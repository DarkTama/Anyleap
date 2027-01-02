//! SPEC-38: the PC link settings, in one file that only this process writes.

use super::commands::AppHost;
use super::desk::Unit;
use super::input_logic::Edge;
use super::link_engine::{self, Engine, Host};
use super::{audio, clipboard, commands, debug_log, dragdrop, open_on_linked, session_sync};
use crate::safe_file;
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

const FILE: &str = "kvm_prefs.json";
const BACKUP: &str = "kvm_prefs.json.bak";
const VERSION: u32 = 1;
const NOT_LOADED: &str = "The link settings are not loaded yet";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KvmSettings {
    pub edge_resistance_ms: u32,
    pub corner_deadzone_px: u32,
    pub indicator_hud: bool,
    pub indicator_hud_corner: String,
    pub indicator_canvas_dot: bool,
    pub sync_clipboard_text: bool,
    pub sync_clipboard_image: bool,
    pub sync_file_transfer: bool,
    pub debug_log: bool,
    pub continuity_drag_drop_experimental: bool,
    pub continuity_file_clipboard: bool,
    pub continuity_staging_limit_mb: u32,
    pub continuity_clip_prefetch_limit_mb: u32,
    pub continuity_pointer_scheme: bool,
    pub continuity_audio_bridge: bool,
    pub continuity_audio_volume: u8,
    pub continuity_media_keys_follow_audio: bool,
    pub continuity_mute_linked_while_bridging: bool,
    /// SPEC-49: Linked PC creates the Main PC as a Windows output device.
    pub continuity_audio_output_device: bool,
    pub continuity_lock_together: bool,
    pub continuity_sleep_together: bool,
    pub continuity_open_on_linked_menu: bool,
    /// Fields of a newer version: kept and written back.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Default for KvmSettings {
    fn default() -> Self {
        Self {
            edge_resistance_ms: 120,
            corner_deadzone_px: 48,
            indicator_hud: true,
            indicator_hud_corner: "top-right".into(),
            indicator_canvas_dot: true,
            sync_clipboard_text: true,
            sync_clipboard_image: true,
            sync_file_transfer: true,
            debug_log: false,
            continuity_drag_drop_experimental: false,
            continuity_file_clipboard: true,
            continuity_staging_limit_mb: 2048,
            continuity_clip_prefetch_limit_mb: 100,
            continuity_pointer_scheme: false,
            continuity_audio_bridge: false,
            continuity_audio_volume: 100,
            continuity_media_keys_follow_audio: true,
            continuity_mute_linked_while_bridging: true,
            continuity_audio_output_device: false,
            continuity_lock_together: true,
            continuity_sleep_together: false,
            continuity_open_on_linked_menu: true,
            other: Map::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoLinkPref {
    pub enabled: bool,
    /// Milliseconds since the epoch.
    pub last_linked: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub main: String,
    pub peer: String,
    pub x: i32,
    pub y: i32,
    pub side: Edge,
    /// What `x` and `y` are measured in; an unknown unit drops the entry.
    #[serde(default, skip_serializing_if = "Unit::is_px")]
    pub unit: Unit,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KvmPrefs {
    pub version: u32,
    pub settings: KvmSettings,
    pub allow_control: bool,
    pub placement: Edge,
    pub auto_link: BTreeMap<String, AutoLinkPref>,
    pub layouts: BTreeMap<String, Vec<SavedLayout>>,
}

impl Default for KvmPrefs {
    fn default() -> Self {
        Self {
            version: VERSION,
            settings: KvmSettings::default(),
            allow_control: true,
            placement: Edge::Right,
            auto_link: BTreeMap::new(),
            layouts: BTreeMap::new(),
        }
    }
}

/// The values of the window's `localStorage`, as stored there.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawPrefs {
    pub settings: Option<String>,
    pub allow_control: Option<String>,
    pub placement: Option<String>,
    pub auto_link: Option<String>,
    pub layouts: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Loaded {
    Ready(KvmPrefs),
    Missing,
    /// Taken from the backup.
    Restored(KvmPrefs),
    /// Unreadable, renamed aside, and there was no usable backup.
    SetAside,
}

/// The parts of the running app that a changed setting has to reach.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Groups {
    pub sync: bool,
    pub debug: bool,
    pub files: bool,
    pub audio: bool,
    pub session: bool,
}

pub fn groups_of(patch: &Map<String, Value>) -> Groups {
    let any = |keys: &[&str]| keys.iter().any(|k| patch.contains_key(*k));
    Groups {
        sync: any(&["syncClipboardText", "syncClipboardImage"]),
        debug: any(&["debugLog"]),
        files: any(&[
            "continuityDragDropExperimental",
            "continuityFileClipboard",
            "continuityStagingLimitMb",
            "continuityPointerScheme",
            "continuityClipPrefetchLimitMb",
        ]),
        audio: any(&[
            "continuityAudioBridge",
            "continuityAudioVolume",
            "continuityMediaKeysFollowAudio",
            "continuityMuteLinkedWhileBridging",
            "continuityAudioOutputDevice",
        ]),
        session: any(&[
            "continuityLockTogether",
            "continuitySleepTogether",
            "continuityOpenOnLinkedMenu",
        ]),
    }
}

impl KvmSettings {
    /// `patch` on top of these settings, field by field: a value of the wrong type changes
    /// nothing and costs no other field.
    fn patched(&self, patch: Map<String, Value>) -> Self {
        let Ok(Value::Object(mut fields)) = serde_json::to_value(self) else {
            return self.clone();
        };
        let mut result = self.clone();
        for (key, value) in patch {
            if key == "continuityDragDrop" {
                continue;
            }
            let before = fields.insert(key.clone(), value);
            match serde_json::from_value(Value::Object(fields.clone())) {
                Ok(next) => result = next,
                Err(_) => {
                    match before {
                        Some(old) => fields.insert(key, old),
                        None => fields.remove(&key),
                    };
                }
            }
        }
        result
    }
}

fn object(value: Option<Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn settings_from(value: Option<Value>) -> KvmSettings {
    KvmSettings::default().patched(object(value))
}

fn placement_from(value: Option<Value>) -> Edge {
    value
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or(Edge::Right)
}

fn auto_link_from(value: Option<Value>) -> BTreeMap<String, AutoLinkPref> {
    object(value)
        .into_iter()
        .filter_map(|(id, v)| {
            let enabled = v.get("enabled")?.as_bool()?;
            let last_linked = v.get("lastLinked").and_then(Value::as_f64).unwrap_or(0.0) as i64;
            Some((
                id,
                AutoLinkPref {
                    enabled,
                    last_linked,
                },
            ))
        })
        .collect()
}

fn layouts_from(value: Option<Value>) -> BTreeMap<String, Vec<SavedLayout>> {
    object(value)
        .into_iter()
        .filter_map(|(id, v)| {
            let Value::Array(list) = v else { return None };
            let list = list
                .into_iter()
                .filter_map(|e| serde_json::from_value(e).ok())
                .collect();
            Some((id, list))
        })
        .collect()
}

/// `None` when the bytes are not a settings file of this version.
fn parse(bytes: &[u8]) -> Option<KvmPrefs> {
    let mut file = object(serde_json::from_slice(bytes).ok());
    if file.get("version").and_then(Value::as_u64) != Some(u64::from(VERSION)) {
        return None;
    }
    Some(KvmPrefs {
        version: VERSION,
        settings: settings_from(file.remove("settings")),
        allow_control: file
            .get("allowControl")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        placement: placement_from(file.remove("placement")),
        auto_link: auto_link_from(file.remove("autoLink")),
        layouts: layouts_from(file.remove("layouts")),
    })
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// An error means the file is there but cannot be opened: it is left as it is.
pub fn load(dir: &Path) -> io::Result<Loaded> {
    let path = dir.join(FILE);
    let set_aside = match read(&path)? {
        Some(bytes) => {
            if let Some(prefs) = parse(&bytes) {
                return Ok(Loaded::Ready(prefs));
            }
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            safe_file::replace(&path, &dir.join(format!("{FILE}.bad-{secs}")))?;
            true
        }
        None => false,
    };
    if let Some(bytes) = read(&dir.join(BACKUP))? {
        if let Some(prefs) = parse(&bytes) {
            // If this fails, the next start takes the backup again.
            let _ = safe_file::write_atomic(&path, &bytes);
            return Ok(Loaded::Restored(prefs));
        }
    }
    Ok(if set_aside {
        Loaded::SetAside
    } else {
        Loaded::Missing
    })
}

/// The carry-over from the window: every value is judged on its own.
pub fn import(raw: RawPrefs) -> KvmPrefs {
    let json = |s: Option<String>| s.and_then(|s| serde_json::from_str::<Value>(&s).ok());
    KvmPrefs {
        version: VERSION,
        settings: settings_from(json(raw.settings)),
        allow_control: raw.allow_control.as_deref() != Some("false"),
        placement: placement_from(raw.placement.map(Value::String)),
        auto_link: auto_link_from(json(raw.auto_link)),
        layouts: layouts_from(json(raw.layouts)),
    }
}

pub fn save(dir: &Path, prefs: &KvmPrefs) -> io::Result<()> {
    let path = dir.join(FILE);
    if let Some(current) = read(&path)? {
        if parse(&current).is_some() {
            safe_file::write_atomic(&dir.join(BACKUP), &current)?;
        }
    }
    safe_file::write_atomic(&path, &serde_json::to_vec_pretty(prefs)?)
}

/// The settings file and what is in memory of it.
pub struct Store {
    dir: PathBuf,
    prefs: Option<KvmPrefs>,
    restored: bool,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            prefs: None,
            restored: false,
        }
    }

    /// Reads the file, unless it has been read already.
    pub fn reload(&mut self) -> io::Result<()> {
        if self.prefs.is_some() {
            return Ok(());
        }
        match load(&self.dir)? {
            Loaded::Ready(prefs) => self.prefs = Some(prefs),
            Loaded::Restored(prefs) => {
                self.prefs = Some(prefs);
                self.restored = true;
            }
            Loaded::SetAside => self.restored = true,
            Loaded::Missing => {}
        }
        Ok(())
    }

    pub fn prefs(&self) -> Option<&KvmPrefs> {
        self.prefs.as_ref()
    }

    /// The settings came from an older copy, or have to be carried over again.
    pub fn restored(&self) -> bool {
        self.restored
    }

    pub fn import(&mut self, raw: RawPrefs) -> Result<KvmPrefs, String> {
        self.reload().map_err(|e| e.to_string())?;
        if let Some(prefs) = &self.prefs {
            return Ok(prefs.clone());
        }
        let prefs = self.prefs.insert(import(raw));
        save(&self.dir, prefs).map_err(|e| e.to_string())?;
        Ok(prefs.clone())
    }

    /// Without settings nothing is written: a file of defaults would end the carry-over.
    pub fn change(&mut self, f: impl FnOnce(&mut KvmPrefs)) -> Result<(), String> {
        let prefs = self.prefs.as_mut().ok_or(NOT_LOADED)?;
        f(prefs);
        save(&self.dir, prefs).map_err(|e| e.to_string())
    }

    pub fn patch_settings(&mut self, patch: Map<String, Value>) -> Result<(), String> {
        self.change(|p| p.settings = p.settings.patched(patch))
    }
}

#[derive(Default)]
pub struct PrefsState {
    /// Its own lock, held across file access: never take another lock while holding it.
    store: Mutex<Option<Store>>,
    /// The settings were applied to the running app; the value is why "Allow control" failed.
    applied: tokio::sync::OnceCell<Option<String>>,
}

impl PrefsState {
    pub fn with<R>(&self, app: &AppHandle, f: impl FnOnce(&mut Store) -> R) -> Result<R, String> {
        let mut guard = self.store.lock().unwrap();
        if guard.is_none() {
            let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
            *guard = Some(Store::new(dir));
        }
        Ok(f(guard.as_mut().expect("just set")))
    }
}

fn apply_settings(app: &AppHandle, s: &KvmSettings, groups: Groups) {
    if groups.sync {
        // The file gate is retired (SPEC-28 §9.3): always on.
        clipboard::set_sync_settings(s.sync_clipboard_text, s.sync_clipboard_image, true);
    }
    if groups.debug {
        if let Ok(dir) = app.path().app_log_dir() {
            debug_log::set_enabled(s.debug_log, debug_log::log_path_for_dir(&dir));
        }
    }
    if groups.files {
        let had_pointer = dragdrop::pointer_scheme_enabled();
        dragdrop::set_files_settings(
            s.continuity_drag_drop_experimental,
            s.continuity_file_clipboard,
            s.continuity_staging_limit_mb,
            s.continuity_pointer_scheme,
            s.continuity_clip_prefetch_limit_mb,
        );
        if had_pointer != s.continuity_pointer_scheme {
            commands::on_pointer_scheme_setting_changed(
                &app.state::<AppState>(),
                app,
                s.continuity_pointer_scheme,
            );
        }
    }
    if groups.audio {
        audio::set_output_device(s.continuity_audio_output_device);
        audio::set_audio_settings(
            s.continuity_audio_bridge,
            s.continuity_audio_volume,
            s.continuity_media_keys_follow_audio,
            s.continuity_mute_linked_while_bridging,
            app,
        );
    }
    if groups.session {
        session_sync::set_session_sync_settings(
            s.continuity_lock_together,
            s.continuity_sleep_together,
        );
        open_on_linked::set_open_on_linked_menu_enabled(s.continuity_open_on_linked_menu);
        let _ = open_on_linked::sync_context_menu(s.continuity_open_on_linked_menu);
    }
}

/// The stored settings are in use; before that the link engine does nothing.
pub fn applied(app: &AppHandle) -> bool {
    app.state::<PrefsState>().applied.initialized()
}

/// Applies the settings once per run, as soon as there are any. Returns why "Allow control"
/// could not be switched on, if it could not.
pub async fn apply_once(app: &AppHandle) -> Option<String> {
    let state = app.state::<PrefsState>();
    let prefs = state
        .with(app, |s| {
            let _ = s.reload();
            s.prefs().cloned()
        })
        .ok()??;
    state
        .applied
        .get_or_init(|| async {
            let all = Groups {
                sync: true,
                debug: true,
                files: true,
                audio: true,
                session: true,
            };
            apply_settings(app, &prefs.settings, all);
            if !prefs.allow_control {
                return None;
            }
            commands::start_server_inner(None, &app.state::<AppState>(), app)
                .await
                .err()
        })
        .await
        .clone()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrefsReply {
    prefs: Option<KvmPrefs>,
    restored: bool,
    start_error: Option<String>,
}

#[tauri::command]
pub async fn kvm_prefs(app: AppHandle) -> Result<PrefsReply, String> {
    let start_error = apply_once(&app).await;
    app.state::<PrefsState>().with(&app, |s| {
        s.reload().map_err(|e| e.to_string())?;
        Ok(PrefsReply {
            prefs: s.prefs().cloned(),
            restored: s.restored(),
            start_error,
        })
    })?
}

#[tauri::command]
pub async fn kvm_prefs_import(raw: RawPrefs, app: AppHandle) -> Result<KvmPrefs, String> {
    let result = app.state::<PrefsState>().with(&app, |s| s.import(raw))?;
    // Also after a failed save: the values are in memory and in use.
    apply_once(&app).await;
    result
}

#[tauri::command]
pub async fn kvm_update_settings(
    patch: Map<String, Value>,
    app: AppHandle,
) -> Result<KvmPrefs, String> {
    let groups = groups_of(&patch);
    let (saved, prefs) = app
        .state::<PrefsState>()
        .with(&app, |s| (s.patch_settings(patch), s.prefs().cloned()))?;
    if let Some(prefs) = &prefs {
        apply_settings(&app, &prefs.settings, groups);
    }
    saved?;
    // Dwell time and dead zone are also part of a live link.
    let host = AppHost(app.clone());
    link_engine::reapply_link_settings(&app.state::<Engine>(), &host)?;
    // The window shows the settings of the snapshot: send the newest one.
    host.changed();
    prefs.ok_or_else(|| NOT_LOADED.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;
    use serde_json::json;

    /// Literal strings as v1.4.0 writes them.
    fn v140() -> RawPrefs {
        RawPrefs {
            settings: Some(r#"{"edgeResistanceMs":250,"cornerDeadzonePx":12,"indicatorHud":false,"indicatorHudCorner":"bottom-left","indicatorCanvasDot":false,"syncClipboardText":false,"syncClipboardImage":false,"syncFileTransfer":false,"debugLog":true,"continuityDragDrop":true,"continuityDragDropExperimental":true,"continuityFileClipboard":false,"continuityStagingLimitMb":512,"continuityClipPrefetchLimitMb":250,"continuityPointerScheme":true,"continuityAudioBridge":true,"continuityAudioVolume":65,"continuityMediaKeysFollowAudio":false,"continuityMuteLinkedWhileBridging":false,"continuityLockTogether":false,"continuitySleepTogether":true,"continuityOpenOnLinkedMenu":false}"#.into()),
            allow_control: Some("false".into()),
            placement: Some("bottom".into()),
            auto_link: Some(r#"{"0123456789abcdef":{"enabled":true,"lastLinked":1790000000000}}"#.into()),
            layouts: Some(r#"{"0123456789abcdef":[{"main":"0,0,1920x1080","peer":"0,0,1920x1080","x":200,"y":1080,"side":"bottom"}]}"#.into()),
        }
    }

    fn some_prefs() -> KvmPrefs {
        KvmPrefs {
            placement: Edge::Top,
            allow_control: false,
            ..KvmPrefs::default()
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn import_takes_every_v140_value() {
        let p = import(v140());
        let expected = KvmSettings {
            edge_resistance_ms: 250,
            corner_deadzone_px: 12,
            indicator_hud: false,
            indicator_hud_corner: "bottom-left".into(),
            indicator_canvas_dot: false,
            sync_clipboard_text: false,
            sync_clipboard_image: false,
            sync_file_transfer: false,
            debug_log: true,
            continuity_drag_drop_experimental: true,
            continuity_file_clipboard: false,
            continuity_staging_limit_mb: 512,
            continuity_clip_prefetch_limit_mb: 250,
            continuity_pointer_scheme: true,
            continuity_audio_bridge: true,
            continuity_audio_volume: 65,
            continuity_media_keys_follow_audio: false,
            continuity_mute_linked_while_bridging: false,
            continuity_audio_output_device: false,
            continuity_lock_together: false,
            continuity_sleep_together: true,
            continuity_open_on_linked_menu: false,
            // The legacy `continuityDragDrop` is dropped.
            other: Map::new(),
        };
        assert_eq!(p.settings, expected);
        assert!(!p.allow_control);
        assert_eq!(p.placement, Edge::Bottom);
        assert_eq!(
            p.auto_link["0123456789abcdef"],
            AutoLinkPref {
                enabled: true,
                last_linked: 1_790_000_000_000
            }
        );
        assert_eq!(
            p.layouts["0123456789abcdef"],
            vec![SavedLayout {
                main: "0,0,1920x1080".into(),
                peer: "0,0,1920x1080".into(),
                x: 200,
                y: 1080,
                side: Edge::Bottom,
                unit: Unit::Px,
            }]
        );
        assert_eq!(p.version, 1);
    }

    #[test]
    fn import_of_nothing_gives_the_defaults() {
        let p = import(RawPrefs::default());
        assert_eq!(p, KvmPrefs::default());
        assert!(p.allow_control);
        assert!(!p.settings.continuity_drag_drop_experimental);
        // The legacy key alone does not switch the experimental drag and drop on.
        let p = import(RawPrefs {
            settings: Some(r#"{"continuityDragDrop":true}"#.into()),
            ..RawPrefs::default()
        });
        assert_eq!(p.settings, KvmSettings::default());
    }

    #[test]
    fn the_defaults_are_those_of_v140() {
        // The window shows these until the file has answered, from the same list.
        let expected: Value =
            serde_json::from_str(include_str!("../../../src/lib/kvmDefaultSettings.json")).unwrap();
        assert_eq!(
            serde_json::to_value(KvmSettings::default()).unwrap(),
            expected
        );
    }

    #[test]
    fn import_keeps_good_keys_when_one_is_broken() {
        let good = import(v140());
        assert_ne!(good, KvmPrefs::default());
        for broken in 0..5 {
            let mut raw = v140();
            let junk = Some("{nope".to_string());
            let mut expected = good.clone();
            match broken {
                0 => (raw.settings, expected.settings) = (junk, KvmSettings::default()),
                1 => (raw.allow_control, expected.allow_control) = (junk, true),
                2 => (raw.placement, expected.placement) = (junk, Edge::Right),
                3 => (raw.auto_link, expected.auto_link) = (junk, BTreeMap::new()),
                _ => (raw.layouts, expected.layouts) = (junk, BTreeMap::new()),
            }
            assert_eq!(import(raw), expected, "broken value {broken}");
        }
    }

    #[test]
    fn bad_entries_are_dropped_one_by_one() {
        let p = import(RawPrefs {
            placement: Some("Left".into()),
            auto_link: Some(
                r#"{"a":{"enabled":"yes"},"b":null,"c":{"enabled":false},"d":{"enabled":true,"lastLinked":"x"}}"#
                    .into(),
            ),
            layouts: Some(
                r#"{"a":5,"b":[null,{"main":1},{"main":"m","peer":"p","x":1.5,"y":0,"side":"left"},{"main":"m","peer":"p","x":1,"y":0,"side":"middle"},{"main":"m","peer":"p","x":-3,"y":0,"side":"left"}]}"#
                    .into(),
            ),
            ..RawPrefs::default()
        });
        assert_eq!(p.placement, Edge::Right);
        assert_eq!(p.auto_link.keys().collect::<Vec<_>>(), ["c", "d"]);
        assert_eq!(p.auto_link["d"].last_linked, 0);
        assert_eq!(p.layouts.keys().collect::<Vec<_>>(), ["b"]);
        assert_eq!(p.layouts["b"].len(), 1);
        assert_eq!(p.layouts["b"][0].x, -3);
        for raw in ["[]", "5", "null"] {
            let p = import(RawPrefs {
                settings: Some(raw.into()),
                auto_link: Some(raw.into()),
                layouts: Some(raw.into()),
                ..RawPrefs::default()
            });
            assert_eq!(p, KvmPrefs::default(), "{raw}");
        }
    }

    #[test]
    fn one_bad_field_falls_back_alone() {
        let p = import(RawPrefs {
            settings: Some(
                r#"{"edgeResistanceMs":"slow","continuityAudioVolume":999,"debugLog":null,"cornerDeadzonePx":12}"#
                    .into(),
            ),
            ..RawPrefs::default()
        });
        assert_eq!(
            p.settings,
            KvmSettings {
                corner_deadzone_px: 12,
                ..KvmSettings::default()
            }
        );
    }

    #[test]
    fn unknown_fields_survive_a_save() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        let p = import(RawPrefs {
            settings: Some(r#"{"fromLater":{"a":1}}"#.into()),
            ..RawPrefs::default()
        });
        save(&dir, &p).unwrap();
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        let json: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["settings"]["fromLater"], json!({ "a": 1 }));
        assert_eq!(load(&dir).unwrap(), Loaded::Ready(p));
    }

    #[test]
    fn file_round_trip() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        let p = import(v140());
        save(&dir, &p).unwrap();
        assert_eq!(load(&dir).unwrap(), Loaded::Ready(p));
        let json: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(FILE)).unwrap()).unwrap();
        // The window reads these names.
        assert_eq!(json["allowControl"], json!(false));
        assert_eq!(
            json["autoLink"]["0123456789abcdef"]["lastLinked"],
            json!(1_790_000_000_000_i64)
        );
        assert_eq!(json["settings"]["edgeResistanceMs"], json!(250));
    }

    #[test]
    fn missing_file_is_missing_not_defaults() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        assert_eq!(load(&dir).unwrap(), Loaded::Missing);
        assert!(files(&dir).is_empty());
    }

    #[test]
    fn unreadable_file_is_set_aside_and_the_backup_used() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        let first = some_prefs();
        save(&dir, &first).unwrap();
        save(&dir, &KvmPrefs::default()).unwrap(); // `first` is now the backup
        std::fs::write(dir.join(FILE), b"{half").unwrap();
        assert_eq!(load(&dir).unwrap(), Loaded::Restored(first.clone()));
        let names = files(&dir);
        assert!(names.iter().any(|n| n.starts_with("kvm_prefs.json.bad-")));
        // Written back at once: the next start must not import over it.
        assert_eq!(load(&dir).unwrap(), Loaded::Ready(first));
    }

    #[test]
    fn missing_file_with_a_backup_uses_the_backup() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        save(&dir, &some_prefs()).unwrap();
        save(&dir, &some_prefs()).unwrap();
        std::fs::remove_file(dir.join(FILE)).unwrap();
        assert_eq!(load(&dir).unwrap(), Loaded::Restored(some_prefs()));
    }

    #[test]
    fn unreadable_file_without_backup_asks_for_an_import() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        std::fs::write(dir.join(FILE), b"[1]").unwrap();
        assert_eq!(load(&dir).unwrap(), Loaded::SetAside);
        let names = files(&dir);
        assert_eq!(names.len(), 1);
        assert!(names[0].starts_with("kvm_prefs.json.bad-"));
        let mut store = Store::new(dir.to_path_buf());
        std::fs::write(dir.join(FILE), b"{half").unwrap();
        store.reload().unwrap();
        assert!(store.restored());
        assert!(store.prefs().is_none());
    }

    #[test]
    fn an_unreadable_current_file_never_replaces_the_backup() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        save(&dir, &some_prefs()).unwrap();
        save(&dir, &some_prefs()).unwrap();
        std::fs::write(dir.join(FILE), b"{half").unwrap();
        save(&dir, &KvmPrefs::default()).unwrap();
        let backup = std::fs::read(dir.join(BACKUP)).unwrap();
        assert!(serde_json::from_slice::<Value>(&backup).is_ok());
    }

    #[test]
    fn import_never_replaces_an_existing_file() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        save(&dir, &some_prefs()).unwrap();
        // Also when the store has not read the file yet.
        let mut store = Store::new(dir.to_path_buf());
        assert_eq!(store.import(v140()).unwrap(), some_prefs());
        assert_eq!(load(&dir).unwrap(), Loaded::Ready(some_prefs()));
    }

    #[test]
    fn nothing_is_written_before_the_import() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        let mut store = Store::new(dir.to_path_buf());
        store.reload().unwrap();
        assert!(store.change(|p| p.allow_control = false).is_err());
        assert!(store.patch_settings(Map::new()).is_err());
        assert!(files(&dir).is_empty());
        let imported = store.import(v140()).unwrap();
        assert_eq!(load(&dir).unwrap(), Loaded::Ready(imported));
    }

    #[test]
    fn a_patch_changes_only_what_it_names() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        let mut store = Store::new(dir.to_path_buf());
        store.import(v140()).unwrap();
        let Value::Object(patch) = json!({ "continuityAudioVolume": 10, "debugLog": "no" }) else {
            unreachable!()
        };
        store.patch_settings(patch).unwrap();
        let mut expected = import(v140());
        expected.settings.continuity_audio_volume = 10;
        assert_eq!(load(&dir).unwrap(), Loaded::Ready(expected));
    }

    #[test]
    fn a_failed_save_keeps_the_value_in_memory() {
        let dir = TempDir::new("anyleap-kvm-prefs");
        // A file where the folder should be: every write fails.
        let blocked = dir.join("blocked");
        std::fs::write(&blocked, b"x").unwrap();
        let mut store = Store::new(blocked);
        assert!(store.import(v140()).is_err());
        assert_eq!(store.prefs(), Some(&import(v140())));
        assert!(store.change(|p| p.placement = Edge::Left).is_err());
        assert_eq!(store.prefs().unwrap().placement, Edge::Left);
    }

    #[test]
    fn a_patch_says_which_parts_to_apply_again() {
        let of = |v: Value| match v {
            Value::Object(m) => groups_of(&m),
            _ => unreachable!(),
        };
        let none = Groups::default();
        assert_eq!(of(json!({ "indicatorHud": true })), none);
        for key in ["syncClipboardText", "syncClipboardImage"] {
            assert_eq!(
                of(json!({ key: false })),
                Groups { sync: true, ..none },
                "{key}"
            );
        }
        assert_eq!(
            of(json!({ "debugLog": true })),
            Groups {
                debug: true,
                ..none
            }
        );
        for key in [
            "continuityDragDropExperimental",
            "continuityFileClipboard",
            "continuityStagingLimitMb",
            "continuityPointerScheme",
            "continuityClipPrefetchLimitMb",
        ] {
            assert_eq!(
                of(json!({ key: 1 })),
                Groups {
                    files: true,
                    ..none
                },
                "{key}"
            );
        }
        for key in [
            "continuityAudioBridge",
            "continuityAudioVolume",
            "continuityMediaKeysFollowAudio",
            "continuityMuteLinkedWhileBridging",
        ] {
            assert_eq!(
                of(json!({ key: 1 })),
                Groups {
                    audio: true,
                    ..none
                },
                "{key}"
            );
        }
        for key in [
            "continuityLockTogether",
            "continuitySleepTogether",
            "continuityOpenOnLinkedMenu",
        ] {
            assert_eq!(
                of(json!({ key: true })),
                Groups {
                    session: true,
                    ..none
                },
                "{key}"
            );
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn an_unknown_unit_drops_that_entry_only_and_pixels_write_no_unit() {
        let raw = RawPrefs {
            layouts: Some(
                r#"{"pc":[
                    {"main":"a","peer":"b","x":1,"y":2,"side":"left"},
                    {"main":"c","peer":"d","x":1,"y":2,"side":"left","unit":"furlong"},
                    {"main":"e","peer":"f","x":1,"y":2,"side":"left","unit":"desk"}
                ]}"#
                .into(),
            ),
            ..RawPrefs::default()
        };
        let list = &import(raw).layouts["pc"];
        assert_eq!(
            list.iter().map(|e| e.main.as_str()).collect::<Vec<_>>(),
            ["a", "e"]
        );
        assert_eq!(list[1].unit, Unit::Desk);
        assert_eq!(
            serde_json::to_string(&list[0]).unwrap(),
            r#"{"main":"a","peer":"b","x":1,"y":2,"side":"left"}"#
        );
    }
}
