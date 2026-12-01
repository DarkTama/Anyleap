//! Live phone camera decode-to-virtual-camera pipeline (`scrcpy-server` -> MF H.264 MFT -> `NV12` SHM).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyleap_vcam_ipc::win_ipc::{now_100ns, to_wide_null, SharedFrameWriter, TelemetryHost};
use anyleap_vcam_ipc::{
    nv12_frame_size, nv12_transform_fit, render_placeholder_nv12, SharedFrameState, DEFAULT_FPS,
    DEFAULT_HEIGHT, DEFAULT_WIDTH, VCAM_CLSID_STR, VCAM_DIR, VCAM_FRIENDLY_NAME,
};
use tauri::AppHandle;
use windows::core::PCWSTR;
use windows::Win32::Media::KernelStreaming::KSCATEGORY_VIDEO_CAMERA;
use windows::Win32::Media::MediaFoundation::{
    IMFVirtualCamera, MFCreateVirtualCamera, MFShutdown, MFStartup,
    MFVirtualCameraAccess_CurrentUser, MFVirtualCameraLifetime_Session,
    MFVirtualCameraType_SoftwareCameraSource, MFSTARTUP_NOSOCKET, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use crate::commands::CameraSettings;

use super::mf_decoder::MfH264Decoder;
use super::scrcpy_stream::ScrcpyCameraSession;

#[derive(Debug, Clone)]
pub struct VcamTransformState {
    pub rotation_deg: u16,
    pub mirror_horizontal: bool,
    pub zoom_x: f32,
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

pub struct LiveVcamSession {
    pub session_id: String,
    pub serial: String,
    vcam: SendVirtualCamera,
    telemetry: TelemetryHost,
    stop_flag: Arc<AtomicBool>,
    restart_stream: Arc<AtomicBool>,
    transform: Arc<Mutex<VcamTransformState>>,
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
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
                .map_err(|e| format!("MFStartup failed: {e:?}"))?;
            let friendly_w = to_wide_null(VCAM_FRIENDLY_NAME);
            let clsid_w = to_wide_null(VCAM_CLSID_STR);
            let cats = [KSCATEGORY_VIDEO_CAMERA];
            let cam = MFCreateVirtualCamera(
                MFVirtualCameraType_SoftwareCameraSource,
                MFVirtualCameraLifetime_Session,
                MFVirtualCameraAccess_CurrentUser,
                PCWSTR(friendly_w.as_ptr()),
                PCWSTR(clsid_w.as_ptr()),
                Some(&cats),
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
            zoom_x: 1.0,
            torch: settings.torch,
        }));

        let app_clone = app.clone();
        let serial_owned = serial.to_string();
        let settings_clone = settings.clone();
        let stop_w = Arc::clone(&stop_flag);
        let restart_w = Arc::clone(&restart_stream);
        let transform_w = Arc::clone(&transform);

        let worker = std::thread::spawn(move || {
            run_pipeline_loop(
                app_clone,
                serial_owned,
                settings_clone,
                writer,
                out_w,
                out_h,
                stop_w,
                restart_w,
                transform_w,
            );
        });

        Ok(Self {
            session_id,
            serial: serial.to_string(),
            vcam: SendVirtualCamera(vcam),
            telemetry,
            stop_flag,
            restart_stream,
            transform,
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

    pub fn set_torch(&self, enabled: bool) {
        let mut t = self.transform.lock().unwrap();
        if t.torch != enabled {
            t.torch = enabled;
            self.restart_stream.store(true, Ordering::Release);
        }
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
    settings: CameraSettings,
    mut writer: SharedFrameWriter,
    out_w: u32,
    out_h: u32,
    stop_flag: Arc<AtomicBool>,
    restart_stream: Arc<AtomicBool>,
    transform: Arc<Mutex<VcamTransformState>>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let mut out_buf = vec![0u8; nv12_frame_size(out_w, out_h)];
    let mut seq = 0u64;
    let mut placeholder_idx = 0u64;

    while !stop_flag.load(Ordering::Acquire) {
        restart_stream.store(false, Ordering::Release);
        let torch = transform.lock().unwrap().torch;

        match ScrcpyCameraSession::connect(&app, &serial, &settings, torch) {
            Ok(mut session) => {
                let mut decoder =
                    match MfH264Decoder::new(session.header.width, session.header.height) {
                        Ok(d) => d,
                        Err(_) => {
                            emit_placeholder_burst(
                                &mut writer,
                                &mut out_buf,
                                out_w,
                                out_h,
                                &mut seq,
                                &mut placeholder_idx,
                                &stop_flag,
                            );
                            continue;
                        }
                    };

                while !stop_flag.load(Ordering::Acquire) && !restart_stream.load(Ordering::Acquire)
                {
                    match session.read_packet() {
                        Ok(Some(pkt)) => {
                            if let Ok(frames) =
                                decoder.push_packet(pkt.is_config, &pkt.payload, pkt.pts_us)
                            {
                                for frame in frames {
                                    let t = transform.lock().unwrap().clone();
                                    nv12_transform_fit(
                                        &frame.nv12,
                                        frame.width,
                                        frame.height,
                                        &mut out_buf,
                                        out_w,
                                        out_h,
                                        t.rotation_deg,
                                        t.mirror_horizontal,
                                        t.zoom_x,
                                    );
                                    seq = seq.wrapping_add(1);
                                    let _ = writer.write_frame(
                                        &out_buf,
                                        seq,
                                        frame.pts_100ns,
                                        SharedFrameState::Streaming,
                                    );
                                }
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
            }
            Err(_) => {
                emit_placeholder_burst(
                    &mut writer,
                    &mut out_buf,
                    out_w,
                    out_h,
                    &mut seq,
                    &mut placeholder_idx,
                    &stop_flag,
                );
            }
        }

        if !stop_flag.load(Ordering::Acquire) && !restart_stream.load(Ordering::Acquire) {
            emit_placeholder_burst(
                &mut writer,
                &mut out_buf,
                out_w,
                out_h,
                &mut seq,
                &mut placeholder_idx,
                &stop_flag,
            );
        }
    }

    unsafe {
        CoUninitialize();
    }
}

fn emit_placeholder_burst(
    writer: &mut SharedFrameWriter,
    out_buf: &mut [u8],
    out_w: u32,
    out_h: u32,
    seq: &mut u64,
    placeholder_idx: &mut u64,
    stop_flag: &AtomicBool,
) {
    // Emit ~1 second of 15fps placeholder frames before next reconnect attempt.
    for _ in 0..15 {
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
