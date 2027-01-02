//! The taskbar's and the load panel's commands through the phone helper (SPEC-45 §8): the second
//! `FlexControl`. The phone reads its dumps itself and answers in JSON, and what SPEC-47 §2 asks
//! of a switch and a close is done there, against the last list it answered.

use super::flex;
use super::screen::{flex_label, FlexState, Screens, FLEX_PREFIX};
use crate::flex_control::{
    AllAppsOutcome, FlexAppLoad, FlexControl, FlexError, FlexFuture, FlexLoadSample, FlexTask,
};
use crate::flex_load::build_load_sample;
use anyleap_proto::transfer::TransferAnswer;
use anyleap_proto::video::{is_package, FlexAct};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

/// More tasks or apps than this is no answer of the helper's.
const MAX_APPS: usize = 64;
/// No list is asked for the follow of a turn when one was asked for within this.
const LIST_APART_MS: u64 = 3_000;
/// 1 TB in MB: no phone has more memory.
const MAX_MEMORY_MB: f64 = 1024.0 * 1024.0;

/// What the PC keeps of one Flex between its commands; it goes with the Flex.
#[derive(Default)]
pub(crate) struct Seen {
    /// The last list answered, told again while the phone is busy with the next one.
    tasks: Vec<FlexTask>,
    /// Who was on top at that list; `None`: not read.
    top: Option<String>,
    /// When a list was last asked for, in the Flex's milliseconds.
    listed_ms: Option<u64>,
    slow: Slow,
}

/// The figures a reading without memory takes from the one before, as over `adb`.
#[derive(Default, Debug)]
struct Slow {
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

#[derive(Deserialize)]
struct ListReply {
    tasks: Vec<FlexTask>,
    top: Option<String>,
}

#[derive(Deserialize)]
struct OpenedReply {
    opened: bool,
}

#[derive(Deserialize)]
struct DoneReply {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoadReply {
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    tasks_known: bool,
    cpu_total: Option<f64>,
    #[serde(default)]
    apps: Vec<AppReply>,
    anyleap_cpu: Option<f64>,
    slow: Option<SlowReply>,
}

#[derive(Deserialize)]
struct AppReply {
    package: String,
    cpu: Option<f64>,
    mem: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SlowReply {
    mem_total: Option<f64>,
    mem_free: Option<f64>,
    anyleap_mem: Option<f64>,
    battery_level: Option<u8>,
    battery_status: Option<String>,
    battery_ma: Option<i32>,
    temp: Option<f64>,
    thermal: Option<String>,
}

fn unavailable(text: &str) -> FlexError {
    FlexError::Unavailable(text.into())
}

fn unreadable() -> FlexError {
    unavailable("The phone's answer could not be read.")
}

const FAILED: &str = "The phone could not do that.";

/// What the phone answered: the JSON of a command, or the word for why there is none.
fn read<T: DeserializeOwned>(said: Result<Vec<u8>, TransferAnswer>) -> Result<T, FlexError> {
    let bytes = said.map_err(|why| match why {
        TransferAnswer::Gone => FlexError::SessionNotFound,
        TransferAnswer::NotAllowed => {
            unavailable("The phone did not allow it. Check May control this phone for this PC.")
        }
        TransferAnswer::Busy => unavailable("The phone is still busy with the last one."),
        _ => unavailable(FAILED),
    })?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    if let Some(word) = value.get("error").and_then(|w| w.as_str()) {
        return Err(match word {
            "gone" => FlexError::TaskGone,
            "changed" => FlexError::TaskChanged,
            "refused" => FlexError::CloseRefused,
            "home" => FlexError::HomeUnavailable,
            "unavailable" => FlexError::DisplayNotReady,
            _ => unavailable(FAILED),
        });
    }
    serde_json::from_value(value).map_err(|_| unreadable())
}

fn checked(mut reply: ListReply) -> Result<ListReply, FlexError> {
    if reply.tasks.len() > MAX_APPS || !reply.tasks.iter().all(|t| is_package(&t.package)) {
        return Err(unreadable());
    }
    reply.top = reply.top.filter(|top| top.is_empty() || is_package(top));
    Ok(reply)
}

fn within(value: Option<f64>, from: f64, to: f64) -> Option<f64> {
    value.filter(|v| (from..=to).contains(v))
}

/// A share of all cores.
fn percent(value: Option<f64>) -> Option<f64> {
    within(value, 0.0, f64::MAX).map(|v| v.min(100.0))
}

fn mb(value: Option<f64>) -> Option<f64> {
    within(value, 0.0, MAX_MEMORY_MB)
}

fn one_of(value: Option<String>, words: &[&str]) -> Option<String> {
    value.filter(|v| words.contains(&v.as_str()))
}

/// The load sample of the phone's figures, by the sums of `flex_load.rs`.
fn sample(reply: LoadReply, slow: &mut Slow) -> Result<FlexLoadSample, FlexError> {
    if reply.paused {
        return Err(FlexError::Paused);
    }
    if reply.apps.len() > MAX_APPS || !reply.apps.iter().all(|a| is_package(&a.package)) {
        return Err(unreadable());
    }
    if let Some(read) = reply.slow {
        *slow = Slow {
            mem_total_mb: mb(read.mem_total),
            mem_free_mb: mb(read.mem_free),
            anyleap_mem_mb: mb(read.anyleap_mem),
            app_mem_mb: reply
                .apps
                .iter()
                .map(|a| (a.package.clone(), mb(a.mem)))
                .collect(),
            battery_level: read.battery_level.filter(|&level| level <= 100),
            battery_status: one_of(read.battery_status, &["charging", "discharging", "full"]),
            battery_current_ma: read.battery_ma.filter(|ma| (0..=20_000).contains(ma)),
            temperature_c: within(read.temp, -40.0, 150.0),
            thermal_status: one_of(
                read.thermal,
                &[
                    "normal",
                    "light",
                    "moderate",
                    "severe",
                    "critical",
                    "emergency",
                    "shutdown",
                ],
            ),
        };
    }
    let apps = reply
        .apps
        .into_iter()
        .map(|a| FlexAppLoad {
            cpu_percent: percent(a.cpu),
            mem_mb: slow.app_mem_mb.get(&a.package).copied().flatten(),
            package: a.package,
        })
        .collect();
    Ok(build_load_sample(
        reply.tasks_known,
        percent(reply.cpu_total),
        apps,
        percent(reply.anyleap_cpu),
        slow.anyleap_mem_mb,
        slow.mem_total_mb,
        slow.mem_free_mb,
        slow.battery_level,
        slow.battery_status.clone(),
        slow.battery_current_ma,
        slow.temperature_c,
        slow.thermal_status.clone(),
    ))
}

fn flex_of(app: &AppHandle, device_id: &str) -> Result<Arc<FlexState>, FlexError> {
    app.state::<Screens>()
        .flex(&flex_label(device_id))
        .ok_or(FlexError::SessionNotFound)
}

/// What the phone answered to `act` for this window's Flex.
async fn ask(
    app: &AppHandle,
    device_id: &str,
    flex: &Arc<FlexState>,
    act: FlexAct,
) -> Result<Result<Vec<u8>, TransferAnswer>, FlexError> {
    let server = super::state(app)
        .ok()
        .and_then(|link| link.server())
        .ok_or_else(|| unavailable("The phone is not connected."))?;
    let said = server
        .flex_read(device_id, flex.number, act)
        .await
        .map_err(FlexError::Unavailable)?;
    // Nothing is told of a Flex that another has replaced meanwhile.
    if !Arc::ptr_eq(&flex_of(app, device_id)?, flex) {
        return Err(FlexError::SessionNotFound);
    }
    Ok(said)
}

async fn list(app: &AppHandle, device_id: &str) -> Result<Vec<FlexTask>, FlexError> {
    let flex = flex_of(app, device_id)?;
    flex.seen.lock().unwrap().listed_ms = Some(flex::now_ms(&flex));
    let said = ask(app, device_id, &flex, FlexAct::Tasks {}).await?;
    if matches!(said, Err(TransferAnswer::Busy)) {
        return Ok(flex.seen.lock().unwrap().tasks.clone());
    }
    let reply = read::<ListReply>(said).and_then(checked);
    let mut seen = flex.seen.lock().unwrap();
    match reply {
        Ok(reply) => {
            seen.tasks = reply.tasks.clone();
            seen.top = reply.top;
            Ok(reply.tasks)
        }
        Err(e) => {
            seen.top = None;
            Err(e)
        }
    }
}

fn recent(listed_ms: Option<u64>, now_ms: u64) -> bool {
    listed_ms.is_some_and(|at| now_ms.saturating_sub(at) < LIST_APART_MS)
}

/// Who is on top of this Flex, for the follow of a turn (SPEC-47 §1). A list asked for within the
/// last 3 s answers, so the follow adds at most one reading in that time; else one is asked for.
pub(crate) async fn top_app(app: &AppHandle, device_id: &str) -> Option<String> {
    let flex = flex_of(app, device_id).ok()?;
    let listed = flex.seen.lock().unwrap().listed_ms;
    if !recent(listed, flex::now_ms(&flex)) {
        let _ = list(app, device_id).await;
    }
    let top = flex.seen.lock().unwrap().top.clone();
    top
}

/// Whether `session_id` names a Flex window of this way, and not a session over `adb`.
pub(crate) fn handles(session_id: &str) -> bool {
    session_id.starts_with(FLEX_PREFIX)
}

fn device(session_id: &str) -> Result<&str, FlexError> {
    session_id
        .strip_prefix(FLEX_PREFIX)
        .ok_or(FlexError::SessionNotFound)
}

/// The session id is the Flex window's label.
pub(crate) struct LinkFlexControl {
    app: AppHandle,
}

impl LinkFlexControl {
    pub(crate) fn new(app: AppHandle) -> Self {
        Self { app }
    }

    async fn act<T: DeserializeOwned>(
        &self,
        session_id: &str,
        act: FlexAct,
    ) -> Result<(Arc<FlexState>, T), FlexError> {
        let device_id = device(session_id)?;
        let flex = flex_of(&self.app, device_id)?;
        let said = ask(&self.app, device_id, &flex, act).await?;
        Ok((flex, read(said)?))
    }
}

impl FlexControl for LinkFlexControl {
    fn list_tasks<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, Vec<FlexTask>> {
        Box::pin(async move { list(&self.app, device(session_id)?).await })
    }

    fn switch_task<'a>(&'a self, session_id: &'a str, task: u32) -> FlexFuture<'a, ()> {
        Box::pin(async move {
            self.act::<DoneReply>(session_id, FlexAct::Switch { task })
                .await
                .map(|_| ())
        })
    }

    fn close_task<'a>(&'a self, session_id: &'a str, task: u32) -> FlexFuture<'a, Vec<FlexTask>> {
        Box::pin(async move {
            let (flex, reply) = self
                .act::<ListReply>(session_id, FlexAct::Close { task })
                .await?;
            let reply = checked(reply)?;
            let mut seen = flex.seen.lock().unwrap();
            seen.tasks = reply.tasks.clone();
            seen.top = reply.top;
            Ok(reply.tasks)
        })
    }

    fn home<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, ()> {
        Box::pin(async move { flex::home(&self.app, device(session_id)?).await })
    }

    fn all_apps<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, AllAppsOutcome> {
        Box::pin(async move {
            let (_, reply) = self
                .act::<OpenedReply>(session_id, FlexAct::AllApps {})
                .await?;
            Ok(if reply.opened {
                AllAppsOutcome::Opened
            } else {
                AllAppsOutcome::OpenPhoneApps
            })
        })
    }

    fn load<'a>(
        &'a self,
        session_id: &'a str,
        include_memory: bool,
    ) -> FlexFuture<'a, FlexLoadSample> {
        Box::pin(async move {
            let act = FlexAct::Load {
                memory: include_memory,
            };
            let (flex, reply) = self.act::<LoadReply>(session_id, act).await?;
            let mut seen = flex.seen.lock().unwrap();
            sample(reply, &mut seen.slow)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said<T: DeserializeOwned>(text: &str) -> Result<T, FlexError> {
        read(Ok(text.as_bytes().to_vec()))
    }

    /// The texts are those the Companion's `FlexTasksTest` and `FlexLoadTest` write.
    #[test]
    fn the_answers_of_the_phone_are_read() {
        let list = said::<ListReply>(
            r#"{"tasks":[{"task":20,"package":"com.real.notes","front":false},{"task":25,"package":"com.real.browser","front":true}],"top":"com.real.browser"}"#,
        )
        .and_then(checked)
        .unwrap();
        assert_eq!(list.tasks.len(), 2);
        assert_eq!(list.tasks[1].task, 25);
        assert!(list.tasks[1].front);
        assert_eq!(list.top.as_deref(), Some("com.real.browser"));
        let empty = said::<ListReply>(r#"{"tasks":[]}"#).unwrap();
        assert_eq!((empty.tasks.len(), empty.top), (0, None));

        let load = said::<LoadReply>(
            r#"{"tasksKnown":true,"cpuTotal":20.0,"apps":[{"package":"app.a","cpu":8.0,"mem":500.5},{"package":"app.b","cpu":null,"mem":null}],"anyleapCpu":3.0,"slow":{"memTotal":7460.0,"memFree":800.0,"anyleapMem":265.0,"batteryLevel":69,"batteryStatus":"discharging","batteryMa":750,"temp":36.0,"thermal":"normal"}}"#,
        )
        .unwrap();
        let mut slow = Slow::default();
        let full = sample(load, &mut slow).unwrap();
        assert_eq!(full.cpu_total_percent, Some(20.0));
        assert_eq!(full.cpu_apps_percent, None);
        assert_eq!(full.apps[0].mem_mb, Some(500.5));
        assert_eq!(full.apps[1].cpu_percent, None);
        assert_eq!(full.battery_status.as_deref(), Some("discharging"));
        assert_eq!(full.thermal_status.as_deref(), Some("normal"));
        assert!(full.memory_warning);

        // A reading without memory keeps the slow figures of the one before.
        let quick = said::<LoadReply>(
            r#"{"tasksKnown":true,"cpuTotal":10.0,"apps":[{"package":"app.a","cpu":1.0}],"anyleapCpu":2.0}"#,
        )
        .unwrap();
        let next = sample(quick, &mut slow).unwrap();
        assert_eq!(next.apps[0].mem_mb, Some(500.5));
        assert_eq!(next.mem_total_mb, Some(7460.0));
        assert_eq!(next.cpu_rest_percent, Some(7.0));
    }

    #[test]
    fn a_refusal_and_a_paused_phone_say_why() {
        for (word, error) in [
            ("gone", FlexError::TaskGone),
            ("changed", FlexError::TaskChanged),
            ("refused", FlexError::CloseRefused),
            ("home", FlexError::HomeUnavailable),
            ("unavailable", FlexError::DisplayNotReady),
        ] {
            let text = format!(r#"{{"error":"{word}"}}"#);
            assert_eq!(said::<DoneReply>(&text).err(), Some(error), "{word}");
        }
        assert!(said::<DoneReply>("{}").is_ok());
        assert_eq!(
            read::<DoneReply>(Err(TransferAnswer::Gone)).err(),
            Some(FlexError::SessionNotFound)
        );
        let paused = said::<LoadReply>(r#"{"paused":true}"#).unwrap();
        assert_eq!(sample(paused, &mut Slow::default()), Err(FlexError::Paused));
    }

    #[test]
    fn what_no_helper_writes_is_refused_or_unknown() {
        let shell = r#"{"tasks":[{"task":1,"package":"a;id","front":true}]}"#;
        assert!(said::<ListReply>(shell).and_then(checked).is_err());
        let one = r#"{"task":1,"package":"a.b","front":false}"#;
        let many = format!(r#"{{"tasks":[{}]}}"#, vec![one; MAX_APPS + 1].join(","));
        assert!(said::<ListReply>(&many).and_then(checked).is_err());
        assert!(said::<ListReply>("not json").is_err());

        let wild = said::<LoadReply>(
            r#"{"tasksKnown":true,"cpuTotal":-1,"apps":[],"slow":{"memTotal":1e30,"batteryStatus":"<b>","temp":900,"batteryMa":-5}}"#,
        )
        .unwrap();
        let read = sample(wild, &mut Slow::default()).unwrap();
        assert_eq!(read.cpu_total_percent, None);
        assert_eq!(read.mem_total_mb, None);
        assert_eq!(read.battery_status, None);
        assert_eq!(read.temperature_c, None);
        assert_eq!(read.battery_current_ma, None);
    }

    #[test]
    fn a_window_of_this_way_is_told_from_a_session_over_adb() {
        assert!(handles("flexlink-abc"));
        assert_eq!(device("flexlink-abc"), Ok("abc"));
        assert!(!handles("s-123"));
    }

    #[test]
    fn the_follow_asks_at_most_one_list_in_three_seconds() {
        assert!(!recent(None, 10_000));
        assert!(recent(Some(10_000), 12_999));
        assert!(!recent(Some(10_000), 13_000));
    }
}
