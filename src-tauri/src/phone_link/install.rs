//! Install or update the Companion on a phone connected over adb (SPEC-35 Phase 5a).
//!
//! Never uninstalls: no code path here sends `uninstall`, `pm clear`, `install -d` or
//! `install -g`. The webview gives a serial and nothing else; the APK comes from the resource
//! folder. Nothing is logged but the class of an error: the phone's own text can hold paths.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub(crate) const PACKAGE: &str = "dev.anyleap.companion";
const ACTIVITY: &str = "dev.anyleap.companion/.MainActivity";
/// The phone may ask for a confirmation; after this the install is given up and adb ended.
pub(crate) const INSTALL_LIMIT: Duration = Duration::from_secs(180);
/// Any other adb command.
const ASK_LIMIT: Duration = Duration::from_secs(20);
const MIN_SDK: u32 = 29;
const ABI: &str = "arm64-v8a";

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    Abi,
    Android,
}

/// What the card shows. Versions are `versionName`s; the comparison uses the codes.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum InstallState {
    /// This build carries no APK.
    NoPackage,
    Missing {
        bundled: String,
    },
    Outdated {
        installed: String,
        bundled: String,
    },
    Current {
        installed: String,
    },
    /// An install for this serial is running now.
    Installing,
    Newer {
        installed: String,
        bundled: String,
    },
    Unsupported {
        why: Why,
    },
}

/// The class of a failure; the only thing that is shown or logged about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallError {
    Signature,
    Storage,
    Refused,
    Timeout,
    Disconnected,
    Busy,
    Failed,
}

impl InstallError {
    pub fn class(self) -> &'static str {
        match self {
            Self::Signature => "signature",
            Self::Storage => "storage",
            Self::Refused => "refused",
            Self::Timeout => "timeout",
            Self::Disconnected => "disconnected",
            Self::Busy => "busy",
            Self::Failed => "failed",
        }
    }
}

/// What one adb command gave: whether it succeeded, and what it printed (both streams).
#[derive(Clone, Debug)]
pub struct AdbOut {
    pub ok: bool,
    pub text: String,
}

/// The APK of this build and the version it carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bundled {
    pub apk: PathBuf,
    pub code: u32,
    pub name: String,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(rename = "applicationId")]
    application_id: String,
    elements: Vec<Element>,
}

#[derive(Deserialize)]
struct Element {
    #[serde(rename = "versionCode")]
    version_code: u32,
    #[serde(rename = "versionName")]
    version_name: String,
}

/// A version name that is safe to show: short, and only the characters a version has.
fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    let ok = !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c));
    ok.then(|| name.to_string())
}

/// The version of a code made by `major * 10000 + minor * 100 + patch`.
fn name_of_code(code: u32) -> String {
    format!("{}.{}.{}", code / 10000, code / 100 % 100, code % 100)
}

/// What a phone told over the link, made safe: a name that is not a version is replaced by
/// the one of its code.
pub(super) fn told_version(code: u32, name: &str) -> (u32, String) {
    (code, clean_name(name).unwrap_or_else(|| name_of_code(code)))
}

/// `<dir>/companion.apk` with `<dir>/output-metadata.json`; either missing or unreadable is
/// `None`, which is "this build has no APK".
pub fn read_bundled(dir: &Path) -> Option<Bundled> {
    let apk = dir.join("companion.apk");
    if !std::fs::metadata(&apk).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return None;
    }
    let text = std::fs::read_to_string(dir.join("output-metadata.json")).ok()?;
    let meta: Metadata = serde_json::from_str(&text).ok()?;
    if meta.application_id != PACKAGE {
        return None;
    }
    let el = meta.elements.first()?;
    Some(Bundled {
        apk,
        code: el.version_code,
        name: clean_name(&el.version_name)?,
    })
}

/// The installed version code from `pm list packages --show-versioncode`: the exact package
/// only. Empty output is `Ok(None)` (not installed); output that is neither is an error.
pub fn installed_code(out: &str) -> Result<Option<u32>, InstallError> {
    let mut found = None;
    for line in out.lines().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        let Some(rest) = line.strip_prefix("package:") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        if parts.next() != Some(PACKAGE) {
            continue;
        }
        let code = parts
            .find_map(|p| p.strip_prefix("versionCode:"))
            .and_then(|c| c.parse::<u32>().ok())
            .ok_or(InstallError::Failed)?;
        found = Some(code);
    }
    if found.is_some() {
        return Ok(found);
    }
    // Other packages that merely share the prefix are not it; anything else is odd.
    if out
        .lines()
        .all(|l| l.trim().is_empty() || l.trim().starts_with("package:"))
    {
        Ok(None)
    } else {
        Err(InstallError::Failed)
    }
}

/// `versionName=` from `dumpsys package` output.
fn installed_name(out: &str) -> Option<String> {
    out.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("versionName="))
        .and_then(clean_name)
}

/// Whether the phone can run the Companion, from `ro.product.cpu.abilist` and
/// `ro.build.version.sdk`.
pub fn support(abilist: &str, sdk: &str) -> Result<Option<Why>, InstallError> {
    if !abilist.trim().split(',').any(|a| a.trim() == ABI) {
        return Ok(Some(Why::Abi));
    }
    let sdk: u32 = sdk.trim().parse().map_err(|_| InstallError::Failed)?;
    Ok((sdk < MIN_SDK).then_some(Why::Android))
}

/// The card's state from the bundled version and what the phone has.
pub fn state_for(bundled: &Bundled, installed: Option<(u32, String)>) -> InstallState {
    match installed {
        None => InstallState::Missing {
            bundled: bundled.name.clone(),
        },
        Some((code, name)) if code < bundled.code => InstallState::Outdated {
            installed: name,
            bundled: bundled.name.clone(),
        },
        Some((code, name)) if code == bundled.code => InstallState::Current { installed: name },
        Some((_, name)) => InstallState::Newer {
            installed: name,
            bundled: bundled.name.clone(),
        },
    }
}

/// The state for a phone reached only over the link. `None` without a bundled APK or a told
/// version: unknown is neither missing nor outdated.
pub(super) fn linked_state(
    bundled: Option<&Bundled>,
    told: Option<(u32, String)>,
) -> Option<InstallState> {
    Some(state_for(bundled?, Some(told?)))
}

/// The class of what adb or the phone said. An exit code 0 with `Failure` is a failure too
/// (the caller checks that).
pub fn classify_failure(text: &str) -> InstallError {
    let t = text.to_lowercase();
    if t.contains("install_failed_update_incompatible") {
        InstallError::Signature
    } else if t.contains("install_failed_insufficient_storage") {
        InstallError::Storage
    } else if t.contains("install_failed_user_restricted")
        || t.contains("install_failed_aborted")
        || t.contains("unauthorized")
    {
        InstallError::Refused
    } else if t.contains("device offline")
        || (t.contains("device '") && t.contains("not found"))
        || t.contains("no devices")
        || t.contains("closed")
    {
        InstallError::Disconnected
    } else {
        InstallError::Failed
    }
}

fn install_succeeded(out: &AdbOut) -> bool {
    out.ok && out.text.contains("Success") && !out.text.contains("Failure")
}

fn args(serial: &str, parts: &[&str]) -> Vec<String> {
    ["-s", serial]
        .iter()
        .chain(parts)
        .map(|p| p.to_string())
        .collect()
}

/// One command, whatever its exit code. Dropping the future on a timeout ends the child: the
/// adapter starts it with `kill_on_drop`.
async fn ask_raw<R, Fut>(run: &R, limit: Duration, a: Vec<String>) -> Result<AdbOut, InstallError>
where
    R: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<AdbOut, String>>,
{
    match tokio::time::timeout(limit, run(a)).await {
        Err(_) => Err(InstallError::Timeout),
        Ok(Err(e)) => Err(classify_failure(&e)),
        Ok(Ok(out)) => Ok(out),
    }
}

/// One command that has to succeed.
async fn ask<R, Fut>(run: &R, limit: Duration, a: Vec<String>) -> Result<AdbOut, InstallError>
where
    R: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<AdbOut, String>>,
{
    let out = ask_raw(run, limit, a).await?;
    if out.ok {
        Ok(out)
    } else {
        Err(classify_failure(&out.text))
    }
}

/// Reads what the phone has, again. Not installed is `Missing`; a phone that does not answer
/// (offline, unauthorized) is an error and never `Missing`. While an install for the serial
/// runs the answer is `Installing` and the phone is not asked.
pub async fn read_state<R, Fut>(
    run: &R,
    bundled: Option<&Bundled>,
    serial: &str,
) -> Result<InstallState, InstallError>
where
    R: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<AdbOut, String>>,
{
    if bundled.is_some() && busy().lock().unwrap().contains(serial) {
        return Ok(InstallState::Installing);
    }
    read_state_now(run, bundled, serial).await
}

async fn read_state_now<R, Fut>(
    run: &R,
    bundled: Option<&Bundled>,
    serial: &str,
) -> Result<InstallState, InstallError>
where
    R: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<AdbOut, String>>,
{
    let Some(bundled) = bundled else {
        return Ok(InstallState::NoPackage);
    };
    let state = ask(run, ASK_LIMIT, args(serial, &["get-state"])).await?;
    match state.text.trim() {
        "device" => {}
        "offline" => return Err(InstallError::Disconnected),
        _ => return Err(InstallError::Refused),
    }
    let shell = |parts: &[&str]| {
        let mut v = vec!["shell"];
        v.extend_from_slice(parts);
        args(serial, &v)
    };
    let abis = ask(
        run,
        ASK_LIMIT,
        shell(&["getprop", "ro.product.cpu.abilist"]),
    )
    .await?;
    let sdk = ask(run, ASK_LIMIT, shell(&["getprop", "ro.build.version.sdk"])).await?;
    if let Some(why) = support(&abis.text, &sdk.text)? {
        return Ok(InstallState::Unsupported { why });
    }
    // Some Android versions exit 1 when nothing matches: empty output is "not installed".
    let pm = ask_raw(
        run,
        ASK_LIMIT,
        // Without `--user` it asks every user, and a phone with cloned apps refuses that.
        shell(&[
            "pm",
            "list",
            "packages",
            "--user",
            "current",
            "--show-versioncode",
            PACKAGE,
        ]),
    )
    .await?;
    if !pm.ok && !pm.text.trim().is_empty() {
        return Err(classify_failure(&pm.text));
    }
    let installed = match installed_code(&pm.text)? {
        None => None,
        Some(code) => {
            let name = ask(run, ASK_LIMIT, shell(&["dumpsys", "package", PACKAGE]))
                .await
                .ok()
                .and_then(|o| installed_name(&o.text))
                .unwrap_or_else(|| name_of_code(code));
            Some((code, name))
        }
    };
    Ok(state_for(bundled, installed))
}

fn busy() -> &'static Mutex<HashSet<String>> {
    static BUSY: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    BUSY.get_or_init(Default::default)
}

/// One install per serial at a time.
struct Installing(String);

impl Installing {
    fn take(serial: &str) -> Result<Self, InstallError> {
        if busy().lock().unwrap().insert(serial.to_string()) {
            Ok(Self(serial.to_string()))
        } else {
            Err(InstallError::Busy)
        }
    }
}

impl Drop for Installing {
    fn drop(&mut self) {
        busy().lock().unwrap().remove(&self.0);
    }
}

/// Installs or updates, only from the state read again here: `NoPackage`, `Current`, `Newer`
/// and `Unsupported` are returned as they are and nothing is installed. After a success the
/// state is read once more, and only `Current` counts. A first install opens the app.
pub async fn install<R, Fut>(
    run: &R,
    bundled: Option<&Bundled>,
    serial: &str,
    limit: Duration,
) -> Result<InstallState, InstallError>
where
    R: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<AdbOut, String>>,
{
    let _one = Installing::take(serial)?;
    let before = read_state_now(run, bundled, serial).await?;
    let first = match before {
        InstallState::Missing { .. } => true,
        InstallState::Outdated { .. } => false,
        other => return Ok(other),
    };
    let bundled = bundled.ok_or(InstallError::Failed)?;
    let apk = bundled.apk.to_string_lossy().into_owned();
    let apk = apk.strip_prefix(r"\\?\").unwrap_or(&apk).to_string();
    // `-r` keeps the app's data. Never `-d` (downgrade), `-g` (grants) or an uninstall.
    let out = ask_raw(run, limit, args(serial, &["install", "-r", &apk])).await?;
    if !install_succeeded(&out) {
        return Err(classify_failure(&out.text));
    }
    match read_state_now(run, Some(bundled), serial).await? {
        done @ InstallState::Current { .. } => {
            if first {
                // A failing start is not a failed install.
                let _ = open(run, serial).await;
            }
            Ok(done)
        }
        _ => Err(InstallError::Failed),
    }
}

/// Opens the Companion on the phone.
pub async fn open<R, Fut>(run: &R, serial: &str) -> Result<(), InstallError>
where
    R: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<AdbOut, String>>,
{
    ask(
        run,
        ASK_LIMIT,
        args(serial, &["shell", "am", "start", "-n", ACTIVITY]),
    )
    .await
    .map(|_| ())
}

// --- the real adb and the Tauri commands ----------------------------------------------------

use tauri::{AppHandle, Emitter, Manager};

/// An install ended (any way); the card reads the state again.
const INSTALL_EVENT: &str = "phone-link-install";

/// The folder of the bundled pair; it may not exist.
fn bundled_dir(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().resource_dir().ok()?.join("companion"))
}

fn bundled_of(app: &AppHandle) -> Option<Bundled> {
    read_bundled(&bundled_dir(app)?)
}

/// One adb command on the bundled adb; the child is ended when the future is dropped (a
/// timeout). The serial is part of the arguments the core builds.
async fn adb_run(app: AppHandle, a: Vec<String>) -> Result<AdbOut, String> {
    crate::commands::ensure_adb_server(&app).await?;
    let exe = crate::commands::adb_path().ok_or("adb is missing")?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(&a)
        .env("ADB_MDNS_OPENSCREEN", "0")
        .env("ADB_MDNS_AUTO_CONNECT", "0")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(crate::proc_util::CREATE_NO_WINDOW);
    let out = cmd.output().await.map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok(AdbOut {
        ok: out.status.success(),
        text,
    })
}

fn check_serial(serial: &str) -> Result<(), String> {
    crate::phone_hub::validate_serial(serial).map_err(|_| InstallError::Failed.class())?;
    // A Companion-only phone has no adb entry.
    if serial.starts_with(super::linking::SERIAL_PREFIX) {
        return Err(InstallError::Failed.class().into());
    }
    Ok(())
}

fn report(e: InstallError) -> String {
    eprintln!("companion install: {}", e.class());
    e.class().to_string()
}

#[tauri::command]
pub async fn phone_link_install_state(
    app: AppHandle,
    serial: String,
) -> Result<InstallState, String> {
    // A phone without adb: what it said over the link. No answer is no card, not a failure.
    let link = super::state(&app);
    let over_link = link
        .as_ref()
        .ok()
        .and_then(|link| link.version_without_adb(&serial));
    if let Some(told) = over_link {
        return linked_state(bundled_of(&app).as_ref(), told)
            .ok_or_else(|| InstallError::Failed.class().into());
    }
    check_serial(&serial)?;
    let bundled = bundled_of(&app);
    let run = |a| adb_run(app.clone(), a);
    read_state(&run, bundled.as_ref(), &serial)
        .await
        .map_err(report)
}

#[tauri::command]
pub async fn phone_link_install_companion(
    app: AppHandle,
    serial: String,
) -> Result<InstallState, String> {
    check_serial(&serial)?;
    let bundled = bundled_of(&app);
    let run = |a| adb_run(app.clone(), a);
    let done = install(&run, bundled.as_ref(), &serial, INSTALL_LIMIT).await;
    // Tells every view that shows this phone, also one that was left during the install.
    let _ = app.emit(INSTALL_EVENT, &serial);
    done.map_err(report)
}

#[tauri::command]
pub async fn phone_link_open_companion(app: AppHandle, serial: String) -> Result<(), String> {
    check_serial(&serial)?;
    let run = |a| adb_run(app.clone(), a);
    open(&run, &serial).await.map_err(report)
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
