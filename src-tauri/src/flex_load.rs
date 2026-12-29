//! Phone load and display state measurement for Flex sessions (SPEC-47 §3).
//!
//! All readings stay strictly in memory for the lifetime of a session: nothing
//! is persisted, logged, or sent anywhere. Unreadable values are `None` ("–"),
//! never `0`.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tauri::{AppHandle, Manager};

use crate::flex_control::{FlexAppLoad, FlexDisplayState, FlexError, FlexLoadSample};
use crate::flex_home::adb_shell;
use crate::state::AppState;

const LOAD_CMD_TIMEOUT: Duration = Duration::from_secs(3);
const LOW_MEMORY_FLOOR_MB: f64 = 1024.0;
const LOW_MEMORY_RATIO: f64 = 0.12;

/// One row parsed from `ps -A -o USER,UID,PID,NAME`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcEntry {
    pub user: String,
    pub uid: u32,
    pub pid: u32,
    pub name: String,
}

/// Parses `ps -A -o USER,UID,PID,NAME` output, skipping the header line.
pub(crate) fn parse_ps_output(text: &str) -> Vec<ProcEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(user), Some(uid_s), Some(pid_s), Some(name)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if uid_s == "UID" || pid_s == "PID" {
            continue;
        }
        let Ok(uid) = uid_s.parse::<u32>() else {
            continue;
        };
        let Ok(pid) = pid_s.parse::<u32>() else {
            continue;
        };
        out.push(ProcEntry {
            user: user.to_string(),
            uid,
            pid,
            name: name.to_string(),
        });
    }
    out
}

/// True when `entry` is an Android isolated process (`u0_i...` or appId 90000..=99999).
pub(crate) fn is_isolated_process(entry: &ProcEntry) -> bool {
    let app_id = entry.uid % 100_000;
    (90_000..=99_999).contains(&app_id) || entry.user.contains("_i")
}

/// True when a UID is shared by multiple system/platform components rather than owned by one app.
pub(crate) fn is_shared_system_uid(uid: u32) -> bool {
    (uid % 100_000) < 10_000
}

fn proc_matches_package(name: &str, package: &str) -> bool {
    name == package
        || name
            .strip_prefix(package)
            .is_some_and(|rest| rest.starts_with(':'))
}

/// Attributes running PIDs to one app in Flex.
///
/// - Shared system UIDs match only the task's `ProcessRecord` name (or exact package).
/// - Ordinary app UIDs match all processes of that UID plus isolated processes
///   (`u0_i...`) in the same Android user whose name starts with `package` (or `package:`).
/// - When no UID is known, matches `package` and `package:*` process names only.
pub(crate) fn attribute_app_pids(
    package: &str,
    task_uid: Option<u32>,
    task_process: Option<&str>,
    procs: &[ProcEntry],
) -> Vec<u32> {
    let mut pids = Vec::new();
    match task_uid {
        Some(uid) if is_shared_system_uid(uid) => {
            let target = task_process.unwrap_or(package);
            for p in procs {
                if p.uid == uid && p.name == target {
                    pids.push(p.pid);
                }
            }
        }
        Some(uid) => {
            let android_user = uid / 100_000;
            for p in procs {
                if p.uid == uid
                    || (is_isolated_process(p)
                        && (p.uid / 100_000) == android_user
                        && proc_matches_package(&p.name, package))
                {
                    pids.push(p.pid);
                }
            }
        }
        None => {
            for p in procs {
                if proc_matches_package(&p.name, package) {
                    pids.push(p.pid);
                }
            }
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// Attributes PIDs belonging to AnyLeap (the Companion and the mirror server process),
/// skipping any PID already counted for an app.
pub(crate) fn attribute_anyleap_pids(procs: &[ProcEntry], claimed: &HashSet<u32>) -> Vec<u32> {
    let companion_uid = procs
        .iter()
        .find(|p| p.name == "dev.anyleap.companion" && !is_shared_system_uid(p.uid))
        .map(|p| p.uid);
    let mut pids: Vec<u32> =
        attribute_app_pids("dev.anyleap.companion", companion_uid, None, procs)
            .into_iter()
            .filter(|pid| !claimed.contains(pid))
            .collect();
    for p in procs {
        if !claimed.contains(&p.pid) && p.name.contains("scrcpy") {
            pids.push(p.pid);
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// Parses `utime + stime` jiffies from `/proc/<pid>/stat`, tolerating spaces and
/// parentheses inside `(comm)`.
pub(crate) fn parse_proc_pid_stat_jiffies(text: &str) -> Option<u64> {
    let close = text.rfind(')')?;
    let after = text.get(close + 1..)?;
    let fields: Vec<&str> = after.split_whitespace().collect();
    // After `) `, index 0 is state (field 3), so utime (14) is 11 and stime (15) is 12.
    let utime = fields.get(11)?.parse::<u64>().ok()?;
    let stime = fields.get(12)?.parse::<u64>().ok()?;
    Some(utime.saturating_add(stime))
}

/// Parses total and available memory (in MB) from `/proc/meminfo`.
pub(crate) fn parse_meminfo(text: &str) -> (Option<f64>, Option<f64>) {
    let parse_kb = |key: &str| -> Option<f64> {
        let line = text.lines().find(|l| l.starts_with(key))?;
        let val = line.split_whitespace().nth(1)?.parse::<f64>().ok()?;
        (val > 0.0).then_some(val / 1024.0)
    };
    let total = parse_kb("MemTotal:");
    let avail = parse_kb("MemAvailable:");
    (total, avail)
}

/// Parses `TOTAL PSS` (in MB) from `dumpsys meminfo <pid>`.
pub(crate) fn parse_dumpsys_meminfo_pss_mb(text: &str) -> Option<f64> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("TOTAL PSS:") {
            let kb = rest.split_whitespace().next()?.replace(',', "");
            return kb.parse::<f64>().ok().map(|v| v / 1024.0);
        }
        if let Some(rest) = trimmed.strip_prefix("TOTAL ") {
            // Legacy format: "TOTAL <pss> <private_dirty> ..."
            let first = rest.split_whitespace().next()?;
            if let Ok(kb) = first.replace(',', "").parse::<f64>() {
                return Some(kb / 1024.0);
            }
        }
    }
    None
}

/// Parses battery level (%) and temperature (°C) from `dumpsys battery`.
pub(crate) fn parse_dumpsys_battery(text: &str) -> (Option<u8>, Option<f64>) {
    let mut level = None;
    let mut temp_c = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("level:") {
            level = v.trim().parse::<u8>().ok().filter(|&n| n <= 100);
        } else if let Some(v) = trimmed.strip_prefix("temperature:") {
            temp_c = v.trim().parse::<f64>().ok().map(|t| t / 10.0);
        }
    }
    (level, temp_c)
}

/// Parses battery current in mA from `/sys/class/power_supply/battery/current_now`.
/// Android kernels normally report microamps (`µA`).
pub(crate) fn parse_current_now_ma(text: &str) -> Option<i32> {
    let raw = text.trim().lines().next()?.trim().parse::<i64>().ok()?;
    let abs = raw.unsigned_abs();
    let ma = if abs >= 20_000 { abs / 1000 } else { abs };
    i32::try_from(ma).ok()
}

/// Maps Android's `Thermal Status` integer to Android's own label.
pub(crate) fn parse_thermal_status(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        let val = trimmed
            .strip_prefix("Thermal Status:")
            .or_else(|| trimmed.strip_prefix("mStatus="))
            .map(str::trim);
        if let Some(v) = val {
            if let Ok(code) = v.parse::<u32>() {
                let word = match code {
                    0 => "normal",
                    1 => "light",
                    2 => "moderate",
                    3 => "severe",
                    4 => "critical",
                    5 => "emergency",
                    6 => "shutdown",
                    _ => return None,
                };
                return Some(word.to_string());
            }
        }
    }
    None
}

/// True when free memory is below 1 GB or 12% of total memory, whichever is less.
pub(crate) fn is_low_memory(free_mb: Option<f64>, total_mb: Option<f64>) -> bool {
    let (Some(free), Some(total)) = (free_mb, total_mb) else {
        return false;
    };
    if total <= 0.0 || !free.is_finite() || !total.is_finite() {
        return false;
    }
    free < LOW_MEMORY_FLOOR_MB.min(total * LOW_MEMORY_RATIO)
}

/// Per-session previous CPU tick snapshot for computing share of all cores.
#[derive(Default)]
struct CpuBaseline {
    total_jiffies: u64,
    total_idle: u64,
    by_pid: HashMap<u32, u64>,
}

/// Per-session cached memory snapshot reused between 15 s memory refreshes.
#[derive(Default, Clone)]
struct MemoryCache {
    mem_total_mb: Option<f64>,
    mem_free_mb: Option<f64>,
    anyleap_mem_mb: Option<f64>,
    app_mem_mb: HashMap<String, Option<f64>>,
}

#[derive(Default)]
pub(crate) struct LoadSamplerState {
    cpu: HashMap<String, CpuBaseline>,
    mem: HashMap<String, MemoryCache>,
}

/// Parses aggregate `(total, idle)` jiffies from `/proc/stat`.
pub(crate) fn parse_proc_stat_total_and_idle(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let vals: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(|tok| tok.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if vals.len() < 4 {
        return None;
    }
    let total: u64 = vals.iter().copied().sum();
    let idle = vals[3].saturating_add(vals.get(4).copied().unwrap_or(0));
    (total > 0).then_some((total, idle))
}

impl LoadSamplerState {
    /// Updates the session's CPU baseline and returns `(total_cpu_pct, per_pid_cpu_pct)`.
    /// The first sample returns `None` for every figure because two readings are required.
    pub fn sample_cpu(
        &mut self,
        session_id: &str,
        total_and_idle: Option<(u64, u64)>,
        pid_jiffies: HashMap<u32, u64>,
    ) -> (Option<f64>, HashMap<u32, Option<f64>>) {
        let Some((total, idle)) = total_and_idle else {
            return (None, HashMap::new());
        };
        let prev = self.cpu.insert(
            session_id.to_string(),
            CpuBaseline {
                total_jiffies: total,
                total_idle: idle,
                by_pid: pid_jiffies.clone(),
            },
        );
        let Some(prev) = prev else {
            return (None, HashMap::new());
        };
        let total_delta = total.saturating_sub(prev.total_jiffies);
        if total_delta == 0 {
            return (None, HashMap::new());
        }
        let idle_delta = idle.saturating_sub(prev.total_idle);
        let total_pct = ((total_delta.saturating_sub(idle_delta) as f64) / (total_delta as f64)
            * 100.0)
            .clamp(0.0, 100.0);

        let mut out = HashMap::with_capacity(pid_jiffies.len());
        for (pid, cur) in pid_jiffies {
            let pct = prev.by_pid.get(&pid).and_then(|&old| {
                if cur < old {
                    return None;
                }
                let delta = cur - old;
                Some(((delta as f64) / (total_delta as f64) * 100.0).clamp(0.0, 100.0))
            });
            out.insert(pid, pct);
        }
        (Some(total_pct), out)
    }

    pub fn set_memory(&mut self, session_id: &str, cache: MemoryCache) {
        self.mem.insert(session_id.to_string(), cache);
    }

    pub fn get_memory(&self, session_id: &str) -> MemoryCache {
        self.mem.get(session_id).cloned().unwrap_or_default()
    }

    pub fn retain_sessions(&mut self, active_session_ids: &[String]) {
        self.cpu
            .retain(|id, _| active_session_ids.iter().any(|a| a == id));
        self.mem
            .retain(|id, _| active_session_ids.iter().any(|a| a == id));
    }
}

fn sampler_state() -> &'static Mutex<LoadSamplerState> {
    static STATE: OnceLock<Mutex<LoadSamplerState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(LoadSamplerState::default()))
}

pub fn retain_sessions(active_session_ids: &[String]) {
    if let Ok(mut st) = sampler_state().lock() {
        st.retain_sessions(active_session_ids);
    }
}

fn sum_all_known(iter: impl Iterator<Item = Option<f64>>, empty_value: Option<f64>) -> Option<f64> {
    let mut sum = 0.0;
    let mut count = 0usize;
    for item in iter {
        let Some(v) = item else {
            return None;
        };
        sum += v;
        count += 1;
    }
    if count == 0 {
        empty_value
    } else {
        Some(sum)
    }
}

/// Combines per-app and AnyLeap measurements honestly: missing pieces stay `None`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_load_sample(
    cpu_total_percent: Option<f64>,
    apps: Vec<FlexAppLoad>,
    anyleap_cpu_percent: Option<f64>,
    anyleap_mem_mb: Option<f64>,
    mem_total_mb: Option<f64>,
    mem_free_mb: Option<f64>,
    battery_level: Option<u8>,
    battery_current_ma: Option<i32>,
    temperature_c: Option<f64>,
    thermal_status: Option<String>,
) -> FlexLoadSample {
    let cpu_apps_percent = sum_all_known(
        apps.iter().map(|a| a.cpu_percent),
        cpu_total_percent.map(|_| 0.0),
    );
    let cpu_rest_percent = match (cpu_total_percent, cpu_apps_percent, anyleap_cpu_percent) {
        (Some(total), Some(apps_c), Some(own_c)) => Some((total - apps_c - own_c).max(0.0)),
        _ => None,
    };

    let mem_apps_mb = sum_all_known(apps.iter().map(|a| a.mem_mb), mem_total_mb.map(|_| 0.0));
    let mem_rest_mb = match (mem_total_mb, mem_free_mb, mem_apps_mb, anyleap_mem_mb) {
        (Some(total), Some(free), Some(apps_m), Some(own_m)) => {
            Some((total - free - apps_m - own_m).max(0.0))
        }
        _ => None,
    };

    let top_memory_app = apps
        .iter()
        .filter_map(|a| a.mem_mb.map(|m| (m, &a.package)))
        .max_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, pkg)| pkg.clone());

    let memory_warning = is_low_memory(mem_free_mb, mem_total_mb);

    FlexLoadSample {
        cpu_apps_percent,
        cpu_anyleap_percent: anyleap_cpu_percent,
        cpu_rest_percent,
        cpu_total_percent,
        mem_apps_mb,
        mem_anyleap_mb: anyleap_mem_mb,
        mem_rest_mb,
        mem_free_mb,
        mem_total_mb,
        apps,
        anyleap_cpu_percent,
        anyleap_mem_mb,
        battery_level,
        battery_current_ma,
        temperature_c,
        thermal_status,
        memory_warning,
        top_memory_app,
    }
}

/// Reads display on/off, awake, and locked state for a Flex session.
pub(crate) async fn read_display_state(
    app: &AppHandle,
    serial: &str,
    display_id: u32,
) -> Result<FlexDisplayState, FlexError> {
    let display_dump = adb_shell(
        app,
        ["-s", serial, "shell", "dumpsys", "display"]
            .into_iter()
            .map(String::from)
            .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await;
    let display_on = display_dump
        .as_deref()
        .and_then(|d| crate::flex_orientation::parse_virtual_display_on(d, display_id));

    let power_dump = adb_shell(
        app,
        ["-s", serial, "shell", crate::flex_watch::POWER_PROBE_SCRIPT]
            .into_iter()
            .map(String::from)
            .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await;

    let (awake, locked) = match power_dump.as_deref() {
        Some(raw) => {
            let (power, window) = raw.split_once("__FL_WIN__").unwrap_or((raw, ""));
            match crate::flex_watch::parse_phone_power_state(power, window, false) {
                crate::flex_watch::PhonePowerState::Active => (Some(true), Some(false)),
                crate::flex_watch::PhonePowerState::Locked => (Some(true), Some(true)),
                crate::flex_watch::PhonePowerState::Asleep => (Some(false), None),
                crate::flex_watch::PhonePowerState::Unknown => (None, None),
            }
        }
        None => (None, None),
    };

    Ok(FlexDisplayState {
        display_on,
        awake,
        locked,
    })
}

async fn read_pid_jiffies(app: &AppHandle, serial: &str, pids: &[u32]) -> HashMap<u32, u64> {
    if pids.is_empty() {
        return HashMap::new();
    }
    let mut script = String::new();
    for pid in pids {
        script.push_str(&format!(
            "echo __P_{pid}__; cat /proc/{pid}/stat 2>/dev/null; "
        ));
    }
    let Some(raw) = adb_shell(
        app,
        ["-s", serial, "shell", &script]
            .into_iter()
            .map(String::from)
            .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await
    else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    let mut current_pid: Option<u32> = None;
    for line in raw.lines() {
        if let Some(rest) = line.trim().strip_prefix("__P_") {
            current_pid = rest.strip_suffix("__").and_then(|s| s.parse::<u32>().ok());
            continue;
        }
        if let Some(pid) = current_pid.take() {
            if let Some(jiffies) = parse_proc_pid_stat_jiffies(line) {
                out.insert(pid, jiffies);
            }
        }
    }
    out
}

async fn read_group_pss_mb(app: &AppHandle, serial: &str, pids: &[u32]) -> Option<f64> {
    if pids.is_empty() {
        return None;
    }
    let mut total = 0.0;
    for pid in pids {
        let out = adb_shell(
            app,
            [
                "-s",
                serial,
                "shell",
                "dumpsys",
                "meminfo",
                &pid.to_string(),
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            LOAD_CMD_TIMEOUT,
        )
        .await?;
        let pss = parse_dumpsys_meminfo_pss_mb(&out)?;
        total += pss;
    }
    Some(total)
}

/// Measures CPU (and optionally memory, one app after the other) for one Flex session.
pub(crate) async fn read_load_sample(
    app: &AppHandle,
    session_id: &str,
    serial: &str,
    display_id: u32,
    include_memory: bool,
) -> Result<FlexLoadSample, FlexError> {
    // 1. Read tasks for this Flex display (sharing the cached activity dump).
    let dump = crate::flex_adb::read_activity_dump_shared(app, serial, false).await;
    let parsed_tasks = dump
        .as_deref()
        .and_then(|d| crate::flex_adb::parse_display_tasks(d, display_id))
        .map(|d| {
            let mut apps: Vec<_> = d
                .root_tasks
                .into_iter()
                .filter(|t| !t.is_anyflex && !t.is_home)
                .collect();
            apps.sort_by_key(|t| t.task);
            apps
        })
        .unwrap_or_default();

    // 2. Read process table + /proc/stat + optional /proc/meminfo + battery + thermal.
    let ps_raw = adb_shell(
        app,
        ["-s", serial, "shell", "ps", "-A", "-o", "USER,UID,PID,NAME"]
            .into_iter()
            .map(String::from)
            .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await;
    let procs = ps_raw.as_deref().map(parse_ps_output).unwrap_or_default();

    let mut claimed: HashSet<u32> = HashSet::new();
    let mut app_pids: Vec<(String, Vec<u32>)> = Vec::with_capacity(parsed_tasks.len());
    for task in &parsed_tasks {
        let pids = attribute_app_pids(
            &task.package,
            task.uid,
            task.process_name.as_deref(),
            &procs,
        )
        .into_iter()
        .filter(|pid| claimed.insert(*pid))
        .collect::<Vec<_>>();
        app_pids.push((task.package.clone(), pids));
    }
    let anyleap_pids = attribute_anyleap_pids(&procs, &claimed);

    let mut all_pids: Vec<u32> = app_pids
        .iter()
        .flat_map(|(_, p)| p.iter().copied())
        .chain(anyleap_pids.iter().copied())
        .collect();
    all_pids.sort_unstable();
    all_pids.dedup();

    let stat_raw = adb_shell(
        app,
        ["-s", serial, "shell", "cat", "/proc/stat"]
            .into_iter()
            .map(String::from)
            .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await;
    let total_and_idle = stat_raw.as_deref().and_then(parse_proc_stat_total_and_idle);
    let pid_jiffies = read_pid_jiffies(app, serial, &all_pids).await;

    let (cpu_total_percent, per_pid_cpu) = {
        let mut st = sampler_state()
            .lock()
            .map_err(|_| FlexError::Unavailable("Load state unavailable.".into()))?;
        st.sample_cpu(session_id, total_and_idle, pid_jiffies)
    };

    let group_cpu = |pids: &[u32]| -> Option<f64> {
        if pids.is_empty() {
            return None;
        }
        sum_all_known(
            pids.iter()
                .map(|pid| per_pid_cpu.get(pid).copied().flatten()),
            None,
        )
    };

    // 3. Memory: refresh one app after the other every 15 s; reuse cached snapshot otherwise.
    let mem_cache = if include_memory {
        let meminfo_raw = adb_shell(
            app,
            ["-s", serial, "shell", "cat", "/proc/meminfo"]
                .into_iter()
                .map(String::from)
                .collect(),
            LOAD_CMD_TIMEOUT,
        )
        .await;
        let (mem_total_mb, mem_free_mb) = meminfo_raw
            .as_deref()
            .map(parse_meminfo)
            .unwrap_or((None, None));
        let mut app_mem_mb = HashMap::new();
        for (pkg, pids) in &app_pids {
            let pss = read_group_pss_mb(app, serial, pids).await;
            app_mem_mb.insert(pkg.clone(), pss);
        }
        let anyleap_mem_mb = read_group_pss_mb(app, serial, &anyleap_pids).await;
        let next = MemoryCache {
            mem_total_mb,
            mem_free_mb,
            anyleap_mem_mb,
            app_mem_mb,
        };
        if let Ok(mut st) = sampler_state().lock() {
            st.set_memory(session_id, next.clone());
        }
        next
    } else {
        sampler_state()
            .lock()
            .map(|st| st.get_memory(session_id))
            .unwrap_or_default()
    };

    // 4. Battery and thermal status.
    let battery_raw = adb_shell(
        app,
        ["-s", serial, "shell", "dumpsys", "battery"]
            .into_iter()
            .map(String::from)
            .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await;
    let (battery_level, temperature_c) = battery_raw
        .as_deref()
        .map(parse_dumpsys_battery)
        .unwrap_or((None, None));

    let current_raw = adb_shell(
        app,
        [
            "-s",
            serial,
            "shell",
            "cat",
            "/sys/class/power_supply/battery/current_now",
        ]
        .into_iter()
        .map(String::from)
        .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await;
    let battery_current_ma = current_raw.as_deref().and_then(parse_current_now_ma);

    let thermal_raw = adb_shell(
        app,
        ["-s", serial, "shell", "dumpsys", "thermalservice"]
            .into_iter()
            .map(String::from)
            .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await;
    let thermal_status = thermal_raw.as_deref().and_then(parse_thermal_status);

    // Confirm session still exists before returning (never leak values after stop).
    let still_running = app
        .try_state::<AppState>()
        .and_then(|st| st.sessions.lock().ok().map(|m| m.contains_key(session_id)))
        .unwrap_or(false);
    if !still_running {
        return Err(FlexError::SessionNotFound);
    }

    let apps: Vec<FlexAppLoad> = app_pids
        .iter()
        .map(|(pkg, pids)| FlexAppLoad {
            package: pkg.clone(),
            cpu_percent: group_cpu(pids),
            mem_mb: mem_cache.app_mem_mb.get(pkg).copied().flatten(),
        })
        .collect();
    let anyleap_cpu_percent = group_cpu(&anyleap_pids);

    Ok(build_load_sample(
        cpu_total_percent,
        apps,
        anyleap_cpu_percent,
        mem_cache.anyleap_mem_mb,
        mem_cache.mem_total_mb,
        mem_cache.mem_free_mb,
        battery_level,
        battery_current_ma,
        temperature_c,
        thermal_status,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_processes_and_shared_system_uids_are_attributed_correctly() {
        let ps = "\
USER       UID   PID NAME
u0_a332  10332  4100 com.example.browser
u0_a332  10332  4120 com.example.browser:privileged_process0
u0_i9001 99001  4150 com.example.browser:sandboxed_process0:org.chromium
u0_i9002 99002  4160 com.example.browser2:sandboxed_process0
u10_i9003 1099003 4170 com.example.browser:sandboxed_process0
system    1000  1200 system_server
system    1000  5200 com.android.settings
system    1000  5300 com.vendor.other
u0_a400  10400  6100 dev.anyleap.companion
shell     2000  6200 app_process_scrcpy
";
        let procs = parse_ps_output(ps);
        assert_eq!(procs.len(), 10);

        // Ordinary app gets its UID processes + same-user isolated processes starting with pkg:.
        // Must NOT include browser2 or work-profile u10 isolated process.
        assert_eq!(
            attribute_app_pids("com.example.browser", Some(10_332), None, &procs),
            vec![4100, 4120, 4150]
        );

        // Shared system UID gets ONLY the task's ProcessRecord process, not system_server or others.
        assert_eq!(
            attribute_app_pids(
                "com.android.settings",
                Some(1000),
                Some("com.android.settings"),
                &procs
            ),
            vec![5200]
        );

        // AnyLeap gets Companion + scrcpy server without double-counting claimed app PIDs.
        let claimed: HashSet<u32> = [4100, 4120, 4150, 5200].into_iter().collect();
        assert_eq!(attribute_anyleap_pids(&procs, &claimed), vec![6100, 6200]);
    }

    #[test]
    fn cpu_requires_two_readings_and_stays_none_when_unreadable() {
        let mut sampler = LoadSamplerState::default();
        let stat1 = "cpu  100 0 100 800 0 0 0 0 0 0\n";
        let stat2 = "cpu  200 0 200 1600 0 0 0 0 0 0\n";
        let p1 = parse_proc_stat_total_and_idle(stat1);
        let p2 = parse_proc_stat_total_and_idle(stat2);
        assert_eq!(p1, Some((1000, 800)));
        assert_eq!(p2, Some((2000, 1600)));

        // First sample has no baseline -> None, never 0.
        let first = sampler.sample_cpu("s1", p1, HashMap::from([(10, 50)]));
        assert_eq!(first.0, None);
        assert!(first.1.is_empty());

        // Second sample: delta total = 1000, busy = 200 (20%), pid 10 delta = 100 (10%).
        let second = sampler.sample_cpu("s1", p2, HashMap::from([(10, 150)]));
        assert_eq!(second.0, Some(20.0));
        assert_eq!(second.1.get(&10).copied().flatten(), Some(10.0));

        // After an in-place restart, new session id starts fresh with None.
        let restarted = sampler.sample_cpu("s2", p2, HashMap::from([(10, 150)]));
        assert_eq!(restarted.0, None);
    }

    #[test]
    fn proc_pid_stat_tolerates_spaces_and_parens_in_name() {
        let stat = "4100 (My (Weird) App) S 1 1 1 0 -1 4194304 100 0 0 0 120 30 0 0";
        assert_eq!(parse_proc_pid_stat_jiffies(stat), Some(150));
    }

    #[test]
    fn memory_battery_thermal_and_warning_threshold_parse_honestly() {
        let meminfo =
            "MemTotal:       7639040 kB\nMemFree:         200000 kB\nMemAvailable:   1024000 kB\n";
        let (tot, free) = parse_meminfo(meminfo);
        assert!((tot.unwrap() - 7460.0).abs() < 0.01);
        assert!((free.unwrap() - 1000.0).abs() < 0.01);
        assert!(is_low_memory(Some(900.0), Some(8000.0))); // 12% = 960, min(1024, 960) = 960
        assert!(!is_low_memory(Some(980.0), Some(8000.0)));
        assert!(is_low_memory(Some(1000.0), Some(12000.0))); // min(1024, 1440) = 1024
        assert!(!is_low_memory(None, Some(8000.0)));

        assert_eq!(
            parse_dumpsys_meminfo_pss_mb(
                "        TOTAL PSS:   271360            TOTAL RSS:   300000"
            ),
            Some(265.0)
        );
        assert_eq!(
            parse_dumpsys_battery("  level: 69\n  temperature: 360\n"),
            (Some(69), Some(36.0))
        );
        assert_eq!(parse_current_now_ma("-750000\n"), Some(750));
        assert_eq!(parse_current_now_ma("bad"), None);
        assert_eq!(
            parse_thermal_status("Thermal Status: 0\n"),
            Some("normal".into())
        );
        assert_eq!(
            parse_thermal_status("Thermal Status: 3\n"),
            Some("severe".into())
        );
        assert_eq!(parse_thermal_status(""), None);

        // Missing app CPU leaves apps/rest as None (never 0).
        let sample = build_load_sample(
            Some(40.0),
            vec![
                FlexAppLoad {
                    package: "app.a".into(),
                    cpu_percent: None,
                    mem_mb: Some(500.0),
                },
                FlexAppLoad {
                    package: "app.b".into(),
                    cpu_percent: Some(5.0),
                    mem_mb: Some(200.0),
                },
            ],
            Some(3.0),
            Some(265.0),
            Some(7460.0),
            Some(800.0),
            Some(69),
            Some(750),
            Some(36.0),
            Some("normal".into()),
        );
        assert_eq!(sample.cpu_apps_percent, None);
        assert_eq!(sample.cpu_rest_percent, None);
        assert_eq!(sample.mem_apps_mb, Some(700.0));
        assert!(sample.memory_warning);
        assert_eq!(sample.top_memory_app.as_deref(), Some("app.a"));
    }
}
