//! Windows notifications for what a Companion sends (SPEC-38 Part B). This file decides;
//! titles and texts are never logged.
use super::transfers::Received;
use crate::phone_files::ParsedNotificationRecord;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_store::StoreExt;

/// The settings the window keeps in `settings.json`, as far as notifications need them.
pub(crate) struct Prefs {
    pub on: bool,
    pub muted: HashSet<String>,
    /// `None`: the list cannot be trusted, so every app is sensitive.
    pub sensitive: Option<HashSet<String>>,
}

impl Prefs {
    fn from_values(
        app_prefs: Option<Value>,
        muted: Option<Value>,
        sensitive: Option<Value>,
    ) -> Self {
        let on = app_prefs
            .and_then(|p| p.get("desktopNotifications")?.as_bool())
            .unwrap_or(false);
        let strings = |v: Value| serde_json::from_value::<HashSet<String>>(v).ok();
        Self {
            on,
            muted: muted.and_then(strings).unwrap_or_default(),
            // Never set is an empty list; anything but a list of names is unreadable.
            sensitive: match sensitive {
                None => Some(HashSet::new()),
                Some(v) => strings(v),
            },
        }
    }

    /// Read anew each time: the window changes these while the app runs.
    fn read(app: &AppHandle) -> Self {
        let Ok(store) = app.store("settings.json") else {
            return Self {
                on: false,
                muted: HashSet::new(),
                sensitive: None,
            };
        };
        Self::from_values(
            store.get("appPrefs"),
            store.get("phoneHubMutedPackages"),
            store.get("phoneHubSensitivePackages"),
        )
    }
}

/// The notification keys each phone has shown since the app started.
#[derive(Default)]
pub(crate) struct Seen(HashMap<String, HashSet<String>>);

impl Seen {
    fn fresh<'a>(
        &mut self,
        device_id: &str,
        items: &'a [ParsedNotificationRecord],
    ) -> Vec<&'a ParsedNotificationRecord> {
        let first = !self.0.contains_key(device_id);
        let seen = self.0.entry(device_id.to_string()).or_default();
        let mut fresh: Vec<_> = items
            .iter()
            .filter(|n| seen.insert(n.base.key.clone()))
            .collect();
        if first {
            fresh.clear();
        }
        fresh
    }

    pub(crate) fn forget(&mut self, device_id: &str) {
        self.0.remove(device_id);
    }
}

pub(crate) struct Toast {
    pub title: String,
    pub body: Option<String>,
}

fn toasts(fresh: &[&ParsedNotificationRecord], prefs: &Prefs) -> Vec<Toast> {
    if !prefs.on {
        return Vec::new();
    }
    fresh
        .iter()
        .map(|n| &n.base)
        .filter(|n| !prefs.muted.contains(&n.package))
        .map(|n| {
            let app_name = n
                .app_label
                .as_ref()
                .filter(|l| !l.is_empty())
                .unwrap_or(&n.package)
                .clone();
            let sensitive = prefs
                .sensitive
                .as_ref()
                .is_none_or(|s| s.contains(&n.package));
            if sensitive {
                Toast {
                    body: Some(format!("New notification from {app_name}")),
                    title: app_name,
                }
            } else {
                Toast {
                    title: if n.title.is_empty() {
                        app_name
                    } else {
                        n.title.clone()
                    },
                    body: Some(n.text.clone()).filter(|t| !t.is_empty()),
                }
            }
        })
        .collect()
}

/// The words for what a phone sent. Counts only, never names of files or the text.
pub(crate) fn received_toast(r: &Received) -> Toast {
    if r.kind == "text" {
        return Toast {
            title: format!("Text from {} copied", r.phone_name),
            body: Some("It is on this PC's clipboard.".to_string()),
        };
    }
    let files = |n: u32| format!("{n} {}", if n == 1 { "file" } else { "files" });
    let count = if r.saved == r.total {
        files(r.saved)
    } else {
        format!("{} of {}", r.saved, files(r.total))
    };
    let folder = r.folder.as_deref().filter(|f| !f.is_empty());
    let folder = folder.map(|f| format!("Saved in {f}")).unwrap_or_default();
    let body = format!("{folder} {}", r.fallback.as_deref().unwrap_or_default());
    let body = body.trim();
    Toast {
        title: format!("{count} from {}", r.phone_name),
        body: (!body.is_empty()).then(|| body.to_string()),
    }
}

/// Whether the user is looking at the main window; `None`: there is none. A failed question
/// counts as looking, so a notification is not shown twice over.
fn in_sight<E>(main: Option<(Result<bool, E>, impl FnOnce() -> Result<bool, E>)>) -> bool {
    match main {
        None | Some((Ok(false), _)) => false,
        Some((Ok(true), focused)) => focused().unwrap_or(true),
        Some((Err(_), _)) => true,
    }
}

/// Say what a phone sent when the window, which says it itself, is out of sight. This does
/// not depend on the desktop notification switch.
pub(crate) fn received(app: &AppHandle, r: &Received) {
    let main = app.get_webview_window("main");
    let main = main.as_ref();
    if !in_sight(main.map(|w| (w.is_visible(), || w.is_focused()))) {
        show(app, received_toast(r));
    }
}

fn show(app: &AppHandle, toast: Toast) {
    let mut note = app.notification().builder().title(toast.title);
    if let Some(body) = toast.body {
        note = note.body(body);
    }
    if note.show().is_err() {
        eprintln!("[phone-link] a notification could not be shown");
    }
}

/// Show what is new in `items`, the list `device_id` just sent.
pub(crate) fn announce(app: &AppHandle, device_id: &str, items: &[ParsedNotificationRecord]) {
    let Ok(link) = super::state(app) else {
        return;
    };
    let prefs = Prefs::read(app);
    // The lock ends here: none is held while a notification is shown.
    let list = {
        let mut seen = link.notif_seen.lock().unwrap_or_else(|e| e.into_inner());
        toasts(&seen.fresh(device_id, items), &prefs)
    };
    for toast in list {
        show(app, toast);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_files::PhoneNotification;
    use serde_json::json;

    fn record(key: &str, package: &str, title: &str, text: &str) -> ParsedNotificationRecord {
        ParsedNotificationRecord {
            base: PhoneNotification {
                key: key.into(),
                package: package.into(),
                app_label: Some("Example".into()),
                title: title.into(),
                text: text.into(),
                posted_unix: 0,
                dismissable: true,
            },
            shortcut: None,
            conversation_title: None,
            is_group: false,
            is_messaging: false,
            messages: Vec::new(),
        }
    }

    fn keys(fresh: Vec<&ParsedNotificationRecord>) -> Vec<String> {
        fresh.iter().map(|r| r.base.key.clone()).collect()
    }

    fn list(k: &[&str]) -> Vec<ParsedNotificationRecord> {
        k.iter()
            .map(|k| record(k, "com.example.chat", "Sam", "hello"))
            .collect()
    }

    fn prefs(on: bool, muted: &[&str], sensitive: &[&str]) -> Prefs {
        let set = |s: &[&str]| s.iter().map(|s| s.to_string()).collect();
        Prefs {
            on,
            muted: set(muted),
            sensitive: Some(set(sensitive)),
        }
    }

    fn words(items: &[ParsedNotificationRecord], p: &Prefs) -> Vec<(String, Option<String>)> {
        let refs: Vec<_> = items.iter().collect();
        toasts(&refs, p)
            .into_iter()
            .map(|t| (t.title, t.body))
            .collect()
    }

    fn said(title: &str, body: Option<&str>) -> (String, Option<String>) {
        (title.into(), body.map(Into::into))
    }

    #[test]
    fn the_first_list_is_silent_and_a_new_key_is_not() {
        let mut seen = Seen::default();
        assert!(seen.fresh("d1", &list(&["a", "b"])).is_empty());
        assert_eq!(keys(seen.fresh("d1", &list(&["a", "b", "c"]))), ["c"]);
    }

    #[test]
    fn an_empty_first_list_is_still_the_first() {
        let mut seen = Seen::default();
        assert!(seen.fresh("d1", &[]).is_empty());
        assert_eq!(keys(seen.fresh("d1", &list(&["a"]))), ["a"]);
    }

    /// The view asking again, and the same phone under another serial, both come back with
    /// the same device id.
    #[test]
    fn the_same_list_again_and_a_returning_key_say_nothing() {
        let mut seen = Seen::default();
        seen.fresh("d1", &list(&["a"]));
        assert_eq!(keys(seen.fresh("d1", &list(&["a", "b"]))), ["b"]);
        assert!(seen.fresh("d1", &list(&["a", "b"])).is_empty());
        assert!(seen.fresh("d1", &list(&[])).is_empty());
        assert!(seen.fresh("d1", &list(&["a", "b"])).is_empty());
    }

    #[test]
    fn each_phone_has_its_own_keys_and_a_forgotten_one_starts_over() {
        let mut seen = Seen::default();
        seen.fresh("d1", &list(&["a"]));
        assert!(seen.fresh("d2", &list(&["b"])).is_empty());
        assert_eq!(keys(seen.fresh("d1", &list(&["a", "b"]))), ["b"]);
        seen.forget("d1");
        assert!(seen.fresh("d1", &list(&["z"])).is_empty());
        assert_eq!(keys(seen.fresh("d2", &list(&["b", "c"]))), ["c"]);
    }

    #[test]
    fn nothing_is_said_while_the_switch_is_off() {
        let items = list(&["a"]);
        assert!(words(&items, &prefs(false, &[], &[])).is_empty());
        assert_eq!(
            words(&items, &prefs(true, &[], &[])),
            [said("Sam", Some("hello"))]
        );
    }

    #[test]
    fn a_muted_app_is_left_out() {
        let items = [
            record("a", "com.example.muted", "No", "no"),
            record("b", "com.example.chat", "Yes", "yes"),
        ];
        assert_eq!(
            words(&items, &prefs(true, &["com.example.muted"], &[])),
            [said("Yes", Some("yes"))]
        );
    }

    #[test]
    fn a_sensitive_app_carries_no_content() {
        let items = [record("a", "com.example.bank", "Secret", "secret")];
        let expected = [said("Example", Some("New notification from Example"))];
        assert_eq!(
            words(&items, &prefs(true, &[], &["com.example.bank"])),
            expected
        );
        let unreadable = Prefs {
            sensitive: None,
            ..prefs(true, &[], &[])
        };
        assert_eq!(words(&items, &unreadable), expected);
    }

    #[test]
    fn empty_label_title_and_text_fall_back_as_in_the_window() {
        let mut bare = record("a", "com.example.chat", "", "");
        assert_eq!(
            words(std::slice::from_ref(&bare), &prefs(true, &[], &[])),
            [said("Example", None)]
        );
        for label in [None, Some(String::new())] {
            bare.base.app_label = label;
            assert_eq!(
                words(std::slice::from_ref(&bare), &prefs(true, &[], &[])),
                [said("com.example.chat", None)]
            );
        }
    }

    #[test]
    fn settings_are_read_from_their_stored_shapes() {
        let p = Prefs::from_values(
            Some(json!({"desktopNotifications": true, "checkUpdates": false})),
            Some(json!(["com.example.muted"])),
            Some(json!(["com.example.bank"])),
        );
        assert!(p.on);
        assert!(p.muted.contains("com.example.muted"));
        assert!(p.sensitive.unwrap().contains("com.example.bank"));
    }

    #[test]
    fn missing_settings_mean_off_nothing_muted_nothing_sensitive() {
        let p = Prefs::from_values(None, None, None);
        assert!(!p.on);
        assert!(p.muted.is_empty());
        assert_eq!(p.sensitive, Some(HashSet::new()));
    }

    #[test]
    fn a_setting_of_the_wrong_type_fails_closed() {
        for app_prefs in [json!("yes"), json!({"desktopNotifications": "true"})] {
            assert!(!Prefs::from_values(Some(app_prefs), None, None).on);
        }
        assert!(Prefs::from_values(None, Some(json!("com.example.a")), None)
            .muted
            .is_empty());
        for sensitive in [
            json!("com.example.bank"),
            json!({}),
            json!(null),
            json!(["com.example.bank", 7]),
        ] {
            assert_eq!(
                Prefs::from_values(None, None, Some(sensitive)).sensitive,
                None
            );
        }
    }

    fn received(kind: &'static str, saved: u32, total: u32) -> Received {
        Received {
            device_id: "d".into(),
            phone_name: "Phone".into(),
            kind,
            saved,
            total,
            folder: Some("C:/in".into()),
            first: Some("C:/in/x.txt".into()),
            fallback: None,
        }
    }

    fn said_of(r: &Received) -> (String, Option<String>) {
        let t = received_toast(r);
        (t.title, t.body)
    }

    #[test]
    fn one_file_and_several_are_counted_without_names() {
        assert_eq!(
            said_of(&received("files", 1, 1)),
            said("1 file from Phone", Some("Saved in C:/in"))
        );
        assert_eq!(
            said_of(&received("files", 2, 2)),
            said("2 files from Phone", Some("Saved in C:/in"))
        );
    }

    #[test]
    fn what_was_really_saved_is_counted() {
        assert_eq!(
            said_of(&received("files", 2, 3)).0,
            "2 of 3 files from Phone"
        );
        assert_eq!(
            said_of(&received("files", 0, 1)).0,
            "0 of 1 file from Phone"
        );
    }

    #[test]
    fn the_body_names_the_folder_and_the_fallback_when_there_are_any() {
        let note = "The chosen folder could not be used";
        let mut r = received("files", 1, 1);
        r.fallback = Some(note.into());
        assert_eq!(
            said_of(&r).1.as_deref(),
            Some("Saved in C:/in The chosen folder could not be used")
        );
        r.folder = None;
        assert_eq!(said_of(&r).1.as_deref(), Some(note));
        r.fallback = None;
        assert_eq!(said_of(&r).1, None);
        r.folder = Some(String::new());
        assert_eq!(said_of(&r).1, None);
    }

    #[test]
    fn text_is_said_to_be_on_the_clipboard_and_not_shown() {
        assert_eq!(
            said_of(&received("text", 1, 1)),
            said(
                "Text from Phone copied",
                Some("It is on this PC's clipboard.")
            )
        );
    }

    #[test]
    fn only_a_visible_and_focused_main_window_is_in_sight() {
        let ask = |visible: Result<bool, ()>, focused: Result<bool, ()>| {
            in_sight(Some((visible, move || focused)))
        };
        assert!(ask(Ok(true), Ok(true)));
        // Behind another window, or minimised.
        assert!(!ask(Ok(true), Ok(false)));
        // Hidden in the tray: focus is not asked about.
        assert!(!ask(Ok(false), Err(())));
        assert!(ask(Err(()), Ok(false)));
        assert!(ask(Ok(true), Err(())));
        // No main window at all.
        assert!(!in_sight::<()>(None::<(_, fn() -> Result<bool, ()>)>));
    }
}
