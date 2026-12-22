//! Do Not Disturb of the phone as the desktop shows and switches it (SPEC-35 Phase 2b).
//! Nothing here is logged beyond ids and results.

use super::notifs::{ACTION_TIMEOUT, NOT_CONNECTED, NO_ANSWER};
use super::{state, PhoneLink};
use anyleap_proto::notif::ActionResult;
use anyleap_proto::phone::PhoneMsg;
use serde::Serialize;
use std::future::Future;
use std::time::Duration;
use tauri::AppHandle;

const ALLOW_ACCESS: &str = "Allow notification access in AnyLeap on the phone first.";
const NOT_TURNED_ON: &str =
    "The phone did not turn Do Not Disturb on. Check its Do Not Disturb settings.";
const NOT_TURNED_OFF: &str =
    "The phone did not turn Do Not Disturb off. Check its Do Not Disturb settings.";
/// How long the phone has to report that adb ended Do Not Disturb.
const SETTLE: Duration = Duration::from_secs(3);

/// What the Do Not Disturb card shows.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDnd {
    pub on: bool,
    pub can_set: bool,
    pub connected: bool,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DndOutcome {
    Done,
    /// Android only lets the user end it: the phone was asked to tell them how.
    AskedOnPhone,
}

impl PhoneLink {
    /// The last reported state of the phone behind `serial`, also while it is offline.
    pub(crate) fn dnd(&self, serial: &str) -> Option<CompanionDnd> {
        let phone = self.phone_for(serial)?;
        let reported = *self.dnd.borrow().get(&phone.device_id)?;
        Some(CompanionDnd {
            on: reported.on,
            can_set: reported.can_set,
            connected: phone.connected,
        })
    }

    /// The adb entry that is this phone: live, and linked by hardware serial, never by
    /// position in the list.
    pub(crate) fn adb_serial_of(&self, device_id: &str) -> Option<String> {
        let hw = self
            .store
            .list()
            .into_iter()
            .find(|p| p.device_id == device_id)?
            .hw_serial?;
        self.live
            .lock()
            .unwrap()
            .adb
            .iter()
            .find(|d| d.state == "device" && d.hw_serial.as_deref() == Some(hw.as_str()))
            .map(|d| d.serial.clone())
    }

    /// Wait until the phone has reported Do Not Disturb off. A report that arrived before
    /// this call counts.
    async fn dnd_reported_off(&self, device_id: &str, wait: Duration) -> bool {
        let mut seen = self.dnd.subscribe();
        let off = seen.wait_for(|m| m.get(device_id).is_some_and(|d| !d.on));
        tokio::time::timeout(wait, off)
            .await
            .is_ok_and(|r| r.is_ok())
    }

    /// Turn Do Not Disturb on or off. The phone ends what the app started itself; what the user
    /// started is ended over adb when adb already reaches this phone, else the user is told
    /// on the phone. `adb_off` gets the linked adb serial.
    pub(crate) async fn set_dnd<F, Fut>(
        &self,
        serial: &str,
        on: bool,
        adb_off: F,
        wait: Duration,
        settle: Duration,
    ) -> Result<DndOutcome, String>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        let device_id = self
            .phone_for(serial)
            .filter(|p| p.connected)
            .map(|p| p.device_id)
            .ok_or(NOT_CONNECTED)?;
        let adb = self.adb_serial_of(&device_id);
        // Without adb the phone is the only way left, so the first request already asks.
        let ask_first = !on && adb.is_none();
        let ask = |ask_user| {
            self.ask_answered(
                &device_id,
                move |id| PhoneMsg::SetDnd { id, on, ask_user },
                wait,
            )
        };
        let answer = ask(ask_first).await?;
        match answer {
            Some(ActionResult::Ok) => return Ok(DndOutcome::Done),
            Some(ActionResult::NotAllowed) => return Err(ALLOW_ACCESS.to_string()),
            Some(ActionResult::Failed) => {
                return Err(if on { NOT_TURNED_ON } else { NOT_TURNED_OFF }.to_string())
            }
            Some(ActionResult::NeedsUser) if !on => {}
            // No answer, or one that makes no sense for this request.
            _ => return Err(NO_ANSWER.to_string()),
        }
        if ask_first {
            return Ok(DndOutcome::AskedOnPhone);
        }
        if let Some(adb) = adb {
            // A failing or hanging command only means the user is asked instead.
            let ended = matches!(tokio::time::timeout(wait, adb_off(adb)).await, Ok(Ok(())));
            if ended && self.dnd_reported_off(&device_id, settle).await {
                return Ok(DndOutcome::Done);
            }
        }
        match ask(true).await? {
            Some(ActionResult::Ok) => Ok(DndOutcome::Done),
            Some(ActionResult::NeedsUser) => Ok(DndOutcome::AskedOnPhone),
            Some(ActionResult::NotAllowed) => Err(ALLOW_ACCESS.to_string()),
            Some(ActionResult::Failed) => Err(NOT_TURNED_OFF.to_string()),
            _ => Err(NO_ANSWER.to_string()),
        }
    }
}

#[tauri::command]
pub fn phone_link_dnd(app: AppHandle, serial: String) -> Option<CompanionDnd> {
    state(&app).ok()?.dnd(&serial)
}

#[tauri::command]
pub async fn phone_link_set_dnd(
    app: AppHandle,
    serial: String,
    on: bool,
) -> Result<DndOutcome, String> {
    let link = state(&app)?;
    let adb = |serial: String| {
        let app = app.clone();
        async move { crate::commands::set_dnd_over_adb(&app, &serial, false).await }
    };
    link.set_dnd(&serial, on, adb, ACTION_TIMEOUT, SETTLE).await
}
