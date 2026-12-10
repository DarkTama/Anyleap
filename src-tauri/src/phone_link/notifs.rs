//! Notifications the Companion pushes (SPEC-35 Phase 2a), fed into the same pipeline as
//! the adb poller's. Titles and texts are never logged.
use super::linking::{companion_serial, SERIAL_PREFIX};
use crate::phone_files::{ParsedChatEntry, ParsedNotificationRecord, PhoneNotification};
use crate::phone_hub::apps::resolve_app_label_for_identity;
use crate::phone_hub::poller::{publish_notifications, PhoneNotificationsEvent};
use crate::phone_hub::PhoneHubState;
use anyleap_proto::notif::NotifWire;
use tauri::{AppHandle, Emitter, Manager};

/// The records the dumpsys parser would give for the same notifications.
pub(crate) fn to_records(items: &[NotifWire]) -> Vec<ParsedNotificationRecord> {
    items
        .iter()
        .map(|n| ParsedNotificationRecord {
            base: PhoneNotification {
                key: n.key.clone(),
                package: n.package.clone(),
                app_label: n.app_label.clone(),
                title: n.title.clone(),
                text: n.text.clone(),
                posted_unix: n.posted_ms / 1000,
            },
            shortcut: n.shortcut.clone(),
            conversation_title: n.conversation_title.clone(),
            is_group: n.is_group,
            is_messaging: n.is_messaging,
            messages: n
                .messages
                .iter()
                .map(|m| ParsedChatEntry {
                    sender: m.sender.clone(),
                    text: m.text.clone(),
                    timestamp_ms: m.ts_ms,
                })
                .collect(),
        })
        .collect()
}

/// The phone's own label wins; the desktop's app list fills the gaps.
fn label(
    app: &AppHandle,
    state: &PhoneHubState,
    identity: &str,
    record: &ParsedNotificationRecord,
) -> String {
    record.base.app_label.clone().unwrap_or_else(|| {
        resolve_app_label_for_identity(app, state, identity, &record.base.package, None)
    })
}

/// Put the stored snapshot of `device_id` through the pipeline, under `serial`.
pub(crate) fn publish(app: &AppHandle, device_id: &str, serial: &str) {
    let (Ok(link), Some(state)) = (super::state(app), app.try_state::<PhoneHubState>()) else {
        return;
    };
    let Some(items) = link.notifications(device_id) else {
        return;
    };
    let identity = link.identity_for(device_id);
    publish_notifications(
        app,
        &state,
        serial,
        &companion_serial(device_id),
        &identity,
        &to_records(&items),
        |r| label(app, &state, &identity, r),
    );
}

/// A view asked about `serial`. The phone sends only changes, and the entry serial changes
/// when adb comes or goes, so the stored snapshot is sent again.
pub(crate) fn republish(app: &AppHandle, serial: &str) {
    if let Some(device_id) = super::state(app)
        .ok()
        .and_then(|l| l.connected_device_for(serial))
    {
        publish(app, &device_id, serial);
    }
}

/// The answer to a one-off fetch: `None` when adb is the source for `serial`.
pub(crate) fn snapshot(
    app: &AppHandle,
    state: &PhoneHubState,
    serial: &str,
) -> Option<Result<Vec<PhoneNotification>, String>> {
    let link = super::state(app).ok()?;
    let provided = link.connected_device_for(serial).and_then(|id| {
        let items = link.notifications(&id)?;
        Some((link.identity_for(&id), items))
    });
    let Some((identity, items)) = provided else {
        return serial
            .starts_with(SERIAL_PREFIX)
            .then(|| Err("Waiting for the phone".to_string()));
    };
    Some(Ok(to_records(&items)
        .into_iter()
        .map(|r| {
            let app_label = Some(label(app, state, &identity, &r));
            PhoneNotification {
                app_label,
                ..r.base
            }
        })
        .collect()))
}

/// The link is gone: its list goes with it. Conversations stay.
pub(crate) fn lost(app: &AppHandle, device_id: &str) {
    let serial = super::state(app)
        .ok()
        .and_then(|l| l.entry_serial(device_id))
        .unwrap_or_else(|| companion_serial(device_id));
    let _ = app.emit(
        "phone-notifications",
        PhoneNotificationsEvent {
            serial,
            items: Vec::new(),
        },
    );
}

/// History captured before the phone was linked joins the phone's own.
pub(crate) fn linked(app: &AppHandle, device_id: &str, hw_serial: &str) {
    let Some(state) = app.try_state::<PhoneHubState>() else {
        return;
    };
    let Ok(mut vault) = state.notification_vault.lock() else {
        return;
    };
    if crate::phone_hub::vault::ensure_vault_dir(app, &mut vault).is_err() {
        return;
    }
    if vault
        .rekey_device(&companion_serial(device_id), hw_serial)
        .is_err()
    {
        eprintln!("[phone-link] history of {device_id} was not moved");
    }
}

/// An unpaired phone leaves no conversations behind.
pub(crate) fn forget(app: &AppHandle, device_id: &str) {
    if let Some(state) = app.try_state::<PhoneHubState>() {
        if let Ok(mut messages) = state.messages.lock() {
            messages.clear(&companion_serial(device_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_files::parse_dumpsys_notifications_rich;
    use anyleap_proto::notif::{ChatLineWire, NotifWire};

    #[test]
    fn to_records_matches_dumpsys_shape() {
        let dumpsys = r#"Current Notification Manager state:
  Notification List:
    NotificationRecord(0x0123abcd: pkg=com.example.chat user=UserHandle{0} id=7 tag=null importance=4 key=0|com.example.chat|7|null|10100: Notification(channel=dm shortcut=conv_sam flags=AUTO_CANCEL category=msg vis=PRIVATE))
      key=0|com.example.chat|7|null|10100
      notification=
            when=1700000200000/1700000200000
            extras={
                android.title=String (Sam)
                android.text=String (second)
                android.conversationTitle=String (Crew)
                android.isGroupConversation=Boolean (true)
                android.template=String (android.app.Notification$MessagingStyle)
                android.messages=Bundle[] (2)
                  [0] Bundle[{sender=Sam, text=first, time=1700000100000}]
                  [1] Bundle[{sender=Sam, text=second, time=1700000200000}]
            }
"#;
        let line = |text: &str, ts_ms| ChatLineWire {
            sender: "Sam".into(),
            text: text.into(),
            ts_ms,
        };
        let wire = NotifWire {
            key: "0|com.example.chat|7|null|10100".into(),
            package: "com.example.chat".into(),
            app_label: None,
            title: "Sam".into(),
            text: "second".into(),
            posted_ms: 1_700_000_200_999,
            shortcut: Some("conv_sam".into()),
            conversation_title: Some("Crew".into()),
            is_group: true,
            is_messaging: true,
            messages: vec![
                line("first", 1_700_000_100_000),
                line("second", 1_700_000_200_000),
            ],
            can_reply: true,
            clearable: true,
        };
        assert_eq!(
            to_records(&[wire]),
            parse_dumpsys_notifications_rich(dumpsys)
        );
    }
}
