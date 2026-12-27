//! Live phone camera decode-to-virtual-camera pipeline (`scrcpy-server` -> MF H.264 MFT -> `NV12` SHM).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyleap_vcam_ipc::win_ipc::{now_100ns, to_wide_null, SharedFrameWriter, TelemetryHost};
use anyleap_vcam_ipc::{
    nv12_frame_size, nv12_transform, render_placeholder_nv12, FitMode, Nv12TransformParams,
    SharedFrameState, DEFAULT_FPS, DEFAULT_HEIGHT, DEFAULT_WIDTH, VCAM_CLSID_STR, VCAM_DIR,
    VCAM_FRIENDLY_NAME,
};
use image::codecs::jpeg::JpegEncoder;
use image::ColorType;
use tauri::{AppHandle, Emitter};
use windows::core::PCWSTR;
use windows::Win32::Media::MediaFoundation::{
    IMFVirtualCamera, MFCreateVirtualCamera, MFShutdown, MFStartup,
    MFVirtualCameraAccess_CurrentUser, MFVirtualCameraLifetime_Session,
    MFVirtualCameraType_SoftwareCameraSource, MFSTARTUP_FULL, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use crate::commands::CameraSettings;

use super::mf_decoder::MfH264Decoder;
use super::scrcpy_stream::{connect_error_is_fatal, ScrcpyCameraSession};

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

type PreviewFrameSlot = Arc<Mutex<Option<(u32, u32, Vec<u8>)>>>;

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
    preview_nv12: PreviewFrameSlot,
    audio_child: Mutex<Option<Child>>,
    worker: Option<JoinHandle<()>>,
}

impl LiveVcamSession {
    pub fn start(
        app: &AppHandle,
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

        let vcam = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL)
                .map_err(|e| format!("MFStartup failed: {e:?}"))?;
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

        let audio_child = if !settings.no_audio {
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
        let shared_settings = Arc::new(Mutex::new(settings.clone()));

        let app_clone = app.clone();
        let serial_owned = serial.to_string();
        let settings_w = Arc::clone(&shared_settings);
        let stop_w = Arc::clone(&stop_flag);
        let restart_w = Arc::clone(&restart_stream);
        let transform_w = Arc::clone(&transform);
        let err_w = Arc::clone(&last_error);
        let state_w = Arc::clone(&live_state);
        let prev_w = Arc::clone(&preview_nv12);

        let worker = std::thread::spawn(move || {
            run_pipeline_loop(
                app_clone,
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
                prev_w,
            );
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
            preview_nv12,
            audio_child: Mutex::new(audio_child),
            worker: Some(worker),
        })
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
        *self.live_state.lock().unwrap() = if paused {
            "paused".to_string()
        } else {
            "streaming".to_string()
        };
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
        let guard = self.preview_nv12.lock().unwrap();
        let (w, h, ref nv12) = *guard
            .as_ref()
            .ok_or_else(|| "No camera frame available yet".to_string())?;
        let step = if quality >= 90 || w < 960 { 1 } else { 3 };
        encode_nv12_jpeg_bytes(nv12, w, h, step, quality)
            .ok_or_else(|| "Failed to encode JPEG photo".to_string())
    }

    pub fn snapshot_preview_jpeg_base64(&self) -> Option<String> {
        let guard = self.preview_nv12.lock().unwrap();
        let (w, h, ref nv12) = *guard.as_ref()?;
        let step = if w >= 960 { 3 } else { 2 };
        let jpeg = encode_nv12_jpeg_bytes(nv12, w, h, step, 72)?;
        Some(base64_encode(&jpeg))
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(mut child) = self.audio_child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        unsafe {
            let _ = self.vcam.0.Stop();
            let _ = self.vcam.0.Shutdown();
            let _ = MFShutdown();
            CoUninitialize();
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
    preview_nv12: PreviewFrameSlot,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let mut out_buf = vec![0u8; nv12_frame_size(out_w, out_h)];
    let mut seq = 0u64;
    let mut placeholder_idx = 0u64;
    let mut had_live_frame = false;
    let mut reconnect_attempts = 0u32;
    let mut last_preview_at = Instant::now() - Duration::from_secs(1);
    const BACKOFF_SECS: [u64; 4] = [2, 5, 10, 20];

    while !stop_flag.load(Ordering::Acquire) {
        restart_stream.store(false, Ordering::Release);
        let settings = settings_lock.lock().unwrap().clone();
        let torch = transform.lock().unwrap().torch;
        let mut stream_err: Option<String> = None;

        match ScrcpyCameraSession::connect(&app, &serial, &settings, torch) {
            Ok(mut session) => {
                reconnect_attempts = 0;
                *last_error.lock().unwrap() = None;

                let mut decoder =
                    match MfH264Decoder::new(session.header.width, session.header.height) {
                        Ok(d) => d,
                        Err(e) => {
                            *last_error.lock().unwrap() = Some(e.clone());
                            *live_state.lock().unwrap() = "error".to_string();
                            let _ = app.emit("vcam-error", e);
                            break;
                        }
                    };

                while !stop_flag.load(Ordering::Acquire) && !restart_stream.load(Ordering::Acquire)
                {
                    match session.read_packet() {
                        Ok(Some(pkt)) => {
                            let frames = match decoder.push_packet(
                                pkt.is_config,
                                &pkt.payload,
                                pkt.pts_us,
                            ) {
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
                                if last_preview_at.elapsed() >= Duration::from_millis(80) {
                                    last_preview_at = Instant::now();
                                    let mut p = preview_nv12.lock().unwrap();
                                    *p = Some((out_w, out_h, out_buf.clone()));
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
                        Ok(None) => {
                            let log = session.server_log();
                            if !log.is_empty() {
                                stream_err = Some(format!("Phone camera stream ended: {log}"));
                            }
                            break;
                        }
                        Err(e) => {
                            let log = session.server_log();
                            stream_err = Some(if log.is_empty() {
                                e
                            } else {
                                format!("{e} ({log})")
                            });
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                // Never retry-spam Android on startup/config errors: surface error and stop cleanly.
                if !had_live_frame || connect_error_is_fatal(&e) {
                    *last_error.lock().unwrap() = Some(e.clone());
                    *live_state.lock().unwrap() = "error".to_string();
                    let _ = app.emit("vcam-error", e);
                    break;
                }
            }
        }

        if stop_flag.load(Ordering::Acquire) || restart_stream.load(Ordering::Acquire) {
            continue;
        }

        if !had_live_frame {
            let msg = stream_err.unwrap_or_else(|| {
                "Camera stream ended before producing any video frames".to_string()
            });
            *last_error.lock().unwrap() = Some(msg.clone());
            *live_state.lock().unwrap() = "error".to_string();
            let _ = app.emit("vcam-error", msg);
            break;
        }

        let idx = reconnect_attempts as usize;
        if idx >= BACKOFF_SECS.len() {
            *last_error.lock().unwrap() =
                Some("Phone camera disconnected and did not reconnect".to_string());
            *live_state.lock().unwrap() = "error".to_string();
            break;
        }

        reconnect_attempts += 1;
        *live_state.lock().unwrap() = "reconnecting".to_string();
        emit_placeholder_for_secs(
            &mut writer,
            &mut out_buf,
            out_w,
            out_h,
            &mut seq,
            &mut placeholder_idx,
            &stop_flag,
            BACKOFF_SECS[idx],
        );
    }

    unsafe {
        CoUninitialize();
    }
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

fn encode_nv12_jpeg_bytes(
    nv12: &[u8],
    width: u32,
    height: u32,
    step: usize,
    quality: u8,
) -> Option<Vec<u8>> {
    if nv12.len() < nv12_frame_size(width, height) || width < 4 || height < 4 {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let step = step.max(1);
    let pw = (w / step).max(2);
    let ph = (h / step).max(2);
    let y_len = w * h;
    let mut rgb = Vec::with_capacity(pw * ph * 3);

    for py in 0..ph {
        let sy = (py * step).min(h - 1);
        let y_row = sy * w;
        let uv_row = y_len + (sy / 2) * w;
        for px in 0..pw {
            let sx = (px * step).min(w - 1);
            let y = nv12[y_row + sx] as i32 - 16;
            let uv_idx = uv_row + (sx & !1);
            let u = nv12[uv_idx] as i32 - 128;
            let v = nv12[uv_idx + 1] as i32 - 128;

            let c = 298 * y;
            let r = ((c + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            let g = ((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            let b = ((c + 516 * u + 128) >> 8).clamp(0, 255) as u8;
            rgb.push(r);
            rgb.push(g);
            rgb.push(b);
        }
    }

    let mut jpeg = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut jpeg, quality);
    enc.encode(&rgb, pw as u32, ph as u32, ColorType::Rgb8.into())
        .ok()?;
    Some(jpeg)
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}
