//! Which notifications cross the phone link, and how large they may be (SPEC-35 Phase 2a).
//! The rules mirror the desktop's `parse_dumpsys_notifications_rich`: a fix there applies here.

use crate::framing::MAX_FRAME;
use serde::{Deserialize, Serialize};

pub const MAX_NOTIFICATIONS: usize = 200;
pub const MAX_CHAT_LINES: usize = 25;
/// Titles, and every other name-like string.
pub const MAX_TITLE_CHARS: usize = 512;
/// Bodies and chat lines.
pub const MAX_BODY_CHARS: usize = 4096;
pub const MAX_REPLY_CHARS: usize = 4096;
pub const MAX_KEY_BYTES: usize = 512;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ChatLineWire {
    pub sender: String,
    pub text: String,
    pub ts_ms: i64,
    /// The phone user wrote this line.
    #[serde(default)]
    pub from_me: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct NotifWire {
    pub key: String,
    pub package: String,
    pub app_label: Option<String>,
    pub title: String,
    pub text: String,
    pub posted_ms: i64,
    /// `Notification.when`, 0 if it has none or a v3-v5 phone did not send it. The PC builds
    /// the history identity on it, like the adb road does.
    #[serde(default)]
    pub when_ms: i64,
    pub shortcut: Option<String>,
    pub conversation_title: Option<String>,
    pub is_group: bool,
    pub is_messaging: bool,
    pub messages: Vec<ChatLineWire>,
    pub can_reply: bool,
    pub clearable: bool,
}

/// Raw fields the phone reads from one notification; the phone does no filtering itself.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct NotifInput {
    pub key: String,
    pub package: String,
    pub app_label: Option<String>,
    pub ongoing: bool,
    pub group_summary: bool,
    pub clearable: bool,
    pub can_reply: bool,
    pub title: String,
    pub text: String,
    pub big_text: String,
    pub sub_text: String,
    /// `EXTRA_TEMPLATE`.
    pub template: Option<String>,
    pub category: Option<String>,
    pub shortcut: Option<String>,
    pub conversation_title: Option<String>,
    pub is_group: bool,
    pub has_messaging_user: bool,
    pub messages: Vec<ChatLineWire>,
    pub posted_ms: i64,
    /// `Notification.when`, 0 if it has none.
    pub when_ms: i64,
}

/// How the phone answered a `Dismiss`, `Reply`, `SetForwarding` or `SetDnd`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum ActionResult {
    Ok,
    Gone,
    NotAllowed,
    Failed,
    /// Only ever the answer to `SetDnd`: Do Not Disturb is still on and only the user can end it.
    NeedsUser,
}

fn trimmed(s: &str) -> String {
    s.trim().to_string()
}

/// `None` for what the dumpsys parser treats as absent.
fn present(s: Option<String>) -> Option<String> {
    s.map(|s| trimmed(&s))
        .filter(|s| !s.is_empty() && s != "null")
}

/// `None` for a notification that is not shown on a PC.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn notif_from_input(input: NotifInput) -> Option<NotifWire> {
    if input.ongoing || input.group_summary || input.key.is_empty() || input.package.is_empty() {
        return None;
    }
    let title = trimmed(&input.title);
    let body = [&input.big_text, &input.text, &input.sub_text]
        .into_iter()
        .map(|s| trimmed(s))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if title.is_empty() && body.is_empty() && input.messages.is_empty() {
        return None;
    }
    let conversation_title = present(input.conversation_title);
    let shortcut = present(input.shortcut);
    let fallback_sender = conversation_title.as_deref().unwrap_or(&title);
    let messages: Vec<ChatLineWire> = input
        .messages
        .into_iter()
        .filter_map(|m| {
            let text = trimmed(&m.text);
            (!text.is_empty()).then(|| ChatLineWire {
                sender: present(Some(m.sender)).unwrap_or_else(|| {
                    if m.from_me {
                        "You".to_string()
                    } else {
                        fallback_sender.to_string()
                    }
                }),
                text,
                ts_ms: if m.ts_ms > 0 {
                    m.ts_ms
                } else {
                    input.posted_ms / 1000 * 1000
                },
                from_me: m.from_me,
            })
        })
        .collect();
    let template = present(input.template);
    let messaging_template = template
        .as_deref()
        .is_some_and(|t| t.ends_with("MessagingStyle"));
    let other_template = template.is_some() && !messaging_template;
    // A promo with another template must not become a chat just because it says `msg`.
    let is_messaging = messaging_template
        || !messages.is_empty()
        || input.has_messaging_user
        || conversation_title.is_some()
        || (input.category.as_deref() == Some("msg") && shortcut.is_some() && !other_template);
    Some(NotifWire {
        key: input.key,
        package: input.package,
        app_label: present(input.app_label),
        title,
        text: body,
        posted_ms: input.posted_ms,
        when_ms: input.when_ms.max(0),
        shortcut,
        conversation_title,
        is_group: input.is_group,
        is_messaging,
        messages,
        can_reply: input.can_reply,
        clearable: input.clearable,
    })
}

pub(crate) fn truncate_chars(s: &mut String, max: usize) {
    if let Some((end, _)) = s.char_indices().nth(max) {
        s.truncate(end);
    }
}

/// Applies the wire limits, newest first. Both ends call it: the receiver does not trust
/// the sender.
pub fn cap_snapshot(mut items: Vec<NotifWire>) -> Vec<NotifWire> {
    // A key cannot be cut: dismiss, reply and history dedupe need it whole.
    items.retain(|n| n.key.len() <= MAX_KEY_BYTES);
    items.sort_by_key(|n| std::cmp::Reverse(n.posted_ms));
    items.truncate(MAX_NOTIFICATIONS);
    for n in &mut items {
        truncate_chars(&mut n.title, MAX_TITLE_CHARS);
        truncate_chars(&mut n.text, MAX_BODY_CHARS);
        for s in [&mut n.app_label, &mut n.shortcut, &mut n.conversation_title]
            .into_iter()
            .flatten()
        {
            truncate_chars(s, MAX_TITLE_CHARS);
        }
        let excess = n.messages.len().saturating_sub(MAX_CHAT_LINES);
        n.messages.drain(..excess);
        for m in &mut n.messages {
            truncate_chars(&mut m.sender, MAX_TITLE_CHARS);
            truncate_chars(&mut m.text, MAX_BODY_CHARS);
        }
    }
    // The limits above still allow more than one frame holds; the oldest give way.
    let mut room = MAX_FRAME - 1024;
    let fits = items
        .iter()
        .take_while(|n| {
            let size = serde_json::to_vec(n).map_or(usize::MAX, |v| v.len() + 1);
            let fits = size <= room;
            room = room.saturating_sub(size);
            fits
        })
        .count();
    items.truncate(fits);
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn from_me_crosses_a_frame_and_an_old_line_has_none() {
        let mine = ChatLineWire {
            sender: "Me".into(),
            text: "hi".into(),
            ts_ms: 1,
            from_me: true,
        };
        let old = serde_json::json!({"sender": "Sam", "text": "hi", "ts_ms": 1});
        let mut buf = Vec::new();
        crate::framing::write_frame(&mut buf, &mine).await.unwrap();
        crate::framing::write_frame(&mut buf, &old).await.unwrap();
        let mut r = buf.as_slice();
        let a: ChatLineWire = crate::framing::read_frame(&mut r).await.unwrap().unwrap();
        let b: ChatLineWire = crate::framing::read_frame(&mut r).await.unwrap().unwrap();
        assert_eq!(a, mine);
        assert!(!b.from_me);
    }

    #[test]
    fn a_nameless_own_line_is_signed_you() {
        let mut raw = input();
        raw.conversation_title = Some("Team".into());
        raw.messages = vec![
            ChatLineWire {
                from_me: true,
                ..line("", "mine", 1)
            },
            line("", "theirs", 2),
        ];
        let n = notif_from_input(raw).unwrap();
        let got: Vec<_> = n
            .messages
            .iter()
            .map(|m| (m.sender.as_str(), m.from_me))
            .collect();
        assert_eq!(got, [("You", true), ("Team", false)]);
    }

    fn input() -> NotifInput {
        NotifInput {
            key: "0|com.example.chat|1|null|10001".into(),
            package: "com.example.chat".into(),
            app_label: Some("Chat".into()),
            ongoing: false,
            group_summary: false,
            clearable: true,
            can_reply: false,
            title: "Title".into(),
            text: "Text".into(),
            big_text: String::new(),
            sub_text: String::new(),
            template: None,
            category: None,
            shortcut: None,
            conversation_title: None,
            is_group: false,
            has_messaging_user: false,
            messages: Vec::new(),
            posted_ms: 1_700_000_000_500,
            when_ms: 0,
        }
    }

    fn line(sender: &str, text: &str, ts_ms: i64) -> ChatLineWire {
        ChatLineWire {
            sender: sender.into(),
            text: text.into(),
            ts_ms,
            from_me: false,
        }
    }

    fn wire(with: impl FnOnce(&mut NotifInput)) -> Option<NotifWire> {
        let mut i = input();
        with(&mut i);
        notif_from_input(i)
    }

    fn messaging(with: impl FnOnce(&mut NotifInput)) -> bool {
        wire(with).unwrap().is_messaging
    }

    #[test]
    fn ongoing_and_summary_are_dropped() {
        assert!(wire(|_| {}).is_some());
        assert_eq!(wire(|i| i.ongoing = true), None);
        assert_eq!(wire(|i| i.group_summary = true), None);
        assert_eq!(wire(|i| i.key.clear()), None);
        assert_eq!(wire(|i| i.package.clear()), None);
        let blank = |i: &mut NotifInput| {
            i.title.clear();
            i.text.clear();
        };
        assert_eq!(wire(blank), None);
        assert!(wire(|i| {
            blank(i);
            i.messages = vec![line("A", "hi", 1)];
        })
        .is_some());
    }

    #[test]
    fn body_prefers_big_text_then_text_then_sub_text() {
        let body = |big: &str, text: &str, sub: &str| {
            wire(|i| {
                i.big_text = big.into();
                i.text = text.into();
                i.sub_text = sub.into();
            })
            .unwrap()
            .text
        };
        assert_eq!(body("big", "text", "sub"), "big");
        assert_eq!(body("", "text", "sub"), "text");
        assert_eq!(body(" ", "", "sub"), "sub");
    }

    #[test]
    fn messaging_by_template_messages_user_or_conversation_title() {
        assert!(!messaging(|_| {}));
        assert!(messaging(
            |i| i.template = Some("android.app.Notification$MessagingStyle".into())
        ));
        assert!(messaging(|i| i.messages = vec![line("A", "hi", 1)]));
        assert!(messaging(|i| i.has_messaging_user = true));
        assert!(messaging(|i| i.conversation_title = Some("Team".into())));
        // Empty values count as absent, as in the dumpsys parser.
        assert!(!messaging(|i| i.conversation_title = Some(String::new())));
        assert!(!messaging(|i| i.messages = vec![line("A", " ", 1)]));
        assert!(!messaging(|i| {
            i.category = Some("msg".into());
            i.shortcut = Some(String::new());
        }));
    }

    #[test]
    fn category_msg_with_shortcut_counts_only_without_other_template() {
        let with = |template: Option<&str>| {
            messaging(|i| {
                i.category = Some("msg".into());
                i.shortcut = Some("chat-1".into());
                i.template = template.map(Into::into);
            })
        };
        assert!(!with(Some("android.app.Notification$BigTextStyle")));
        assert!(with(None));
        assert!(with(Some("")));
        assert!(!messaging(|i| i.category = Some("msg".into())));
        assert!(!messaging(|i| i.shortcut = Some("chat-1".into())));
    }

    #[test]
    fn chat_lines_get_the_parser_fallbacks() {
        let n = wire(|i| {
            i.messages = vec![line("", "a", 0), line("B", "", 5), line("B", " b ", 7)];
        })
        .unwrap();
        // No sender: the title. No time: the post time, in whole seconds.
        assert_eq!(
            n.messages,
            vec![line("Title", "a", 1_700_000_000_000), line("B", "b", 7)]
        );
        let n = wire(|i| {
            i.conversation_title = Some("Team".into());
            i.messages = vec![line("", "a", 1)];
        })
        .unwrap();
        assert_eq!(n.messages[0].sender, "Team");
    }

    #[test]
    fn snapshot_caps_keep_newest() {
        let base = wire(|_| {}).unwrap();
        let items: Vec<NotifWire> = (0..250)
            .map(|n| NotifWire {
                key: format!("k{n}"),
                posted_ms: n,
                when_ms: 0,
                ..base.clone()
            })
            .collect();
        let got = cap_snapshot(items);
        assert_eq!(got.len(), 200);
        assert_eq!(got.iter().map(|n| n.posted_ms).min(), Some(50));
        assert_eq!(got.iter().map(|n| n.posted_ms).max(), Some(249));

        let got = cap_snapshot(vec![NotifWire {
            title: "é".repeat(600),
            text: "é".repeat(5000),
            messages: (0..30).map(|n| line("A", &"é".repeat(5000), n)).collect(),
            ..base.clone()
        }]);
        assert_eq!(got[0].title.chars().count(), 512);
        assert_eq!(got[0].text.chars().count(), 4096);
        assert_eq!(got[0].messages.len(), 25);
        assert_eq!(got[0].messages[0].ts_ms, 5);
        assert_eq!(got[0].messages[24].text.chars().count(), 4096);

        // A key cannot be cut: dismiss and history dedupe need it whole.
        let long = NotifWire {
            key: "k".repeat(513),
            ..base
        };
        assert!(cap_snapshot(vec![long]).is_empty());
    }

    #[test]
    fn snapshot_always_fits_one_frame() {
        let base = wire(|_| {}).unwrap();
        let items: Vec<NotifWire> = (0..200)
            .map(|n| NotifWire {
                key: format!("k{n}"),
                posted_ms: n,
                when_ms: 0,
                messages: vec![line("A", &"é".repeat(4096), n); 25],
                ..base.clone()
            })
            .collect();
        let got = cap_snapshot(items);
        let frame =
            serde_json::to_vec(&crate::phone::PhoneMsg::Notifications { items: got.clone() })
                .unwrap();
        assert!(frame.len() <= crate::framing::MAX_FRAME);
        assert_eq!(got.first().map(|n| n.posted_ms), Some(199));
    }
}
