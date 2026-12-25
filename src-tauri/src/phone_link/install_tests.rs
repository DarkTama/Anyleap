//! The Companion install with a made-up phone behind a closure: no real adb is ever run.
use super::*;
use std::sync::{Arc, Mutex};

const SERIAL: &str = "R58M-test";

fn temp(name: &str) -> crate::test_dir::TempDir {
    crate::test_dir::TempDir::new(&format!("anyleap-install-{name}"))
}

/// The shape Gradle writes next to a release APK.
fn metadata(code: u32, name: &str) -> String {
    format!(
        r#"{{"version":3,"artifactType":{{"type":"APK","kind":"Directory"}},"applicationId":"dev.anyleap.companion","variantName":"release","elements":[{{"type":"SINGLE","filters":[],"attributes":[],"versionCode":{code},"versionName":"{name}","outputFile":"app-release.apk"}}],"elementType":"File"}}"#
    )
}

fn bundle(code: u32, name: &str) -> (crate::test_dir::TempDir, Bundled) {
    let dir = temp("bundle");
    std::fs::write(dir.join("companion.apk"), b"PK made-up apk").unwrap();
    std::fs::write(dir.join("output-metadata.json"), metadata(code, name)).unwrap();
    let b = read_bundled(&dir).unwrap();
    (dir, b)
}

fn out(ok: bool, text: &str) -> Result<AdbOut, String> {
    Ok(AdbOut {
        ok,
        text: text.to_string(),
    })
}

// --- the bundled pair -----------------------------------------------------------------------

#[test]
fn the_bundled_pair_is_read_and_anything_missing_is_no_package() {
    let (dir, b) = bundle(10400, "1.4.0");
    assert_eq!((b.code, b.name.as_str()), (10400, "1.4.0"));
    assert_eq!(b.apk, dir.join("companion.apk"));

    let empty = temp("empty");
    assert_eq!(read_bundled(&empty), None);
    assert_eq!(read_bundled(&empty.join("nowhere")), None);

    std::fs::remove_file(dir.join("output-metadata.json")).unwrap();
    assert_eq!(read_bundled(&dir), None, "no metadata");
    std::fs::write(dir.join("output-metadata.json"), "{ not json").unwrap();
    assert_eq!(read_bundled(&dir), None, "unreadable metadata");
    std::fs::write(
        dir.join("output-metadata.json"),
        metadata(1, "1.0.0").replace("dev.anyleap.companion", "dev.other.app"),
    )
    .unwrap();
    assert_eq!(read_bundled(&dir), None, "another application id");
    std::fs::write(dir.join("output-metadata.json"), metadata(1, "1.0.0")).unwrap();
    std::fs::write(dir.join("companion.apk"), b"").unwrap();
    assert_eq!(read_bundled(&dir), None, "an empty APK");
    std::fs::write(dir.join("companion.apk"), b"x").unwrap();
    std::fs::write(
        dir.join("output-metadata.json"),
        metadata(1, "1.0.0; reboot"),
    )
    .unwrap();
    assert_eq!(
        read_bundled(&dir),
        None,
        "a version name that is not a version"
    );
}

// --- the pure parts -------------------------------------------------------------------------

#[test]
fn the_installed_version_is_read_for_the_exact_package_only() {
    assert_eq!(
        installed_code("package:dev.anyleap.companion versionCode:10300\r\n"),
        Ok(Some(10300))
    );
    assert_eq!(
        installed_code(
            "package:dev.anyleap.companion.test versionCode:9\npackage:dev.anyleap.companion versionCode:1\n"
        ),
        Ok(Some(1))
    );
    // Only a package that shares the prefix: the Companion is not installed.
    assert_eq!(
        installed_code("package:dev.anyleap.companion.test versionCode:9\n"),
        Ok(None)
    );
    assert_eq!(installed_code(""), Ok(None));
    assert_eq!(installed_code("\r\n"), Ok(None));
    for odd in [
        "Error: Could not access the Package Manager",
        "cmd: Can't find service: package",
        "package:dev.anyleap.companion",
        "package:dev.anyleap.companion versionCode:x",
    ] {
        assert_eq!(installed_code(odd), Err(InstallError::Failed), "{odd}");
    }
}

#[test]
fn support_needs_arm64_and_android_10() {
    assert_eq!(
        support("arm64-v8a,armeabi-v7a,armeabi\r\n", "34\r\n"),
        Ok(None)
    );
    assert_eq!(support("arm64-v8a", "29"), Ok(None));
    assert_eq!(support("arm64-v8a", "28"), Ok(Some(Why::Android)));
    assert_eq!(support("armeabi-v7a,armeabi", "34"), Ok(Some(Why::Abi)));
    assert_eq!(support("x86_64,x86", "34"), Ok(Some(Why::Abi)));
    assert_eq!(support("", "34"), Ok(Some(Why::Abi)));
    assert_eq!(support("arm64-v8a", "unknown"), Err(InstallError::Failed));
}

#[test]
fn the_state_follows_the_codes_and_names_follow_the_phone() {
    let b = Bundled {
        apk: PathBuf::from("a.apk"),
        code: 10300,
        name: "1.3.0".into(),
    };
    assert_eq!(
        state_for(&b, None),
        InstallState::Missing {
            bundled: "1.3.0".into()
        }
    );
    assert_eq!(
        state_for(&b, Some((1, "0.1.0".into()))),
        InstallState::Outdated {
            installed: "0.1.0".into(),
            bundled: "1.3.0".into()
        }
    );
    assert_eq!(
        state_for(&b, Some((10300, "1.3.0".into()))),
        InstallState::Current {
            installed: "1.3.0".into()
        }
    );
    assert_eq!(
        state_for(&b, Some((10301, "1.3.1".into()))),
        InstallState::Newer {
            installed: "1.3.1".into(),
            bundled: "1.3.0".into()
        }
    );
    assert_eq!(name_of_code(10405), "1.4.5");
}

#[test]
fn failures_are_classified_and_a_signature_is_never_hidden() {
    use InstallError::*;
    for (text, class) in [
        (
            "Failure [INSTALL_FAILED_UPDATE_INCOMPATIBLE: Package signatures do not match]",
            Signature,
        ),
        (
            "adb: failed to install x.apk: Failure [INSTALL_FAILED_INSUFFICIENT_STORAGE]",
            Storage,
        ),
        (
            "Failure [INSTALL_FAILED_USER_RESTRICTED: Install canceled by user]",
            Refused,
        ),
        (
            "Failure [INSTALL_FAILED_ABORTED: User rejected permissions]",
            Refused,
        ),
        ("adb: device unauthorized.", Refused),
        ("error: device offline", Disconnected),
        ("error: device 'R58M' not found", Disconnected),
        ("adb: error: closed", Disconnected),
        ("Failure [INSTALL_FAILED_VERSION_DOWNGRADE]", Failed),
        (
            "Failure [INSTALL_FAILED_INVALID_APK: /data/local/tmp/secret/x.apk]",
            Failed,
        ),
        ("", Failed),
    ] {
        assert_eq!(classify_failure(text), class, "{text}");
    }
    // The class has no path in it.
    assert_eq!(Failed.class(), "failed");
}

// --- a made-up phone ------------------------------------------------------------------------

#[derive(Default)]
struct PhoneState {
    /// `get-state` answer.
    link: String,
    abis: String,
    sdk: String,
    /// Installed (code, name), if any.
    installed: Option<(u32, String)>,
    /// What `install` prints; on `Success` the bundled version lands.
    install_text: String,
    install_exit_ok: bool,
    /// What the phone has after a successful install.
    lands: Option<(u32, String)>,
    pm_exit_fails_when_empty: bool,
    start_fails: bool,
    log: Vec<Vec<String>>,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<PhoneState>>);

impl Fake {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(PhoneState {
            link: "device".into(),
            abis: "arm64-v8a,armeabi-v7a".into(),
            sdk: "34".into(),
            install_text: "Performing Streamed Install\nSuccess".into(),
            install_exit_ok: true,
            ..Default::default()
        })))
    }

    fn with(self, f: impl FnOnce(&mut PhoneState)) -> Self {
        f(&mut self.0.lock().unwrap());
        self
    }

    fn log(&self) -> Vec<Vec<String>> {
        self.0.lock().unwrap().log.clone()
    }

    fn installs(&self) -> usize {
        self.log()
            .iter()
            .filter(|c| c.contains(&"install".to_string()))
            .count()
    }

    async fn run(&self, a: Vec<String>) -> Result<AdbOut, String> {
        let mut s = self.0.lock().unwrap();
        s.log.push(a.clone());
        let rest: Vec<&str> = a.iter().skip(2).map(String::as_str).collect();
        match rest.as_slice() {
            ["get-state"] if s.link == "device" => out(true, "device\n"),
            ["get-state"] => out(false, &format!("error: device {}\n", s.link)),
            ["shell", "getprop", "ro.product.cpu.abilist"] => out(true, &format!("{}\r\n", s.abis)),
            ["shell", "getprop", "ro.build.version.sdk"] => out(true, &format!("{}\r\n", s.sdk)),
            ["shell", "pm", "list", "packages", "--user", "current", "--show-versioncode", _] => {
                match &s.installed {
                    Some((code, _)) => out(
                        true,
                        &format!("package:dev.anyleap.companion versionCode:{code}\r\n"),
                    ),
                    None => out(!s.pm_exit_fails_when_empty, ""),
                }
            }
            ["shell", "dumpsys", "package", _] => match &s.installed {
                Some((_, name)) => out(true, &format!("  versionName={name}\n  other=1\n")),
                None => out(true, ""),
            },
            ["install", "-r", _apk] => {
                if s.install_text.contains("Success") {
                    s.installed = s.lands.clone();
                }
                out(s.install_exit_ok, &s.install_text.clone())
            }
            ["shell", "am", "start", "-n", _] if s.start_fails => out(false, "Error: not found"),
            ["shell", "am", "start", "-n", _] => out(true, "Starting: Intent\n"),
            other => panic!("a command nothing should send: {other:?}"),
        }
    }
}

macro_rules! run {
    ($fake:expr) => {{
        let f = $fake.clone();
        move |a: Vec<String>| {
            let f = f.clone();
            async move { f.run(a).await }
        }
    }};
}

const LIMIT: Duration = Duration::from_secs(5);

fn uniq(tag: &str) -> String {
    format!("{tag}-{}", uuid::Uuid::new_v4())
}

#[tokio::test]
async fn a_build_without_an_apk_says_so_and_asks_the_phone_nothing() {
    let fake = Fake::new();
    let state = read_state(&run!(fake), None, SERIAL).await.unwrap();
    assert_eq!(state, InstallState::NoPackage);
    assert!(fake.log().is_empty());
    assert_eq!(
        install(&run!(fake), None, &uniq("np"), LIMIT).await,
        Ok(InstallState::NoPackage)
    );
    assert!(fake.log().is_empty());
}

#[tokio::test]
async fn every_command_names_the_serial() {
    let (_d, b) = bundle(10300, "1.3.0");
    let fake = Fake::new().with(|s| s.lands = Some((10300, "1.3.0".into())));
    let serial = uniq("serial");
    install(&run!(fake), Some(&b), &serial, LIMIT)
        .await
        .unwrap();
    for cmd in fake.log() {
        assert_eq!(&cmd[..2], ["-s".to_string(), serial.clone()], "{cmd:?}");
    }
}

#[tokio::test]
async fn missing_then_install_ends_current_and_opens_the_app_once() {
    let (_d, b) = bundle(10300, "1.3.0");
    let fake = Fake::new().with(|s| s.lands = Some((10300, "1.3.0".into())));
    let serial = uniq("first");
    assert_eq!(
        read_state(&run!(fake), Some(&b), &serial).await,
        Ok(InstallState::Missing {
            bundled: "1.3.0".into()
        })
    );
    let done = install(&run!(fake), Some(&b), &serial, LIMIT).await;
    assert_eq!(
        done,
        Ok(InstallState::Current {
            installed: "1.3.0".into()
        })
    );
    let log = fake.log();
    assert_eq!(fake.installs(), 1);
    assert_eq!(
        log.iter().filter(|c| c.contains(&"am".to_string())).count(),
        1,
        "a first install opens the app"
    );
    // The install command is `install -r <apk>` and the apk is the bundled one.
    let install_cmd = log.iter().find(|c| c[2] == "install").unwrap();
    assert_eq!(install_cmd[3], "-r");
    assert_eq!(install_cmd[4], b.apk.to_string_lossy());
}

#[tokio::test]
async fn an_update_keeps_the_data_and_does_not_open_the_app() {
    let (_d, b) = bundle(10300, "1.3.0");
    let fake = Fake::new().with(|s| {
        s.installed = Some((1, "0.1.0".into()));
        s.lands = Some((10300, "1.3.0".into()));
    });
    let done = install(&run!(fake), Some(&b), &uniq("upd"), LIMIT).await;
    assert_eq!(
        done,
        Ok(InstallState::Current {
            installed: "1.3.0".into()
        })
    );
    assert!(!fake.log().iter().any(|c| c.contains(&"am".to_string())));
}

#[tokio::test]
async fn a_failing_start_is_not_a_failed_install() {
    let (_d, b) = bundle(10300, "1.3.0");
    let fake = Fake::new().with(|s| {
        s.lands = Some((10300, "1.3.0".into()));
        s.start_fails = true;
    });
    assert!(install(&run!(fake), Some(&b), &uniq("start"), LIMIT)
        .await
        .is_ok());
}

#[tokio::test]
async fn nothing_that_removes_or_forces_is_ever_sent() {
    let (_d, b) = bundle(10300, "1.3.0");
    let cases: Vec<Fake> = vec![
        Fake::new().with(|s| s.lands = Some((10300, "1.3.0".into()))),
        Fake::new().with(|s| {
            s.installed = Some((1, "0.1.0".into()));
            s.install_text = "Failure [INSTALL_FAILED_UPDATE_INCOMPATIBLE]".into();
            s.install_exit_ok = false;
        }),
        Fake::new().with(|s| {
            s.installed = Some((1, "0.1.0".into()));
            s.install_text = "Failure [INSTALL_FAILED_VERSION_DOWNGRADE]".into();
            s.install_exit_ok = false;
        }),
        Fake::new().with(|s| s.installed = Some((20000, "2.0.0".into()))),
    ];
    for fake in cases {
        let _ = install(&run!(fake), Some(&b), &uniq("never"), LIMIT).await;
        for cmd in fake.log() {
            for bad in [
                "uninstall",
                "-d",
                "-g",
                "clear",
                "-f",
                "--user",
                "rm",
                "pm-uninstall",
            ] {
                // Only the question what is installed names a user.
                let reads = cmd[2..].starts_with(&["shell", "pm", "list"].map(String::from));
                if bad == "--user" && reads {
                    continue;
                }
                assert!(!cmd.iter().any(|a| a == bad), "{bad} in {cmd:?}");
            }
            let joined = cmd.join(" ");
            assert!(
                !joined.contains("uninstall") && !joined.contains("pm clear"),
                "{joined}"
            );
        }
    }
}

#[tokio::test]
async fn a_signature_clash_is_told_and_nothing_else_is_tried() {
    let (_d, b) = bundle(10300, "1.3.0");
    let fake = Fake::new().with(|s| {
        s.installed = Some((1, "0.1.0".into()));
        s.install_text =
            "adb: failed to install x.apk: Failure [INSTALL_FAILED_UPDATE_INCOMPATIBLE: signatures do not match]"
                .into();
        s.install_exit_ok = false;
    });
    let done = install(&run!(fake), Some(&b), &uniq("sig"), LIMIT).await;
    assert_eq!(done, Err(InstallError::Signature));
    assert_eq!(fake.installs(), 1, "no second attempt, no other way");
    // The installed version stays what it was.
    assert_eq!(fake.0.lock().unwrap().installed, Some((1, "0.1.0".into())));
}

#[tokio::test]
async fn a_failure_printed_with_exit_code_zero_is_a_failure() {
    let (_d, b) = bundle(10300, "1.3.0");
    let fake = Fake::new().with(|s| {
        s.install_text = "Failure [INSTALL_FAILED_INSUFFICIENT_STORAGE]".into();
        s.install_exit_ok = true;
    });
    assert_eq!(
        install(&run!(fake), Some(&b), &uniq("zero"), LIMIT).await,
        Err(InstallError::Storage)
    );
}

#[tokio::test]
async fn success_that_does_not_show_as_current_is_not_a_success() {
    let (_d, b) = bundle(10300, "1.3.0");
    // The phone says Success but still has the old version.
    let fake = Fake::new().with(|s| {
        s.installed = Some((1, "0.1.0".into()));
        s.lands = Some((1, "0.1.0".into()));
    });
    assert_eq!(
        install(&run!(fake), Some(&b), &uniq("liar"), LIMIT).await,
        Err(InstallError::Failed)
    );
}

#[tokio::test]
async fn newer_unsupported_and_current_refuse_the_install_in_the_backend() {
    let (_d, b) = bundle(10300, "1.3.0");
    let cases = [
        (
            Fake::new().with(|s| s.installed = Some((10400, "1.4.0".into()))),
            InstallState::Newer {
                installed: "1.4.0".into(),
                bundled: "1.3.0".into(),
            },
        ),
        (
            Fake::new().with(|s| s.abis = "armeabi-v7a".into()),
            InstallState::Unsupported { why: Why::Abi },
        ),
        (
            Fake::new().with(|s| s.sdk = "28".into()),
            InstallState::Unsupported { why: Why::Android },
        ),
        (
            Fake::new().with(|s| s.installed = Some((10300, "1.3.0".into()))),
            InstallState::Current {
                installed: "1.3.0".into(),
            },
        ),
    ];
    for (fake, expected) in cases {
        // The UI's idea of the state is not an input at all: the backend reads it again.
        let got = install(&run!(fake), Some(&b), &uniq("refuse"), LIMIT).await;
        assert_eq!(got, Ok(expected));
        assert_eq!(fake.installs(), 0);
    }
}

#[tokio::test]
async fn a_phone_that_does_not_answer_is_an_error_and_never_missing() {
    let (_d, b) = bundle(10300, "1.3.0");
    for (link, class) in [
        ("unauthorized", InstallError::Refused),
        ("offline", InstallError::Disconnected),
    ] {
        let fake = Fake::new().with(|s| s.link = link.into());
        let got = read_state(&run!(fake), Some(&b), SERIAL).await;
        assert_eq!(got, Err(class), "{link}");
        let got = install(&run!(fake), Some(&b), &uniq("na"), LIMIT).await;
        assert_eq!(got, Err(class), "{link}");
        assert_eq!(fake.installs(), 0);
    }
}

#[tokio::test]
async fn an_empty_package_list_with_exit_code_one_is_missing() {
    let (_d, b) = bundle(10300, "1.3.0");
    let fake = Fake::new().with(|s| s.pm_exit_fails_when_empty = true);
    assert_eq!(
        read_state(&run!(fake), Some(&b), SERIAL).await,
        Ok(InstallState::Missing {
            bundled: "1.3.0".into()
        })
    );
}

#[tokio::test]
async fn the_phone_disconnecting_during_the_copy_is_a_plain_failure() {
    let (_d, b) = bundle(10300, "1.3.0");
    let fake = Fake::new().with(|s| {
        s.installed = Some((1, "0.1.0".into()));
        s.install_text = "adb: error: closed".into();
        s.install_exit_ok = false;
    });
    assert_eq!(
        install(&run!(fake), Some(&b), &uniq("gone"), LIMIT).await,
        Err(InstallError::Disconnected)
    );
    assert_eq!(fake.0.lock().unwrap().installed, Some((1, "0.1.0".into())));
}

#[tokio::test]
async fn a_second_install_on_the_same_serial_is_busy_and_is_free_again_after() {
    let (_d, b) = bundle(10300, "1.3.0");
    let serial = uniq("busy");
    let gate = Arc::new(tokio::sync::Notify::new());
    let fake = Fake::new().with(|s| s.lands = Some((10300, "1.3.0".into())));
    let slow = {
        let (fake, gate) = (fake.clone(), gate.clone());
        move |a: Vec<String>| {
            let (fake, gate) = (fake.clone(), gate.clone());
            async move {
                if a.contains(&"install".to_string()) {
                    gate.notified().await;
                }
                fake.run(a).await
            }
        }
    };
    let first = {
        let (b, serial) = (b.clone(), serial.clone());
        tokio::spawn(async move { install(&slow, Some(&b), &serial, LIMIT).await })
    };
    // Wait until the first one is inside the install.
    for _ in 0..200 {
        if fake
            .log()
            .iter()
            .any(|c| c.contains(&"get-state".to_string()))
            && busy().lock().unwrap().contains(&serial)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        install(&run!(fake), Some(&b), &serial, LIMIT).await,
        Err(InstallError::Busy)
    );
    // Another serial is not blocked by it.
    assert!(install(&run!(fake), Some(&b), &uniq("other"), LIMIT)
        .await
        .is_ok());
    gate.notify_one();
    assert!(first.await.unwrap().is_ok());
    assert!(!busy().lock().unwrap().contains(&serial));
}

#[tokio::test]
async fn the_state_tells_that_an_install_is_running_for_that_serial_only() {
    let (_d, b) = bundle(10300, "1.3.0");
    let serial = uniq("running");
    let gate = Arc::new(tokio::sync::Notify::new());
    let fake = Fake::new().with(|s| s.lands = Some((10300, "1.3.0".into())));
    let slow = {
        let (fake, gate) = (fake.clone(), gate.clone());
        move |a: Vec<String>| {
            let (fake, gate) = (fake.clone(), gate.clone());
            async move {
                if a.contains(&"install".to_string()) {
                    gate.notified().await;
                }
                fake.run(a).await
            }
        }
    };
    let first = {
        let (b, serial) = (b.clone(), serial.clone());
        tokio::spawn(async move { install(&slow, Some(&b), &serial, LIMIT).await })
    };
    for _ in 0..200 {
        if busy().lock().unwrap().contains(&serial) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let commands_before = fake.log().len();
    assert_eq!(
        read_state(&run!(fake), Some(&b), &serial).await,
        Ok(InstallState::Installing)
    );
    assert_eq!(
        fake.log().len(),
        commands_before,
        "the phone is not asked meanwhile"
    );
    assert!(matches!(
        read_state(&run!(fake), Some(&b), &uniq("other")).await,
        Ok(InstallState::Missing { .. } | InstallState::Current { .. })
    ));
    gate.notify_one();
    assert!(first.await.unwrap().is_ok());
    assert!(matches!(
        read_state(&run!(fake), Some(&b), &serial).await,
        Ok(InstallState::Current { .. })
    ));
}

struct EndsOnDrop(Arc<std::sync::atomic::AtomicBool>);
impl Drop for EndsOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[tokio::test]
async fn a_phone_that_never_answers_times_out_and_the_command_is_dropped() {
    let (_d, b) = bundle(10300, "1.3.0");
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fake = Fake::new().with(|s| s.installed = Some((1, "0.1.0".into())));
    let hang = {
        let (fake, ended) = (fake.clone(), ended.clone());
        move |a: Vec<String>| {
            let (fake, ended) = (fake.clone(), ended.clone());
            async move {
                if a.contains(&"install".to_string()) {
                    // Stands for the adb child: it is ended when this future is dropped.
                    let _child = EndsOnDrop(ended);
                    std::future::pending::<()>().await;
                }
                fake.run(a).await
            }
        }
    };
    let serial = uniq("hang");
    let got = install(&hang, Some(&b), &serial, Duration::from_millis(80)).await;
    assert_eq!(got, Err(InstallError::Timeout));
    assert!(
        ended.load(std::sync::atomic::Ordering::SeqCst),
        "the child was ended"
    );
    assert!(
        !busy().lock().unwrap().contains(&serial),
        "the serial is free again"
    );
}

/// The real adapter: dropping the future ends the child process.
#[cfg(windows)]
#[tokio::test]
async fn a_child_process_is_ended_when_its_future_is_dropped() {
    let mut cmd = tokio::process::Command::new("ping");
    cmd.args(["-n", "30", "127.0.0.1"]).kill_on_drop(true);
    let child = cmd.spawn().unwrap();
    let pid = child.id().unwrap();
    drop(child);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let list = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}")])
        .output()
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&list.stdout).contains(&pid.to_string()),
        "the process is gone"
    );
}

#[test]
fn a_serial_of_a_companion_only_phone_or_a_bad_one_is_refused() {
    assert!(check_serial("emulator-5554").is_ok());
    assert!(check_serial("companion-abc").is_err());
    assert!(check_serial("").is_err());
    assert!(check_serial("a b").is_err());
}

fn package_identity(dumpsys: &str) -> Vec<String> {
    const KEYS: &[&str] = &[
        "codePath=",
        "userId=",
        "appId=",
        "versionCode=",
        "versionName=",
        "firstInstallTime=",
        "lastUpdateTime=",
        "signatures=",
    ];
    let mut lines: Vec<String> = dumpsys
        .lines()
        .map(str::trim)
        .filter(|l| KEYS.iter().any(|k| l.starts_with(k)))
        .map(str::to_string)
        .collect();
    lines.sort();
    lines
}

#[test]
fn package_identity_keeps_install_timestamps_and_path() {
    let dump = "\
  Package [dev.anyleap.companion]
    userId=10142
    codePath=/data/app/~~abc/dev.anyleap.companion-1
    versionCode=10300 minSdk=29 targetSdk=37
    versionName=1.3.0
    firstInstallTime=2026-12-24 00:00:00
    lastUpdateTime=2026-12-24 00:00:00
    signatures=PackageSignatures{abc}
    unrelated=ignored
";
    let got = package_identity(dump);
    assert_eq!(
        got,
        vec![
            "codePath=/data/app/~~abc/dev.anyleap.companion-1",
            "firstInstallTime=2026-12-24 00:00:00",
            "lastUpdateTime=2026-12-24 00:00:00",
            "signatures=PackageSignatures{abc}",
            "userId=10142",
            "versionCode=10300 minSdk=29 targetSdk=37",
            "versionName=1.3.0",
        ]
    );
}

/// Needs an emulator: `ANYLEAP_E2E_SERIAL=emulator-5554`, `ANYLEAP_E2E_APK` (the bundled
/// folder), `ANYLEAP_E2E_OTHER_KEY_APK` (a copy signed with another key) and `ANYLEAP_ADB`.
/// Refuses any serial that is not an emulator. Runs later on a CI emulator.
#[tokio::test]
#[ignore]
async fn on_an_emulator_missing_to_current_then_a_signature_clash_leaves_the_app() {
    let serial = std::env::var("ANYLEAP_E2E_SERIAL").expect("ANYLEAP_E2E_SERIAL");
    assert!(
        serial.starts_with("emulator-"),
        "only an emulator, never a phone"
    );
    let adb = std::env::var("ANYLEAP_ADB").unwrap_or_else(|_| "adb".into());
    let dir = PathBuf::from(std::env::var("ANYLEAP_E2E_APK").expect("ANYLEAP_E2E_APK"));
    let b = read_bundled(&dir).expect("a bundled pair");
    let run = |a: Vec<String>| {
        let adb = adb.clone();
        async move {
            let o = tokio::process::Command::new(adb)
                .args(&a)
                .kill_on_drop(true)
                .output()
                .await
                .map_err(|e| e.to_string())?;
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            Ok(AdbOut {
                ok: o.status.success(),
                text,
            })
        }
    };
    let snapshot = || async {
        let path = run(args(&serial, &["shell", "pm", "path", PACKAGE]))
            .await
            .unwrap();
        let dump = run(args(&serial, &["shell", "dumpsys", "package", PACKAGE]))
            .await
            .unwrap();
        (path.text.trim().to_string(), package_identity(&dump.text))
    };

    // Missing -> install -> current.
    let state = read_state(&run, Some(&b), &serial).await.unwrap();
    assert!(matches!(
        state,
        InstallState::Missing { .. } | InstallState::Outdated { .. }
    ));
    let done = install(&run, Some(&b), &serial, INSTALL_LIMIT)
        .await
        .unwrap();
    assert!(matches!(done, InstallState::Current { .. }));
    let before = snapshot().await;
    assert!(
        !before.0.is_empty(),
        "pm path must be present after install"
    );
    assert!(
        !before.1.is_empty(),
        "dumpsys package identity must be present after install"
    );

    // An APK with another key: the signature class, and the app and its data stay.
    if let Ok(other) = std::env::var("ANYLEAP_E2E_OTHER_KEY_APK") {
        let marker = [
            "-s",
            &serial,
            "shell",
            "run-as",
            PACKAGE,
            "sh",
            "-c",
            "mkdir -p files && echo kept > files/marker",
        ];
        let marked = run(marker.iter().map(|s| s.to_string()).collect())
            .await
            .unwrap();
        let check_marker = if marked.ok {
            true
        } else if marked.text.contains("not debuggable") {
            println!("note: non-debuggable build; checking pm path and dumpsys identity instead of run-as");
            false
        } else {
            panic!("unexpected run-as failure writing marker: {}", marked.text);
        };
        let r = run(vec![
            "-s".into(),
            serial.clone(),
            "install".into(),
            "-r".into(),
            other,
        ])
        .await
        .unwrap();
        assert_eq!(classify_failure(&r.text), InstallError::Signature);
        let still = read_state(&run, Some(&b), &serial).await.unwrap();
        assert!(matches!(still, InstallState::Current { .. }));
        let after = snapshot().await;
        assert_eq!(after, before, "the installed app must stay unchanged");
        if check_marker {
            let kept = run([
                "-s",
                &serial,
                "shell",
                "run-as",
                PACKAGE,
                "cat",
                "files/marker",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect())
            .await
            .unwrap();
            assert!(kept.text.contains("kept"), "the data is still there");
        }
    }

    // A higher installed code than the bundled one: newer, and install refuses.
    let mut lower = b.clone();
    lower.code = 1;
    let newer = install(&run, Some(&lower), &serial, INSTALL_LIMIT)
        .await
        .unwrap();
    assert!(matches!(newer, InstallState::Newer { .. }));

    // Open the app the way the PC does.
    open(&run, &serial).await.unwrap();
}

#[test]
fn over_the_link_the_state_needs_a_told_version() {
    let b = Bundled {
        apk: PathBuf::from("a.apk"),
        code: 10300,
        name: "1.3.0".into(),
    };
    let at = |code, name: &str| linked_state(Some(&b), Some((code, name.to_string())));
    assert_eq!(
        at(10200, "1.2.0"),
        Some(InstallState::Outdated {
            installed: "1.2.0".into(),
            bundled: "1.3.0".into()
        })
    );
    assert!(matches!(
        at(10300, "1.3.0"),
        Some(InstallState::Current { .. })
    ));
    assert!(matches!(
        at(10301, "1.3.1"),
        Some(InstallState::Newer { .. })
    ));
    // Unknown is not missing and not outdated.
    assert_eq!(linked_state(Some(&b), None), None);
    assert_eq!(linked_state(None, Some((1, "0.0.1".into()))), None);
}
