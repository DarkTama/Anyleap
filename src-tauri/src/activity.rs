//! The activity log (SPEC-38 Part C). Rust is the only writer of `activities` in
//! `settings.json`; windows send entries and are told what was written. Titles, details and
//! labels are never printed to a log.
use crate::commands::SessionInfo;
use crate::phone_link::transfers::Received;
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_store::StoreExt;

pub const MAX_ACTIVITIES: usize = 200;
const STORE: &str = "settings.json";
const KEY: &str = "activities";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mirror,
    Camera,
    Screenshot,
    Files,
    Clipboard,
    App,
    Kvm,
    Device,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NewActivity {
    pub kind: Kind,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
}

/// What the window calls a phone with a session, and its hardware serial.
#[derive(Clone, Debug)]
struct Label {
    label: String,
    device_id: Option<String>,
}

/// One lock around read and save of the log.
static LOG: Mutex<()> = Mutex::new(());
/// By adb serial; kept in memory only.
static LABELS: Mutex<BTreeMap<String, Label>> = Mutex::new(BTreeMap::new());

/// Newest first, capped. Stored items are kept as they are, known or not; a stored value
/// that is no list counts as empty, as the window reads it.
fn prepend(stored: Option<Value>, entry: Value) -> Vec<Value> {
    let mut list = vec![entry];
    if let Some(Value::Array(older)) = stored {
        list.extend(older);
    }
    list.truncate(MAX_ACTIVITIES);
    list
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    at: i64,
    #[serde(flatten)]
    what: NewActivity,
}

/// Writes one entry and tells the windows. Id and time are given here.
pub fn add(app: &AppHandle, a: NewActivity) {
    let entry = Entry {
        id: uuid::Uuid::new_v4().to_string(),
        at: crate::commands::now_ms(),
        what: a,
    };
    let Ok(entry) = serde_json::to_value(entry) else {
        return;
    };
    let Ok(store) = app.store(STORE) else {
        eprintln!("[activity] the log could not be opened");
        return;
    };
    let _one = LOG.lock().unwrap_or_else(|e| e.into_inner());
    store.set(KEY, prepend(store.get(KEY), entry.clone()));
    if store.save().is_err() {
        eprintln!("[activity] the log could not be saved");
    }
    let _ = app.emit("activity-added", entry);
}

#[tauri::command]
pub async fn activity_add(app: AppHandle, activity: NewActivity) {
    add(&app, activity);
}

#[tauri::command]
pub async fn activity_clear(app: AppHandle) -> Result<(), String> {
    let store = app.store(STORE).map_err(|e| e.to_string())?;
    let _one = LOG.lock().unwrap_or_else(|e| e.into_inner());
    store.set(KEY, Value::Array(Vec::new()));
    store.save().map_err(|e| e.to_string())?;
    let _ = app.emit("activity-cleared", ());
    Ok(())
}

/// The window says what it calls the phone of a session, for the entries of its end.
#[tauri::command]
pub fn session_label(serial: String, label: String, device_id: Option<String>) {
    let mut labels = LABELS.lock().unwrap_or_else(|e| e.into_inner());
    labels.insert(serial, Label { label, device_id });
}

/// The entry for a link that was made.
pub(crate) fn linked_entry(name: &str, address: &str) -> NewActivity {
    NewActivity {
        kind: Kind::Kvm,
        title: format!("Connected KVM peer {name}"),
        detail: Some(address.to_string()),
        device_id: None,
        duration_ms: None,
    }
}

/// How a session stopped being there.
#[derive(Clone, Copy)]
pub(crate) enum End<'a> {
    Stopped,
    Died(&'a str),
    Replaced,
    RestartFailed,
}

/// The error to log with the end of a session; `None`: the log gets nothing.
fn logged_error(end: End<'_>, another_runs: bool) -> Option<&'_ str> {
    match end {
        _ if another_runs => None,
        End::Stopped => Some(""),
        End::Died(error) => Some(error),
        End::Replaced | End::RestartFailed => None,
    }
}

/// The entries for a session that ended.
fn ended_entries(
    info: &SessionInfo,
    label: Option<&Label>,
    last_error: &str,
    now_ms: i64,
) -> Vec<NewActivity> {
    let name = label.map_or(info.serial.as_str(), |l| l.label.as_str());
    let (kind, title) = if info.mode == "camera" {
        (Kind::Camera, format!("Camera Studio {name}"))
    } else {
        (Kind::Mirror, format!("Mirrored {name}"))
    };
    let entry = |kind, title, detail: Option<String>| NewActivity {
        kind,
        title,
        detail,
        device_id: label.and_then(|l| l.device_id.clone()),
        duration_ms: Some((now_ms - info.started_at).max(0)),
    };
    let detail = Some(last_error.to_string()).filter(|e| !e.is_empty());
    let mut entries = vec![entry(kind, title, detail)];
    if let Some(path) = &info.recording_path {
        let title = format!("Recording saved ({name})");
        entries.push(entry(Kind::Mirror, title, Some(path.clone())));
    }
    entries
}

/// Whether the phone of the ended session still has one like it, so that this end is
/// part of a replaced or restarted session. `sessions` and `camera` are serial and mode.
fn another_runs(
    info: &SessionInfo,
    sessions: &[(String, String)],
    restarting: &[String],
    camera: Option<&str>,
    same: impl Fn(&str) -> bool,
) -> bool {
    // A mirror and the camera of one phone are two sessions, each logged when it ends.
    let is_camera = info.mode == "camera";
    let one_like_it =
        |(serial, mode): &(String, String)| (mode == "camera") == is_camera && same(serial);
    // The native camera never restarts in place.
    let restarts = !info.id.starts_with("vcam-") && restarting.iter().any(|s| same(s));
    sessions.iter().any(one_like_it) || restarts || (is_camera && camera.is_some_and(&same))
}

/// Everything the log gets for a session that stopped being there. `saved`: its recording
/// file is on disk.
fn session_entries(
    info: &SessionInfo,
    label: Option<&Label>,
    end: End,
    another: bool,
    saved: bool,
    now_ms: i64,
) -> Vec<NewActivity> {
    match logged_error(end, another) {
        Some(error) => ended_entries(info, label, error, now_ms),
        // The recording is there whatever became of the session.
        None if saved => ended_entries(info, label, "", now_ms).split_off(1),
        None => Vec::new(),
    }
}

/// The entries for a session that ended, beside what runs now.
#[allow(clippy::too_many_arguments)] // What `session_ended` reads from the app.
fn entries_at_end(
    info: &SessionInfo,
    sessions: &[(String, String)],
    restarting: &[String],
    camera: Option<&str>,
    same: impl Fn(&str) -> bool,
    label: Option<&Label>,
    end: End,
    now_ms: i64,
) -> Vec<NewActivity> {
    let another = another_runs(info, sessions, restarting, camera, same);
    let saved = info
        .recording_path
        .as_ref()
        .is_some_and(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0));
    session_entries(info, label, end, another, saved, now_ms)
}

/// Called where a session ends. `info` is the ended one, which may be out of the map already.
pub(crate) fn session_ended(app: &AppHandle, info: &SessionInfo, end: End) {
    let (mut sessions, mut restarting) = (Vec::new(), Vec::new());
    if let Some(state) = app.try_state::<AppState>() {
        // One after the other: a phone restarting in place is in one of the two.
        if let Ok(map) = state.sessions.lock() {
            sessions.extend(map.values().map(|s| (s.serial.clone(), s.mode.clone())));
        }
        if let Ok(map) = state.restarting_serials.lock() {
            restarting.extend(map.keys().cloned());
        }
    }
    let camera = app
        .try_state::<crate::vcam::VcamState>()
        .and_then(|v| v.active_session_info())
        .map(|s| s.serial);
    let label = LABELS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&info.serial)
        .cloned();
    let entries = entries_at_end(
        info,
        &sessions,
        &restarting,
        camera.as_deref(),
        |serial| crate::vcam::is_same_phone(app, serial, &info.serial),
        label.as_ref(),
        end,
        crate::commands::now_ms(),
    );
    for a in entries {
        add(app, a);
    }
}

/// The entry for what a phone sent. Counts only, never names of files or the text.
pub(crate) fn received_entry(r: &Received) -> NewActivity {
    NewActivity {
        kind: if r.kind == "text" {
            Kind::Clipboard
        } else {
            Kind::Files
        },
        title: crate::phone_link::toasts::received_toast(r).title,
        detail: None,
        device_id: Some(r.device_id.clone()),
        duration_ms: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(title: &str) -> Value {
        json!({ "id": title, "kind": "device", "title": title, "at": 1 })
    }

    #[test]
    fn a_new_entry_leaves_the_older_entries_stored() {
        let got = prepend(Some(json!([item("a"), item("b")])), item("new"));
        assert_eq!(got, vec![item("new"), item("a"), item("b")]);
    }

    #[test]
    fn the_newest_200_stay() {
        let old: Vec<Value> = (0..MAX_ACTIVITIES).map(|i| item(&i.to_string())).collect();
        let got = prepend(Some(Value::Array(old)), item("new"));
        assert_eq!(got.len(), MAX_ACTIVITIES);
        assert_eq!(got[0], item("new"));
        assert_eq!(got[MAX_ACTIVITIES - 1], item("198"));
    }

    #[test]
    fn unknown_items_are_kept_and_a_malformed_list_starts_over() {
        let odd = json!([{ "what": 1 }, 7, null]);
        let got = prepend(Some(odd), item("new"));
        assert_eq!(
            got,
            vec![item("new"), json!({ "what": 1 }), json!(7), json!(null)]
        );
        for bad in [None, Some(json!("text")), Some(json!({ "a": 1 }))] {
            assert_eq!(prepend(bad, item("new")), vec![item("new")]);
        }
    }

    #[test]
    fn an_entry_is_stored_in_the_shape_the_window_wrote() {
        let sent: NewActivity =
            serde_json::from_value(json!({ "kind": "kvm", "title": "t", "deviceId": "d" }))
                .unwrap();
        assert_eq!(
            serde_json::to_value(sent).unwrap(),
            json!({ "kind": "kvm", "title": "t", "deviceId": "d" })
        );
    }

    #[test]
    fn only_a_stopped_or_dead_session_with_no_other_is_logged() {
        assert_eq!(logged_error(End::Stopped, false), Some(""));
        assert_eq!(logged_error(End::Died("boom"), false), Some("boom"));
        assert_eq!(logged_error(End::Replaced, false), None);
        assert_eq!(logged_error(End::RestartFailed, false), None);
        assert_eq!(logged_error(End::Stopped, true), None);
        assert_eq!(logged_error(End::Died("boom"), true), None);
    }

    #[test]
    fn a_made_link_is_named_with_its_address() {
        let got = linked_entry("Laptop", "10.0.0.2");
        assert_eq!(got.kind, Kind::Kvm);
        assert_eq!(got.title, "Connected KVM peer Laptop");
        assert_eq!(got.detail.as_deref(), Some("10.0.0.2"));
    }

    #[test]
    fn what_a_phone_sent_has_the_words_the_window_used() {
        let mut got = Received {
            device_id: "d".into(),
            phone_name: "Pixel".into(),
            kind: "files",
            saved: 2,
            total: 3,
            folder: Some("X".into()),
            first: None,
            fallback: None,
        };
        let files = received_entry(&got);
        assert_eq!(files.kind, Kind::Files);
        assert_eq!(files.title, "2 of 3 files from Pixel");
        assert_eq!(files.device_id.as_deref(), Some("d"));
        got.saved = 1;
        got.total = 1;
        assert_eq!(received_entry(&got).title, "1 file from Pixel");
        got.kind = "text";
        let text = received_entry(&got);
        assert_eq!(text.kind, Kind::Clipboard);
        assert_eq!(text.title, "Text from Pixel copied");
    }

    fn session(mode: &str, recording: Option<&str>) -> SessionInfo {
        SessionInfo {
            id: "s1".into(),
            serial: "SER1".into(),
            pid: 1,
            started_at: 1_000,
            mode: mode.into(),
            recording_path: recording.map(String::from),
            turn_screen_off: false,
            embedded: false,
            windowless: false,
        }
    }

    fn pixel() -> Label {
        Label {
            label: "Pixel".into(),
            device_id: Some("HW1".into()),
        }
    }

    fn entry(kind: Kind, title: &str, detail: Option<&str>) -> NewActivity {
        NewActivity {
            kind,
            title: title.into(),
            detail: detail.map(String::from),
            device_id: Some("HW1".into()),
            duration_ms: Some(4_000),
        }
    }

    #[test]
    fn mirror_and_camera_end_each_in_their_own_right() {
        let mirror = session("display", None);
        let camera = SessionInfo {
            id: "vcam-1".into(),
            serial: "companion-d1".into(),
            ..session("camera", None)
        };
        let same = |s: &str| s == "SER1" || s == "companion-d1";
        let running = |mode: &str| vec![("SER1".to_string(), mode.to_string())];
        let restarting = vec!["SER1".to_string()];

        assert!(!another_runs(&mirror, &[], &[], Some("companion-d1"), same));
        assert!(!another_runs(&camera, &running("display"), &[], None, same));
        assert!(!another_runs(&camera, &[], &restarting, None, same));
        // Replaced or restarted on the same phone: once.
        assert!(another_runs(&mirror, &running("display"), &[], None, same));
        assert!(another_runs(&mirror, &[], &restarting, None, same));
        assert!(another_runs(&camera, &running("camera"), &[], None, same));
        let over_adb = session("camera", None);
        assert!(another_runs(
            &over_adb,
            &[],
            &[],
            Some("companion-d1"),
            same
        ));
    }

    #[test]
    fn a_mirror_that_ends_beside_the_camera_is_logged_with_its_recording() {
        let file = std::env::temp_dir().join(format!("anyleap-rec-{}.mp4", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let info = session("display", file.to_str());
        let camera_runs = [("SER1".to_string(), "camera".to_string())];
        let titles = |sessions: &[(String, String)]| -> Vec<String> {
            let same = |s: &str| s == "SER1";
            let label = pixel();
            entries_at_end(
                &info,
                sessions,
                &[],
                None,
                same,
                Some(&label),
                End::Stopped,
                5_000,
            )
            .into_iter()
            .map(|a| a.title)
            .collect()
        };
        let both = titles(&camera_runs);
        assert_eq!(both.len(), 2, "{both:?}");
        assert_eq!(both, titles(&[]));
        // Replaced by another mirror of the same phone: only the recording.
        let replaced = titles(&[("SER1".to_string(), "display".to_string())]);
        assert_eq!(replaced, ["Recording saved (Pixel)"]);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_saved_recording_is_always_logged() {
        let info = session("display", Some("rec.mp4"));
        let titles = |end, another, saved| -> Vec<String> {
            session_entries(&info, Some(&pixel()), end, another, saved, 5_000)
                .into_iter()
                .map(|a| a.title)
                .collect()
        };
        let recording = ["Recording saved (Pixel)".to_string()];
        assert_eq!(titles(End::Stopped, true, true), recording);
        assert_eq!(titles(End::Replaced, false, true), recording);
        assert_eq!(titles(End::RestartFailed, false, true), recording);
        assert!(titles(End::Replaced, false, false).is_empty());
        assert_eq!(titles(End::Stopped, false, true).len(), 2);
    }

    #[test]
    fn a_mirror_session_and_its_recording() {
        let got = ended_entries(
            &session("display", Some("rec.mp4")),
            Some(&pixel()),
            "",
            5_000,
        );
        assert_eq!(
            got,
            vec![
                entry(Kind::Mirror, "Mirrored Pixel", None),
                entry(Kind::Mirror, "Recording saved (Pixel)", Some("rec.mp4")),
            ]
        );
    }

    #[test]
    fn a_camera_session_that_died() {
        let got = ended_entries(&session("camera", None), Some(&pixel()), "boom", 5_000);
        assert_eq!(
            got,
            vec![entry(Kind::Camera, "Camera Studio Pixel", Some("boom"))]
        );
    }

    #[test]
    fn without_a_label_the_serial_is_used() {
        let got = ended_entries(&session("display", None), None, "", 0);
        assert_eq!(got[0].title, "Mirrored SER1");
        assert_eq!(got[0].device_id, None);
        assert_eq!(got[0].duration_ms, Some(0), "never negative");
    }
}
