use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::phone_files::ParsedNotificationRecord;
use crate::phone_hub::apps::resolve_app_label_cached;
use crate::phone_hub::{validate_serial, PhoneHubState};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub sender: String,
    pub text: String,
    pub timestamp_ms: i64,
    /// The phone user wrote it.
    #[serde(default)]
    pub from_me: bool,
    /// Sent from this PC and not yet seen in the app's own notification.
    #[serde(default)]
    pub local_echo: bool,
    /// The app's `(sender, time)` for a line sent from this PC, so it is not added again.
    #[serde(skip)]
    pub adopted: Option<(String, i64)>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub package: String,
    pub app_label: String,
    pub key: String,
    pub title: String,
    pub is_group: bool,
    pub messages: Vec<ChatMessage>,
    pub unread: u32,
    /// Filled in when read: whether the phone can take a reply right now.
    #[serde(default)]
    pub can_reply: bool,
}

#[derive(Default)]
pub struct MessageStore {
    by_serial: HashMap<String, HashMap<String, Conversation>>,
    /// What each notification key of a phone has stood for while it was there.
    known: HashMap<String, HashMap<String, Known>>,
}

struct Known {
    /// `None` once the key has stood for more than one chat: it is never trusted again.
    chat: Option<String>,
    /// The titles and people seen under it.
    names: HashSet<String>,
}

/// Bounds of that memory; a key or name beyond them is simply not remembered.
const MAX_KNOWN_KEYS: usize = 512;
const MAX_KNOWN_NAMES: usize = 32;

const MAX_MESSAGES_PER_CONVERSATION: usize = 200;
/// How far apart an echo and the app's copy of it may be dated.
const ECHO_WINDOW_MS: i64 = 120_000;
const SELF_SENDER: &str = "You";

/// Whether `name` is the phone user's in this notification.
fn is_own(rec: &ParsedNotificationRecord, name: &str) -> bool {
    name == SELF_SENDER || rec.messages.iter().any(|m| m.from_me && m.sender == name)
}

/// The people in a notification other than the phone user. A line without a name of its own
/// carries the title, which may be the user's, so those do not count.
fn others(rec: &ParsedNotificationRecord) -> impl Iterator<Item = &str> {
    rec.messages
        .iter()
        .filter(|m| !m.from_me && !is_own(rec, &m.sender))
        .map(|m| m.sender.as_str())
}

/// Who or what a chat without a conversation title is with, and whether the title says so;
/// `None` when the notification does not tell. After a reply many apps title it with the
/// user's own name, so only then does the sole other person stand in for the title.
fn chat_name(rec: &ParsedNotificationRecord) -> Option<(&str, bool)> {
    let title = rec.base.title.as_str();
    let by_title = (!is_own(rec, title)).then_some((title, true));
    let replied = rec.messages.iter().any(|m| m.from_me);
    let name = if rec.messages.is_empty() {
        Some((title, true))
    } else if rec.is_group || (!replied && !title.is_empty() && !is_own(rec, title)) {
        by_title
    } else {
        let mut people = others(rec);
        match people.next() {
            None => None,
            Some(first) if !people.all(|s| s == first) => by_title,
            Some(first) if first == title => Some((first, true)),
            // A title that is neither the person's nor the user's may be a group's.
            Some(first) => is_own(rec, title).then_some((first, false)),
        }
    };
    name.filter(|(name, _)| !name.is_empty())
}

/// The id the app gave the chat, which outlives any change of names.
fn chat_id(rec: &ParsedNotificationRecord) -> Option<&str> {
    rec.shortcut
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| rec.conversation_title.as_deref().filter(|s| !s.is_empty()))
}

/// Whether the notification says for certain which chat it is.
fn is_certain(rec: &ParsedNotificationRecord) -> bool {
    chat_id(rec).is_some() || chat_name(rec).is_some_and(|(_, by_title)| by_title)
}

/// Whether nothing in an uncertain notification speaks against the remembered chat.
fn fits(known: &Known, rec: &ParsedNotificationRecord) -> bool {
    let title = rec.base.title.as_str();
    (title.is_empty() || is_own(rec, title) || known.names.contains(title))
        && others(rec).all(|s| known.names.contains(s))
}

/// Which conversation a notification belongs to.
pub(crate) fn conversation_key(rec: &ParsedNotificationRecord) -> String {
    let conv_id = chat_id(rec)
        .or_else(|| chat_name(rec).map(|(name, _)| name))
        .unwrap_or(rec.base.key.as_str());
    format!("{}::{conv_id}", rec.base.package)
}

impl MessageStore {
    pub(crate) fn ingest(
        &mut self,
        serial: &str,
        records: &[ParsedNotificationRecord],
        labels: &HashMap<String, String>,
    ) -> Vec<String> {
        let mut changed = Vec::new();
        // The list is all the phone shows now: what is gone from it is forgotten.
        if let Some(keys) = self.known.get_mut(serial) {
            let live: HashSet<&str> = records.iter().map(|r| r.base.key.as_str()).collect();
            keys.retain(|key, _| live.contains(key.as_str()));
        }

        for rec in records {
            if !rec.is_messaging {
                continue;
            }

            let key = self.chat_of(serial, rec);
            self.remember(serial, rec, &key);
            let convs = self.by_serial.entry(serial.to_string()).or_default();

            let app_label = labels
                .get(&rec.base.package)
                .cloned()
                .or_else(|| rec.base.app_label.clone())
                .unwrap_or_else(|| rec.base.package.clone());

            // A chat known only from memory keeps the title it has.
            let name = rec
                .conversation_title
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| chat_name(rec).map(|(name, _)| name))
                .filter(|_| key == conversation_key(rec));
            let title = name.unwrap_or(&app_label).to_string();

            let mut incoming: Vec<ChatMessage> = if !rec.messages.is_empty() {
                rec.messages
                    .iter()
                    .map(|m| ChatMessage {
                        sender: m.sender.clone(),
                        text: m.text.clone(),
                        timestamp_ms: m.timestamp_ms,
                        from_me: m.from_me,
                        local_echo: false,
                        adopted: None,
                    })
                    .collect()
            } else if !rec.base.text.is_empty() {
                let (sender, text) = if rec.is_group || rec.conversation_title.is_some() {
                    if let Some((s, t)) = rec.base.text.split_once(": ") {
                        (s.trim().to_string(), t.to_string())
                    } else {
                        (title.clone(), rec.base.text.clone())
                    }
                } else {
                    (title.clone(), rec.base.text.clone())
                };
                vec![ChatMessage {
                    sender,
                    text,
                    timestamp_ms: rec.base.posted_unix.saturating_mul(1000),
                    from_me: false,
                    local_echo: false,
                    adopted: None,
                }]
            } else {
                Vec::new()
            };

            if incoming.is_empty() {
                continue;
            }

            // A notification that names only the user leaves a known title alone.
            let named = name.is_some();
            let conv = convs.entry(key.clone()).or_insert_with(|| Conversation {
                package: rec.base.package.clone(),
                app_label: app_label.clone(),
                key: key.clone(),
                title: title.clone(),
                is_group: rec.is_group,
                messages: Vec::new(),
                unread: 0,
                can_reply: false,
            });
            let label_changed = conv.app_label != app_label;
            conv.app_label = app_label;
            if named {
                conv.title = title;
            }
            conv.is_group |= rec.is_group;

            let mut added = 0u32;
            let mut adopted = false;
            let oldest_retained = if conv.messages.len() >= MAX_MESSAGES_PER_CONVERSATION {
                conv.messages.first().map(|m| m.timestamp_ms)
            } else {
                None
            };

            for msg in incoming.drain(..) {
                if let Some(floor_ts) = oldest_retained {
                    if msg.timestamp_ms < floor_ts {
                        continue;
                    }
                }
                let duplicate = conv.messages.iter().any(|existing| {
                    // The user's own line is named differently by adb and by the Companion.
                    let both_mine = existing.from_me && msg.from_me;
                    let same = |sender: &str, ts: i64| {
                        ts == msg.timestamp_ms && (both_mine || sender == msg.sender)
                    };
                    existing.text == msg.text
                        && (same(&existing.sender, existing.timestamp_ms)
                            || existing
                                .adopted
                                .as_ref()
                                .is_some_and(|(sender, ts)| same(sender, *ts)))
                });
                if duplicate {
                    continue;
                }
                // Only the user's own line can be the app's copy of a reply sent from here.
                // The app may send it long after, but not once someone else has spoken.
                let echoed = conv.messages.iter().position(|e| {
                    let gap = msg.timestamp_ms - e.timestamp_ms;
                    msg.from_me
                        && e.local_echo
                        && e.text == msg.text
                        && gap >= -ECHO_WINDOW_MS
                        && (gap <= ECHO_WINDOW_MS
                            || !conv.messages.iter().any(|o| {
                                !o.from_me
                                    && o.timestamp_ms > e.timestamp_ms
                                    && o.timestamp_ms < msg.timestamp_ms
                            }))
                });
                if let Some(index) = echoed {
                    let echo = &mut conv.messages[index];
                    echo.local_echo = false;
                    echo.adopted = Some((msg.sender, msg.timestamp_ms));
                    adopted = true;
                } else {
                    conv.messages.push(msg);
                    added = added.saturating_add(1);
                }
            }

            if added > 0 {
                conv.messages.sort_by_key(|m| m.timestamp_ms);
                if conv.messages.len() > MAX_MESSAGES_PER_CONVERSATION {
                    let drop_n = conv.messages.len() - MAX_MESSAGES_PER_CONVERSATION;
                    conv.messages.drain(..drop_n);
                }
                conv.unread = conv.unread.saturating_add(added);
            }
            if (added > 0 || adopted || label_changed) && !changed.contains(&key) {
                changed.push(key);
            }
        }

        changed
    }

    /// The conversation a notification of this phone belongs to. What is shown and where a
    /// reply goes both ask here.
    pub(crate) fn chat_of(&self, serial: &str, rec: &ParsedNotificationRecord) -> String {
        let remembered = (!is_certain(rec))
            .then(|| self.known.get(serial)?.get(&rec.base.key))
            .flatten()
            .filter(|known| fits(known, rec))
            .and_then(|known| known.chat.clone());
        remembered.unwrap_or_else(|| conversation_key(rec))
    }

    /// Note what a notification says about its key; `chat` is what `chat_of` answered.
    fn remember(&mut self, serial: &str, rec: &ParsedNotificationRecord, chat: &str) {
        let keys = self.known.entry(serial.to_string()).or_default();
        let certain = is_certain(rec);
        if !certain {
            if let Some(known) = keys.get_mut(&rec.base.key) {
                if !fits(known, rec) {
                    known.chat = None;
                }
                return;
            }
            // Nothing to learn from a notification that names nobody.
            if chat_name(rec).is_none() {
                return;
            }
        }
        if keys.len() >= MAX_KNOWN_KEYS && !keys.contains_key(&rec.base.key) {
            return;
        }
        let known = keys.entry(rec.base.key.clone()).or_insert_with(|| Known {
            chat: Some(chat.to_string()),
            names: HashSet::new(),
        });
        if known.chat.as_deref() != Some(chat) {
            known.chat = None;
        }
        let title = Some(rec.base.title.as_str()).filter(|t| !t.is_empty() && !is_own(rec, t));
        for name in title.into_iter().chain(others(rec)) {
            if known.names.len() < MAX_KNOWN_NAMES {
                known.names.insert(name.to_string());
            }
        }
    }

    /// `(sender, time)` of the lines in a conversation that say `text`.
    pub(crate) fn lines_with_text(
        &self,
        serial: &str,
        key: &str,
        text: &str,
    ) -> HashSet<(String, i64)> {
        self.by_serial
            .get(serial)
            .and_then(|convs| convs.get(key))
            .into_iter()
            .flat_map(|conv| &conv.messages)
            .filter(|m| m.text == text)
            .map(|m| (m.sender.clone(), m.timestamp_ms))
            .collect()
    }

    /// Show a reply the phone accepted. A line with that text that is not in `before` is the
    /// app's own copy, already here: it becomes the reply instead of gaining a twin.
    pub(crate) fn echo(
        &mut self,
        serial: &str,
        key: &str,
        text: &str,
        now_ms: i64,
        before: &HashSet<(String, i64)>,
    ) {
        let Some(conv) = self.by_serial.get_mut(serial).and_then(|c| c.get_mut(key)) else {
            return;
        };
        let arrived = conv.messages.iter().position(|m| {
            m.from_me
                && m.text == text
                && !m.local_echo
                && m.adopted.is_none()
                && !before.contains(&(m.sender.clone(), m.timestamp_ms))
        });
        match arrived {
            Some(index) => {
                let line = &mut conv.messages[index];
                let sender = std::mem::replace(&mut line.sender, SELF_SENDER.to_string());
                line.adopted = Some((sender, line.timestamp_ms));
                conv.unread = conv.unread.saturating_sub(1);
            }
            None => {
                conv.messages.push(ChatMessage {
                    sender: SELF_SENDER.to_string(),
                    text: text.to_string(),
                    // The PC clock may trail the phone's, which dates every other line.
                    timestamp_ms: conv
                        .messages
                        .last()
                        .map_or(now_ms, |last| now_ms.max(last.timestamp_ms)),
                    from_me: true,
                    local_echo: true,
                    adopted: None,
                });
                conv.messages.sort_by_key(|m| m.timestamp_ms);
            }
        }
    }

    pub fn conversations(&self, serial: &str) -> Vec<Conversation> {
        let Some(map) = self.by_serial.get(serial) else {
            return Vec::new();
        };
        let mut out: Vec<Conversation> = map.values().cloned().collect();
        out.sort_by(|a, b| {
            let ta = a.messages.last().map(|m| m.timestamp_ms).unwrap_or(0);
            let tb = b.messages.last().map(|m| m.timestamp_ms).unwrap_or(0);
            tb.cmp(&ta).then_with(|| a.title.cmp(&b.title))
        });
        out
    }

    pub fn mark_read(&mut self, serial: &str, key: &str) {
        if let Some(map) = self.by_serial.get_mut(serial) {
            if let Some(conv) = map.get_mut(key) {
                conv.unread = 0;
            }
        }
    }

    pub fn clear(&mut self, serial: &str) {
        self.by_serial.remove(serial);
        self.known.remove(serial);
    }

    pub fn clear_all(&mut self) {
        self.by_serial.clear();
        self.known.clear();
    }

    pub(crate) fn refresh_app_labels(
        &mut self,
        serial: &str,
        labels: &HashMap<String, String>,
    ) -> Vec<String> {
        let Some(map) = self.by_serial.get_mut(serial) else {
            return Vec::new();
        };
        let mut changed = Vec::new();
        for conv in map.values_mut() {
            if let Some(label) = labels.get(&conv.package) {
                if conv.app_label != *label {
                    conv.app_label = label.clone();
                    changed.push(conv.key.clone());
                }
            }
        }
        changed
    }

    pub(crate) fn tracked_serials(&self) -> Vec<String> {
        self.by_serial.keys().cloned().collect()
    }
}

#[tauri::command]
pub fn phone_get_conversations(
    app: AppHandle,
    state: State<'_, PhoneHubState>,
    serial: String,
) -> Result<Vec<Conversation>, String> {
    validate_serial(&serial)?;
    let key = crate::phone_hub::poller::message_key(&app, &serial);
    let mut convs = {
        let store = state.messages.lock().map_err(crate::state::poison_error)?;
        store.conversations(&key)
    };
    let replyable = crate::phone_link::notifs::replyable(&app, &state.messages, &serial);
    for conv in &mut convs {
        conv.can_reply = replyable.contains(&conv.key);
        if conv.app_label.is_empty() || conv.app_label == conv.package {
            let resolved = resolve_app_label_cached(&app, &state, &serial, &conv.package, None);
            if resolved != conv.package {
                conv.app_label = resolved;
            }
        }
    }
    Ok(convs)
}

#[tauri::command]
pub fn phone_mark_conversation_read(
    app: AppHandle,
    state: State<'_, PhoneHubState>,
    serial: String,
    key: String,
) -> Result<(), String> {
    validate_serial(&serial)?;
    let device = crate::phone_hub::poller::message_key(&app, &serial);
    let mut store = state.messages.lock().map_err(crate::state::poison_error)?;
    store.mark_read(&device, &key);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_files::parse_dumpsys_notifications_rich;

    #[test]
    fn dedupes_group_messages_with_unicode() {
        let raw = include_str!("../../tests/fixtures/phone_hub/notif_group_chat.txt");
        let records = parse_dumpsys_notifications_rich(raw);
        let mut store = MessageStore::default();
        let mut labels = HashMap::new();
        labels.insert("com.example.chat".to_string(), "Example Chat".to_string());

        let changed = store.ingest("SER1", &records, &labels);
        assert_eq!(changed.len(), 1);
        let convs = store.conversations("SER1");
        assert_eq!(convs.len(), 1);
        assert!(convs[0].is_group);
        assert_eq!(convs[0].title, "Weekend Crew");
        assert_eq!(convs[0].app_label, "Example Chat");
        assert_eq!(convs[0].messages.len(), 3);
        assert_eq!(convs[0].messages[0].sender, "Sam");
        assert_eq!(convs[0].messages[1].sender, "Sam");
        assert_eq!(convs[0].unread, 3);

        // Re-ingesting exact same snapshot must dedupe and report no changes.
        let changed2 = store.ingest("SER1", &records, &labels);
        assert!(changed2.is_empty());
        assert_eq!(store.conversations("SER1")[0].messages.len(), 3);
        assert_eq!(store.conversations("SER1")[0].unread, 3);

        store.mark_read("SER1", &convs[0].key);
        assert_eq!(store.conversations("SER1")[0].unread, 0);
    }

    #[test]
    fn retention_keeps_last_200_messages() {
        let mut store = MessageStore::default();
        let labels = HashMap::new();
        let mut msgs = Vec::new();
        for i in 0..250i64 {
            msgs.push(crate::phone_files::ParsedChatEntry {
                sender: "Alex".to_string(),
                text: format!("msg {i}"),
                timestamp_ms: 1_700_000_000_000 + i * 1000,
                from_me: false,
            });
        }
        let rec = ParsedNotificationRecord {
            base: crate::phone_files::PhoneNotification {
                key: "k1".into(),
                package: "com.example.chat".into(),
                app_label: Some("Chat".into()),
                title: "Alex".into(),
                text: "msg 249".into(),
                posted_unix: 1_700_000_249,
                dismissable: false,
            },
            shortcut: Some("alex_1".into()),
            conversation_title: None,
            is_group: false,
            is_messaging: true,
            messages: msgs,
        };
        store.ingest("SER1", &[rec], &labels);
        let convs = store.conversations("SER1");
        assert_eq!(convs[0].messages.len(), 200);
        assert_eq!(convs[0].messages[0].text, "msg 50");
        assert_eq!(convs[0].messages[199].text, "msg 249");
    }

    #[test]
    fn conversations_are_per_serial_and_clear_empties() {
        let raw1 = include_str!("../../tests/fixtures/phone_hub/notif_messaging_style.txt");
        let raw2 = include_str!("../../tests/fixtures/phone_hub/notif_oem_variant.txt");
        let r1 = parse_dumpsys_notifications_rich(raw1);
        let r2 = parse_dumpsys_notifications_rich(raw2);

        let mut store = MessageStore::default();
        let labels = HashMap::new();
        store.ingest("SER_A", &r1, &labels);
        store.ingest("SER_B", &r2, &labels);

        assert_eq!(store.conversations("SER_A").len(), 1);
        assert_eq!(store.conversations("SER_A")[0].title, "Alex");
        assert_eq!(store.conversations("SER_B").len(), 1);
        assert_eq!(store.conversations("SER_B")[0].title, "Pat");

        store.clear("SER_A");
        assert!(store.conversations("SER_A").is_empty());
        assert_eq!(store.conversations("SER_B").len(), 1);
    }

    #[test]
    fn companion_conversations_survive_adb_cleanup() {
        use crate::phone_hub::poller::disconnect_cleanup_state;
        let raw = include_str!("../../tests/fixtures/phone_hub/notif_messaging_style.txt");
        let records = parse_dumpsys_notifications_rich(raw);
        let state = PhoneHubState::default();
        state
            .messages
            .lock()
            .unwrap()
            .ingest("companion-x", &records, &HashMap::new());
        disconnect_cleanup_state(&state, "adb-serial");
        // What the reaper does with a key adb never lists.
        disconnect_cleanup_state(&state, "companion-x");
        assert_eq!(
            state
                .messages
                .lock()
                .unwrap()
                .conversations("companion-x")
                .len(),
            1
        );
    }

    const ECHO_KEY: &str = "com.example.chat::Sam";

    /// Sam's chat as the app reports it, with these `(sender, text, ts)` lines.
    fn sam(lines: &[(&str, &str, i64)]) -> ParsedNotificationRecord {
        ParsedNotificationRecord {
            base: crate::phone_files::PhoneNotification {
                key: "k1".into(),
                package: "com.example.chat".into(),
                app_label: None,
                title: "Sam".into(),
                text: String::new(),
                posted_unix: 1_700_000_000,
                dismissable: true,
            },
            shortcut: None,
            conversation_title: None,
            is_group: false,
            is_messaging: true,
            messages: lines
                .iter()
                .map(|(sender, text, ts)| crate::phone_files::ParsedChatEntry {
                    sender: sender.to_string(),
                    text: text.to_string(),
                    timestamp_ms: *ts,
                    from_me: matches!(*sender, "Me" | "You"),
                })
                .collect(),
        }
    }

    fn lines(store: &MessageStore) -> Vec<(String, String)> {
        store.conversations("d")[0]
            .messages
            .iter()
            .map(|m| (m.sender.clone(), m.text.clone()))
            .collect()
    }

    fn expect(want: &[(&str, &str)]) -> Vec<(String, String)> {
        want.iter()
            .map(|(s, t)| (s.to_string(), t.to_string()))
            .collect()
    }

    const T: i64 = 1_700_000_000_000;

    #[test]
    fn local_echo_merges_with_app_update() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        store.ingest("d", &[sam(&[("Sam", "where", T)])], &none);
        let before = store.lines_with_text("d", ECHO_KEY, "here");
        store.echo("d", ECHO_KEY, "here", T + 5_000, &before);
        assert_eq!(lines(&store), expect(&[("Sam", "where"), ("You", "here")]));

        // The app's own update repeats the reply, under a name of its choosing.
        let update = sam(&[("Sam", "where", T), ("Me", "here", T + 6_000)]);
        for changed in [vec![ECHO_KEY.to_string()], Vec::new()] {
            assert_eq!(
                store.ingest("d", std::slice::from_ref(&update), &none),
                changed
            );
            assert_eq!(lines(&store), expect(&[("Sam", "where"), ("You", "here")]));
        }
    }

    #[test]
    fn app_update_that_beats_the_answer_is_adopted() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        // An older "ok" from Sam is not the reply being sent.
        store.ingest("d", &[sam(&[("Sam", "ok", T)])], &none);
        let before = store.lines_with_text("d", ECHO_KEY, "ok");
        let update = sam(&[("Sam", "ok", T), ("Me", "ok", T + 6_000)]);
        store.ingest("d", std::slice::from_ref(&update), &none);
        store.echo("d", ECHO_KEY, "ok", T + 7_000, &before);
        assert_eq!(lines(&store), expect(&[("Sam", "ok"), ("You", "ok")]));
        assert!(store.ingest("d", &[update], &none).is_empty());
        assert_eq!(lines(&store).len(), 2);
    }

    #[test]
    fn app_copy_already_signed_you_is_not_doubled() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        store.ingest("d", &[sam(&[("Sam", "where", T)])], &none);
        let before = store.lines_with_text("d", ECHO_KEY, "here");
        let update = sam(&[("Sam", "where", T), ("You", "here", T + 6_000)]);
        store.ingest("d", &[update], &none);
        store.echo("d", ECHO_KEY, "here", T + 7_000, &before);
        assert_eq!(lines(&store), expect(&[("Sam", "where"), ("You", "here")]));
    }

    #[test]
    fn the_other_side_saying_the_same_words_is_kept() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        store.ingest("d", &[sam(&[("Sam", "where", T)])], &none);
        // The app never repeats the reply; Sam answers with the same word.
        let before = store.lines_with_text("d", ECHO_KEY, "ok");
        store.echo("d", ECHO_KEY, "ok", T + 5_000, &before);
        store.ingest("d", &[sam(&[("Sam", "ok", T + 30_000)])], &none);
        assert_eq!(
            lines(&store),
            expect(&[("Sam", "where"), ("You", "ok"), ("Sam", "ok")])
        );
    }

    #[test]
    fn the_same_words_arriving_during_the_send_are_not_taken() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        store.ingest("d", &[sam(&[("Sam", "where", T)])], &none);
        let before = store.lines_with_text("d", ECHO_KEY, "ok");
        store.ingest("d", &[sam(&[("Sam", "ok", T + 4_000)])], &none);
        store.echo("d", ECHO_KEY, "ok", T + 5_000, &before);
        assert_eq!(
            lines(&store),
            expect(&[("Sam", "where"), ("Sam", "ok"), ("You", "ok")])
        );
    }

    #[test]
    fn a_reply_never_sorts_above_the_line_it_answers() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        // The PC clock is behind the phone's.
        store.ingest("d", &[sam(&[("Sam", "where", T)])], &none);
        let before = store.lines_with_text("d", ECHO_KEY, "here");
        store.echo("d", ECHO_KEY, "here", T - 9_000, &before);
        assert_eq!(lines(&store), expect(&[("Sam", "where"), ("You", "here")]));
    }

    #[test]
    fn a_reply_does_not_twin_when_the_user_also_types_on_the_phone() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        store.ingest(
            "d",
            &[sam(&[("Sam", "where", T), ("Me", "wait", T + 1_000)])],
            &none,
        );
        let before = store.lines_with_text("d", ECHO_KEY, "here");
        store.echo("d", ECHO_KEY, "here", T + 5_000, &before);
        store.ingest(
            "d",
            &[sam(&[("Sam", "where", T), ("Me", "here", T + 6_000)])],
            &none,
        );
        assert_eq!(
            lines(&store),
            expect(&[("Sam", "where"), ("Me", "wait"), ("You", "here")])
        );
    }

    #[test]
    fn a_group_member_repeating_the_words_is_not_merged() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        let group = |lines: &[(&str, &str, i64)]| ParsedNotificationRecord {
            is_group: true,
            ..sam(lines)
        };
        store.ingest("d", &[group(&[("Sam", "who is in", T)])], &none);
        let before = store.lines_with_text("d", ECHO_KEY, "me");
        store.echo("d", ECHO_KEY, "me", T + 5_000, &before);
        // Someone who has not written here before.
        store.ingest("d", &[group(&[("Kim", "me", T + 9_000)])], &none);
        assert_eq!(
            lines(&store),
            expect(&[("Sam", "who is in"), ("You", "me"), ("Kim", "me")])
        );
    }

    #[test]
    fn echo_does_not_swallow_a_different_text() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        store.ingest("d", &[sam(&[("Sam", "where", T)])], &none);
        let before = store.lines_with_text("d", ECHO_KEY, "here");
        store.echo("d", ECHO_KEY, "here", T + 5_000, &before);
        store.ingest("d", &[sam(&[("Sam", "good", T + 6_000)])], &none);
        // The same words long afterwards are a new message too.
        store.ingest("d", &[sam(&[("Sam", "here", T + 600_000)])], &none);
        assert_eq!(
            lines(&store),
            expect(&[
                ("Sam", "where"),
                ("You", "here"),
                ("Sam", "good"),
                ("Sam", "here")
            ])
        );
    }

    /// A 1:1 chat without shortcut: `(sender, text, from_me)` under an app-given title.
    fn chat_rec(key: &str, title: &str, lines: &[(&str, &str, bool)]) -> ParsedNotificationRecord {
        let mut rec = sam(&[]);
        rec.base.key = key.into();
        rec.base.title = title.into();
        rec.messages = lines
            .iter()
            .enumerate()
            .map(
                |(i, (sender, text, from_me))| crate::phone_files::ParsedChatEntry {
                    sender: sender.to_string(),
                    text: text.to_string(),
                    timestamp_ms: T + i as i64,
                    from_me: *from_me,
                },
            )
            .collect();
        rec
    }

    fn titles(store: &MessageStore) -> Vec<(String, String)> {
        let mut out: Vec<_> = store
            .conversations("d")
            .into_iter()
            .map(|c| (c.key, c.title))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn a_chat_keeps_its_name_and_key_after_a_reply() {
        let before = chat_rec("k1", "Sam", &[("Sam", "where", false)]);
        let after = chat_rec(
            "k1",
            "Robin",
            &[("Sam", "where", false), ("Robin", "here", true)],
        );
        assert_eq!(conversation_key(&before), conversation_key(&after));
        let mut store = MessageStore::default();
        let none = HashMap::new();
        store.ingest("d", &[before], &none);
        store.ingest("d", &[after], &none);
        assert_eq!(titles(&store), expect(&[(ECHO_KEY, "Sam")]));
    }

    #[test]
    fn chats_that_end_in_the_users_line_keep_apart() {
        let mut store = MessageStore::default();
        store.ingest(
            "d",
            &[
                chat_rec("k1", "You", &[("Sam", "where", false), ("You", "a", true)]),
                chat_rec("k2", "You", &[("Kim", "when", false), ("You", "b", true)]),
            ],
            &HashMap::new(),
        );
        assert_eq!(
            titles(&store),
            expect(&[("com.example.chat::Kim", "Kim"), (ECHO_KEY, "Sam")])
        );
    }

    #[test]
    fn a_notification_naming_only_the_user_guesses_nobody() {
        let only_mine = chat_rec("k9", "You", &[("You", "here", true)]);
        assert_eq!(conversation_key(&only_mine), "com.example.chat::k9");
        // A title known to be the user's leaves the only other person in it.
        let theirs = chat_rec("k6", "You", &[("Sam", "where", false)]);
        assert_eq!(conversation_key(&theirs), "com.example.chat::Sam");
        // A name of the user's own is no better.
        let named = chat_rec("k8", "Robin", &[("Robin", "here", true)]);
        assert_eq!(conversation_key(&named), "com.example.chat::k8");
        // A line with no name of its own carries the title, which here is the user's.
        let nameless = chat_rec(
            "k7",
            "Robin",
            &[("Robin", "where", false), ("Robin", "here", true)],
        );
        assert_eq!(conversation_key(&nameless), "com.example.chat::k7");
    }

    #[test]
    fn a_known_title_is_kept_when_a_notification_names_only_the_user() {
        let mut store = MessageStore::default();
        let none = HashMap::new();
        let mut first = chat_rec("k1", "Sam", &[("Sam", "where", false)]);
        first.shortcut = Some("conv_sam".into());
        let mut mine = chat_rec("k1", "You", &[("You", "here", true)]);
        mine.shortcut = first.shortcut.clone();
        store.ingest("d", &[first], &none);
        store.ingest("d", &[mine], &none);
        assert_eq!(
            titles(&store),
            expect(&[("com.example.chat::conv_sam", "Sam")])
        );
    }

    #[test]
    fn several_names_without_a_group_flag_keep_the_title() {
        let rec = chat_rec("k4", "Team", &[("Sam", "a", false), ("Kim", "b", false)]);
        assert_eq!(conversation_key(&rec), "com.example.chat::Team");
    }

    #[test]
    fn a_group_without_a_title_is_not_keyed_by_the_user() {
        let mut group = chat_rec("k5", "You", &[("Sam", "who", false), ("You", "me", true)]);
        group.is_group = true;
        assert_eq!(conversation_key(&group), "com.example.chat::k5");
    }

    /// Sam's chat after "ok" was sent from here at `T + 5_000`.
    fn after_reply(store: &mut MessageStore) {
        store.ingest("d", &[sam(&[("Sam", "where", T)])], &HashMap::new());
        let before = store.lines_with_text("d", ECHO_KEY, "ok");
        store.echo("d", ECHO_KEY, "ok", T + 5_000, &before);
    }

    fn waiting(store: &MessageStore) -> Vec<bool> {
        let json = serde_json::to_value(&store.conversations("d")[0]).unwrap();
        json["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["localEcho"].as_bool().unwrap())
            .collect()
    }

    #[test]
    fn a_reply_says_it_is_waiting_until_the_app_shows_it() {
        let mut store = MessageStore::default();
        after_reply(&mut store);
        assert_eq!(waiting(&store), [false, true]);
        let copy = sam(&[("Sam", "where", T), ("Me", "ok", T + 6_000)]);
        // The thread on screen has to hear that the wait is over.
        assert_eq!(store.ingest("d", &[copy], &HashMap::new()), [ECHO_KEY]);
        assert_eq!(waiting(&store), [false, false]);
    }

    #[test]
    fn a_copy_sent_much_later_is_not_a_second_line() {
        let mut store = MessageStore::default();
        after_reply(&mut store);
        let late = sam(&[("Sam", "where", T), ("Me", "ok", T + 3_600_000)]);
        store.ingest("d", std::slice::from_ref(&late), &HashMap::new());
        store.ingest("d", &[late], &HashMap::new());
        assert_eq!(lines(&store), expect(&[("Sam", "where"), ("You", "ok")]));
        assert_eq!(waiting(&store), [false, false]);
    }

    #[test]
    fn the_same_words_really_written_twice_are_two_lines() {
        let mut store = MessageStore::default();
        after_reply(&mut store);
        // The app's copy, then the same words typed on the phone.
        let typed = sam(&[
            ("Sam", "where", T),
            ("Me", "ok", T + 6_000),
            ("Me", "ok", T + 900_000),
        ]);
        store.ingest("d", &[typed], &HashMap::new());
        assert_eq!(
            lines(&store),
            expect(&[("Sam", "where"), ("You", "ok"), ("Me", "ok")])
        );

        // No copy ever came and the chat went on: a later "ok" is its own line.
        let mut store = MessageStore::default();
        after_reply(&mut store);
        let later = sam(&[("Sam", "good", T + 60_000), ("Me", "ok", T + 900_000)]);
        store.ingest("d", &[later], &HashMap::new());
        assert_eq!(
            lines(&store),
            expect(&[
                ("Sam", "where"),
                ("You", "ok"),
                ("Sam", "good"),
                ("Me", "ok")
            ])
        );
    }

    /// Put each notification snapshot through, as the phone would send them.
    fn snapshots(store: &mut MessageStore, all: &[&[ParsedNotificationRecord]]) {
        for records in all {
            store.ingest("d", records, &HashMap::new());
        }
    }

    const SAM_CHAT: &str = "com.example.chat::Sam";

    #[test]
    fn an_unflagged_group_is_not_the_chat_with_its_only_speaker() {
        let direct = chat_rec("k1", "Sam", &[("Sam", "hi", false)]);
        let group = chat_rec("k2", "Team", &[("Sam", "meet", false)]);
        let replied = chat_rec("k2", "Team", &[("Sam", "meet", false), ("You", "ok", true)]);
        let mut store = MessageStore::default();
        snapshots(&mut store, &[&[direct.clone(), group]]);
        assert_eq!(
            titles(&store),
            expect(&[(SAM_CHAT, "Sam"), ("com.example.chat::Team", "Team")])
        );
        snapshots(&mut store, &[&[direct, replied.clone()]]);
        assert_eq!(store.chat_of("d", &replied), "com.example.chat::Team");
        assert_eq!(store.conversations("d").len(), 2);
        // Seen first after the reply, nothing says whose it is: it joins nobody.
        assert_eq!(
            MessageStore::default().chat_of("d", &replied),
            "com.example.chat::k2"
        );
    }

    #[test]
    fn a_notification_stays_in_its_chat_when_only_the_users_line_is_left() {
        let first = chat_rec("k1", "Sam", &[("Sam", "hi", false)]);
        let mine = chat_rec("k1", "You", &[("You", "here", true)]);
        let mut store = MessageStore::default();
        snapshots(&mut store, &[&[first], std::slice::from_ref(&mine)]);
        assert_eq!(store.chat_of("d", &mine), SAM_CHAT);
        assert_eq!(titles(&store), expect(&[(SAM_CHAT, "Sam")]));
    }

    #[test]
    fn a_notification_key_used_for_two_people_is_not_trusted() {
        let sam = chat_rec("k1", "Sam", &[("Sam", "hi", false)]);
        let kim = chat_rec("k1", "Kim", &[("Kim", "yo", false)]);
        let mine = chat_rec("k1", "You", &[("You", "here", true)]);
        let mut store = MessageStore::default();
        snapshots(
            &mut store,
            &[
                std::slice::from_ref(&sam),
                &[kim],
                std::slice::from_ref(&mine),
            ],
        );
        assert_eq!(store.chat_of("d", &mine), "com.example.chat::k1");
        // Nor after it names one of them again.
        snapshots(&mut store, &[&[sam]]);
        assert_eq!(store.chat_of("d", &mine), "com.example.chat::k1");
    }

    #[test]
    fn a_stranger_in_the_notification_ends_the_trust() {
        let sam = chat_rec("k1", "Sam", &[("Sam", "hi", false)]);
        let stranger = chat_rec("k1", "Other", &[("Kim", "yo", false), ("You", "a", true)]);
        let mine = chat_rec("k1", "You", &[("You", "here", true)]);
        let mut store = MessageStore::default();
        snapshots(&mut store, &[&[sam]]);
        assert_eq!(store.chat_of("d", &stranger), "com.example.chat::k1");
        snapshots(&mut store, &[&[stranger], std::slice::from_ref(&mine)]);
        assert_eq!(store.chat_of("d", &mine), "com.example.chat::k1");
    }

    #[test]
    fn a_removed_notification_is_forgotten() {
        let sam = chat_rec("k1", "Sam", &[("Sam", "hi", false)]);
        let mine = chat_rec("k1", "You", &[("You", "here", true)]);
        let mut store = MessageStore::default();
        snapshots(&mut store, &[std::slice::from_ref(&sam), &[]]);
        assert_eq!(store.chat_of("d", &mine), "com.example.chat::k1");
        // Another phone's list says nothing about this one.
        snapshots(&mut store, &[&[sam]]);
        store.ingest("other", &[], &HashMap::new());
        assert_eq!(store.chat_of("d", &mine), SAM_CHAT);
    }

    #[test]
    fn non_chat_notifications_ignored() {
        let raw = include_str!("../../tests/fixtures/phone_hub/notif_messaging_style.txt");
        let records = parse_dumpsys_notifications_rich(raw);
        let mut store = MessageStore::default();
        store.ingest("SER1", &records, &HashMap::new());
        let convs = store.conversations("SER1");
        // notif_messaging_style.txt has 1 chat notification and 1 Verification Code BigTextStyle.
        assert_eq!(convs.len(), 1);
        assert_eq!(convs[0].package, "com.example.chat");
    }

    #[test]
    fn promo_notifications_ignored_by_message_store() {
        let raw = include_str!("../../tests/fixtures/phone_hub/notif_promo.txt");
        let records = parse_dumpsys_notifications_rich(raw);
        assert_eq!(records.len(), 2);
        assert!(records.iter().all(|r| !r.is_messaging));

        let mut store = MessageStore::default();
        let changed = store.ingest("SER1", &records, &HashMap::new());
        assert!(changed.is_empty());
        assert!(store.conversations("SER1").is_empty());
    }

    #[test]
    fn messaging_style_and_conversation_data_accepted() {
        let raw = include_str!("../../tests/fixtures/phone_hub/notif_messaging_style.txt");
        let records = parse_dumpsys_notifications_rich(raw);
        let mut store = MessageStore::default();
        let mut labels = HashMap::new();
        labels.insert("com.example.chat".to_string(), "Example Chat".to_string());
        store.ingest("SER1", &records, &labels);
        let convs = store.conversations("SER1");
        assert_eq!(convs.len(), 1);
        assert_eq!(convs[0].app_label, "Example Chat");
        assert_eq!(convs[0].title, "Alex");

        // Also accept notifications carrying android.messagingStyleUser or category=msg + shortcut.
        let extra_raw = r#"Current Notification Manager state:
  Notification List:
    NotificationRecord(0x0777aaaa: pkg=com.example.chat user=UserHandle{0} id=70 tag=null importance=4 key=0|com.example.chat|70|null|10100: Notification(channel=dm shortcut=null flags=AUTO_CANCEL vis=PRIVATE))
      key=0|com.example.chat|70|null|10100
      notification=
            when=1787287600000/1787287600000
            extras={
                android.title=String (Morgan)
                android.text=String (See you at 5!)
                android.messagingStyleUser=Bundle (Bundle[mParcelledData.dataSize=64])
            }
    NotificationRecord(0x0888bbbb: pkg=com.example.sms user=UserHandle{0} id=80 tag=null importance=4 key=0|com.example.sms|80|null|10200: Notification(channel=sms shortcut=conv_lee flags=AUTO_CANCEL category=msg vis=PRIVATE))
      key=0|com.example.sms|80|null|10200
      notification=
            when=1787287700000/1787287700000
            extras={
                android.title=String (Lee)
                android.text=String (Running 5 mins late)
            }
"#;
        let extra_recs = parse_dumpsys_notifications_rich(extra_raw);
        assert_eq!(extra_recs.len(), 2);
        assert!(extra_recs.iter().all(|r| r.is_messaging));

        store.ingest("SER2", &extra_recs, &labels);
        assert_eq!(store.conversations("SER2").len(), 2);
    }

    #[test]
    fn label_refresh_updates_conversation_and_reports_changed() {
        let raw = include_str!("../../tests/fixtures/phone_hub/notif_messaging_style.txt");
        let records = parse_dumpsys_notifications_rich(raw);
        let mut store = MessageStore::default();
        store.ingest("SER1", &records, &HashMap::new());
        assert_eq!(store.conversations("SER1")[0].app_label, "Example Chat");

        // Simulate missing appName so package ID was initially used.
        let mut no_label_recs = records.clone();
        for rec in &mut no_label_recs {
            rec.base.app_label = None;
        }
        let mut store2 = MessageStore::default();
        store2.ingest("SER1", &no_label_recs, &HashMap::new());
        assert_eq!(
            store2.conversations("SER1")[0].app_label,
            "com.example.chat"
        );

        let mut labels = HashMap::new();
        labels.insert("com.example.chat".to_string(), "Example Chat".to_string());
        let changed = store2.refresh_app_labels("SER1", &labels);
        assert_eq!(changed.len(), 1);
        assert_eq!(store2.conversations("SER1")[0].app_label, "Example Chat");
    }
}
