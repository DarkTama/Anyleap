//! Live phone camera decode-to-virtual-camera pipeline (`scrcpy-server` -> MF H.264 MFT -> `NV12` SHM).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyleap_vcam_ipc::win_ipc::{now_100ns, to_wide_null, SharedFrameWriter, TelemetryHost};
use anyleap_vcam_ipc::{
    nv12_frame_size, nv12_transform, render_placeholder_nv12, FitMode, Nv12TransformParams,
    SharedFrameState, DEFAULT_FPS, DEFAULT_HEIGHT, DEFAULT_WIDTH, VCAM_CLSID_STR, VCAM_DIR,
    VCAM_FRIENDLY_NAME,
};
use tauri::{AppHandle, Emitter, Manager};
use windows::core::PCWSTR;
use windows::Win32::Media::MediaFoundation::{
    IMFVirtualCamera, MFCreateVirtualCamera, MFShutdown, MFStartup,
    MFVirtualCameraAccess_CurrentUser, MFVirtualCameraLifetime_Session,
    MFVirtualCameraType_SoftwareCameraSource, MFSTARTUP_FULL, MF_VERSION,
};
use windows::Win32::System::Com::{
    CoDecrementMTAUsage, CoIncrementMTAUsage, CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED,
    CO_MTA_USAGE_COOKIE,
};

use crate::commands::CameraSettings;

use super::link_stream::{LinkCameraSession, LinkRead};
use super::mf_decoder::MfH264Decoder;
use super::preview::{encode_nv12_jpeg_bytes, Pace, Picture, Preview};
use super::scrcpy_stream::{connect_error_is_fatal, ScrcpyCameraSession};
use super::{
    ends_itself, link_end_is_final, out_of_retries, retry_wait, tells_phone_on_stop,
    want_from_settings, CameraSource, LinkEnd, Loss,
};
use crate::phone_link::server::VideoRefusal;

/// Media Foundation and the process's multithreaded COM, held for one virtual camera and
/// given back once, when dropped. Neither half belongs to a thread: a session starts on one
/// and may end on another.
pub(super) struct MediaRuntime(CO_MTA_USAGE_COOKIE);

// The cookie is a process-wide count, given back from any thread.
unsafe impl Send for MediaRuntime {}
unsafe impl Sync for MediaRuntime {}

impl MediaRuntime {
    pub(super) fn start() -> Result<Self, String> {
        unsafe {
            let com = CoIncrementMTAUsage().map_err(|e| format!("COM failed: {e:?}"))?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                let _ = CoDecrementMTAUsage(com);
                return Err(format!("MFStartup failed: {e:?}"));
            }
            Ok(Self(com))
        }
    }
}

impl Drop for MediaRuntime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            let _ = CoDecrementMTAUsage(self.0);
        }
    }
}

#[derive(Debug, Clone)]
pub struct VcamTransformState {
    pub rotation_deg: u16,
    pub mirror_horizontal: bool,
    pub fit_mode: FitMode,
    pub zoom_x: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub paused: bool,
    pub torch: bool,
}

struct SendVirtualCamera(IMFVirtualCamera);
unsafe impl Send for SendVirtualCamera {}
unsafe impl Sync for SendVirtualCamera {}

fn parse_rotation(orientation: Option<&str>) -> u16 {
    match orientation.unwrap_or("0").trim() {
        "90" => 90,
        "180" => 180,
        "270" => 270,
        _ => 0,
    }
}

pub fn parse_fit_mode(raw: Option<&str>) -> FitMode {
    match raw.unwrap_or("fill").trim().to_ascii_lowercase().as_str() {
        "fit" => FitMode::Fit,
        _ => FitMode::Fill,
    }
}

fn parse_output_dimensions(size: Option<&str>) -> (u32, u32) {
    if let Some(s) = size {
        if let Some((w_str, h_str)) = s.split_once('x') {
            if let (Ok(w), Ok(h)) = (w_str.trim().parse::<u32>(), h_str.trim().parse::<u32>()) {
                if matches!((w, h), (1920, 1080) | (1280, 720) | (640, 480)) {
                    return (w, h);
                }
            }
        }
    }
    (DEFAULT_WIDTH, DEFAULT_HEIGHT)
}

fn resolve_scrcpy_binary() -> PathBuf {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("scrcpy.exe"));
            candidates.push(dir.join("scrcpy"));
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(
        manifest_dir
            .join("binaries")
            .join("scrcpy-x86_64-pc-windows-msvc.exe"),
    );
    candidates.push(manifest_dir.join("binaries").join("scrcpy.exe"));
    candidates
        .into_iter()
        .find(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("scrcpy"))
}

fn spawn_audio_only_sidecar(serial: &str) -> Option<Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let scrcpy = resolve_scrcpy_binary();
    let mut cmd = Command::new(scrcpy);
    cmd.args([
        "--serial",
        serial,
        "--no-video",
        "--no-window",
        "--audio-source=mic",
    ])
    .env("ADB_MDNS_OPENSCREEN", "0")
    .env("ADB_MDNS_AUTO_CONNECT", "0")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .creation_flags(CREATE_NO_WINDOW);
    cmd.spawn().ok()
}

/// The stream of one connection, whichever way it comes.
enum Feed {
    Adb(ScrcpyCameraSession),
    Link(Box<LinkCameraSession>),
}

enum Next {
    Packet {
        is_config: bool,
        pts_us: u64,
        payload: Vec<u8>,
    },
    /// The stream is over, with what went wrong if something did.
    Over(Option<String>, Option<LinkEnd>),
    /// Stop or restart was asked for.
    Cancelled,
}

enum Failed {
    Adb(String),
    Link(LinkEnd),
}

impl Feed {
    /// The decoder's starting size. The stream's own headers correct it.
    fn size(&self, settings: &CameraSettings) -> (u32, u32) {
        match self {
            Feed::Adb(s) => (s.header.width, s.header.height),
            Feed::Link(_) => {
                let want = want_from_settings(settings, false);
                (want.width, want.height)
            }
        }
    }

    fn next(&mut self, cancelled: &dyn Fn() -> bool) -> Next {
        match self {
            Feed::Adb(session) => match session.read_packet() {
                Ok(Some(p)) => Next::Packet {
                    is_config: p.is_config,
                    pts_us: p.pts_us,
                    payload: p.payload,
                },
                Ok(None) => {
                    let log = session.server_log();
                    let error =
                        (!log.is_empty()).then(|| format!("Phone camera stream ended: {log}"));
                    Next::Over(error, None)
                }
                Err(e) => {
                    let log = session.server_log();
                    let error = if log.is_empty() {
                        e
                    } else {
                        format!("{e} ({log})")
                    };
                    Next::Over(Some(error), None)
                }
            },
            Feed::Link(session) => match session.read_packet(cancelled) {
                LinkRead::Packet(p) => Next::Packet {
                    is_config: p.config,
                    pts_us: p.pts_us,
                    payload: p.payload,
                },
                LinkRead::Ended(end) => Next::Over(None, Some(end)),
                LinkRead::Cancelled => Next::Cancelled,
            },
        }
    }
}

/// The newest picture, for the photo button. Taken out to be encoded, never encoded in place.
type PreviewFrameSlot = Arc<Mutex<Option<Picture>>>;

pub struct LiveVcamSession {
    pub session_id: String,
    pub serial: String,
    /// Milliseconds since 1970.
    pub started_at: i64,
    vcam: SendVirtualCamera,
    telemetry: TelemetryHost,
    stop_flag: Arc<AtomicBool>,
    restart_stream: Arc<AtomicBool>,
    settings: Arc<Mutex<CameraSettings>>,
    transform: Arc<Mutex<VcamTransformState>>,
    last_error: Arc<Mutex<Option<String>>>,
    live_state: Arc<Mutex<String>>,
    /// The frame rate of a phone that records slower than asked; 0: as asked.
    lowered_fps: Arc<AtomicU32>,
    preview_nv12: PreviewFrameSlot,
    audio_child: Mutex<Option<Child>>,
    worker: Option<JoinHandle<()>>,
    source: CameraSource,
    /// Cleared when a new session on the same phone takes this one's place.
    tell_phone: Arc<AtomicBool>,
    /// Last, so that it outlives the camera.
    _media: MediaRuntime,
}

impl LiveVcamSession {
    pub fn start(
        app: &AppHandle,
        source: CameraSource,
        serial: &str,
        settings: &CameraSettings,
        session_id: String,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(VCAM_DIR)
            .map_err(|e| format!("Failed to prepare {VCAM_DIR}: {e}"))?;

        let (out_w, out_h) = parse_output_dimensions(settings.size.as_deref());
        let out_fps = settings.fps.unwrap_or(DEFAULT_FPS).max(1);

        let writer = SharedFrameWriter::create(out_w, out_h, out_fps)?;
        let telemetry = TelemetryHost::create()?;

        // Declared before the camera: a failed start gives it back after the camera.
        let media = MediaRuntime::start()?;
        let vcam = unsafe {
            let friendly_w = to_wide_null(VCAM_FRIENDLY_NAME);
            let clsid_w = to_wide_null(VCAM_CLSID_STR);
            let cam = MFCreateVirtualCamera(
                MFVirtualCameraType_SoftwareCameraSource,
                MFVirtualCameraLifetime_Session,
                MFVirtualCameraAccess_CurrentUser,
                PCWSTR(friendly_w.as_ptr()),
                PCWSTR(clsid_w.as_ptr()),
                None,
            )
            .map_err(|e| format!("MFCreateVirtualCamera failed: {e:?}"))?;
            cam.Start(None)
                .map_err(|e| format!("IMFVirtualCamera::Start failed: {e:?}"))?;
            cam
        };

        // The microphone has no road over the link.
        let audio_child = if source == CameraSource::Adb && !settings.no_audio {
            spawn_audio_only_sidecar(serial)
        } else {
            None
        };

        let stop_flag = Arc::new(AtomicBool::new(false));
        let restart_stream = Arc::new(AtomicBool::new(false));
        let transform = Arc::new(Mutex::new(VcamTransformState {
            rotation_deg: parse_rotation(settings.orientation.as_deref()),
            mirror_horizontal: settings.mirror_horizontal,
            fit_mode: parse_fit_mode(settings.fit_mode.as_deref()),
            zoom_x: settings.zoom.unwrap_or(1.0).clamp(1.0, 3.0),
            pan_x: settings.pan_x.unwrap_or(0.0).clamp(-1.0, 1.0),
            pan_y: settings.pan_y.unwrap_or(0.0).clamp(-1.0, 1.0),
            paused: false,
            torch: settings.torch,
        }));
        let last_error = Arc::new(Mutex::new(None));
        let live_state = Arc::new(Mutex::new("connecting".to_string()));
        let preview_nv12 = Arc::new(Mutex::new(None));
        let lowered_fps = Arc::new(AtomicU32::new(0));
        let fps_w = Arc::clone(&lowered_fps);
        let shared_settings = Arc::new(Mutex::new(settings.clone()));

        let tell_phone = Arc::new(AtomicBool::new(true));

        let app_clone = app.clone();
        let serial_owned = serial.to_string();
        let source_w = source.clone();
        let tell_w = Arc::clone(&tell_phone);
        let id_w = session_id.clone();
        let settings_w = Arc::clone(&shared_settings);
        let stop_w = Arc::clone(&stop_flag);
        let restart_w = Arc::clone(&restart_stream);
        let transform_w = Arc::clone(&transform);
        let err_w = Arc::clone(&last_error);
        let state_w = Arc::clone(&live_state);
        let prev_w = Arc::clone(&preview_nv12);

        let worker = std::thread::spawn(move || {
            let app_end = app_clone.clone();
            let stopped = Arc::clone(&stop_w);
            let final_text = run_pipeline_loop(
                app_clone,
                source_w.clone(),
                serial_owned,
                settings_w,
                writer,
                out_w,
                out_h,
                stop_w,
                restart_w,
                transform_w,
                err_w,
                state_w,
                fps_w,
                prev_w,
            );
            if let CameraSource::Link { device_id } = source_w {
                match ends_itself(final_text, stopped.load(Ordering::Acquire)) {
                    // Its own thread: ending the session joins this one.
                    Some(text) => {
                        std::thread::spawn(move || {
                            app_end
                                .state::<super::VcamState>()
                                .finish(&app_end, &id_w, text);
                        });
                    }
                    _ => {
                        // A session that gave up stays until Stop, and the phone hears of
                        // that Stop too.
                        while !stopped.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        if tell_w.load(Ordering::Acquire) {
                            if let Some(server) = link_server(&app_end) {
                                tauri::async_runtime::block_on(server.end_camera(&device_id));
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            session_id,
            serial: serial.to_string(),
            started_at: crate::commands::now_ms(),
            vcam: SendVirtualCamera(vcam),
            telemetry,
            stop_flag,
            restart_stream,
            settings: shared_settings,
            transform,
            last_error,
            live_state,
            lowered_fps,
            preview_nv12,
            audio_child: Mutex::new(audio_child),
            worker: Some(worker),
            source,
            tell_phone,
            _media: media,
        })
    }

    /// Before a stop that makes room for a new session.
    pub fn replaced_by(&self, next: &CameraSource) {
        if let CameraSource::Link { device_id } = &self.source {
            let next = match next {
                CameraSource::Link { device_id } => Some(device_id.as_str()),
                CameraSource::Adb => None,
            };
            let tell = tells_phone_on_stop(device_id, next);
            self.tell_phone.store(tell, Ordering::Release);
        }
    }

    pub fn consumer_count(&self) -> u32 {
        self.telemetry
            .snapshot()
            .map(|s| s.consumer_count)
            .unwrap_or(0)
    }

    pub fn is_paused(&self) -> bool {
        self.transform.lock().unwrap().paused
    }

    pub fn lowered_fps(&self) -> Option<u32> {
        Some(self.lowered_fps.load(Ordering::Acquire)).filter(|&fps| fps > 0)
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().clone()
    }

    pub fn state_str(&self) -> String {
        self.live_state.lock().unwrap().clone()
    }

    pub fn rotate_cw(&self) {
        let mut t = self.transform.lock().unwrap();
        t.rotation_deg = (t.rotation_deg + 90) % 360;
    }

    pub fn rotate_ccw(&self) {
        let mut t = self.transform.lock().unwrap();
        t.rotation_deg = (t.rotation_deg + 270) % 360;
    }

    pub fn zoom_in(&self) {
        let mut t = self.transform.lock().unwrap();
        t.zoom_x = (t.zoom_x + 0.25).min(3.0);
    }

    pub fn zoom_out(&self) {
        let mut t = self.transform.lock().unwrap();
        t.zoom_x = (t.zoom_x - 0.25).max(1.0);
    }

    pub fn set_mirror_horizontal(&self, enabled: bool) {
        let mut t = self.transform.lock().unwrap();
        t.mirror_horizontal = enabled;
    }

    pub fn set_framing(
        &self,
        rotation_deg: u16,
        mirror_horizontal: bool,
        fit_mode: FitMode,
        zoom_x: f32,
        pan_x: f32,
        pan_y: f32,
    ) {
        let mut t = self.transform.lock().unwrap();
        t.rotation_deg = match rotation_deg % 360 {
            90 => 90,
            180 => 180,
            270 => 270,
            _ => 0,
        };
        t.mirror_horizontal = mirror_horizontal;
        t.fit_mode = fit_mode;
        t.zoom_x = zoom_x.clamp(1.0, 3.0);
        t.pan_x = pan_x.clamp(-1.0, 1.0);
        t.pan_y = pan_y.clamp(-1.0, 1.0);
    }

    pub fn set_paused(&self, paused: bool) {
        let mut t = self.transform.lock().unwrap();
        t.paused = paused;
        let mut state = self.live_state.lock().unwrap();
        if matches!(state.as_str(), "streaming" | "paused") {
            *state = if paused { "paused" } else { "streaming" }.to_string();
        }
    }

    pub fn set_torch(&self, enabled: bool) {
        let mut t = self.transform.lock().unwrap();
        if t.torch != enabled {
            t.torch = enabled;
            self.restart_stream.store(true, Ordering::Release);
        }
    }

    pub fn update_stream_settings(&self, next: CameraSettings) {
        {
            let mut t = self.transform.lock().unwrap();
            t.rotation_deg = parse_rotation(next.orientation.as_deref());
            t.mirror_horizontal = next.mirror_horizontal;
            t.fit_mode = parse_fit_mode(next.fit_mode.as_deref());
            t.zoom_x = next.zoom.unwrap_or(1.0).clamp(1.0, 3.0);
            t.pan_x = next.pan_x.unwrap_or(0.0).clamp(-1.0, 1.0);
            t.pan_y = next.pan_y.unwrap_or(0.0).clamp(-1.0, 1.0);
            t.torch = next.torch;
        }
        *self.settings.lock().unwrap() = next;
        self.restart_stream.store(true, Ordering::Release);
    }

    pub fn snapshot_preview_jpeg_bytes(&self, quality: u8) -> Result<Vec<u8>, String> {
        let picture = self.preview_nv12.lock().unwrap().clone();
        let picture = picture.ok_or_else(|| "No camera frame available yet".to_string())?;
        let (w, h, ref nv12) = *picture;
        let step = if quality >= 90 || w < 960 { 1 } else { 3 };
        encode_nv12_jpeg_bytes(nv12, w, h, step, quality)
            .ok_or_else(|| "Failed to encode JPEG photo".to_string())
    }

    /// Once: `Drop` asks again after a caller that stopped it.
    pub fn stop(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        self.stop_flag.store(true, Ordering::Release);
        if let Some(mut child) = self.audio_child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = worker.join();
        unsafe {
            let _ = self.vcam.0.Stop();
            let _ = self.vcam.0.Shutdown();
        }
    }
}

impl Drop for LiveVcamSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_pipeline_loop(
    app: AppHandle,
    source: CameraSource,
    serial: String,
    settings_lock: Arc<Mutex<CameraSettings>>,
    mut writer: SharedFrameWriter,
    out_w: u32,
    out_h: u32,
    stop_flag: Arc<AtomicBool>,
    restart_stream: Arc<AtomicBool>,
    transform: Arc<Mutex<VcamTransformState>>,
    last_error: Arc<Mutex<Option<String>>>,
    live_state: Arc<Mutex<String>>,
    lowered_fps: Arc<AtomicU32>,
    preview_nv12: PreviewFrameSlot,
) -> Option<&'static str> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let mut out_buf = vec![0u8; nv12_frame_size(out_w, out_h)];
    let mut seq = 0u64;
    let mut placeholder_idx = 0u64;
    let mut had_live_frame = false;
    let mut reconnect_attempts = 0u32;
    let mut preview_pace = Pace::default();
    // Since the loss that no stream has made good yet.
    let mut loss = Loss::default();
    let mut final_text = None;
    // The phone still waits for this PC to come back: it has to hear the end.
    let mut gave_up = false;

    while !stop_flag.load(Ordering::Acquire) {
        restart_stream.store(false, Ordering::Release);
        let settings = settings_lock.lock().unwrap().clone();
        let torch = transform.lock().unwrap().torch;
        let mut stream_err: Option<String> = None;
        let mut link_end = None;
        let cancelled =
            || stop_flag.load(Ordering::Acquire) || restart_stream.load(Ordering::Acquire);

        let connected = match &source {
            CameraSource::Adb => ScrcpyCameraSession::connect(&app, &serial, &settings, torch)
                .map(|s| Some(Feed::Adb(s)))
                .map_err(Failed::Adb),
            CameraSource::Link { device_id } => connect_link(
                &app,
                device_id,
                &settings,
                torch,
                &cancelled,
                !had_live_frame,
                // Asking again for a stream that was lost, not at a start.
                loss.marks_retry(had_live_frame),
                &live_state,
            )
            .map(|s| s.map(|s| Feed::Link(Box::new(s))))
            .map_err(Failed::Link),
        };

        match connected {
            // Cancelled while waiting for the phone.
            Ok(None) => continue,
            Ok(Some(mut feed)) => {
                reconnect_attempts = 0;
                let lowered = match &feed {
                    Feed::Link(session) => session.lowered_fps,
                    Feed::Adb(_) => None,
                };
                lowered_fps.store(lowered.unwrap_or(0), Ordering::Release);
                loss.made_good();
                *last_error.lock().unwrap() = None;
                if matches!(feed, Feed::Link(_)) {
                    *live_state.lock().unwrap() = "connecting".to_string();
                }

                let (width, height) = feed.size(&settings);
                let mut decoder = match MfH264Decoder::new(width, height) {
                    Ok(d) => d,
                    Err(e) => {
                        *last_error.lock().unwrap() = Some(e.clone());
                        *live_state.lock().unwrap() = "error".to_string();
                        let _ = app.emit("vcam-error", e);
                        break;
                    }
                };

                while !cancelled() {
                    match feed.next(&cancelled) {
                        Next::Packet {
                            is_config,
                            pts_us,
                            payload,
                        } => {
                            let frames = match decoder.push_packet(is_config, &payload, pts_us) {
                                Ok(frames) => frames,
                                Err(e) => {
                                    stream_err = Some(e);
                                    break;
                                }
                            };
                            if let Some(frame) = frames.into_iter().last() {
                                had_live_frame = true;
                                let t = transform.lock().unwrap().clone();
                                if t.paused {
                                    *live_state.lock().unwrap() = "paused".to_string();
                                    continue;
                                }
                                *live_state.lock().unwrap() = "streaming".to_string();
                                nv12_transform(
                                    &frame.nv12,
                                    frame.width,
                                    frame.height,
                                    &mut out_buf,
                                    out_w,
                                    out_h,
                                    Nv12TransformParams {
                                        rotation_deg: t.rotation_deg,
                                        mirror_h: t.mirror_horizontal,
                                        fit_mode: t.fit_mode,
                                        zoom_x: t.zoom_x,
                                        pan_x: t.pan_x,
                                        pan_y: t.pan_y,
                                    },
                                );
                                if preview_pace.take(Instant::now()) {
                                    let picture = Arc::new((out_w, out_h, out_buf.clone()));
                                    *preview_nv12.lock().unwrap() = Some(picture.clone());
                                    app.state::<Preview>().offer(picture);
                                }
                                seq = seq.wrapping_add(1);
                                let _ = writer.write_frame(
                                    &out_buf,
                                    seq,
                                    frame.pts_100ns,
                                    SharedFrameState::Streaming,
                                );
                            }
                        }
                        Next::Over(error, end) => {
                            stream_err = error;
                            link_end = end;
                            break;
                        }
                        Next::Cancelled => break,
                    }
                }
            }
            Err(Failed::Adb(e)) => {
                // Never retry-spam Android on startup/config errors: surface error and stop cleanly.
                if !had_live_frame || connect_error_is_fatal(&e) {
                    *last_error.lock().unwrap() = Some(e.clone());
                    *live_state.lock().unwrap() = "error".to_string();
                    let _ = app.emit("vcam-error", e);
                    break;
                }
            }
            Err(Failed::Link(end)) => link_end = Some(end),
        }

        if let Some(end) = link_end {
            if !cancelled() {
                if let Some(text) = link_end_is_final(end, had_live_frame) {
                    *last_error.lock().unwrap() = Some(text.to_string());
                    *live_state.lock().unwrap() = "error".to_string();
                    final_text = Some(text);
                    break;
                }
            }
        }

        // Noted before a restart can skip the rest: the next request follows a loss then too.
        if link_end.is_some() {
            loss.lost();
        }

        if stop_flag.load(Ordering::Acquire) || restart_stream.load(Ordering::Acquire) {
            continue;
        }

        // A link stream that got here was judged above and is retried.
        if !had_live_frame && link_end.is_none() {
            let msg = stream_err.unwrap_or_else(|| {
                "Camera stream ended before producing any video frames".to_string()
            });
            *last_error.lock().unwrap() = Some(msg.clone());
            *live_state.lock().unwrap() = "error".to_string();
            let _ = app.emit("vcam-error", msg);
            break;
        }

        let busy = link_end == Some(LinkEnd::Refused(VideoRefusal::Busy));
        let since_loss = loss.seconds();
        let Some(secs) = retry_wait(reconnect_attempts as usize, since_loss, busy) else {
            let out = out_of_retries(busy);
            final_text = out.final_text;
            gave_up = final_text.is_some();
            *last_error.lock().unwrap() = Some(out.why.to_string());
            *live_state.lock().unwrap() = "error".to_string();
            break;
        };

        reconnect_attempts += 1;
        let state = if busy {
            "phone_camera_busy"
        } else {
            "reconnecting"
        };
        *live_state.lock().unwrap() = state.to_string();
        emit_placeholder_for_secs(
            &mut writer,
            &mut out_buf,
            out_w,
            out_h,
            &mut seq,
            &mut placeholder_idx,
            &stop_flag,
            secs,
        );
    }

    app.state::<Preview>().forget();
    unsafe {
        CoUninitialize();
    }
    if let (true, CameraSource::Link { device_id }) = (gave_up, &source) {
        if let Some(server) = link_server(&app) {
            tauri::async_runtime::block_on(server.end_camera(device_id));
        }
    }
    final_text
}

fn link_server(app: &AppHandle) -> Option<Arc<crate::phone_link::server::LinkServer>> {
    crate::phone_link::state(app).ok()?.server()
}

/// Asks the phone, looked up anew each time: pairing restarts the link's server.
#[allow(clippy::too_many_arguments)] // The loop's flags for one ask; it has this one caller.
fn connect_link(
    app: &AppHandle,
    device_id: &str,
    settings: &CameraSettings,
    torch: bool,
    cancelled: &dyn Fn() -> bool,
    first: bool,
    retry: bool,
    live_state: &Mutex<String>,
) -> Result<Option<LinkCameraSession>, LinkEnd> {
    let server = link_server(app).ok_or(LinkEnd::Refused(VideoRefusal::Offline))?;
    let asked = Instant::now();
    // A phone that still runs its service answers at once; a longer wait is a wait for
    // the tap. At the first ask there is nothing else to show.
    let waiting = || {
        if first || asked.elapsed() >= Duration::from_secs(1) {
            *live_state.lock().unwrap() = "waiting_for_phone".to_string();
        }
        cancelled()
    };
    LinkCameraSession::connect(
        tauri::async_runtime::handle().inner(),
        server,
        device_id,
        want_from_settings(settings, torch),
        retry,
        &waiting,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_placeholder_for_secs(
    writer: &mut SharedFrameWriter,
    out_buf: &mut [u8],
    out_w: u32,
    out_h: u32,
    seq: &mut u64,
    placeholder_idx: &mut u64,
    stop_flag: &AtomicBool,
    secs: u64,
) {
    let ticks = secs.saturating_mul(15);
    for _ in 0..ticks {
        if stop_flag.load(Ordering::Acquire) {
            break;
        }
        *placeholder_idx = placeholder_idx.wrapping_add(1);
        *seq = seq.wrapping_add(1);
        render_placeholder_nv12(out_buf, out_w, out_h, *placeholder_idx);
        let _ = writer.write_frame(out_buf, *seq, now_100ns(), SharedFrameState::Placeholder);
        std::thread::sleep(Duration::from_millis(66));
    }
}

#[cfg(test)]
mod tests {
    use super::MediaRuntime;

    #[test]
    fn media_foundation_is_held_on_one_thread_and_given_back_on_another() {
        let held = MediaRuntime::start().unwrap();
        std::thread::spawn(move || drop(held)).join().unwrap();
        drop(MediaRuntime::start().unwrap());
    }
}
