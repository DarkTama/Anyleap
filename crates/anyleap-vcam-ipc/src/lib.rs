//! Cross-session NV12 shared frame ring, telemetry buffer, and SDDL helpers
//! for the AnyLeap Windows 11 Media Foundation virtual camera.

pub mod nv12;

#[cfg(windows)]
pub mod win_ipc;

use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering};

pub use nv12::{
    nv12_frame_size, nv12_transform, nv12_transform_fit, render_placeholder_nv12,
    render_test_card_nv12, FitMode, Nv12TransformParams,
};

pub const VCAM_CLSID_STR: &str = "{B8F5C21D-6E3B-4A9F-8D42-9C3F5E2A9B10}";
pub const VCAM_CLSID_U128: u128 = 0xb8f5c21d_6e3b_4a9f_8d42_9c3f5e2a9b10;
pub const VCAM_FRIENDLY_NAME: &str = "AnyLeap Camera";

pub const VCAM_DIR: &str = r"C:\ProgramData\AnyLeap\vcam";
pub const FRAMES_SHM_FILE: &str = r"C:\ProgramData\AnyLeap\vcam\frames.shm";
pub const TELEMETRY_SHM_FILE: &str = r"C:\ProgramData\AnyLeap\vcam\telemetry.shm";
pub const GLOBAL_FRAME_EVENT: &str = r"Global\AnyLeapVCamFrameEvent";

pub const SHM_MAGIC: u32 = 0x414C_5643; // "ALVC"
pub const TELEMETRY_MAGIC: u32 = 0x414C_5654; // "ALVT"
pub const SHM_VERSION: u32 = 1;
pub const SLOT_COUNT: usize = 3;

pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 720;
pub const DEFAULT_FPS: u32 = 30;
pub const MAX_WIDTH: u32 = 3840;
pub const MAX_HEIGHT: u32 = 2160;
pub const MAX_SLOT_CAPACITY: usize = nv12_frame_size(1920, 1080);

/// Lifecycle state communicated from `anyleap.exe` to `anyleap_vcam.dll`.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharedFrameState {
    Stopped = 0,
    Streaming = 1,
    Placeholder = 2,
    Reconnecting = 3,
}

impl SharedFrameState {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Streaming,
            2 => Self::Placeholder,
            3 => Self::Reconnecting,
            _ => Self::Stopped,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Streaming => "streaming",
            Self::Placeholder => "placeholder",
            Self::Reconnecting => "reconnecting",
        }
    }
}

/// Header for `frames.shm` (strictly single-writer `anyleap.exe`, read-only to `LOCAL SERVICE`).
#[repr(C, align(64))]
pub struct SharedFrameHeader {
    pub magic: u32,
    pub version: u32,
    pub writer_pid: u32,
    pub writer_session_id: u32,
    pub state: AtomicU32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub slot_capacity: u32,
    pub active_slot: AtomicU32,
    pub frame_seq: AtomicU64,
    pub timestamp_100ns: AtomicI64,
    pub writer_sid_len: u32,
    pub writer_sid: [u8; 64],
}

impl SharedFrameHeader {
    /// Validates header magic, version, dimensions, stride, slot index, and total mapping size.
    pub fn validate(&self, total_bytes: usize) -> Result<(), &'static str> {
        if self.magic != SHM_MAGIC {
            return Err("invalid frames.shm magic");
        }
        if self.version != SHM_VERSION {
            return Err("unsupported frames.shm version");
        }
        if self.width < 2 || self.width > MAX_WIDTH || (self.width & 1) != 0 {
            return Err("invalid width");
        }
        if self.height < 2 || self.height > MAX_HEIGHT || (self.height & 1) != 0 {
            return Err("invalid height");
        }
        if self.stride < self.width {
            return Err("stride smaller than width");
        }
        if self.fps_num == 0 || self.fps_den == 0 {
            return Err("invalid fps");
        }
        let slot = self.active_slot.load(Ordering::Acquire);
        if slot >= SLOT_COUNT as u32 {
            return Err("active_slot out of bounds");
        }
        let frame_bytes = nv12_frame_size(self.width, self.height);
        let cap = self.slot_capacity as usize;
        if cap < frame_bytes {
            return Err("slot_capacity smaller than frame size");
        }
        let required = std::mem::size_of::<Self>()
            .checked_add(SLOT_COUNT.checked_mul(cap).ok_or("slot overflow")?)
            .ok_or("size overflow")?;
        if total_bytes < required {
            return Err("mapping smaller than header + slots");
        }
        Ok(())
    }
}

/// Dedicated 1-page telemetry header (`telemetry.shm`) writable by `LOCAL SERVICE` (`FrameServer`).
#[repr(C, align(64))]
pub struct TelemetryHeader {
    pub magic: u32,
    pub version: u32,
    pub consumer_count: AtomicU32,
    pub last_consumer_pid: AtomicU32,
    pub last_heartbeat_100ns: AtomicI64,
}

impl TelemetryHeader {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.magic != TELEMETRY_MAGIC {
            return Err("invalid telemetry.shm magic");
        }
        if self.version != SHM_VERSION {
            return Err("unsupported telemetry.shm version");
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FrameSnapshot {
    pub seq: u64,
    pub state: SharedFrameState,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub timestamp_100ns: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetrySnapshot {
    pub consumer_count: u32,
    pub last_consumer_pid: u32,
    pub last_heartbeat_100ns: i64,
}

/// Validates an ASCII Windows SID string (e.g. `S-1-5-21-...`).
pub fn validate_sid_ascii(sid: &str) -> bool {
    sid.starts_with("S-1-")
        && sid.len() <= 64
        && sid
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
}

/// SDDL for `frames.shm`: `CurrentUser` full, `LOCAL SERVICE` (`S-1-5-19`) strictly read-only (`FR`).
pub fn build_frames_sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user_sid})(A;;FR;;;S-1-5-19)")
}

/// SDDL for `telemetry.shm`: `CurrentUser` and `LOCAL SERVICE` (`S-1-5-19`) read/write (`GA`).
pub fn build_telemetry_sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user_sid})(A;;GA;;;S-1-5-19)")
}

/// SDDL for `Global\AnyLeapVCamFrameEvent`: `LOCAL SERVICE` full, `CurrentUser` `EVENT_ALL_ACCESS`.
pub fn build_event_sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;S-1-5-19)(A;;0x001F0003;;;{user_sid})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::fence;
    use std::sync::Arc;
    use std::thread;

    fn valid_header(width: u32, height: u32) -> SharedFrameHeader {
        let cap = nv12_frame_size(width, height) as u32;
        SharedFrameHeader {
            magic: SHM_MAGIC,
            version: SHM_VERSION,
            writer_pid: 1234,
            writer_session_id: 1,
            state: AtomicU32::new(SharedFrameState::Streaming as u32),
            width,
            height,
            stride: width,
            fps_num: 30,
            fps_den: 1,
            slot_capacity: cap,
            active_slot: AtomicU32::new(0),
            frame_seq: AtomicU64::new(1),
            timestamp_100ns: AtomicI64::new(0),
            writer_sid_len: 0,
            writer_sid: [0; 64],
        }
    }

    #[test]
    fn shared_frame_header_validation_rejects_bad_fields() {
        let cap = nv12_frame_size(1280, 720);
        let total = std::mem::size_of::<SharedFrameHeader>() + SLOT_COUNT * cap;

        let ok = valid_header(1280, 720);
        assert!(ok.validate(total).is_ok());

        let mut bad_magic = valid_header(1280, 720);
        bad_magic.magic = 0xDEAD_BEEF;
        assert!(bad_magic.validate(total).is_err());

        let mut bad_ver = valid_header(1280, 720);
        bad_ver.version = 99;
        assert!(bad_ver.validate(total).is_err());

        let mut bad_w = valid_header(1280, 720);
        bad_w.width = MAX_WIDTH + 2;
        assert!(bad_w.validate(total).is_err());

        let mut odd_w = valid_header(1280, 720);
        odd_w.width = 1281;
        assert!(odd_w.validate(total).is_err());

        let mut bad_h = valid_header(1280, 720);
        bad_h.height = MAX_HEIGHT + 2;
        assert!(bad_h.validate(total).is_err());

        let mut bad_stride = valid_header(1280, 720);
        bad_stride.stride = 640;
        assert!(bad_stride.validate(total).is_err());

        let bad_slot = valid_header(1280, 720);
        bad_slot.active_slot.store(3, Ordering::SeqCst);
        assert!(bad_slot.validate(total).is_err());

        assert!(ok.validate(total - 1).is_err());
    }

    #[test]
    fn telemetry_header_validation_and_atomic_counts() {
        let tel = TelemetryHeader {
            magic: TELEMETRY_MAGIC,
            version: SHM_VERSION,
            consumer_count: AtomicU32::new(0),
            last_consumer_pid: AtomicU32::new(0),
            last_heartbeat_100ns: AtomicI64::new(0),
        };
        assert!(tel.validate().is_ok());
        assert_eq!(tel.consumer_count.fetch_add(1, Ordering::AcqRel), 0);
        assert_eq!(tel.consumer_count.load(Ordering::Acquire), 1);
        assert_eq!(tel.consumer_count.fetch_sub(1, Ordering::AcqRel), 1);

        let bad = TelemetryHeader {
            magic: SHM_MAGIC,
            version: SHM_VERSION,
            consumer_count: AtomicU32::new(0),
            last_consumer_pid: AtomicU32::new(0),
            last_heartbeat_100ns: AtomicI64::new(0),
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn seqlock_ring_roundtrip_has_no_torn_frames() {
        let frame_bytes = nv12_frame_size(64, 64);
        let header = Arc::new(valid_header(64, 64));
        // The writer publishes from seq 1; until then the reader must see "no frame yet".
        header.frame_seq.store(0, Ordering::SeqCst);
        let slots = Arc::new(vec![
            std::sync::Mutex::new(vec![0u8; frame_bytes]),
            std::sync::Mutex::new(vec![0u8; frame_bytes]),
            std::sync::Mutex::new(vec![0u8; frame_bytes]),
        ]);

        let h_w = Arc::clone(&header);
        let s_w = Arc::clone(&slots);
        let writer = thread::spawn(move || {
            for seq in 1u64..=200 {
                let cur = h_w.active_slot.load(Ordering::Relaxed) as usize;
                let next = (cur + 1) % SLOT_COUNT;
                let tag = (seq & 0xFF) as u8;
                {
                    let mut buf = s_w[next].lock().unwrap();
                    buf.fill(tag);
                }
                fence(Ordering::Release);
                h_w.active_slot.store(next as u32, Ordering::Release);
                h_w.frame_seq.store(seq, Ordering::Release);
            }
        });

        let h_r = Arc::clone(&header);
        let s_r = Arc::clone(&slots);
        let reader = thread::spawn(move || {
            let mut local = vec![0u8; frame_bytes];
            for _ in 0..200 {
                for _attempt in 0..8 {
                    let seq1 = h_r.frame_seq.load(Ordering::Acquire);
                    let slot = (h_r.active_slot.load(Ordering::Acquire) as usize) % SLOT_COUNT;
                    {
                        let buf = s_r[slot].lock().unwrap();
                        local.copy_from_slice(&buf);
                    }
                    fence(Ordering::Acquire);
                    let seq2 = h_r.frame_seq.load(Ordering::Acquire);
                    if seq1 == seq2 && seq1 > 0 {
                        let first = local[0];
                        assert!(local.iter().all(|&b| b == first));
                        let cur_tag = (seq1 & 0xFF) as u8;
                        let next_tag = ((seq1 + 1) & 0xFF) as u8;
                        assert!(first == cur_tag || first == next_tag);
                        break;
                    }
                }
            }
        });

        writer.join().unwrap();
        reader.join().unwrap();
    }

    #[test]
    fn nv12_generators_produce_valid_non_black_frames() {
        for &(w, h) in &[(1280u32, 720u32), (1920u32, 1080u32)] {
            let size = nv12_frame_size(w, h);
            let mut buf = vec![0u8; size];

            render_test_card_nv12(&mut buf, w, h, 5);
            let y_len = (w as usize) * (h as usize);
            let max_y = *buf[..y_len].iter().max().unwrap();
            let min_y = *buf[..y_len].iter().min().unwrap();
            assert!(max_y >= 200, "test card should have bright luma");
            assert!(min_y >= 16, "test card luma should stay >= studio black");

            render_placeholder_nv12(&mut buf, w, h, 3);
            let ph_max_y = *buf[..y_len].iter().max().unwrap();
            assert!(ph_max_y >= 180, "placeholder should have visible accent");
        }
    }

    #[test]
    fn sddl_builders_enforce_least_privilege() {
        let sid = "S-1-5-21-1000-2000-3000-1001";
        assert!(validate_sid_ascii(sid));
        assert!(!validate_sid_ascii("Everyone"));

        let frames = build_frames_sddl(sid);
        assert!(frames.contains("(A;;FR;;;S-1-5-19)"));
        assert!(!frames.contains("S-1-5-19)") || frames.contains("(A;;FR;;;S-1-5-19)"));
        assert!(!frames.contains(";;;WD)"));
        assert!(!frames.contains(";;;BU)"));

        let tel = build_telemetry_sddl(sid);
        assert!(tel.contains("(A;;GA;;;S-1-5-19)"));
        assert!(!tel.contains(";;;WD)"));

        let ev = build_event_sddl(sid);
        assert!(ev.contains("(A;;GA;;;S-1-5-19)"));
        assert!(ev.contains(&format!("(A;;0x001F0003;;;{sid})")));
    }

    #[test]
    fn nv12_transform_identity_mirror_rotate_and_zoom() {
        let w = 8u32;
        let h = 4u32;
        let sz = nv12_frame_size(w, h);
        let mut src = vec![0u8; sz];
        for y in 0..h as usize {
            for x in 0..w as usize {
                src[y * w as usize + x] = 50 + (x as u8) * 10 + (y as u8);
            }
        }
        let y_len = (w * h) as usize;
        for uv_row in 0..(h as usize / 2) {
            for uv_col in (0..w as usize).step_by(2) {
                let idx = y_len + uv_row * w as usize + uv_col;
                src[idx] = 60 + uv_col as u8; // U
                src[idx + 1] = 200 - uv_col as u8; // V
            }
        }

        // Identity fast path
        let mut dst = vec![0u8; sz];
        nv12_transform_fit(&src, w, h, &mut dst, w, h, 0, false, 1.0);
        assert_eq!(dst, src);

        // Horizontal mirror reverses Y columns and preserves [U, V] pair ordering
        nv12_transform_fit(&src, w, h, &mut dst, w, h, 0, true, 1.0);
        assert_eq!(dst[0], src[w as usize - 1]);
        assert_eq!(dst[w as usize - 1], src[0]);
        assert_eq!(dst[y_len], src[y_len + w as usize - 2]); // U stays U
        assert_eq!(dst[y_len + 1], src[y_len + w as usize - 1]); // V stays V

        // 90-degree rotation into same 8x4 landscape canvas creates studio-black pillarbox bars
        let mut rot_dst = vec![0u8; sz];
        nv12_transform_fit(&src, w, h, &mut rot_dst, w, h, 90, false, 1.0);
        assert_eq!(rot_dst[0], 16); // left pillarbox Y=16
        assert_eq!(rot_dst[w as usize - 1], 16); // right pillarbox Y=16
        assert!(rot_dst[2] >= 50 && rot_dst[3] >= 50); // centered 2-px wide content

        // 2x digital zoom samples center region (x=2..6)
        let mut zoom_dst = vec![0u8; sz];
        nv12_transform_fit(&src, w, h, &mut zoom_dst, w, h, 0, false, 2.0);
        assert_eq!(zoom_dst[0], src[w as usize + 2]);

        // Fill mode on rotated 90° fills edge-to-edge (no Y=16 pillarbox bars) and pan shifts crop
        let mut fill_dst = vec![0u8; sz];
        nv12_transform(
            &src,
            w,
            h,
            &mut fill_dst,
            w,
            h,
            Nv12TransformParams {
                rotation_deg: 90,
                mirror_h: false,
                fit_mode: FitMode::Fill,
                zoom_x: 1.0,
                pan_x: 0.0,
                pan_y: 0.0,
            },
        );
        assert!(fill_dst[0] >= 50);
        assert!(fill_dst[w as usize - 1] >= 50);

        let mut pan_top = vec![0u8; sz];
        let mut pan_bot = vec![0u8; sz];
        nv12_transform(
            &src,
            w,
            h,
            &mut pan_top,
            w,
            h,
            Nv12TransformParams {
                rotation_deg: 0,
                mirror_h: false,
                fit_mode: FitMode::Fill,
                zoom_x: 2.0,
                pan_x: -1.0,
                pan_y: -1.0,
            },
        );
        nv12_transform(
            &src,
            w,
            h,
            &mut pan_bot,
            w,
            h,
            Nv12TransformParams {
                rotation_deg: 0,
                mirror_h: false,
                fit_mode: FitMode::Fill,
                zoom_x: 2.0,
                pan_x: 1.0,
                pan_y: 1.0,
            },
        );
        assert_ne!(pan_top[0], pan_bot[0]);
    }
}
