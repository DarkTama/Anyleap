//! Direct `scrcpy-server` camera socket client (`--video-source=camera`, H.264).

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tauri::AppHandle;

use crate::commands::{resolve_server_path, CameraSettings};

pub const SCRCPY_SERVER_VERSION: &str = "5.0.1";
pub const SC_PACKET_FLAG_CONFIG: u64 = 1u64 << 63;
pub const SC_PACKET_FLAG_KEYFRAME: u64 = 1u64 << 62;
pub const SC_PACKET_PTS_MASK: u64 = !(SC_PACKET_FLAG_CONFIG | SC_PACKET_FLAG_KEYFRAME);
pub const MAX_PACKET_SIZE: usize = 16 * 1024 * 1024;
const REMOTE_SERVER_PATH: &str = "/data/local/tmp/scrcpy-server.jar";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamHeader {
    pub device_name: String,
    pub codec_id: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPacket {
    pub is_config: bool,
    pub is_keyframe: bool,
    pub pts_us: u64,
    pub payload: Vec<u8>,
}

/// Parses `scrcpy-server 5.0.1` initial handshake:
/// 1-byte dummy byte + 64-byte NUL-padded device name + 12-byte big-endian codec/width/height.
pub fn parse_stream_header<R: Read>(reader: &mut R) -> Result<StreamHeader, String> {
    let mut dummy = [0u8; 1];
    reader
        .read_exact(&mut dummy)
        .map_err(|e| format!("failed to read scrcpy dummy byte: {e}"))?;

    let mut name_buf = [0u8; 64];
    reader
        .read_exact(&mut name_buf)
        .map_err(|e| format!("failed to read scrcpy device name: {e}"))?;
    let end = name_buf
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(name_buf.len());
    let device_name = String::from_utf8_lossy(&name_buf[..end]).trim().to_string();

    let mut meta = [0u8; 12];
    reader
        .read_exact(&mut meta)
        .map_err(|e| format!("failed to read scrcpy codec header: {e}"))?;
    let codec_id = u32::from_be_bytes([meta[0], meta[1], meta[2], meta[3]]);
    let width = u32::from_be_bytes([meta[4], meta[5], meta[6], meta[7]]);
    let height = u32::from_be_bytes([meta[8], meta[9], meta[10], meta[11]]);

    Ok(StreamHeader {
        device_name,
        codec_id,
        width,
        height,
    })
}

/// Reads a single 12-byte-framed `scrcpy-server` video packet.
/// Returns `Ok(None)` on clean EOF at packet boundary.
pub fn read_video_packet<R: Read>(reader: &mut R) -> Result<Option<VideoPacket>, String> {
    let mut hdr = [0u8; 12];
    let mut read_so_far = 0usize;
    while read_so_far < hdr.len() {
        match reader.read(&mut hdr[read_so_far..]) {
            Ok(0) => {
                if read_so_far == 0 {
                    return Ok(None);
                }
                return Err("unexpected EOF in scrcpy packet header".to_string());
            }
            Ok(n) => read_so_far += n,
            Err(e) => return Err(format!("scrcpy socket read error: {e}")),
        }
    }

    let pts_flags = u64::from_be_bytes(hdr[0..8].try_into().unwrap());
    let size = u32::from_be_bytes(hdr[8..12].try_into().unwrap()) as usize;
    if size > MAX_PACKET_SIZE {
        return Err(format!(
            "scrcpy packet size {size} exceeds max {MAX_PACKET_SIZE}"
        ));
    }

    let mut payload = vec![0u8; size];
    if size > 0 {
        reader
            .read_exact(&mut payload)
            .map_err(|e| format!("failed to read scrcpy packet payload ({size} bytes): {e}"))?;
    }

    Ok(Some(VideoPacket {
        is_config: (pts_flags & SC_PACKET_FLAG_CONFIG) != 0,
        is_keyframe: (pts_flags & SC_PACKET_FLAG_KEYFRAME) != 0,
        pts_us: pts_flags & SC_PACKET_PTS_MASK,
        payload,
    }))
}

/// Builds `app_process` arguments for `scrcpy-server 5.0.1` camera mode (forced H.264, no audio).
pub fn build_scrcpy_camera_server_args(
    scid: u32,
    settings: &CameraSettings,
    torch: bool,
) -> Vec<String> {
    let mut args = vec![
        "com.genymobile.scrcpy.Server".to_string(),
        SCRCPY_SERVER_VERSION.to_string(),
        format!("scid={scid:08x}"),
        "video_source=camera".to_string(),
        "video_codec=h264".to_string(),
        "tunnel_forward=true".to_string(),
        "send_frame_meta=true".to_string(),
        "audio=false".to_string(),
        "control=false".to_string(),
    ];

    if let Some(ref id) = settings.camera_id {
        if !id.is_empty() {
            args.push(format!("camera_id={id}"));
        }
    } else if !settings.facing.is_empty() {
        args.push(format!("camera_facing={}", settings.facing));
    }

    let size = settings
        .size
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("1280x720");
    args.push(format!("camera_size={size}"));

    if let Some(fps) = settings.fps {
        if fps > 0 {
            args.push(format!("camera_fps={fps}"));
        }
    }
    if settings.high_speed {
        args.push("camera_high_speed=true".to_string());
    }
    if torch {
        args.push("camera_torch=true".to_string());
    }
    if let Some(br) = settings.video_bit_rate {
        if br > 0 {
            args.push(format!("video_bit_rate={br}"));
        }
    }
    args
}

pub fn resolve_adb_binary() -> PathBuf {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("adb.exe"));
            candidates.push(dir.join("adb"));
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(
        manifest_dir
            .join("binaries")
            .join("adb-x86_64-pc-windows-msvc.exe"),
    );
    candidates.push(manifest_dir.join("binaries").join("adb.exe"));
    candidates.push(manifest_dir.join("binaries").join("adb"));

    candidates
        .into_iter()
        .find(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("adb"))
}

fn new_adb_command(adb_path: &PathBuf) -> Command {
    let mut cmd = Command::new(adb_path);
    cmd.env("ADB_MDNS_OPENSCREEN", "0")
        .env("ADB_MDNS_AUTO_CONNECT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn allocate_local_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("failed to bind ephemeral TCP port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("failed to read local TCP addr: {e}"))?
        .port();
    Ok(port)
}

pub struct ScrcpyCameraSession {
    adb_path: PathBuf,
    serial: String,
    port: u16,
    child: Child,
    stream: TcpStream,
    pub header: StreamHeader,
}

impl ScrcpyCameraSession {
    pub fn connect(
        app: &AppHandle,
        serial: &str,
        settings: &CameraSettings,
        torch: bool,
    ) -> Result<Self, String> {
        let server_path = resolve_server_path(app)
            .ok_or_else(|| "scrcpy-server binary was not found".to_string())?;
        let adb_path = resolve_adb_binary();

        let push_out = new_adb_command(&adb_path)
            .args([
                "-s",
                serial,
                "push",
                &server_path.to_string_lossy(),
                REMOTE_SERVER_PATH,
            ])
            .output()
            .map_err(|e| format!("failed to run adb push scrcpy-server: {e}"))?;
        if !push_out.status.success() {
            return Err(format!(
                "adb push scrcpy-server failed: {}",
                String::from_utf8_lossy(&push_out.stderr).trim()
            ));
        }

        let scid = rand::random::<u32>() & 0x7FFF_FFFF;
        let port = allocate_local_port()?;
        let local_spec = format!("tcp:{port}");
        let remote_spec = format!("localabstract:scrcpy_{scid:08x}");

        let fwd_out = new_adb_command(&adb_path)
            .args(["-s", serial, "forward", &local_spec, &remote_spec])
            .output()
            .map_err(|e| format!("failed to run adb forward: {e}"))?;
        if !fwd_out.status.success() {
            return Err(format!(
                "adb forward failed: {}",
                String::from_utf8_lossy(&fwd_out.stderr).trim()
            ));
        }

        let server_args = build_scrcpy_camera_server_args(scid, settings, torch);
        let shell_cmd = format!(
            "CLASSPATH={REMOTE_SERVER_PATH} app_process / {}",
            server_args.join(" ")
        );

        let mut child = new_adb_command(&adb_path)
            .args(["-s", serial, "shell", &shell_cmd])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                let _ = new_adb_command(&adb_path)
                    .args(["-s", serial, "forward", "--remove", &local_spec])
                    .output();
                format!("failed to spawn scrcpy-server: {e}")
            })?;

        let deadline = Instant::now() + Duration::from_secs(4);
        let addr = format!("127.0.0.1:{port}");
        let mut connected = None;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                let _ = new_adb_command(&adb_path)
                    .args(["-s", serial, "forward", "--remove", &local_spec])
                    .output();
                return Err(format!("scrcpy-server exited early with {status}"));
            }
            if let Ok(s) = TcpStream::connect(&addr) {
                connected = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(60));
        }

        let mut stream = match connected {
            Some(s) => s,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = new_adb_command(&adb_path)
                    .args(["-s", serial, "forward", "--remove", &local_spec])
                    .output();
                return Err("timed out connecting to scrcpy-server camera socket".to_string());
            }
        };

        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let header = parse_stream_header(&mut stream)?;

        Ok(Self {
            adb_path,
            serial: serial.to_string(),
            port,
            child,
            stream,
            header,
        })
    }

    pub fn read_packet(&mut self) -> Result<Option<VideoPacket>, String> {
        read_video_packet(&mut self.stream)
    }
}

impl Drop for ScrcpyCameraSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let local_spec = format!("tcp:{}", self.port);
        let _ = new_adb_command(&self.adb_path)
            .args(["-s", &self.serial, "forward", "--remove", &local_spec])
            .output();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_scrcpy_stream_header() {
        let mut raw = Vec::new();
        raw.push(0x00); // dummy byte
        let mut name = [0u8; 64];
        name[..7].copy_from_slice(b"Pixel 8");
        raw.extend_from_slice(&name);
        raw.extend_from_slice(&0x6832_3634u32.to_be_bytes()); // "h264"
        raw.extend_from_slice(&1280u32.to_be_bytes());
        raw.extend_from_slice(&720u32.to_be_bytes());

        let hdr = parse_stream_header(&mut Cursor::new(raw)).unwrap();
        assert_eq!(hdr.device_name, "Pixel 8");
        assert_eq!(hdr.codec_id, 0x6832_3634);
        assert_eq!(hdr.width, 1280);
        assert_eq!(hdr.height, 720);
    }

    #[test]
    fn parses_video_packets_flags_pts_and_eof() {
        let mut raw = Vec::new();
        // Config packet
        raw.extend_from_slice(&SC_PACKET_FLAG_CONFIG.to_be_bytes());
        raw.extend_from_slice(&3u32.to_be_bytes());
        raw.extend_from_slice(&[0x00, 0x00, 0x01]);
        // Keyframe packet with PTS=12345
        let flags_pts = SC_PACKET_FLAG_KEYFRAME | 12_345u64;
        raw.extend_from_slice(&flags_pts.to_be_bytes());
        raw.extend_from_slice(&2u32.to_be_bytes());
        raw.extend_from_slice(&[0xAA, 0xBB]);

        let mut cur = Cursor::new(raw);
        let p1 = read_video_packet(&mut cur).unwrap().unwrap();
        assert!(p1.is_config);
        assert!(!p1.is_keyframe);
        assert_eq!(p1.payload, vec![0x00, 0x00, 0x01]);

        let p2 = read_video_packet(&mut cur).unwrap().unwrap();
        assert!(!p2.is_config);
        assert!(p2.is_keyframe);
        assert_eq!(p2.pts_us, 12_345);
        assert_eq!(p2.payload, vec![0xAA, 0xBB]);

        assert!(read_video_packet(&mut cur).unwrap().is_none());
    }

    #[test]
    fn rejects_oversized_packet() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&0u64.to_be_bytes());
        raw.extend_from_slice(&((MAX_PACKET_SIZE as u32) + 1).to_be_bytes());
        let err = read_video_packet(&mut Cursor::new(raw)).unwrap_err();
        assert!(err.contains("exceeds max"));
    }

    #[test]
    fn builds_camera_server_args_forcing_h264() {
        let settings = CameraSettings {
            facing: "back".to_string(),
            camera_id: None,
            size: Some("1920x1080".to_string()),
            fps: Some(60),
            high_speed: true,
            torch: false,
            no_audio: false,
            embedded: false,
            orientation: Some("270".to_string()),
            video_bit_rate: Some(8_000_000),
            video_buffer: None,
            virtual_camera: Some(true),
            mirror_horizontal: false,
        };
        let args = build_scrcpy_camera_server_args(0x1234abcd, &settings, true);
        assert!(args.contains(&"video_source=camera".to_string()));
        assert!(args.contains(&"video_codec=h264".to_string()));
        assert!(args.contains(&"audio=false".to_string()));
        assert!(args.contains(&"camera_size=1920x1080".to_string()));
        assert!(args.contains(&"camera_fps=60".to_string()));
        assert!(args.contains(&"camera_torch=true".to_string()));
        assert!(args.contains(&"camera_high_speed=true".to_string()));
        assert!(args.contains(&"video_bit_rate=8000000".to_string()));
    }
}
