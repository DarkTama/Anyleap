use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::phone_hub::audio_only::build_audio_only_args;

fn e2e_serial() -> String {
    std::env::var("ANYLEAP_E2E_SERIAL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .expect("ANYLEAP_E2E_SERIAL must be set when running ignored real-device e2e tests")
}

fn bundled_paths() -> (PathBuf, PathBuf, PathBuf) {
    let mut adb_candidates = Vec::new();
    let mut scrcpy_candidates = Vec::new();
    let mut server_candidates = Vec::new();

    // Prefer the workspace's staged binaries so e2e tests always exercise the
    // version currently under test rather than an older installed release.
    let manifest_bin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries");
    let triple = env!("TARGET");
    adb_candidates.push(manifest_bin.join(format!("adb-{triple}.exe")));
    scrcpy_candidates.push(manifest_bin.join(format!("scrcpy-{triple}.exe")));
    server_candidates.push(manifest_bin.join("scrcpy-server"));

    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("AnyLeap");
        adb_candidates.push(dir.join("adb.exe"));
        scrcpy_candidates.push(dir.join("scrcpy.exe"));
        server_candidates.push(dir.join("scrcpy-res").join("scrcpy-server"));
        // Fallback for older installs that placed the jar under scrcpy/.
        server_candidates.push(dir.join("scrcpy").join("scrcpy-server"));
        server_candidates.push(dir.join("scrcpy-server"));
    }

    let adb = adb_candidates
        .into_iter()
        .find(|p| p.exists())
        .expect("bundled adb binary not found");
    let scrcpy = scrcpy_candidates
        .into_iter()
        .find(|p| p.exists())
        .expect("bundled scrcpy binary not found");
    let server = server_candidates
        .into_iter()
        .find(|p| p.exists())
        .expect("bundled scrcpy-server not found");

    (adb, scrcpy, server)
}

fn prepend_dll_dir(cmd: &mut Command) {
    let dll_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("binaries")
        .join("dll");
    if dll_dir.exists() {
        let existing = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![dll_dir];
        paths.extend(std::env::split_paths(&existing));
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("PATH", joined);
        }
    }
}

fn new_scrcpy_cmd() -> Command {
    let (adb, scrcpy, server) = bundled_paths();
    let mut cmd = Command::new(scrcpy);
    prepend_dll_dir(&mut cmd);
    cmd.env("SCRCPY_SERVER_PATH", server)
        .env("ADB", adb)
        .env("ADB_MDNS_OPENSCREEN", "0")
        .env("ADB_MDNS_AUTO_CONNECT", "0");
    cmd
}

#[test]
#[ignore]
fn e2e_audio_only_start_stop_real_device() {
    let serial = e2e_serial();
    let args = build_audio_only_args(&serial);
    let mut child = new_scrcpy_cmd()
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn scrcpy audio-only");

    let start = Instant::now();
    let mut exited_early = None;
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(status) = child.try_wait().expect("try_wait failed") {
            exited_early = Some(status);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    if let Some(status) = exited_early {
        let out = child.wait_with_output().expect("wait_with_output failed");
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        eprintln!(
            "[e2e:audio_only] status=exited_early code={:?} stderr={}",
            status.code(),
            stderr
        );
    } else {
        child.kill().expect("failed to kill scrcpy audio-only");
        let _ = child.wait();
        eprintln!("[e2e:audio_only] status=started_and_stopped_ok");
    }
}
