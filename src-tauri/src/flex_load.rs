//! Phone load and display state measurement for Flex sessions (SPEC-47 §3).
//!
//! All readings stay strictly in memory for the lifetime of a session: nothing
//! is persisted, logged, or sent anywhere. Unreadable values are `None` ("–"),
//! never `0`.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tauri::{AppHandle, Manager};

use crate::flex_control::{FlexAppLoad, FlexError, FlexLoadSample};
use crate::flex_home::adb_shell;
use crate::state::AppState;

const LOAD_CMD_TIMEOUT: Duration = Duration::from_secs(3);
const LOW_MEMORY_FLOOR_MB: f64 = 1024.0;
const LOW_MEMORY_RATIO: f64 = 0.12;
/// Upper limits on what a phone may make this PC work through. Past one of
/// them the figure is unknown, never a part of it.
const MAX_PS_ROWS: usize = 8192;
const MAX_STAT_PIDS: usize = 400;
const MAX_PIDS_PER_APP: usize = 32;
/// 1 TB: no phone has more memory.
const MAX_MEMORY_MB: f64 = 1024.0 * 1024.0;
const MIRROR_SERVER_CLASS: &str = "com.genymobile.scrcpy.Server";
/// The kernel documents `current_now` in microamps. Under 10 mA with the screen
/// working, or over 20 A, the value cannot be in that unit.
const CURRENT_UA: std::ops::RangeInclusive<u64> = 10_000..=20_000_000;
const FAST_PROBE_SCRIPT: &str = concat!(
    "echo __AL_PS__; ps -A -o USER,UID,PID,NAME; ",
    // Filtered on the phone: no other process's arguments leave it.
    "echo __AL_SRV__; ps -A -o PID,ARGS | grep -F com.genymobile.scrcpy.Server; ",
    "echo __AL_STAT__; cat /proc/stat",
);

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
        if out.len() > MAX_PS_ROWS {
            return Vec::new();
        }
    }
    out
}

/// Pids of the mirror server from `ps -A -o PID,ARGS`. It runs through
/// `app_process`, so only its arguments name it. The shell that runs the probe
/// and the `grep` name it too, and are refused by their first argument.
pub(crate) fn parse_mirror_server_pids(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|line| {
            let mut args = line.split_whitespace();
            let pid = args.next()?.parse::<u32>().ok()?;
            let program = args.next()?.rsplit('/').next()?;
            (program.starts_with("app_process") && args.any(|a| a == MIRROR_SERVER_CLASS))
                .then_some(pid)
        })
        .take(MAX_PIDS_PER_APP)
        .collect()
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
pub(crate) fn attribute_anyleap_pids(
    procs: &[ProcEntry],
    server_pids: &[u32],
    claimed: &HashSet<u32>,
) -> Vec<u32> {
    let companion_uid = procs
        .iter()
        .find(|p| p.name == "dev.anyleap.companion" && !is_shared_system_uid(p.uid))
        .map(|p| p.uid);
    let mut pids: Vec<u32> =
        attribute_app_pids("dev.anyleap.companion", companion_uid, None, procs)
            .into_iter()
            .filter(|pid| !claimed.contains(pid))
            .collect();
    pids.extend(server_pids.iter().filter(|pid| !claimed.contains(*pid)));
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

fn plausible_mb(mb: f64) -> Option<f64> {
    (0.0..=MAX_MEMORY_MB).contains(&mb).then_some(mb)
}

/// Parses total and available memory (in MB) from `/proc/meminfo`.
pub(crate) fn parse_meminfo(text: &str) -> (Option<f64>, Option<f64>) {
    let parse_kb = |key: &str| -> Option<f64> {
        let line = text.lines().find(|l| l.starts_with(key))?;
        let val = line.split_whitespace().nth(1)?.parse::<f64>().ok()?;
        plausible_mb(val / 1024.0).filter(|&mb| mb > 0.0)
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
            return plausible_mb(kb.parse::<f64>().ok()? / 1024.0);
        }
        if let Some(rest) = trimmed.strip_prefix("TOTAL ") {
            // Legacy format: "TOTAL <pss> <private_dirty> ..."
            let first = rest.split_whitespace().next()?;
            if let Ok(kb) = first.replace(',', "").parse::<f64>() {
                return plausible_mb(kb / 1024.0);
            }
        }
    }
    None
}

/// Parses battery level (%) and temperature (°C) from `dumpsys battery`.
/// Parses battery level (%), status word, and temperature (°C) from `dumpsys battery`.
/// Status codes follow Android's `BatteryManager`: 2 = charging, 3 = discharging, 5 = full.
pub(crate) fn parse_dumpsys_battery(text: &str) -> (Option<u8>, Option<String>, Option<f64>) {
    let mut level = None;
    let mut status = None;
    let mut temp_c = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("level:") {
            level = v.trim().parse::<u8>().ok().filter(|&n| n <= 100);
        } else if let Some(v) = trimmed.strip_prefix("status:") {
            status = match v.trim() {
                "2" => Some("charging".to_string()),
                "3" => Some("discharging".to_string()),
                "5" => Some("full".to_string()),
                _ => None,
            };
        } else if let Some(v) = trimmed.strip_prefix("temperature:") {
            temp_c = v
                .trim()
                .parse::<f64>()
                .ok()
                .map(|t| t / 10.0)
                .filter(|t| (-40.0..=150.0).contains(t));
        }
    }
    (level, status, temp_c)
}

/// Start and end of the first line that is exactly `marker`.
fn marker_line(text: &str, marker: &str) -> Option<(usize, usize)> {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.trim() == marker {
            return Some((at, at + line.len()));
        }
        at += line.len();
    }
    None
}

/// The part of a combined shell output between two marker lines.
fn split_section<'a>(raw: &'a str, start_marker: &str, end_marker: Option<&str>) -> &'a str {
    let Some((_, from)) = marker_line(raw, start_marker) else {
        return "";
    };
    let after = &raw[from..];
    match end_marker.and_then(|end| marker_line(after, end)) {
        Some((to, _)) => &after[..to],
        None => after,
    }
}

/// What one run of `FAST_PROBE_SCRIPT` says.
pub(crate) struct FastProbe {
    pub procs: Option<Vec<ProcEntry>>,
    pub server_pids: Vec<u32>,
    pub total_and_idle: Option<(u64, u64)>,
}

/// Combines `ps` and `/proc/stat` output into one shell command so 3 s CPU ticks
/// avoid spawning separate processes for each file.
pub(crate) fn parse_fast_probe(raw: &str) -> FastProbe {
    let procs = parse_ps_output(split_section(raw, "__AL_PS__", Some("__AL_SRV__")));
    FastProbe {
        procs: (!procs.is_empty()).then_some(procs),
        server_pids: parse_mirror_server_pids(split_section(
            raw,
            "__AL_SRV__",
            Some("__AL_STAT__"),
        )),
        total_and_idle: parse_proc_stat_total_and_idle(split_section(raw, "__AL_STAT__", None)),
    }
}

/// Memory total and free (MB), battery level and state, current (mA), temperature
/// (°C) and heat state.
type SlowProbe = (
    Option<f64>,
    Option<f64>,
    Option<u8>,
    Option<String>,
    Option<i32>,
    Option<f64>,
    Option<String>,
);

/// Parses the combined 15 s slow probe (`/proc/meminfo`, battery, current, thermal).
pub(crate) fn parse_slow_probe(raw: &str) -> SlowProbe {
    let mem_text = split_section(raw, "__AL_MEM__", Some("__AL_BAT__"));
    let bat_text = split_section(raw, "__AL_BAT__", Some("__AL_CUR__"));
    let cur_text = split_section(raw, "__AL_CUR__", Some("__AL_THM__"));
    let thm_text = split_section(raw, "__AL_THM__", None);
    let (mem_total, mem_free) = parse_meminfo(mem_text);
    let (bat_level, bat_status, temp_c) = parse_dumpsys_battery(bat_text);
    let bat_current = parse_current_now_ma(cur_text);
    let thermal = parse_thermal_status(thm_text);
    (
        mem_total,
        mem_free,
        bat_level,
        bat_status,
        bat_current,
        temp_c,
        thermal,
    )
}

/// Parses battery current in mA from `/sys/class/power_supply/battery/current_now`.
/// The unit is the documented one, never guessed from the size of the value.
pub(crate) fn parse_current_now_ma(text: &str) -> Option<i32> {
    let raw = text.trim().lines().next()?.trim().parse::<i64>().ok()?;
    let ua = raw.unsigned_abs();
    CURRENT_UA
        .contains(&ua)
        .then(|| i32::try_from(ua / 1000).ok())?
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
    /// The pids of that reading's `ps`: one that is not in them has started since.
    ran: HashSet<u32>,
}

/// Per-session cached slow metrics (memory, battery, thermal) reused between 15 s refreshes.
#[derive(Default, Clone)]
pub(crate) struct SlowMetricsCache {
    mem_total_mb: Option<f64>,
    mem_free_mb: Option<f64>,
    anyleap_mem_mb: Option<f64>,
    app_mem_mb: HashMap<String, Option<f64>>,
    battery_level: Option<u8>,
    battery_status: Option<String>,
    battery_current_ma: Option<i32>,
    temperature_c: Option<f64>,
    thermal_status: Option<String>,
}

#[derive(Default)]
pub(crate) struct LoadSamplerState {
    cpu: HashMap<String, CpuBaseline>,
    slow: HashMap<String, SlowMetricsCache>,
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
    /// A process that was not running at the last one counts from 0; one that could not be
    /// read this time is not in the answer.
    pub fn sample_cpu(
        &mut self,
        session_id: &str,
        total_and_idle: Option<(u64, u64)>,
        running: HashSet<u32>,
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
                ran: running,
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
            // An empty list is an unread one: nothing is new against it.
            let old = prev
                .by_pid
                .get(&pid)
                .copied()
                .or_else(|| (!prev.ran.is_empty() && !prev.ran.contains(&pid)).then_some(0));
            let pct = old.and_then(|old| {
                let delta = cur.checked_sub(old)?;
                Some(((delta as f64) / (total_delta as f64) * 100.0).clamp(0.0, 100.0))
            });
            out.insert(pid, pct);
        }
        (Some(total_pct), out)
    }

    pub fn set_slow(&mut self, session_id: &str, cache: SlowMetricsCache) {
        self.slow.insert(session_id.to_string(), cache);
    }

    pub fn get_slow(&self, session_id: &str) -> SlowMetricsCache {
        self.slow.get(session_id).cloned().unwrap_or_default()
    }

    /// Readings from before a pause are no baseline for the one after it.
    pub fn forget_cpu(&mut self, session_id: &str) {
        self.cpu.remove(session_id);
    }

    #[cfg(windows)]
    pub fn retain_sessions(&mut self, active_session_ids: &[String]) {
        self.cpu
            .retain(|id, _| active_session_ids.iter().any(|a| a == id));
        self.slow
            .retain(|id, _| active_session_ids.iter().any(|a| a == id));
    }
}

fn sampler_state() -> &'static Mutex<LoadSamplerState> {
    static STATE: OnceLock<Mutex<LoadSamplerState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(LoadSamplerState::default()))
}

#[cfg(windows)]
pub fn retain_sessions(active_session_ids: &[String]) {
    if let Ok(mut st) = sampler_state().lock() {
        st.retain_sessions(active_session_ids);
    }
}

fn sum_all_known(iter: impl Iterator<Item = Option<f64>>, empty_value: Option<f64>) -> Option<f64> {
    let mut sum = 0.0;
    let mut count = 0usize;
    for item in iter {
        sum += item?;
        count += 1;
    }
    if count == 0 {
        empty_value
    } else {
        Some(sum)
    }
}

/// Computes CPU cost for a group of PIDs.
///
/// - Unreadable `ps` or missing CPU baseline -> `None` ("–").
/// - Valid `ps` with no running process for this app (or PIDs claimed by a sibling
///   package sharing the same UID) -> `Some(0.0)`.
pub(crate) fn group_cpu_percent(
    pids: &[u32],
    ps_ok: bool,
    cpu_total_percent: Option<f64>,
    per_pid_cpu: &HashMap<u32, Option<f64>>,
) -> Option<f64> {
    if !ps_ok || cpu_total_percent.is_none() {
        return None;
    }
    if pids.is_empty() {
        return Some(0.0);
    }
    // A pid without an entry ended or could not be read, and only it is missing. With none
    // read at all, or one without an earlier reading, the app's figure is unknown.
    sum_all_known(
        pids.iter().filter_map(|pid| per_pid_cpu.get(pid).copied()),
        None,
    )
}

/// Deduplicates parsed tasks by package so each app is measured once per sample.
pub(crate) fn dedup_tasks_by_package(
    tasks: Vec<crate::flex_adb::ParsedTask>,
) -> Vec<crate::flex_adb::ParsedTask> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(tasks.len());
    for task in tasks {
        if seen.insert(task.package.clone()) {
            out.push(task);
        }
    }
    out
}

/// Gives every listed app its processes, each process to one app only. Returns
/// them with all pids taken.
pub(crate) fn attribute_groups(
    tasks: &[crate::flex_adb::ParsedTask],
    procs: &[ProcEntry],
) -> (Vec<(String, Vec<u32>)>, HashSet<u32>) {
    let mut claimed: HashSet<u32> = HashSet::new();
    let groups: Vec<(String, Vec<u32>)> = tasks
        .iter()
        .map(|task| {
            let pids: Vec<u32> =
                attribute_app_pids(&task.package, task.uid, task.process_name.as_deref(), procs)
                    .into_iter()
                    .filter(|pid| claimed.insert(*pid))
                    .collect();
            (task.package.clone(), pids)
        })
        .collect();
    (groups, claimed)
}

/// Reads the memory of one group after the other, and stops as soon as nobody
/// wants the answer any more. `None` = stopped.
pub(crate) async fn read_memory_while<R, F>(
    groups: Vec<Vec<u32>>,
    mut go_on: impl FnMut() -> bool,
    mut read: R,
) -> Option<Vec<Option<f64>>>
where
    R: FnMut(Vec<u32>) -> F,
    F: std::future::Future<Output = Option<f64>>,
{
    let mut out = Vec::with_capacity(groups.len());
    for pids in groups {
        if !go_on() {
            return None;
        }
        out.push(read(pids).await);
    }
    go_on().then_some(out)
}

/// Combines per-app and AnyLeap measurements honestly: missing pieces stay `None`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_load_sample(
    tasks_known: bool,
    cpu_total_percent: Option<f64>,
    apps: Vec<FlexAppLoad>,
    anyleap_cpu_percent: Option<f64>,
    anyleap_mem_mb: Option<f64>,
    mem_total_mb: Option<f64>,
    mem_free_mb: Option<f64>,
    battery_level: Option<u8>,
    battery_status: Option<String>,
    battery_current_ma: Option<i32>,
    temperature_c: Option<f64>,
    thermal_status: Option<String>,
) -> FlexLoadSample {
    let cpu_apps_percent = if tasks_known {
        sum_all_known(
            apps.iter().map(|a| a.cpu_percent),
            cpu_total_percent.map(|_| 0.0),
        )
    } else {
        None
    };
    let cpu_rest_percent = match (cpu_total_percent, cpu_apps_percent, anyleap_cpu_percent) {
        (Some(total), Some(apps_c), Some(own_c)) => Some((total - apps_c - own_c).max(0.0)),
        _ => None,
    };

    let mem_apps_mb = if tasks_known {
        sum_all_known(apps.iter().map(|a| a.mem_mb), mem_total_mb.map(|_| 0.0))
    } else {
        None
    };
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
        battery_status,
        battery_current_ma,
        temperature_c,
        thermal_status,
        memory_warning,
        top_memory_app,
    }
}

async fn read_pid_jiffies(app: &AppHandle, serial: &str, pids: &[u32]) -> HashMap<u32, u64> {
    // Past the limit every figure is unknown, never a part of it.
    if pids.is_empty() || pids.len() > MAX_STAT_PIDS {
        return HashMap::new();
    }
    // One `cat` for all: one per process took the phone about 17 ms each.
    let mut script = String::from("cat");
    for pid in pids {
        script.push_str(&format!(" /proc/{pid}/stat"));
    }
    script.push_str(" 2>/dev/null");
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
    parse_pid_stats(&raw)
}

/// The `/proc/<pid>/stat` lines of several processes. Each starts with its pid; a process
/// that has ended has none.
fn parse_pid_stats(raw: &str) -> HashMap<u32, u64> {
    raw.lines()
        .filter_map(|line| {
            let pid = line.split_whitespace().next()?.parse().ok()?;
            Some((pid, parse_proc_pid_stat_jiffies(line)?))
        })
        .collect()
}

async fn read_group_pss_mb(
    app: &AppHandle,
    serial: &str,
    pids: &[u32],
    ps_ok: bool,
) -> Option<f64> {
    if !ps_ok {
        return None;
    }
    if pids.is_empty() {
        return Some(0.0);
    }
    if pids.len() > MAX_PIDS_PER_APP {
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

/// Measures CPU (and optionally memory, battery, thermal) for one Flex session.
pub(crate) async fn read_load_sample(
    app: &AppHandle,
    session_id: &str,
    serial: &str,
    display_id: u32,
    include_memory: bool,
) -> Result<FlexLoadSample, FlexError> {
    // Asked again between the slow steps: an ended session or a locked phone
    // stops the reading, and nothing of it is kept.
    let running = || {
        app.try_state::<AppState>()
            .and_then(|st| st.sessions.lock().ok().map(|m| m.contains_key(session_id)))
            .unwrap_or(false)
    };
    let wanted = || running() && crate::flex_watch::load_readable(session_id);
    let stopped = || {
        if let Ok(mut st) = sampler_state().lock() {
            st.forget_cpu(session_id);
        }
        if running() {
            FlexError::Paused
        } else {
            FlexError::SessionNotFound
        }
    };
    if !wanted() {
        return Err(stopped());
    }

    // 1. Read tasks for this Flex display (sharing the cached activity dump).
    //    `None` means the dump was unreadable or this display was missing.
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
            dedup_tasks_by_package(apps)
        });
    let tasks_known = parsed_tasks.is_some();

    // 2. Fast probe (3 s): combine `ps` and `/proc/stat` into one shell call.
    let fast = adb_shell(
        app,
        ["-s", serial, "shell", FAST_PROBE_SCRIPT]
            .into_iter()
            .map(String::from)
            .collect(),
        LOAD_CMD_TIMEOUT,
    )
    .await
    .as_deref()
    .map(parse_fast_probe);
    let (procs_opt, server_pids, total_and_idle) = match fast {
        Some(f) => (f.procs, f.server_pids, f.total_and_idle),
        None => (None, Vec::new(), None),
    };
    let ps_ok = procs_opt.is_some();
    let procs = procs_opt.unwrap_or_default();

    let (app_pids, claimed) = attribute_groups(parsed_tasks.as_deref().unwrap_or_default(), &procs);
    let anyleap_pids = attribute_anyleap_pids(&procs, &server_pids, &claimed);

    let mut all_pids: Vec<u32> = app_pids
        .iter()
        .flat_map(|(_, p)| p.iter().copied())
        .chain(anyleap_pids.iter().copied())
        .collect();
    all_pids.sort_unstable();
    all_pids.dedup();

    if !wanted() {
        return Err(stopped());
    }
    let pid_jiffies = read_pid_jiffies(app, serial, &all_pids).await;
    if !wanted() {
        return Err(stopped());
    }

    let (cpu_total_percent, per_pid_cpu) = {
        let mut st = sampler_state()
            .lock()
            .map_err(|_| FlexError::Unavailable("Load state unavailable.".into()))?;
        let running = procs.iter().map(|p| p.pid).collect();
        st.sample_cpu(session_id, total_and_idle, running, pid_jiffies)
    };

    // 3. Slow probe (15 s): combine meminfo, battery, current, and thermal into one
    //    shell call, then read per-app PSS one after the other. Reused on 3 s ticks.
    let slow = if include_memory {
        let slow_raw = adb_shell(
            app,
            [
                "-s",
                serial,
                "shell",
                concat!(
                    "echo __AL_MEM__; cat /proc/meminfo 2>/dev/null; ",
                    "echo __AL_BAT__; dumpsys battery 2>/dev/null; ",
                    "echo __AL_CUR__; cat /sys/class/power_supply/battery/current_now 2>/dev/null; ",
                    "echo __AL_THM__; dumpsys thermalservice 2>/dev/null",
                ),
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            LOAD_CMD_TIMEOUT,
        )
        .await;
        let (
            mem_total_mb,
            mem_free_mb,
            battery_level,
            battery_status,
            battery_current_ma,
            temperature_c,
            thermal_status,
        ) = slow_raw
            .as_deref()
            .map(parse_slow_probe)
            .unwrap_or((None, None, None, None, None, None, None));

        let groups = app_pids
            .iter()
            .map(|(_, pids)| pids.clone())
            .chain(std::iter::once(anyleap_pids.clone()))
            .collect();
        let Some(mut memory) = read_memory_while(groups, wanted, move |pids| async move {
            read_group_pss_mb(app, serial, &pids, ps_ok).await
        })
        .await
        else {
            return Err(stopped());
        };
        let anyleap_mem_mb = memory.pop().flatten();
        let app_mem_mb = app_pids
            .iter()
            .map(|(pkg, _)| pkg.clone())
            .zip(memory)
            .collect();
        let next = SlowMetricsCache {
            mem_total_mb,
            mem_free_mb,
            anyleap_mem_mb,
            app_mem_mb,
            battery_level,
            battery_status,
            battery_current_ma,
            temperature_c,
            thermal_status,
        };
        if let Ok(mut st) = sampler_state().lock() {
            st.set_slow(session_id, next.clone());
        }
        next
    } else {
        sampler_state()
            .lock()
            .map(|st| st.get_slow(session_id))
            .unwrap_or_default()
    };

    // Confirm session still exists before returning (never leak values after stop).
    if !running() {
        return Err(FlexError::SessionNotFound);
    }

    let apps: Vec<FlexAppLoad> = app_pids
        .iter()
        .map(|(pkg, pids)| FlexAppLoad {
            package: pkg.clone(),
            cpu_percent: group_cpu_percent(pids, ps_ok, cpu_total_percent, &per_pid_cpu),
            mem_mb: slow.app_mem_mb.get(pkg).copied().flatten(),
        })
        .collect();
    let anyleap_cpu_percent =
        group_cpu_percent(&anyleap_pids, ps_ok, cpu_total_percent, &per_pid_cpu);

    Ok(build_load_sample(
        tasks_known,
        cpu_total_percent,
        apps,
        anyleap_cpu_percent,
        slow.anyleap_mem_mb,
        slow.mem_total_mb,
        slow.mem_free_mb,
        slow.battery_level,
        slow.battery_status,
        slow.battery_current_ma,
        slow.temperature_c,
        slow.thermal_status,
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
u0_i9001 99001  4150 com.example.browser:sandboxed_process0:web
u0_i9002 99002  4160 com.example.browser2:sandboxed_process0
u10_i9003 1099003 4170 com.example.browser:sandboxed_process0
system    1000  1200 system_server
system    1000  5200 com.android.settings
system    1000  5300 com.vendor.other
u0_a400  10400  6100 dev.anyleap.companion
shell     2000  6200 app_process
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

        // AnyLeap gets Companion + mirror server without double-counting claimed app PIDs.
        let claimed: HashSet<u32> = [4100, 4120, 4150, 5200].into_iter().collect();
        assert_eq!(
            attribute_anyleap_pids(&procs, &[6200], &claimed),
            vec![6100, 6200]
        );
    }

    #[test]
    fn mirror_server_is_found_by_its_arguments_not_by_its_process_name() {
        // As Android prints a process started through `app_process`, next to the
        // probe's own shell and `grep`, which carry the class name too.
        let text = "\
 6200 app_process / com.genymobile.scrcpy.Server 3.3.1 scid=1a2b3c4d log_level=info
 6201 /system/bin/app_process64 / com.genymobile.scrcpy.Server 3.3.1
 6300 sh -c echo __AL_SRV__; ps -A -o PID,ARGS | grep -F com.genymobile.scrcpy.Server; echo __AL_STAT__
 6301 grep -F com.genymobile.scrcpy.Server
 6400 app_process / com.example.other.Server
";
        assert_eq!(parse_mirror_server_pids(text), vec![6200, 6201]);

        let raw = format!(
            "__AL_PS__\nshell 2000 6200 app_process\n__AL_SRV__\n{text}__AL_STAT__\ncpu  1 0 1 8\n"
        );
        let fast = parse_fast_probe(&raw);
        assert_eq!(fast.procs.map(|p| p.len()), Some(1));
        assert_eq!(fast.server_pids, vec![6200, 6201]);
        // The markers inside the shell's own command line cut nothing.
        assert_eq!(fast.total_and_idle, Some((10, 8)));
    }

    #[test]
    fn numbers_from_the_phone_are_finite_plausible_and_limited() {
        assert_eq!(parse_current_now_ma("15000\n"), Some(15));
        // Too small to be microamps: no guess at another unit.
        assert_eq!(parse_current_now_ma("750\n"), None);
        assert_eq!(parse_current_now_ma("0\n"), None);
        assert_eq!(parse_current_now_ma("999999999999\n"), None);
        for bad in ["NaN", "inf", "-4", "1e30"] {
            assert_eq!(
                parse_dumpsys_meminfo_pss_mb(&format!("TOTAL PSS: {bad}")),
                None,
                "{bad}"
            );
            let (_, _, temp) = parse_dumpsys_battery(&format!("temperature: {bad}0000"));
            assert_eq!(temp, None, "{bad}");
        }
        assert_eq!(parse_meminfo("MemTotal: inf kB").0, None);

        let many = "u0_a1 10001 5 app\n".repeat(MAX_PS_ROWS + 1);
        assert!(parse_ps_output(&many).is_empty());
    }

    #[test]
    fn two_apps_of_one_uid_keep_the_totals_known() {
        let mk = |task: u32, pkg: &str| crate::flex_adb::ParsedTask {
            task,
            package: pkg.to_string(),
            front: false,
            is_anyflex: false,
            is_home: false,
            process_name: None,
            uid: Some(10_200),
        };
        let procs = parse_ps_output("u0_a200 10200 7 app.one\nu0_a200 10200 8 app.two\n");
        let (groups, claimed) = attribute_groups(&[mk(1, "app.one"), mk(2, "app.two")], &procs);
        assert_eq!(
            groups,
            vec![
                ("app.one".to_string(), vec![7, 8]),
                ("app.two".to_string(), vec![])
            ]
        );
        assert_eq!(claimed.len(), 2);
        let per_pid = HashMap::from([(7u32, Some(1.0)), (8, Some(2.0))]);
        assert_eq!(
            group_cpu_percent(&groups[1].1, true, Some(9.0), &per_pid),
            Some(0.0)
        );
    }

    #[tokio::test]
    async fn memory_reading_stops_between_apps_once_nobody_wants_it() {
        use std::cell::Cell;
        let asked = Cell::new(0);
        let read = Cell::new(0);
        // The session ends while the first app is being read.
        let out = read_memory_while(
            vec![vec![1], vec![2], vec![3]],
            || {
                asked.set(asked.get() + 1);
                asked.get() == 1
            },
            |_| {
                read.set(read.get() + 1);
                std::future::ready(Some(1.0))
            },
        )
        .await;
        assert_eq!(out, None);
        assert_eq!(read.get(), 1);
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
        let first = sampler.sample_cpu("s1", p1, HashSet::from([10]), HashMap::from([(10, 50)]));
        assert_eq!(first.0, None);
        assert!(first.1.is_empty());

        // Second sample: delta total = 1000, busy = 200 (20%), pid 10 delta = 100 (10%).
        let second = sampler.sample_cpu("s1", p2, HashSet::from([10]), HashMap::from([(10, 150)]));
        assert_eq!(second.0, Some(20.0));
        assert_eq!(second.1.get(&10).copied().flatten(), Some(10.0));

        // After an in-place restart, new session id starts fresh with None.
        let restarted =
            sampler.sample_cpu("s2", p2, HashSet::from([10]), HashMap::from([(10, 150)]));
        assert_eq!(restarted.0, None);
    }

    // Shared with the Companion's `FlexLoadTest`: a process starts between two readings and
    // another ends.
    const PS_FIRST: &str = "USER UID PID NAME\n\
        u0_a332 10332 4100 com.example.browser\n\
        u0_a332 10332 4120 com.example.browser:tab0\n";
    const PS_SECOND: &str = "USER UID PID NAME\n\
        u0_a332 10332 4100 com.example.browser\n\
        u0_a332 10332 4120 com.example.browser:tab0\n\
        u0_a332 10332 4300 com.example.browser:tab1\n";
    const STATS_FIRST: &str = "4100 (a) S 1 1 0 0 -1 0 0 0 0 0 60 40 0 0\n\
        4120 (b) S 1 1 0 0 -1 0 0 0 0 0 30 20 0 0\n";
    const STATS_SECOND: &str = "4100 (a) S 1 1 0 0 -1 0 0 0 0 0 90 60 0 0\n\
        4300 (c) S 1 1 0 0 -1 0 0 0 0 0 20 10 0 0\n";

    fn pids(ps: &str) -> HashSet<u32> {
        parse_ps_output(ps).iter().map(|p| p.pid).collect()
    }

    #[test]
    fn a_new_process_counts_from_zero_and_an_ended_one_is_only_left_out() {
        let mut sampler = LoadSamplerState::default();
        let first = Some((1000, 800));
        let second = Some((2000, 1600));
        sampler.sample_cpu("s", first, pids(PS_FIRST), parse_pid_stats(STATS_FIRST));
        let (total, per_pid) =
            sampler.sample_cpu("s", second, pids(PS_SECOND), parse_pid_stats(STATS_SECOND));
        // 50 of 4100 since the last reading, and all 30 of 4300.
        assert_eq!(
            group_cpu_percent(&[4100, 4120, 4300], true, total, &per_pid),
            Some(8.0)
        );
        // Only the ended one: nothing of it could be read.
        assert_eq!(group_cpu_percent(&[4120], true, total, &per_pid), None);
    }

    #[test]
    fn a_process_that_ran_but_was_not_read_leaves_its_app_unknown() {
        let mut sampler = LoadSamplerState::default();
        let only_4100 = parse_pid_stats(STATS_FIRST.lines().next().unwrap());
        sampler.sample_cpu("s", Some((1000, 800)), pids(PS_FIRST), only_4100);
        let both = parse_pid_stats(STATS_FIRST);
        let (total, per_pid) = sampler.sample_cpu("s", Some((2000, 1600)), pids(PS_FIRST), both);
        assert_eq!(
            group_cpu_percent(&[4100, 4120], true, total, &per_pid),
            None
        );
        // With no list of the last reading, nothing is taken for new.
        sampler.sample_cpu("t", Some((1000, 800)), HashSet::new(), HashMap::new());
        let (total, per_pid) = sampler.sample_cpu(
            "t",
            Some((2000, 1600)),
            pids(PS_FIRST),
            parse_pid_stats(STATS_FIRST),
        );
        assert_eq!(group_cpu_percent(&[4100], true, total, &per_pid), None);
    }

    #[test]
    fn stats_of_several_processes_keep_their_pids_when_one_has_ended() {
        // 4101 ended between `ps` and `cat`: its line is missing. The shell plugin's `output()`
        // puts an empty line after every line; a reader that took the line after a marker got
        // that one, and every figure per app stayed unknown.
        let raw = "4100 (My (Weird) App) S 1 1 1 0 -1 4194304 100 0 0 0 120 30 0 0\n\n\
                   4102 (b) S 1 1 1 0 -1 4194304 100 0 0 0 7 1 0 0\n\n\n";
        assert_eq!(
            parse_pid_stats(raw),
            HashMap::from([(4100, 150), (4102, 8)])
        );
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
            parse_dumpsys_battery("  status: 3\n  level: 69\n  temperature: 360\n"),
            (Some(69), Some("discharging".to_string()), Some(36.0))
        );
        assert_eq!(
            parse_dumpsys_battery("  status: 2\n  level: 80\n  temperature: 380\n"),
            (Some(80), Some("charging".to_string()), Some(38.0))
        );
        assert_eq!(
            parse_dumpsys_battery("  status: 5\n  level: 100\n"),
            (Some(100), Some("full".to_string()), None)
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
            true,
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
            Some("discharging".into()),
            Some(750),
            Some(36.0),
            Some("normal".into()),
        );
        assert_eq!(sample.cpu_apps_percent, None);
        assert_eq!(sample.cpu_rest_percent, None);
        assert_eq!(sample.mem_apps_mb, Some(700.0));
        assert!(sample.memory_warning);
        assert_eq!(sample.top_memory_app.as_deref(), Some("app.a"));
        assert_eq!(sample.battery_status.as_deref(), Some("discharging"));
    }

    #[test]
    fn ended_process_is_zero_only_when_ps_ok_and_missing_dump_is_none() {
        let per_pid = HashMap::from([(10u32, Some(5.0))]);
        // Task alive in list but process ended while ps succeeded -> measured 0.
        assert_eq!(
            group_cpu_percent(&[], true, Some(20.0), &per_pid),
            Some(0.0)
        );
        // ps failed/empty -> None ("–"), never 0.
        assert_eq!(group_cpu_percent(&[], false, Some(20.0), &per_pid), None);
        // No CPU baseline yet -> None even when ps succeeded.
        assert_eq!(group_cpu_percent(&[], true, None, &per_pid), None);

        // Unreadable activity dump / missing display -> apps & rest stay None, never 0.
        let unread = build_load_sample(
            false,
            Some(40.0),
            vec![],
            Some(3.0),
            Some(265.0),
            Some(7460.0),
            Some(3000.0),
            Some(80),
            Some("charging".into()),
            Some(1200),
            Some(35.0),
            Some("normal".into()),
        );
        assert_eq!(unread.cpu_apps_percent, None);
        assert_eq!(unread.cpu_rest_percent, None);
        assert_eq!(unread.mem_apps_mb, None);
        assert_eq!(unread.mem_rest_mb, None);
    }

    #[test]
    fn duplicate_package_tasks_are_measured_once() {
        let mk = |task: u32, pkg: &str| crate::flex_adb::ParsedTask {
            task,
            package: pkg.to_string(),
            front: false,
            is_anyflex: false,
            is_home: false,
            process_name: None,
            uid: Some(10_200),
        };
        let deduped =
            dedup_tasks_by_package(vec![mk(1, "app.one"), mk(2, "app.one"), mk(3, "app.two")]);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].package, "app.one");
        assert_eq!(deduped[1].package, "app.two");
    }

    #[test]
    fn combined_fast_and_slow_probes_parse_cleanly() {
        let fast = "\
__AL_PS__
USER       UID   PID NAME
u0_a332  10332  4100 com.example.browser
__AL_SRV__
__AL_STAT__
cpu  100 0 100 800 0 0 0 0 0 0
";
        let probe = parse_fast_probe(fast);
        assert_eq!(probe.procs.unwrap().len(), 1);
        assert_eq!(probe.total_and_idle, Some((1000, 800)));

        let empty = parse_fast_probe("__AL_PS__\n__AL_SRV__\n__AL_STAT__\ncpu 1 2 3 4\n");
        assert!(empty.procs.is_none());

        let slow = "\
__AL_MEM__
MemTotal:       7639040 kB
MemAvailable:   2048000 kB
__AL_BAT__
  status: 2
  level: 74
  temperature: 345
__AL_CUR__
1500000
__AL_THM__
Thermal Status: 0
";
        let (tot, free, lvl, st, ma, temp, thm) = parse_slow_probe(slow);
        assert!((tot.unwrap() - 7460.0).abs() < 0.01);
        assert!((free.unwrap() - 2000.0).abs() < 0.01);
        assert_eq!(lvl, Some(74));
        assert_eq!(st.as_deref(), Some("charging"));
        assert_eq!(ma, Some(1500));
        assert_eq!(temp, Some(34.5));
        assert_eq!(thm.as_deref(), Some("normal"));
    }
}
