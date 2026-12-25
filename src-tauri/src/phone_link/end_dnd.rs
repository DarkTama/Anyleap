//! Ending Do Not Disturb over adb, including a schedule that is running (SPEC-35 Phase 2b).
//! Nothing here is logged; the helper's answer holds a count or an exception class, no names.

use std::future::Future;

const PACKAGE: &str = "dev.anyleap.companion";
const HELPER: &str = "dev.anyleap.companion.shell.EndDnd";

/// The installed APK from `pm path` output, only when it is safe to put into a shell command:
/// under `/data/app/`, a short set of characters, no `..`, ending in `.apk`. The base APK is
/// preferred over split APKs.
pub(crate) fn apk_path(pm_output: &str) -> Option<String> {
    let safe = |p: &str| {
        p.starts_with("/data/app/")
            && p.ends_with(".apk")
            && !p.contains("..")
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "/._=~+-".contains(c))
    };
    let paths: Vec<&str> = pm_output
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter_map(|l| l.strip_prefix("package:"))
        .collect();
    // One path per line, and every line must be a safe one: odd output is refused whole.
    if paths.is_empty()
        || paths.len() != pm_output.lines().count()
        || !paths.iter().all(|p| safe(p))
    {
        return None;
    }
    paths
        .iter()
        .find(|p| p.ends_with("/base.apk"))
        .or(paths.first())
        .map(|p| p.to_string())
}

/// What the helper printed: the number of rules it ended, or why it could not.
pub(crate) fn parse_helper(output: &str) -> Result<u32, String> {
    let line = output.lines().map(str::trim).rfind(|l| !l.is_empty());
    match line {
        Some(l) if l.starts_with("ended=") => l["ended=".len()..]
            .parse()
            .map_err(|_| "unreadable helper answer".to_string()),
        Some(l) if l.starts_with("failed=") => Err(l.to_string()),
        _ => Err("no helper answer".to_string()),
    }
}

/// Ends Do Not Disturb the way `cmd notification set_dnd off` can (turned on by hand), then asks
/// the Companion's helper to end every automatic rule that is running (a schedule), which
/// that command leaves on. `run` executes one shell command on the phone and returns its
/// output. Either step working counts; whether Do Not Disturb really ended is the phone's
/// report to say. A missing Companion or a failing helper only leaves the manual result.
pub(crate) async fn end_dnd<R, Fut>(run: R) -> Result<(), String>
where
    R: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    let args = |parts: &[&str]| parts.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    let manual = run(args(&["cmd", "notification", "set_dnd", "off"])).await;
    let helper = async {
        let out = run(args(&["pm", "path", PACKAGE])).await?;
        let apk = apk_path(&out).ok_or("no usable Companion package")?;
        let classpath = format!("CLASSPATH={apk}");
        let out = run(args(&[&classpath, "app_process", "/", HELPER])).await?;
        parse_helper(&out)
    }
    .await;
    match (manual, helper) {
        (Ok(_), _) | (_, Ok(_)) => Ok(()),
        (Err(e), Err(_)) => Err(e),
    }
}

/// [`end_dnd`] on a real phone: every command goes to the one adb serial given.
pub(crate) async fn end_dnd_over_adb(app: &tauri::AppHandle, serial: &str) -> Result<(), String> {
    end_dnd(|shell_args: Vec<String>| async move {
        let out = crate::commands::adb_cmd(app)
            .await?
            .args(["-s", serial, "shell"])
            .args(shell_args)
            .output()
            .await
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const PATH: &str = "package:/data/app/~~Ab1-_x==/dev.anyleap.companion-9z_Q==/base.apk";

    #[test]
    fn a_normal_apk_path_is_accepted() {
        assert_eq!(
            apk_path(&format!("{PATH}\r\n")).as_deref(),
            Some("/data/app/~~Ab1-_x==/dev.anyleap.companion-9z_Q==/base.apk")
        );
    }

    #[test]
    fn the_base_apk_wins_over_splits() {
        let out = "package:/data/app/x/dev.anyleap.companion-1/split_config.arm64_v8a.apk\npackage:/data/app/x/dev.anyleap.companion-1/base.apk\n";
        assert_eq!(
            apk_path(out).as_deref(),
            Some("/data/app/x/dev.anyleap.companion-1/base.apk")
        );
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            "",
            "package:",
            "package:/system/app/x/base.apk",
            "package:/data/app/x/base.apk; reboot",
            "package:/data/app/x/base.apk && id",
            "package:/data/app/$(id)/base.apk",
            "package:/data/app/`id`/base.apk",
            "package:/data/app/x y/base.apk",
            "package:/data/app/x/../../../system/base.apk",
            "package:/data/app/x/base.apk'",
            "package:/data/app/x/base.jar",
            "package:/data/app/x/base.apk\n/data/app/y",
            "/data/app/x/base.apk",
            "Error: package not found",
        ] {
            assert_eq!(apk_path(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_helper_answer_is_read() {
        assert_eq!(parse_helper("ended=2\n"), Ok(2));
        assert_eq!(parse_helper("noise\r\nended=0\r\n"), Ok(0));
        assert!(parse_helper("failed=SecurityException").is_err());
        assert!(parse_helper("").is_err());
        assert!(parse_helper("ended=x").is_err());
        assert!(parse_helper("Exception in thread main").is_err());
    }

    type Log = Arc<Mutex<Vec<String>>>;

    /// A phone shell: answers each command by its start, and records what was asked.
    fn shell(
        log: &Log,
        manual: Result<String, String>,
        pm: Result<String, String>,
        helper: Result<String, String>,
    ) -> impl Fn(Vec<String>) -> std::future::Ready<Result<String, String>> {
        let log = log.clone();
        move |args: Vec<String>| {
            log.lock().unwrap().push(args.join(" "));
            std::future::ready(if args[0] == "cmd" {
                manual.clone()
            } else if args[0] == "pm" {
                pm.clone()
            } else {
                helper.clone()
            })
        }
    }

    fn ok(s: &str) -> Result<String, String> {
        Ok(s.to_string())
    }

    #[tokio::test]
    async fn manual_off_comes_first_then_the_helper_from_the_installed_apk() {
        let log = Log::default();
        let run = shell(&log, ok(""), ok(PATH), ok("ended=1\n"));
        assert_eq!(end_dnd(run).await, Ok(()));
        let log = log.lock().unwrap();
        assert_eq!(log[0], "cmd notification set_dnd off");
        assert_eq!(log[1], "pm path dev.anyleap.companion");
        assert_eq!(
            log[2],
            "CLASSPATH=/data/app/~~Ab1-_x==/dev.anyleap.companion-9z_Q==/base.apk app_process / dev.anyleap.companion.shell.EndDnd"
        );
    }

    #[tokio::test]
    async fn a_missing_companion_only_leaves_the_manual_result() {
        let log = Log::default();
        let run = shell(&log, ok(""), ok(""), ok("ended=1"));
        assert_eq!(end_dnd(run).await, Ok(()));
        // The helper never ran without a valid path.
        assert_eq!(log.lock().unwrap().len(), 2);
        let run = shell(&log, Err("no permission".into()), ok(""), ok("ended=1"));
        assert!(end_dnd(run).await.is_err());
    }

    #[tokio::test]
    async fn a_failing_helper_does_not_hide_the_manual_result() {
        let log = Log::default();
        let run = shell(&log, ok(""), ok(PATH), Err("died".into()));
        assert_eq!(end_dnd(run).await, Ok(()));
        let run = shell(&log, ok(""), ok(PATH), ok("failed=SecurityException"));
        assert_eq!(end_dnd(run).await, Ok(()));
    }

    #[tokio::test]
    async fn the_helper_alone_counts_when_manual_off_fails() {
        let log = Log::default();
        let run = shell(&log, Err("no".into()), ok(PATH), ok("ended=1"));
        assert_eq!(end_dnd(run).await, Ok(()));
    }

    #[tokio::test]
    async fn everything_failing_is_an_error() {
        let log = Log::default();
        let run = shell(&log, Err("no".into()), ok(PATH), ok("failed=X"));
        assert!(end_dnd(run).await.is_err());
    }
}
