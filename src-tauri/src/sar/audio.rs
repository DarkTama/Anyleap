//! Windows side of the SAR host (SPEC-49): probing, default-output snapshot and
//! restore, the endpoint appear wait, local replay and the period loop.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{IUnknown, Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_Device_DeviceDesc, PKEY_Device_FriendlyName,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateWaitableTimerExW,
    SetWaitableTimer, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS,
};

use super::driver;
use super::proto::*;
use super::{EndpointRequest, SarStatus};

/// SAR's own endpoint property: the `id` the host gave (A.10).
const PKEY_SAR_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xF4B15B6F_8C3F_48B6_A115_42FDE19EF05B),
    pid: 0,
};

/// The three default render roles in `defaults_to_restore` order.
const ROLES: [(&str, ERole); 3] = [
    ("console", eConsole),
    ("multimedia", eMultimedia),
    ("communications", eCommunications),
];

/// `IPolicyConfig` client class (undocumented, Windows 7+).
const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
/// `IID_IPolicyConfig`: vtable slot 13 is `SetDefaultEndpoint`.
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xF8679F50_850A_41CF_9C72_430F290290C8);
/// `IID_IPolicyConfigVista`: vtable slot 12 is `SetDefaultEndpoint`.
const IID_IPOLICY_CONFIG_VISTA: GUID = GUID::from_u128(0x568B9108_44BF_40B4_9006_86AFE5B5A620);

#[allow(dead_code)]
#[repr(C)]
struct PolicyConfigVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_mix_format: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut *mut c_void) -> HRESULT,
    get_device_format:
        unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *mut *mut c_void) -> HRESULT,
    reset_device_format: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    set_device_format:
        unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void, *mut c_void) -> HRESULT,
    get_processing_period:
        unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *mut i64, *mut i64) -> HRESULT,
    set_processing_period: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut i64) -> HRESULT,
    get_share_mode: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT,
    set_share_mode: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT,
    get_property_value:
        unsafe extern "system" fn(*mut c_void, PCWSTR, *const c_void, *mut c_void) -> HRESULT,
    set_property_value:
        unsafe extern "system" fn(*mut c_void, PCWSTR, *const c_void, *const c_void) -> HRESULT,
    set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
    set_endpoint_visibility: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
}

/// `IPolicyConfigVista`: same layout without `ResetDeviceFormat`, so
/// `SetDefaultEndpoint` sits at slot 12.
#[allow(dead_code)]
#[repr(C)]
struct PolicyConfigVistaVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_mix_format: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut *mut c_void) -> HRESULT,
    get_device_format:
        unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *mut *mut c_void) -> HRESULT,
    set_device_format:
        unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void, *mut c_void) -> HRESULT,
    get_processing_period:
        unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *mut i64, *mut i64) -> HRESULT,
    set_processing_period: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut i64) -> HRESULT,
    get_share_mode: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT,
    set_share_mode: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT,
    get_property_value:
        unsafe extern "system" fn(*mut c_void, PCWSTR, *const c_void, *mut c_void) -> HRESULT,
    set_property_value:
        unsafe extern "system" fn(*mut c_void, PCWSTR, *const c_void, *const c_void) -> HRESULT,
    set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
    set_endpoint_visibility: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
}

/// Queries `iid` from `unknown`. The returned `IUnknown` owns the queried
/// reference (it calls `Release` on drop); `None` when the object lacks it.
unsafe fn query_policy_config(unknown: &IUnknown, iid: GUID) -> Option<IUnknown> {
    let mut raw: *mut c_void = std::ptr::null_mut();
    let hr = unknown.query(&iid, &mut raw);
    if hr.is_err() || raw.is_null() {
        return None;
    }
    Some(IUnknown::from_raw(raw))
}

struct ComGuard(bool);

impl ComGuard {
    unsafe fn init() -> Self {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

struct MmcssGuard(HANDLE);

impl MmcssGuard {
    unsafe fn pro_audio() -> Option<Self> {
        let mut task = 0u32;
        AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut task)
            .ok()
            .map(Self)
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
        }
    }
}

struct TimerHandle(HANDLE);

impl Drop for TimerHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

static LOGGED: AtomicBool = AtomicBool::new(false);

fn log_once(message: &str) {
    if !LOGGED.swap(true, Ordering::AcqRel) {
        crate::kvm::debug_log::note(|| message.to_string());
    }
}

fn qpc() -> i64 {
    let mut now = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut now) };
    now
}

fn qpc_frequency() -> i64 {
    let mut frequency = 0;
    let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
    frequency.max(1)
}

#[derive(Clone, Debug)]
struct AudioEndpoint {
    id: String,
    description: String,
    sar_id: String,
}

fn id_of(device: &IMMDevice) -> Option<String> {
    unsafe {
        let raw = device.GetId().ok()?;
        let id = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0.cast_const().cast()));
        Some(id)
    }
}

/// Finds one present SAR control interface path.
fn interface_path() -> Result<String, String> {
    let paths = driver::find_interfaces()?;
    paths
        .into_iter()
        .next()
        .ok_or_else(|| "Synchronous Audio Router is not installed.".to_string())
}

/// `{ installed, accessible }`: the control interface is present and can be
/// opened for read/write by this process. Never panics, logs nothing.
pub fn probe() -> SarStatus {
    let paths = match driver::find_interfaces() {
        Ok(paths) if !paths.is_empty() => paths,
        _ => {
            return SarStatus {
                installed: false,
                accessible: false,
            }
        }
    };
    let accessible = paths.iter().any(|path| match driver::open(path) {
        Ok(handle) => {
            let _ = unsafe { CloseHandle(handle) };
            true
        }
        Err(_) => false,
    });
    SarStatus {
        installed: true,
        accessible,
    }
}

/// Reads `PKEY_SAR_ID` from a device: empty for a physical endpoint, the
/// host-assigned id for a SAR virtual one.
unsafe fn sar_id_of(device: &IMMDevice) -> String {
    let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
        return String::new();
    };
    match store.GetValue(&PKEY_SAR_ID) {
        Ok(value) => value.to_string(),
        Err(_) => String::new(),
    }
}

unsafe fn active_endpoints() -> Vec<AudioEndpoint> {
    let Ok(enumerator) =
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
    else {
        return Vec::new();
    };
    let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
        return Vec::new();
    };
    let count = collection.GetCount().unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..count {
        let Ok(device) = collection.Item(i) else {
            continue;
        };
        let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
            continue;
        };
        let description = store
            .GetValue(&PKEY_Device_DeviceDesc)
            .or_else(|_| store.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default();
        out.push(AudioEndpoint {
            id: id_of(&device).unwrap_or_default(),
            description,
            sar_id: sar_id_of(&device),
        });
    }
    out
}

/// The current default render endpoint ids for console, multimedia and
/// communications.
fn defaults() -> [Option<String>; 3] {
    unsafe {
        let mut out: [Option<String>; 3] = [None, None, None];
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };
        for (i, (_, role)) in ROLES.iter().enumerate() {
            if let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, *role) {
                out[i] = id_of(&device).filter(|id| !id.is_empty());
            }
        }
        out
    }
}

fn set_default_endpoint(device_id: &str, role: ERole) -> bool {
    unsafe {
        let Ok(unknown) =
            CoCreateInstance::<_, IUnknown>(&CLSID_POLICY_CONFIG, None, CLSCTX_INPROC_SERVER)
        else {
            return false;
        };
        let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
        let device = PCWSTR(wide.as_ptr());
        if let Some(policy) = query_policy_config(&unknown, IID_IPOLICY_CONFIG) {
            let raw = policy.as_raw();
            let vtbl = *(raw as *const *const PolicyConfigVtbl);
            return !vtbl.is_null() && ((*vtbl).set_default_endpoint)(raw, device, role.0).is_ok();
        }
        if let Some(policy) = query_policy_config(&unknown, IID_IPOLICY_CONFIG_VISTA) {
            let raw = policy.as_raw();
            let vtbl = *(raw as *const *const PolicyConfigVistaVtbl);
            return !vtbl.is_null() && ((*vtbl).set_default_endpoint)(raw, device, role.0).is_ok();
        }
        false
    }
}

/// Puts the snapshotted defaults back after Windows switched to the new SAR
/// endpoint. Best effort: a missing `IPolicyConfig` logs once and the session
/// continues.
fn restore_defaults(snapshot: &[Option<String>; 3]) {
    let current = defaults();
    let actions = defaults_to_restore(snapshot, &current, false);
    if actions.is_empty() {
        return;
    }
    let mut failed = false;
    for (role, id) in actions {
        if !set_default_endpoint(&id, ROLES[role].1) {
            failed = true;
        }
    }
    if failed {
        log_once("SAR_DEFAULT_RESTORE result=unavailable");
    }
}

/// Writes 5 ms chunks to a physical render endpoint after the 110 ms delay.
fn spawn_local_player(
    device_id: String,
    stop: Arc<AtomicBool>,
) -> (Sender<Vec<u8>>, std::thread::JoinHandle<()>) {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let handle = std::thread::spawn(move || {
        let mut pending: VecDeque<u8> = VecDeque::new();
        loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(frame) => {
                    pending.extend(frame);
                    break;
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        unsafe {
            run_local_playback(&device_id, &stop, &rx, pending);
        }
    });
    (tx, handle)
}

/// Stops and joins the local replay thread on every exit path of
/// [`run_endpoint`], even if the endpoint host fails early.
struct LocalReplayGuard {
    local: Option<(Sender<Vec<u8>>, std::thread::JoinHandle<()>)>,
    local_stop: Arc<AtomicBool>,
}

impl LocalReplayGuard {
    fn send(&self, frame: Vec<u8>) {
        if let Some((tx, _)) = &self.local {
            let _ = tx.send(frame);
        }
    }
}

impl Drop for LocalReplayGuard {
    fn drop(&mut self) {
        self.local_stop.store(true, Ordering::Release);
        if let Some((tx, handle)) = self.local.take() {
            drop(tx);
            let _ = handle.join();
        }
    }
}

/// Restores the snapshotted defaults when `run_endpoint` leaves, whatever the
/// reason. Declared before `Host` so reverse drop order closes the SAR
/// endpoint first and restores the defaults second.
struct DefaultRestoreGuard {
    snapshot: [Option<String>; 3],
    keep_default: bool,
}

impl Drop for DefaultRestoreGuard {
    fn drop(&mut self) {
        if !self.keep_default {
            restore_defaults(&self.snapshot);
        }
    }
}

const ARRIVAL_RECHECK_INTERVAL: Duration = Duration::from_millis(100);
const ARRIVAL_RECHECK_WINDOW: Duration = Duration::from_millis(800);

/// Windows' audio service switches defaults asynchronously, so a single check
/// right after the endpoint appears can race it. Re-checks for a short window
/// and restores once if a role moved onto the new SAR endpoint.
struct ArrivalRecheck {
    snapshot: [Option<String>; 3],
    sar_device_id: Option<String>,
    keep_default: bool,
    next_check: Instant,
    deadline: Instant,
    done: bool,
}

impl ArrivalRecheck {
    fn new(
        snapshot: [Option<String>; 3],
        sar_device_id: Option<String>,
        keep_default: bool,
    ) -> Self {
        let now = Instant::now();
        Self {
            snapshot,
            sar_device_id: sar_device_id.filter(|id| !id.is_empty()),
            keep_default,
            next_check: now + ARRIVAL_RECHECK_INTERVAL,
            deadline: now + ARRIVAL_RECHECK_WINDOW,
            done: false,
        }
    }

    fn poll(&mut self) {
        if self.keep_default || self.done {
            return;
        }
        let Some(sar_id) = self.sar_device_id.as_deref() else {
            return;
        };
        let now = Instant::now();
        if now < self.next_check {
            return;
        }
        self.next_check = now + ARRIVAL_RECHECK_INTERVAL;
        if defaults_switched_to(&defaults(), sar_id) {
            restore_defaults(&self.snapshot);
            self.done = true;
        } else if now >= self.deadline {
            self.done = true;
        }
    }
}

unsafe fn run_local_playback(
    device_id: &str,
    stop: &AtomicBool,
    rx: &Receiver<Vec<u8>>,
    mut pending: VecDeque<u8>,
) {
    let _com = ComGuard::init();
    let _priority = MmcssGuard::pro_audio();
    let Ok(enumerator) =
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
    else {
        return;
    };
    let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
    let Ok(device) = enumerator.GetDevice(PCWSTR(wide.as_ptr())) else {
        return;
    };
    // Never echo captured audio back into a SAR virtual endpoint: that would
    // close a 110 ms feedback loop.
    if !sar_id_of(&device).is_empty() {
        return;
    }
    let Ok(client): windows::core::Result<IAudioClient> = device.Activate(CLSCTX_ALL, None) else {
        return;
    };
    let target_fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: CHANNELS as u16,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * CHANNELS * SAMPLE_SIZE,
        nBlockAlign: (CHANNELS * SAMPLE_SIZE) as u16,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if client
        .Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            200_000,
            0,
            &target_fmt,
            None,
        )
        .is_err()
    {
        return;
    }
    let Ok(buffer_frames) = client.GetBufferSize() else {
        return;
    };
    let Ok(render): windows::core::Result<IAudioRenderClient> = client.GetService() else {
        return;
    };
    if client.Start().is_err() {
        return;
    }
    let mut disconnected = false;
    while !stop.load(Ordering::Acquire) {
        loop {
            match rx.try_recv() {
                Ok(frame) => {
                    pending.extend(frame);
                    if pending.len() > PERIOD_BYTES * 8 {
                        let drop = pending.len() - PERIOD_BYTES * 8;
                        for _ in 0..drop {
                            pending.pop_front();
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            break;
        }
        let Ok(padding) = client.GetCurrentPadding() else {
            // AUDCLNT_E_DEVICE_INVALIDATED or a fatal WASAPI error: stop
            // instead of spinning forever with a non-empty queue.
            break;
        };
        let available = buffer_frames.saturating_sub(padding);
        if available > 0 {
            match render.GetBuffer(available) {
                Ok(dst_ptr) if !dst_ptr.is_null() => {
                    let dst = std::slice::from_raw_parts_mut(dst_ptr, available as usize * 4);
                    for (i, byte) in dst.iter_mut().enumerate() {
                        *byte = if i < pending.len() { pending[i] } else { 0 };
                    }
                    let written = pending.len().min(dst.len());
                    for _ in 0..written {
                        pending.pop_front();
                    }
                    let _ = render.ReleaseBuffer(available, 0);
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = client.Stop();
}

/// Runs one virtual render endpoint until `stop` or an error (SPEC-49).
pub fn run_endpoint(request: EndpointRequest, stop: Arc<AtomicBool>) -> Result<(), String> {
    let _com = unsafe { ComGuard::init() };
    unsafe {
        let _priority = MmcssGuard::pro_audio();
        // Snapshot BEFORE creating anything: Windows switches the defaults to
        // every new SAR endpoint.
        let snapshot = defaults();
        // Declared before `host`: reverse drop order closes the SAR endpoint
        // (and joins the local player) before the defaults are restored.
        let _default_guard = DefaultRestoreGuard {
            snapshot: snapshot.clone(),
            keep_default: request.keep_default,
        };
        let before = active_endpoints();
        let path = interface_path()?;
        let handle = driver::open(&path)?;
        let mut host = driver::Host::new(handle, PERIOD_FRAMES, MIN_PERIODS)?;
        host.create_endpoint(&request.id, &request.name)?;

        // Wait for Windows to publish it (~770 ms measured), up to 5 s.
        let started = Instant::now();
        let mut shown_id: Option<String> = None;
        while started.elapsed() < Duration::from_secs(5) && !stop.load(Ordering::Acquire) {
            let now = active_endpoints();
            shown_id = now
                .iter()
                .find(|e| {
                    e.sar_id == request.id
                        || (e.description == request.name && !before.iter().any(|b| b.id == e.id))
                })
                .map(|e| e.id.clone());
            if shown_id.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if shown_id.is_none() && !stop.load(Ordering::Acquire) {
            return Err("Windows did not show the output device within 5 s.".to_string());
        }
        if !request.keep_default {
            restore_defaults(&snapshot);
        }
        let mut recheck = ArrivalRecheck::new(snapshot.clone(), shown_id, request.keep_default);

        let local_stop = Arc::new(AtomicBool::new(false));
        let local = {
            let spawned = if request.replay_local.is_some() {
                let active: Vec<RenderEndpoint> = before
                    .iter()
                    .map(|e| RenderEndpoint {
                        id: e.id.clone(),
                        sar_id: e.sar_id.clone(),
                    })
                    .collect();
                select_local_replay_endpoint(&snapshot, &active)
                    .map(|device_id| spawn_local_player(device_id, Arc::clone(&local_stop)))
            } else {
                None
            };
            LocalReplayGuard {
                local: spawned,
                local_stop,
            }
        };
        let mut delay = SyncDelay::new(SYNC_DELAY_MS);

        let timer = CreateWaitableTimerExW(
            None,
            PCWSTR::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
        .map(TimerHandle)
        .map_err(|e| format!("creating the period timer failed: {e}"))?;

        let frequency = qpc_frequency();
        let mut clock = PeriodClock::new(qpc(), frequency, PERIOD_FRAMES);
        let mut out = vec![0i16; (PERIOD_FRAMES * CHANNELS) as usize];
        let mut period_bytes = [0u8; PERIOD_BYTES];
        let mut result: Result<(), String> = Ok(());
        while !stop.load(Ordering::Acquire) {
            recheck.poll();
            if let Some(e) = host.error.take() {
                result = Err(format!("output device events: {e}"));
                break;
            }
            let wait = (clock.next_deadline() - qpc()).max(0);
            // Relative due time in 100 ns units, negative.
            let due = -((wait as i128 * 10_000_000 / frequency as i128) as i64).max(1);
            if let Err(e) = SetWaitableTimer(timer.0, &due, 0, None, None, false) {
                result = Err(format!("SetWaitableTimer: {e}"));
                break;
            }
            let waited = WaitForSingleObject(timer.0, 100);
            if stop.load(Ordering::Acquire) {
                break;
            }
            if waited != WAIT_OBJECT_0 {
                continue;
            }
            let now = qpc();
            let owed = clock.due(now);
            host.poll_events();
            if let Some(e) = host.error.take() {
                result = Err(format!("output device events: {e}"));
                break;
            }
            for _ in 0..owed.run {
                host.period(&mut out);
                for (i, sample) in out.iter().enumerate() {
                    let bytes = sample.to_le_bytes();
                    period_bytes[i * 2] = bytes[0];
                    period_bytes[i * 2 + 1] = bytes[1];
                }
                for chunk in period_bytes.as_chunks::<CHUNK_BYTES>().0 {
                    (request.on_frame)(chunk);
                    let replay = request.replay_local.as_ref().is_some_and(|f| f());
                    if !replay {
                        delay.clear();
                        continue;
                    }
                    let Some(frame) = delay.push(chunk) else {
                        continue;
                    };
                    local.send(frame);
                }
            }
        }
        // Stop and join the local player, then close the control handle:
        // withdrawing the endpoint precedes the default restore guard.
        drop(local);
        drop(host);
        result
    }
}
