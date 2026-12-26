//! Reconnect wireless phones (SPEC-38 Part C): the rules of the window's former health check,
//! and the 15 s tick it shares with the battery alerts. Addresses, serials and names are never
//! logged.
use crate::device_identity::{
    is_auth_connect_error, is_wifi_serial, mdns_connect_instance, parse_mdns_instance_serial,
    split_wifi_serial, DeviceInfo, DeviceTransports, ReconnectResult, ReconnectTarget,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_store::StoreExt;

const TICK: Duration = Duration::from_secs(15);
const LIST_LIMIT: Duration = Duration::from_secs(30);
/// Held while adb has not answered this module's last question for the list.
static LISTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Retry delays after consecutive failed reconnects; the last value is the cap.
const BACKOFF_MS: [i64; 3] = [15_000, 30_000, 60_000];
/// Between two tries after an error.
const ERROR_DEBOUNCE_MS: i64 = 10_000;
/// Held by `reconnect_wireless`: one reconnect at a time in the whole app.
pub(crate) static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A `savedDevices` entry as far as reconnecting needs it; old entries lack fields.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Saved {
    id: Option<String>,
    hw_serial: Option<String>,
    host: Option<String>,
    port: u16,
    #[serde(rename = "lastSerial")]
    last_serial: Option<String>,
    transports: Option<DeviceTransports>,
}

impl Saved {
    /// What the window knows the entry by (`savedHardwareKey`).
    fn key(&self) -> String {
        [&self.hw_serial, &self.id, &self.host]
            .into_iter()
            .flatten()
            .find(|k| !k.is_empty())
            .cloned()
            .unwrap_or_default()
    }

    fn host(&self) -> &str {
        self.host.as_deref().unwrap_or("")
    }

    fn address(&self) -> String {
        format!("{}:{}", self.host(), self.port)
    }

    fn usb(&self) -> Option<&str> {
        let usb = self.transports.as_ref().and_then(|t| t.usb.as_deref());
        usb.filter(|s| !s.is_empty())
    }

    fn wifi(&self) -> Option<&str> {
        let wifi = self.transports.as_ref().and_then(|t| t.wifi.as_deref());
        wifi.filter(|s| !s.is_empty())
    }

    fn last(&self) -> Option<&str> {
        self.last_serial.as_deref().filter(|s| !s.is_empty())
    }

    fn hw(&self) -> Option<&str> {
        self.hw_serial.as_deref().filter(|s| !s.is_empty())
    }

    /// The listed phone this entry stands for: by hardware serial, then by transport serial,
    /// then by host (wireless ports change).
    fn find_live<'a>(&self, devices: &'a [DeviceInfo]) -> Option<&'a DeviceInfo> {
        let by = |same: &dyn Fn(&DeviceInfo) -> bool| devices.iter().find(|d| same(d));
        let prefix = format!("{}:", self.host());
        self.hw()
            .and_then(|hw| by(&|d| d.hw_serial.as_deref() == Some(hw)))
            .or_else(|| {
                let usb = self.usb()?;
                by(&|d| d.transports.usb.as_deref() == Some(usb) || d.serial == usb)
            })
            .or_else(|| {
                let last = self.last()?;
                by(&|d| d.transports.wifi.as_deref() == Some(last) || d.serial == last)
            })
            .or_else(|| {
                by(&|d| {
                    let wifi = d.transports.wifi.as_deref();
                    wifi.is_some_and(|w| w.starts_with(&prefix)) || d.serial.starts_with(&prefix)
                })
            })
    }

    /// Whether a session runs on any serial this phone is known by.
    fn in_session(&self, seen_as: &[&str], sessions: &[String]) -> bool {
        let address = self.address();
        let own = [self.last(), self.usb(), self.wifi(), Some(address.as_str())];
        sessions.iter().any(|s| {
            seen_as.contains(&s.as_str()) || own.iter().flatten().any(|o| *o == s.as_str())
        })
    }

    /// Whether an error about this adb serial is about this phone.
    fn is_named(&self, serial: &str) -> bool {
        let same_host =
            split_wifi_serial(serial).is_some_and(|(host, port)| port > 0 && host == self.host());
        let hw = mdns_connect_instance(serial).and_then(parse_mdns_instance_serial);
        self.last() == Some(serial)
            || self.wifi() == Some(serial)
            || self.address() == serial
            || same_host
            || hw.is_some_and(|hw| self.hw() == Some(hw.as_str()))
    }

    fn target(&self) -> ReconnectTarget {
        ReconnectTarget {
            hw_serial: self.hw_serial.clone(),
            host: self.host().to_string(),
            port: self.port,
        }
    }
}

/// The serial an adb "device not found/offline" error names; `None` for any other error.
fn gone_serial(message: &str) -> Option<Option<String>> {
    // Lower-casing ASCII keeps every byte position.
    let low = message.to_ascii_lowercase();
    let named = low.match_indices("device '").find_map(|(at, open)| {
        let start = at + open.len();
        let end = start + low[start..].find('\'')?;
        (end > start && low[end..].starts_with("' not found"))
            .then(|| message[start..end].to_string())
    });
    match named {
        Some(serial) => Some(Some(serial)),
        None => low.contains("device offline").then_some(None),
    }
}

/// What the window is told: `result` is `None` when a reconnect starts.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct PhoneReconnect {
    key: String,
    result: Option<ReconnectResult>,
}

/// What the rules need from the app; a fake in the tests.
pub(crate) trait Host: Send + Sync {
    fn now_ms(&self) -> i64;
    /// The saved phones that have a wireless address.
    fn saved(&self) -> Vec<Saved>;
    /// The serials a session runs on.
    fn sessions(&self) -> Vec<String>;
    /// A reconnect is running, this module's or the user's.
    fn busy(&self) -> bool;
    /// The phones as they were last listed, without asking adb. `None`: not known here.
    fn known(&self) -> Option<Vec<DeviceInfo>>;
    fn list(&self) -> impl Future<Output = Option<Vec<DeviceInfo>>> + Send;
    fn battery(&self, devices: &[DeviceInfo]) -> impl Future<Output = ()> + Send;
    fn reconnect(
        &self,
        saved: &Saved,
    ) -> impl Future<Output = Result<ReconnectResult, String>> + Send;
    fn send(&self, event: PhoneReconnect);
}

/// The saved phones with a wireless address. An entry that cannot be read is left out alone.
fn wireless_saved(stored: Option<Value>) -> Vec<Saved> {
    let Some(Value::Array(entries)) = stored else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter_map(|e| serde_json::from_value::<Saved>(e).ok())
        .filter(|s| !s.host().is_empty() && s.port > 0)
        .collect()
}

#[derive(Default)]
pub(crate) struct Monitor(Mutex<State>);

#[derive(Default)]
struct State {
    failures: HashMap<String, usize>,
    next_try: HashMap<String, i64>,
    last_error: HashMap<String, i64>,
    in_flight: HashSet<String>,
}

impl Monitor {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One try for one phone, with the window told of its start and its end.
    async fn reconnect_one<H: Host>(&self, host: &H, saved: &Saved) -> bool {
        let key = saved.key();
        if !self.state().in_flight.insert(key.clone()) {
            return false;
        }
        host.send(PhoneReconnect {
            key: key.clone(),
            result: None,
        });
        let result = host.reconnect(saved).await.unwrap_or_else(|e| {
            let status = if is_auth_connect_error(&e) {
                "needs_repair"
            } else {
                "unreachable"
            };
            ReconnectResult {
                status: status.into(),
                serial: None,
                hw_serial: saved.hw_serial.clone(),
                host: None,
                port: None,
                message: None,
            }
        });
        let back = matches!(result.status.as_str(), "already_connected" | "reconnected");
        host.send(PhoneReconnect {
            key: key.clone(),
            result: Some(result),
        });
        let mut state = self.state();
        state.in_flight.remove(&key);
        if back {
            state.failures.remove(&key);
            state.next_try.remove(&key);
        } else {
            let failures = state.failures.entry(key.clone()).or_default();
            *failures += 1;
            let wait = BACKOFF_MS[(*failures - 1).min(BACKOFF_MS.len() - 1)];
            state.next_try.insert(key, host.now_ms() + wait);
        }
        back
    }

    /// Every saved wireless phone that adb does not have, has no session and is due.
    async fn pass<H: Host>(&self, host: &H, devices: &[DeviceInfo]) {
        let saved = host.saved();
        let sessions = host.sessions();
        for phone in &saved {
            let key = phone.key();
            let live = phone.find_live(devices);
            if live.is_some_and(|d| d.state == "device") {
                let mut state = self.state();
                state.failures.remove(&key);
                state.next_try.remove(&key);
                continue;
            }
            let seen_as: Vec<&str> = live
                .into_iter()
                .flat_map(|d| {
                    let t = &d.transports;
                    [Some(&d.serial), t.usb.as_ref(), t.wifi.as_ref()]
                })
                .flatten()
                .map(String::as_str)
                .collect();
            if phone.in_session(&seen_as, &sessions) {
                continue;
            }
            if host.now_ms() < self.state().next_try.get(&key).copied().unwrap_or(0) {
                continue;
            }
            if host.busy() {
                break;
            }
            self.reconnect_one(host, phone).await;
        }
    }

    /// An adb error about `serial_hint`: true when that phone is back.
    pub(crate) async fn report<H: Host>(
        &self,
        host: &H,
        message: &str,
        serial_hint: Option<&str>,
    ) -> bool {
        let Some(named) = gone_serial(message) else {
            return false;
        };
        let Some(serial) = named.as_deref().or(serial_hint) else {
            return false;
        };
        if !is_wifi_serial(serial) {
            return false;
        }
        let saved = host.saved();
        let Some(phone) = saved.iter().find(|s| s.is_named(serial)) else {
            return false;
        };
        if phone.in_session(&[serial], &host.sessions()) {
            return false;
        }
        let now = host.now_ms();
        {
            let mut state = self.state();
            let last = state.last_error.get(&phone.key()).copied();
            if last.is_some_and(|last| now - last < ERROR_DEBOUNCE_MS) {
                return false;
            }
            state.last_error.insert(phone.key(), now);
        }
        self.reconnect_one(host, phone).await
    }
}

/// One tick. adb lists the phones once, and only for reconnecting; the battery alerts alone
/// take the last list, so a PC without a saved wireless phone starts no adb for nothing.
pub(crate) async fn tick<H: Host>(monitor: &Monitor, host: &H, battery_on: bool) {
    let reconnect = !host.busy() && !host.saved().is_empty();
    if !battery_on && !reconnect {
        return;
    }
    // An adb hiccup: the next tick tries again.
    let known = if reconnect { None } else { host.known() };
    let devices = match known {
        Some(devices) => devices,
        None => match host.list().await {
            Some(devices) => devices,
            None => return,
        },
    };
    let battery = async {
        if battery_on {
            host.battery(&devices).await;
        }
    };
    let pass = async {
        if reconnect {
            monitor.pass(host, &devices).await;
        }
    };
    tokio::join!(battery, pass);
}

struct App(AppHandle);

impl Host for App {
    fn now_ms(&self) -> i64 {
        crate::commands::now_ms()
    }

    /// Read anew each time, and never written: the window keeps this list.
    fn saved(&self) -> Vec<Saved> {
        let store = self.0.store("settings.json").ok();
        wireless_saved(store.and_then(|s| s.get("savedDevices")))
    }

    fn sessions(&self) -> Vec<String> {
        let state = self.0.state::<crate::state::AppState>();
        let mut serials = Vec::new();
        // One after the other: a phone restarting in place is in one of the two.
        if let Ok(sessions) = state.sessions.lock() {
            serials.extend(sessions.values().map(|s| s.serial.clone()));
        }
        if let Ok(restarting) = state.restarting_serials.lock() {
            serials.extend(restarting.keys().cloned());
        }
        let camera = self.0.state::<crate::vcam::VcamState>();
        serials.extend(camera.active_session_info().map(|s| s.serial));
        serials
    }

    fn busy(&self) -> bool {
        ONE_AT_A_TIME.try_lock().is_err()
    }

    fn known(&self) -> Option<Vec<DeviceInfo>> {
        crate::phone_link::known_devices(&self.0)
    }

    async fn list(&self) -> Option<Vec<DeviceInfo>> {
        // With the phone link up, a change in what adb lists sends `phone-link-changed`,
        // and the window lists again.
        // An adb that never answers must not end the ticks, nor get one more process per
        // tick: the question goes on by itself, and none is asked beside it.
        let one = LISTING.try_lock().ok()?;
        let app = self.0.clone();
        let list = tauri::async_runtime::spawn(async move {
            let _one = one;
            crate::commands::list_devices(app).await.ok()
        });
        tokio::time::timeout(LIST_LIMIT, list).await.ok()?.ok()?
    }

    async fn battery(&self, devices: &[DeviceInfo]) {
        crate::battery_alert::over_adb(&self.0, devices).await;
    }

    async fn reconnect(&self, saved: &Saved) -> Result<ReconnectResult, String> {
        crate::commands::reconnect_wireless(self.0.clone(), saved.target()).await
    }

    fn send(&self, event: PhoneReconnect) {
        let _ = self.0.emit("phone-reconnect", event);
    }
}

/// An adb action of the window failed: reconnect that phone if its transport is gone.
#[tauri::command]
pub(crate) async fn report_device_error(
    app: AppHandle,
    message: String,
    serial_hint: Option<String>,
) -> Result<bool, String> {
    let monitor = app.state::<Monitor>();
    let host = App(app.clone());
    Ok(monitor
        .report(&host, &message, serial_hint.as_deref())
        .await)
}

pub(crate) fn start(app: &AppHandle) {
    app.manage(Monitor::default());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut ticks = tokio::time::interval(TICK);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let host = App(app.clone());
        // The first tick is at once, and the window lists and reconnects while it loads.
        ticks.tick().await;
        loop {
            ticks.tick().await;
            let battery_on = crate::battery_alert::enabled(&app);
            let monitor = app.state::<Monitor>();
            tick(&monitor, &host, battery_on).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;
    use tokio::sync::Notify;

    const ENDPOINT: &str = "192.168.0.175:37317";
    const GONE: &str = "adb.exe: device '192.168.0.175:37317' not found";

    fn migrated() -> Value {
        json!({ "id": "HW1", "hw_serial": "HW1", "label": "Phone", "host": "192.168.0.175",
            "port": 37317, "lastSerial": ENDPOINT,
            "transports": { "usb": null, "wifi": ENDPOINT } })
    }

    fn live(state: &str) -> DeviceInfo {
        DeviceInfo {
            serial: ENDPOINT.into(),
            hw_serial: Some("HW1".into()),
            state: state.into(),
            transports: DeviceTransports {
                usb: None,
                wifi: Some(ENDPOINT.into()),
            },
            ..Default::default()
        }
    }

    fn result(status: &str) -> ReconnectResult {
        ReconnectResult {
            status: status.into(),
            serial: None,
            hw_serial: Some("HW1".into()),
            host: None,
            port: None,
            message: None,
        }
    }

    #[derive(Default)]
    struct World {
        now: i64,
        stored: Vec<Value>,
        devices: Vec<DeviceInfo>,
        /// The last list is known without asking adb.
        known: bool,
        sessions: Vec<String>,
        busy: bool,
        /// What every reconnect answers; unset means refused.
        answer: Option<Result<ReconnectResult, String>>,
        lists: usize,
        batteries: usize,
        asked: Vec<Saved>,
        sent: Vec<(String, Option<String>)>,
        /// A reconnect waits for this before it answers.
        hold: Option<Arc<Notify>>,
        /// The user starts a reconnect of their own while the first of ours runs.
        busy_after_first: bool,
    }

    struct Fake(Mutex<World>);

    impl Fake {
        fn new() -> Self {
            Fake(Mutex::new(World {
                now: 1_000_000,
                stored: vec![migrated()],
                devices: vec![live("device")],
                ..Default::default()
            }))
        }
        fn set<T>(&self, change: impl FnOnce(&mut World) -> T) -> T {
            change(&mut self.0.lock().unwrap())
        }
        fn asked(&self) -> usize {
            self.set(|w| w.asked.len())
        }
    }

    impl Host for Fake {
        fn now_ms(&self) -> i64 {
            self.set(|w| w.now)
        }
        fn saved(&self) -> Vec<Saved> {
            wireless_saved(Some(Value::Array(self.set(|w| w.stored.clone()))))
        }
        fn sessions(&self) -> Vec<String> {
            self.set(|w| w.sessions.clone())
        }
        fn busy(&self) -> bool {
            self.set(|w| w.busy)
        }
        fn known(&self) -> Option<Vec<DeviceInfo>> {
            self.set(|w| w.known.then(|| w.devices.clone()))
        }
        async fn list(&self) -> Option<Vec<DeviceInfo>> {
            Some(self.set(|w| {
                w.lists += 1;
                w.devices.clone()
            }))
        }
        async fn battery(&self, _: &[DeviceInfo]) {
            self.set(|w| w.batteries += 1);
        }
        async fn reconnect(&self, saved: &Saved) -> Result<ReconnectResult, String> {
            let hold = self.set(|w| {
                w.asked.push(saved.clone());
                w.busy |= w.busy_after_first;
                w.hold.clone()
            });
            if let Some(hold) = hold {
                hold.notified().await;
            }
            self.set(|w| w.answer.clone())
                .unwrap_or_else(|| Ok(result("needs_repair")))
        }
        fn send(&self, event: PhoneReconnect) {
            self.set(|w| w.sent.push((event.key, event.result.map(|r| r.status))));
        }
    }

    async fn run(monitor: &Monitor, host: &Fake) {
        tick(monitor, host, false).await;
    }

    #[test]
    fn saved_entries_of_every_shape_are_read_one_by_one() {
        let stored = json!([
            migrated(),
            // Address only, as old versions stored it.
            { "id": "10.0.0.2", "label": "Old", "host": "10.0.0.2", "port": 5555 },
            { "id": "10.0.0.3", "hw_serial": null, "host": "10.0.0.3", "port": 5555,
              "lastSerial": "10.0.0.3:5555", "transports": null },
            // USB only: no address, so not wireless.
            { "id": "USB1", "hw_serial": "USB1", "host": "", "port": 0, "lastSerial": "USB1" },
            { "id": "broken", "host": 7, "port": "x" },
            "nonsense",
        ]);
        let keys: Vec<String> = wireless_saved(Some(stored))
            .iter()
            .map(Saved::key)
            .collect();
        assert_eq!(keys, ["HW1", "10.0.0.2", "10.0.0.3"]);
        assert!(wireless_saved(None).is_empty());
        assert!(wireless_saved(Some(json!({}))).is_empty());
    }

    #[tokio::test]
    async fn a_present_phone_is_left_alone() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        run(&monitor, &host).await;
        assert_eq!(
            host.set(|w| (w.lists, w.asked.len(), w.batteries)),
            (1, 0, 0)
        );
    }

    #[tokio::test]
    async fn a_missing_phone_is_reconnected_and_the_window_told_both_ways() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| {
            w.devices.clear();
            w.answer = Some(Ok(result("reconnected")));
        });
        run(&monitor, &host).await;
        assert_eq!(host.asked(), 1);
        assert_eq!(
            host.set(|w| w.sent.clone()),
            [
                ("HW1".to_string(), None),
                ("HW1".to_string(), Some("reconnected".to_string()))
            ]
        );
    }

    #[tokio::test]
    async fn an_entry_that_is_listed_but_not_ready_is_reconnected() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.devices = vec![live("offline")]);
        run(&monitor, &host).await;
        assert_eq!(host.asked(), 1);
    }

    #[tokio::test]
    async fn an_old_address_only_entry_matches_the_live_phone_by_host() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| {
            w.stored = vec![json!({ "id": "192.168.0.175", "host": "192.168.0.175", "port": 5555 })]
        });
        run(&monitor, &host).await;
        assert_eq!(host.set(|w| (w.lists, w.asked.len())), (1, 0));
    }

    #[tokio::test]
    async fn an_error_answer_still_ends_with_a_result() {
        for (error, status) in [
            ("failed to authenticate to x", "needs_repair"),
            ("adb devices failed", "unreachable"),
        ] {
            let (monitor, host) = (Monitor::default(), Fake::new());
            host.set(|w| {
                w.devices.clear();
                w.answer = Some(Err(error.into()));
            });
            run(&monitor, &host).await;
            assert_eq!(host.set(|w| w.sent[1].1.clone()), Some(status.to_string()));
        }
    }

    #[tokio::test]
    async fn no_reconnect_while_a_session_of_the_phone_runs() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| {
            w.devices.clear();
            w.sessions = vec![ENDPOINT.into()];
        });
        run(&monitor, &host).await;
        assert_eq!(host.set(|w| (w.lists, w.asked.len())), (1, 0));
    }

    #[tokio::test]
    async fn backs_off_15_30_60_seconds_then_stays_at_60() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.devices.clear());
        run(&monitor, &host).await;
        let mut count = 1;
        assert_eq!(host.asked(), count);
        for wait in [15_000, 30_000, 60_000, 60_000] {
            host.set(|w| w.now += wait - 1_000);
            run(&monitor, &host).await;
            assert_eq!(host.asked(), count, "too early after {wait}");
            host.set(|w| w.now += 1_000);
            run(&monitor, &host).await;
            count += 1;
            assert_eq!(host.asked(), count, "due after {wait}");
        }
    }

    #[tokio::test]
    async fn a_phone_that_is_seen_again_starts_the_back_off_anew() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.devices.clear());
        run(&monitor, &host).await;
        host.set(|w| w.devices = vec![live("device")]);
        run(&monitor, &host).await;
        host.set(|w| w.devices.clear());
        run(&monitor, &host).await;
        assert_eq!(host.asked(), 2);
    }

    #[tokio::test]
    async fn nothing_is_listed_while_busy_or_without_a_saved_wireless_phone() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.busy = true);
        run(&monitor, &host).await;
        host.set(|w| {
            w.busy = false;
            w.stored.clear();
        });
        run(&monitor, &host).await;
        assert_eq!(host.set(|w| w.lists), 0);
    }

    #[tokio::test]
    async fn the_battery_and_the_reconnect_share_one_list() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.devices.clear());
        tick(&monitor, &host, true).await;
        assert_eq!(
            host.set(|w| (w.lists, w.batteries, w.asked.len())),
            (1, 1, 1)
        );
        // The battery alerts do not wait for a saved phone or a free adb.
        host.set(|w| w.busy = true);
        tick(&monitor, &host, true).await;
        assert_eq!(
            host.set(|w| (w.lists, w.batteries, w.asked.len())),
            (2, 2, 1)
        );
    }

    #[tokio::test]
    async fn the_battery_alone_takes_the_last_list() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| {
            w.known = true;
            w.stored.clear();
        });
        tick(&monitor, &host, true).await;
        assert_eq!(host.set(|w| (w.lists, w.batteries)), (0, 1));
    }

    #[tokio::test]
    async fn reconnecting_asks_adb_even_with_a_last_list() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.known = true);
        tick(&monitor, &host, true).await;
        assert_eq!(host.set(|w| (w.lists, w.batteries)), (1, 1));
    }

    #[tokio::test]
    async fn the_pass_stops_when_the_user_starts_a_reconnect() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| {
            w.devices.clear();
            w.stored
                .push(json!({ "id": "HW2", "hw_serial": "HW2", "host": "10.0.0.2", "port": 5555 }));
            w.busy_after_first = true;
        });
        run(&monitor, &host).await;
        assert_eq!(host.asked(), 1);
    }

    #[test]
    fn a_gone_transport_is_recognised() {
        assert_eq!(gone_serial(GONE), Some(Some(ENDPOINT.to_string())));
        assert_eq!(gone_serial("error: Device Offline"), Some(None));
        assert_eq!(gone_serial("permission denied"), None);
        assert_eq!(gone_serial("device 'x' is busy"), None);
    }

    #[tokio::test]
    async fn an_error_reconnects_once_per_10_seconds() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.answer = Some(Ok(result("already_connected"))));
        assert!(monitor.report(&host, GONE, None).await);
        assert!(!monitor.report(&host, GONE, None).await);
        assert_eq!(host.asked(), 1);
        host.set(|w| w.now += 10_000);
        assert!(monitor.report(&host, GONE, None).await);
        assert_eq!(host.asked(), 2);
    }

    #[tokio::test]
    async fn the_hint_names_the_offline_phone_and_other_errors_are_ignored() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.answer = Some(Ok(result("reconnected"))));
        assert!(!monitor.report(&host, "boom", Some(ENDPOINT)).await);
        assert!(
            monitor
                .report(&host, "device offline", Some(ENDPOINT))
                .await
        );
    }

    #[tokio::test]
    async fn a_gone_service_name_finds_the_saved_phone_by_its_hardware_serial() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        host.set(|w| w.answer = Some(Ok(result("reconnected"))));
        let gone = |hw: &str| format!("device 'adb-{hw}-abc123._adb-tls-connect._tcp' not found");
        assert!(!monitor.report(&host, &gone("OTHER"), None).await);
        assert!(monitor.report(&host, &gone("HW1"), None).await);
        assert_eq!(host.set(|w| w.asked[0].key()), "HW1");
    }

    #[tokio::test]
    async fn unknown_and_usb_serials_and_phones_in_a_session_are_ignored() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        assert!(
            !monitor
                .report(&host, "device 'ABC123' not found", None)
                .await
        );
        assert!(
            !monitor
                .report(&host, "device '10.0.0.9:5555' not found", None)
                .await
        );
        host.set(|w| w.sessions = vec![ENDPOINT.into()]);
        assert!(!monitor.report(&host, GONE, None).await);
        assert_eq!(host.asked(), 0);
    }

    #[tokio::test]
    async fn a_phone_already_being_reconnected_is_not_asked_twice() {
        let (monitor, host) = (Monitor::default(), Fake::new());
        let hold = Arc::new(Notify::new());
        host.set(|w| {
            w.devices.clear();
            w.hold = Some(hold.clone());
        });
        tokio::join!(run(&monitor, &host), async {
            tokio::task::yield_now().await;
            let answered = monitor.report(&host, GONE, None);
            hold.notify_one();
            assert!(!answered.await);
        });
        assert_eq!(host.asked(), 1);
    }
}
