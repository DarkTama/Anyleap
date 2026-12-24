//! Notifications the Companion pushes (SPEC-35 Phase 2a), fed into the same pipeline as
//! the adb poller's. Titles and texts are never logged.
use super::linking::{companion_serial, SERIAL_PREFIX};
use super::store::now_ms;
use crate::phone_files::{ParsedChatEntry, ParsedNotificationRecord, PhoneNotification};
use crate::phone_hub::apps::resolve_app_label_for_identity;
use crate::phone_hub::messages::MessageStore;
use crate::phone_hub::poller::{
    publish_notifications, PhoneMessagesUpdatedEvent, PhoneNotificationsEvent,
};
use crate::phone_hub::PhoneHubState;
use anyleap_proto::notif::{ActionResult, NotifWire, MAX_REPLY_CHARS};
use anyleap_proto::phone::PhoneMsg;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

/// How long the phone has to answer a dismiss or reply.
pub(super) const ACTION_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const NOT_CONNECTED: &str = "The phone is not connected";
pub(super) const NO_ANSWER: &str = "The phone did not answer";
const SAME_NAME: &str = "Two chats have this name. Answer this one on the phone.";

fn outcome(result: ActionResult) -> Result<(), String> {
    Err(match result {
        ActionResult::Ok => return Ok(()),
        ActionResult::Gone => "This notification is no longer on the phone",
        ActionResult::NotAllowed => "The phone did not allow this action",
        // Only Do Not Disturb answers `NeedsUser`; here it can only be a misbehaving phone.
        ActionResult::Failed | ActionResult::NeedsUser => NO_ANSWER,
    }
    .to_string())
}

impl super::PhoneLink {
    /// Ask the phone for one action and wait for its answer. Losing the link drops the
    /// phone's live state, and the sender with it, so the wait ends at once.
    async fn ask(
        &self,
        device_id: &str,
        request: impl FnOnce(u32) -> PhoneMsg,
        wait: Duration,
    ) -> Result<(), String> {
        outcome(self.ask_result(device_id, request, wait).await?)
    }

    /// `ask` that hands the phone's answer to the caller, for a request with its own wording.
    pub(super) async fn ask_result(
        &self,
        device_id: &str,
        request: impl FnOnce(u32) -> PhoneMsg,
        wait: Duration,
    ) -> Result<ActionResult, String> {
        // An answer that never came counts as a failure here; callers that must tell the
        // two apart use `ask_answered`.
        Ok(self
            .ask_answered(device_id, request, wait)
            .await?
            .unwrap_or(ActionResult::Failed))
    }

    /// `ask_result` that says when there was no answer: `None` after the wait or when the
    /// link was lost.
    pub(super) async fn ask_answered(
        &self,
        device_id: &str,
        request: impl FnOnce(u32) -> PhoneMsg,
        wait: Duration,
    ) -> Result<Option<ActionResult>, String> {
        let server = self.server().ok_or(NOT_CONNECTED)?;
        let id = self.next_action.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        self.live
            .lock()
            .unwrap()
            .phones
            .get_mut(device_id)
            .ok_or(NOT_CONNECTED)?
            .pending
            .insert(id, answer);
        server.send(device_id, &request(id)).await;
        let result = tokio::time::timeout(wait, answered).await;
        if let Some(phone) = self.live.lock().unwrap().phones.get_mut(device_id) {
            phone.pending.remove(&id);
        }
        Ok(match result {
            Ok(Ok(result)) => Some(result),
            _ => None,
        })
    }

    pub(crate) async fn dismiss(
        &self,
        serial: &str,
        key: &str,
        wait: Duration,
    ) -> Result<(), String> {
        let device_id = self.connected_device_for(serial).ok_or(NOT_CONNECTED)?;
        let key = key.to_string();
        self.ask(&device_id, |id| PhoneMsg::Dismiss { id, key }, wait)
            .await
    }

    /// Answer a chat through its newest notification that allows it. Returns the text sent.
    pub(crate) async fn reply(
        &self,
        store: &Mutex<MessageStore>,
        serial: &str,
        conversation: &str,
        text: &str,
        wait: Duration,
    ) -> Result<String, String> {
        let text: String = text.trim().chars().take(MAX_REPLY_CHARS).collect();
        if text.is_empty() {
            return Err("Type a reply first".to_string());
        }
        let device_id = self.connected_device_for(serial).ok_or(NOT_CONNECTED)?;
        let items = self.replyable_items(&device_id);
        let chats = self.chats(store, serial, &items);
        let matching: Vec<&NotifWire> = chats
            .iter()
            .zip(&items)
            .filter(|(chat, _)| *chat == conversation)
            .map(|(_, wire)| wire)
            .collect();
        // A name alone does not tell two people apart: better nothing than the wrong one.
        let named_only = |n: &&NotifWire| {
            [&n.shortcut, &n.conversation_title]
                .iter()
                .all(|id| id.as_deref().is_none_or(str::is_empty))
        };
        if matching.len() > 1 && matching.iter().any(named_only) {
            return Err(SAME_NAME.to_string());
        }
        let key = matching
            .into_iter()
            .max_by_key(|wire| wire.posted_ms)
            .map(|wire| wire.key.clone())
            .ok_or("This conversation cannot be answered from the PC right now")?;
        let sent = text.clone();
        self.ask(&device_id, |id| PhoneMsg::Reply { id, key, text }, wait)
            .await?;
        Ok(sent)
    }

    /// The conversation of each item, as the store files it. The lock ends here.
    fn chats(&self, store: &Mutex<MessageStore>, serial: &str, items: &[NotifWire]) -> Vec<String> {
        let Some(store_key) = self.message_key_for(serial) else {
            return Vec::new();
        };
        let store = store.lock().unwrap_or_else(|e| e.into_inner());
        to_records(items)
            .iter()
            .map(|rec| store.chat_of(&store_key, rec))
            .collect()
    }

    fn replyable_items(&self, device_id: &str) -> Vec<NotifWire> {
        let mut items = self.notifications(device_id).unwrap_or_default();
        items.retain(|n| n.can_reply);
        items
    }

    /// The conversations of this phone that can be answered now.
    pub(crate) fn replyable(&self, store: &Mutex<MessageStore>, serial: &str) -> HashSet<String> {
        let Some(device_id) = self.connected_device_for(serial) else {
            return HashSet::new();
        };
        self.chats(store, serial, &self.replyable_items(&device_id))
            .into_iter()
            .collect()
    }
}

pub(crate) fn replyable(
    app: &AppHandle,
    store: &Mutex<MessageStore>,
    serial: &str,
) -> HashSet<String> {
    super::state(app)
        .map(|l| l.replyable(store, serial))
        .unwrap_or_default()
}

fn messages_updated(app: &AppHandle, serial: &str, conversation_key: &str) {
    let _ = app.emit(
        "phone-messages-updated",
        PhoneMessagesUpdatedEvent {
            serial: serial.to_string(),
            conversation_key: conversation_key.to_string(),
        },
    );
}

#[tauri::command]
pub async fn phone_link_dismiss(app: AppHandle, serial: String, key: String) -> Result<(), String> {
    super::state(&app)?
        .dismiss(&serial, &key, ACTION_TIMEOUT)
        .await
}

#[tauri::command]
pub async fn phone_link_reply(
    app: AppHandle,
    serial: String,
    conversation_key: String,
    text: String,
) -> Result<(), String> {
    let link = super::state(&app)?;
    let store_key = link.message_key_for(&serial).ok_or(NOT_CONNECTED)?;
    let state = app.try_state::<PhoneHubState>().ok_or(NOT_CONNECTED)?;
    // What already says this, so the app's own update is recognised if it beats the answer.
    let before = state
        .messages
        .lock()
        .ok()
        .map(|store| store.lines_with_text(&store_key, &conversation_key, text.trim()))
        .unwrap_or_default();
    let sent = link
        .reply(
            &state.messages,
            &serial,
            &conversation_key,
            &text,
            ACTION_TIMEOUT,
        )
        .await?;
    if let Ok(mut store) = state.messages.lock() {
        store.echo(&store_key, &conversation_key, &sent, now_ms(), &before);
    }
    messages_updated(&app, &serial, &conversation_key);
    Ok(())
}

/// The time a stored history entry is identified by, as adb reads it: the notification's own
/// `when`, else its post time. Ordering, toasts and "newest" keep using `posted_ms`.
pub(crate) fn identity_unix(n: &NotifWire) -> i64 {
    if n.when_ms > 0 {
        n.when_ms / 1000
    } else {
        n.posted_ms / 1000
    }
}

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
                dismissable: n.clearable,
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
                    from_me: m.from_me,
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
    let identities: HashMap<&str, i64> = items
        .iter()
        .map(|n| (n.key.as_str(), identity_unix(n)))
        .collect();
    publish_notifications(
        app,
        &state,
        serial,
        &companion_serial(device_id),
        &identity,
        &to_records(&items),
        |r| {
            let when = identities
                .get(r.base.key.as_str())
                .copied()
                .unwrap_or(r.base.posted_unix);
            (label(app, &state, &identity, r), when)
        },
    );
    // What can be answered may have changed without a new message.
    messages_updated(app, serial, "");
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
            serial: serial.clone(),
            items: Vec::new(),
        },
    );
    messages_updated(app, &serial, "");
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
            from_me: false,
        };
        let wire = NotifWire {
            key: "0|com.example.chat|7|null|10100".into(),
            package: "com.example.chat".into(),
            app_label: None,
            title: "Sam".into(),
            text: "second".into(),
            posted_ms: 1_700_000_200_999,
            when_ms: 0,
            shortcut: Some("conv_sam".into()),
            conversation_title: Some("Crew".into()),
            is_group: true,
            is_messaging: true,
            messages: vec![
                line("first", 1_700_000_100_000),
                line("second", 1_700_000_200_000),
            ],
            can_reply: true,
            clearable: false,
        };
        assert_eq!(
            to_records(std::slice::from_ref(&wire)),
            parse_dumpsys_notifications_rich(dumpsys)
        );
        // Only the Companion can clear one.
        let clearable = NotifWire {
            clearable: true,
            ..wire
        };
        assert!(to_records(&[clearable])[0].base.dismissable);
    }

    /// One notification, read over adb and by the Companion, is one history entry, also when
    /// its `when` and its post time lie in different seconds.
    #[cfg(windows)]
    #[test]
    fn one_notification_over_adb_and_the_wire_is_one_history_entry() {
        use crate::phone_hub::poller::PhoneHubNotification;
        use crate::phone_hub::vault::{
            AppNotificationPolicy, NotificationStorageConfig, RetentionPolicy, VaultStore,
        };

        let dumpsys = r#"Current Notification Manager state:
  Notification List:
    NotificationRecord(0x0123abcd: pkg=com.example.chat user=UserHandle{0} id=7 tag=null importance=4 key=0|com.example.chat|7|null|10100: Notification(channel=dm shortcut=conv_sam flags=AUTO_CANCEL category=msg vis=PRIVATE))
      key=0|com.example.chat|7|null|10100
      notification=
            when=1700000200000
            extras={
                android.title=String (Sam)
                android.text=String (hello there)
            }
      mCreationTimeMs=1700000100999
"#;
        let adb = parse_dumpsys_notifications_rich(dumpsys);
        assert_eq!(adb.len(), 1);
        assert_eq!(adb[0].base.posted_unix, 1_700_000_200);

        // The phone read the same notification, posted (again) in another second.
        let wire = NotifWire {
            key: "0|com.example.chat|7|null|10100".into(),
            package: "com.example.chat".into(),
            app_label: None,
            title: "Sam".into(),
            text: "hello there".into(),
            posted_ms: 1_700_000_301_500,
            when_ms: 1_700_000_200_000,
            shortcut: None,
            conversation_title: None,
            is_group: false,
            is_messaging: false,
            messages: vec![],
            can_reply: false,
            clearable: true,
        };
        assert_eq!(identity_unix(&wire), 1_700_000_200);
        // Ordering keeps the post time.
        assert_eq!(
            to_records(std::slice::from_ref(&wire))[0].base.posted_unix,
            1_700_000_301
        );
        // No `when`: the post time is the identity.
        let no_when = NotifWire {
            when_ms: 0,
            ..wire.clone()
        };
        assert_eq!(identity_unix(&no_when), 1_700_000_301);

        let item = |posted_unix: i64, identity_unix: i64| PhoneHubNotification {
            key: wire.key.clone(),
            package: wire.package.clone(),
            app_label: "Chat".into(),
            title: "Sam".into(),
            text: "hello there".into(),
            posted_unix,
            identity_unix,
            dismissable: false,
        };
        let dir = std::env::temp_dir().join(format!("anyleap_twin_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = VaultStore::new_with_dir(dir.clone());
        let mut per_app = std::collections::HashMap::new();
        per_app.insert(
            "com.example.chat".to_string(),
            AppNotificationPolicy {
                retention: RetentionPolicy::History,
                retention_days: 30,
                money_sources: Vec::new(),
                sensitive: false,
            },
        );
        let cfg = NotificationStorageConfig {
            history_enabled: true,
            per_app,
            ..Default::default()
        };
        store.apply_config(cfg, 1_700_000_400).unwrap();
        store
            .ingest_notifications(
                "HW1",
                &[item(adb[0].base.posted_unix, adb[0].base.posted_unix)],
                1_700_000_400,
            )
            .unwrap();
        store
            .ingest_notifications(
                "HW1",
                &[item(1_700_000_301, identity_unix(&wire))],
                1_700_000_401,
            )
            .unwrap();
        assert_eq!(store.history_vault().entries.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
