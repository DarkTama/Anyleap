//! Win32 file-backed shared memory (`frames.shm` + `telemetry.shm`) and `Global\` event IPC.

use std::ffi::c_void;
use std::ptr::{copy_nonoverlapping, null_mut};
use std::sync::atomic::{fence, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL,
    INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_ALWAYS,
    OPEN_EXISTING,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READONLY, PAGE_READWRITE,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenEventW, OpenProcessToken, SetEvent,
    WaitForSingleObject, EVENT_MODIFY_STATE,
};

use crate::{
    build_event_sddl, build_frames_sddl, build_telemetry_sddl, nv12_frame_size, validate_sid_ascii,
    FrameSnapshot, SharedFrameHeader, SharedFrameState, TelemetryHeader, TelemetrySnapshot,
    FRAMES_SHM_FILE, GLOBAL_FRAME_EVENT, MAX_SLOT_CAPACITY, SHM_MAGIC, SHM_VERSION, SLOT_COUNT,
    TELEMETRY_MAGIC, TELEMETRY_SHM_FILE,
};

const SYNCHRONIZE_ACCESS: u32 = 0x0010_0000;
const TELEMETRY_SHM_BYTES: usize = 4096;

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn now_100ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_nanos() / 100) as i64)
        .unwrap_or(0)
}

pub fn current_process_sid_string() -> Result<String, String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| format!("OpenProcessToken failed: {e:?}"))?;

        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return Err("GetTokenInformation returned needed=0".to_string());
        }

        let mut buf = vec![0u8; needed as usize];
        let res = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut c_void),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        res.map_err(|e| format!("GetTokenInformation(TokenUser) failed: {e:?}"))?;

        let token_user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_pwstr = PWSTR::null();
        ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr)
            .map_err(|e| format!("ConvertSidToStringSidW failed: {e:?}"))?;

        let mut len = 0usize;
        while *sid_pwstr.0.add(len) != 0 {
            len += 1;
        }
        let sid_str = String::from_utf16_lossy(std::slice::from_raw_parts(sid_pwstr.0, len));
        let _ = LocalFree(Some(HLOCAL(sid_pwstr.0 as *mut c_void)));
        Ok(sid_str)
    }
}

struct OwnedSecurityDescriptor(PSECURITY_DESCRIPTOR);

impl Drop for OwnedSecurityDescriptor {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0 .0)));
            }
        }
    }
}

fn security_descriptor_from_sddl(sddl: &str) -> Result<OwnedSecurityDescriptor, String> {
    let wide = to_wide_null(sddl);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(wide.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| {
            format!("ConvertStringSecurityDescriptorToSecurityDescriptorW({sddl}) failed: {e:?}")
        })?;
    }
    Ok(OwnedSecurityDescriptor(sd))
}

fn total_frames_shm_bytes() -> usize {
    std::mem::size_of::<SharedFrameHeader>() + SLOT_COUNT * MAX_SLOT_CAPACITY
}

/// Host-side writer for `frames.shm` (Session 1+ `anyleap.exe`).
pub struct SharedFrameWriter {
    file: HANDLE,
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    event: Option<HANDLE>,
    slot_capacity: usize,
}

unsafe impl Send for SharedFrameWriter {}

impl SharedFrameWriter {
    pub fn create(width: u32, height: u32, fps: u32) -> Result<Self, String> {
        let frame_bytes = nv12_frame_size(width, height);
        if frame_bytes > MAX_SLOT_CAPACITY {
            return Err(format!(
                "resolution {width}x{height} exceeds max slot capacity {MAX_SLOT_CAPACITY}"
            ));
        }

        let user_sid = current_process_sid_string()?;
        let sddl = build_frames_sddl(&user_sid);
        let sd = security_descriptor_from_sddl(&sddl)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0 .0,
            bInheritHandle: false.into(),
        };

        let _ = std::fs::remove_file(FRAMES_SHM_FILE);
        let path_w = to_wide_null(FRAMES_SHM_FILE);
        let file = unsafe {
            CreateFileW(
                PCWSTR(path_w.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                Some(&sa),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .map_err(|e| format!("CreateFileW({FRAMES_SHM_FILE}) failed: {e:?}"))?
        };
        if file == INVALID_HANDLE_VALUE {
            return Err("CreateFileW returned INVALID_HANDLE_VALUE".to_string());
        }

        let total_bytes = total_frames_shm_bytes();
        let mapping = unsafe {
            CreateFileMappingW(
                file,
                Some(&sa),
                PAGE_READWRITE,
                0,
                total_bytes as u32,
                PCWSTR::null(),
            )
            .map_err(|e| {
                let _ = CloseHandle(file);
                format!("CreateFileMappingW(frames.shm) failed: {e:?}")
            })?
        };

        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, total_bytes) };
        if view.Value.is_null() {
            let err = unsafe { GetLastError() };
            unsafe {
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
            }
            return Err(format!("MapViewOfFile(frames.shm) failed: {err:?}"));
        }

        unsafe {
            let hdr = &mut *(view.Value as *mut SharedFrameHeader);
            let pid = GetCurrentProcessId();
            let mut session_id = 0u32;
            let _ = ProcessIdToSessionId(pid, &mut session_id);

            hdr.magic = SHM_MAGIC;
            hdr.version = SHM_VERSION;
            hdr.writer_pid = pid;
            hdr.writer_session_id = session_id;
            hdr.state = AtomicU32::new(SharedFrameState::Placeholder as u32);
            hdr.width = width;
            hdr.height = height;
            hdr.stride = width;
            hdr.fps_num = fps.max(1);
            hdr.fps_den = 1;
            hdr.slot_capacity = MAX_SLOT_CAPACITY as u32;
            hdr.active_slot = AtomicU32::new(0);
            hdr.frame_seq = AtomicU64::new(0);
            hdr.timestamp_100ns = AtomicI64::new(0);

            let sid_bytes = user_sid.as_bytes();
            let copy_len = sid_bytes.len().min(hdr.writer_sid.len());
            hdr.writer_sid.fill(0);
            hdr.writer_sid[..copy_len].copy_from_slice(&sid_bytes[..copy_len]);
            hdr.writer_sid_len = copy_len as u32;
        }

        Ok(Self {
            file,
            mapping,
            view,
            event: None,
            slot_capacity: MAX_SLOT_CAPACITY,
        })
    }

    pub fn set_state(&self, state: SharedFrameState) {
        unsafe {
            let hdr = &*(self.view.Value as *const SharedFrameHeader);
            hdr.state.store(state as u32, Ordering::Release);
        }
    }

    pub fn try_open_event(&mut self) {
        if self.event.is_some() {
            return;
        }
        let name_w = to_wide_null(GLOBAL_FRAME_EVENT);
        unsafe {
            if let Ok(h) = OpenEventW(
                windows::Win32::System::Threading::SYNCHRONIZATION_ACCESS_RIGHTS(
                    EVENT_MODIFY_STATE.0 | SYNCHRONIZE_ACCESS,
                ),
                false,
                PCWSTR(name_w.as_ptr()),
            ) {
                self.event = Some(h);
            }
        }
    }

    pub fn write_frame(
        &mut self,
        nv12: &[u8],
        seq: u64,
        pts_100ns: i64,
        state: SharedFrameState,
    ) -> Result<(), String> {
        if nv12.len() > self.slot_capacity {
            return Err(format!(
                "frame size {} exceeds slot capacity {}",
                nv12.len(),
                self.slot_capacity
            ));
        }
        self.try_open_event();
        unsafe {
            let hdr = &*(self.view.Value as *const SharedFrameHeader);
            let cur_slot = (hdr.active_slot.load(Ordering::Relaxed) as usize) % SLOT_COUNT;
            let next_slot = (cur_slot + 1) % SLOT_COUNT;
            let base = (self.view.Value as *mut u8).add(std::mem::size_of::<SharedFrameHeader>());
            let dst = base.add(next_slot * self.slot_capacity);
            copy_nonoverlapping(nv12.as_ptr(), dst, nv12.len());
            fence(Ordering::Release);
            hdr.state.store(state as u32, Ordering::Release);
            hdr.timestamp_100ns.store(pts_100ns, Ordering::Release);
            hdr.active_slot.store(next_slot as u32, Ordering::Release);
            hdr.frame_seq.store(seq, Ordering::Release);
        }
        if let Some(ev) = self.event {
            unsafe {
                let _ = SetEvent(ev);
            }
        }
        Ok(())
    }
}

impl Drop for SharedFrameWriter {
    fn drop(&mut self) {
        self.set_state(SharedFrameState::Stopped);
        unsafe {
            if let Some(ev) = self.event.take() {
                let _ = CloseHandle(ev);
            }
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
                self.view.Value = null_mut();
            }
            if !self.mapping.is_invalid() && !self.mapping.0.is_null() {
                let _ = CloseHandle(self.mapping);
            }
            if !self.file.is_invalid() && !self.file.0.is_null() {
                let _ = CloseHandle(self.file);
            }
        }
    }
}

/// DLL-side read-only reader for `frames.shm` (`FrameServer`, Session 0).
pub struct SharedFrameReader {
    file: HANDLE,
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    event: Option<HANDLE>,
}

unsafe impl Send for SharedFrameReader {}

impl SharedFrameReader {
    pub fn open() -> Result<Self, String> {
        let path_w = to_wide_null(FRAMES_SHM_FILE);
        let file = unsafe {
            CreateFileW(
                PCWSTR(path_w.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .map_err(|e| format!("Reader CreateFileW({FRAMES_SHM_FILE}) failed: {e:?}"))?
        };
        if file == INVALID_HANDLE_VALUE {
            return Err("Reader CreateFileW returned INVALID_HANDLE_VALUE".to_string());
        }

        let mapping = unsafe {
            CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, PCWSTR::null()).map_err(|e| {
                let _ = CloseHandle(file);
                format!("Reader CreateFileMappingW(PAGE_READONLY) failed: {e:?}")
            })?
        };

        let total_bytes = total_frames_shm_bytes();
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, total_bytes) };
        if view.Value.is_null() {
            let err = unsafe { GetLastError() };
            unsafe {
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
            }
            return Err(format!("Reader MapViewOfFile failed: {err:?}"));
        }

        let mut reader = Self {
            file,
            mapping,
            view,
            event: None,
        };
        reader.ensure_global_event();
        Ok(reader)
    }

    fn read_writer_sid(&self) -> Result<String, ()> {
        let hdr = unsafe { &*(self.view.Value as *const SharedFrameHeader) };
        if hdr.magic != SHM_MAGIC || hdr.version != SHM_VERSION {
            return Err(());
        }
        let len = (hdr.writer_sid_len as usize).min(hdr.writer_sid.len());
        if len == 0 {
            return Err(());
        }
        let s = std::str::from_utf8(&hdr.writer_sid[..len]).map_err(|_| ())?;
        if validate_sid_ascii(s) {
            Ok(s.to_string())
        } else {
            Err(())
        }
    }

    fn ensure_global_event(&mut self) {
        if self.event.is_some() {
            return;
        }
        let Ok(user_sid) = self.read_writer_sid() else {
            return;
        };
        let sddl = build_event_sddl(&user_sid);
        let Ok(sd) = security_descriptor_from_sddl(&sddl) else {
            return;
        };
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0 .0,
            bInheritHandle: false.into(),
        };
        let name_w = to_wide_null(GLOBAL_FRAME_EVENT);
        unsafe {
            if let Ok(h) = CreateEventW(Some(&sa), false, false, PCWSTR(name_w.as_ptr())) {
                self.event = Some(h);
            }
        }
    }

    pub fn wait_frame_event(&self, timeout_ms: u32) {
        if let Some(ev) = self.event {
            unsafe {
                let _ = WaitForSingleObject(ev, timeout_ms);
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(timeout_ms as u64));
        }
    }

    pub fn read_latest(&mut self, out: &mut Vec<u8>) -> Result<FrameSnapshot, String> {
        self.ensure_global_event();
        let total_bytes = total_frames_shm_bytes();
        for _attempt in 0..4 {
            let hdr = unsafe { &*(self.view.Value as *const SharedFrameHeader) };
            hdr.validate(total_bytes).map_err(|e| e.to_string())?;

            let seq1 = hdr.frame_seq.load(Ordering::Acquire);
            if seq1 == 0 {
                return Err("no frames written yet".to_string());
            }
            let slot = hdr.active_slot.load(Ordering::Acquire) as usize;
            if slot >= SLOT_COUNT {
                return Err("active_slot out of bounds".to_string());
            }
            let width = hdr.width;
            let height = hdr.height;
            let stride = hdr.stride;
            let slot_capacity = hdr.slot_capacity as usize;
            let frame_bytes = nv12_frame_size(width, height);
            let state = SharedFrameState::from_u32(hdr.state.load(Ordering::Acquire));
            let timestamp_100ns = hdr.timestamp_100ns.load(Ordering::Acquire);

            if out.len() < frame_bytes {
                out.resize(frame_bytes, 0);
            }
            unsafe {
                let base =
                    (self.view.Value as *const u8).add(std::mem::size_of::<SharedFrameHeader>());
                let src = base.add(slot * slot_capacity);
                copy_nonoverlapping(src, out.as_mut_ptr(), frame_bytes);
            }
            fence(Ordering::Acquire);
            let seq2 = hdr.frame_seq.load(Ordering::Acquire);
            if seq1 == seq2 {
                return Ok(FrameSnapshot {
                    seq: seq1,
                    state,
                    width,
                    height,
                    stride,
                    timestamp_100ns,
                });
            }
        }
        Err("seqlock contention exceeded retries".to_string())
    }
}

impl Drop for SharedFrameReader {
    fn drop(&mut self) {
        unsafe {
            if let Some(ev) = self.event.take() {
                let _ = CloseHandle(ev);
            }
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
                self.view.Value = null_mut();
            }
            if !self.mapping.is_invalid() && !self.mapping.0.is_null() {
                let _ = CloseHandle(self.mapping);
            }
            if !self.file.is_invalid() && !self.file.0.is_null() {
                let _ = CloseHandle(self.file);
            }
        }
    }
}

/// Host-side creator and reader for `telemetry.shm` (`anyleap.exe`).
pub struct TelemetryHost {
    file: HANDLE,
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

unsafe impl Send for TelemetryHost {}

impl TelemetryHost {
    pub fn create() -> Result<Self, String> {
        let user_sid = current_process_sid_string()?;
        let sddl = build_telemetry_sddl(&user_sid);
        let sd = security_descriptor_from_sddl(&sddl)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0 .0,
            bInheritHandle: false.into(),
        };

        let _ = std::fs::remove_file(TELEMETRY_SHM_FILE);
        let path_w = to_wide_null(TELEMETRY_SHM_FILE);
        let file = unsafe {
            CreateFileW(
                PCWSTR(path_w.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                Some(&sa),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .map_err(|e| format!("CreateFileW({TELEMETRY_SHM_FILE}) failed: {e:?}"))?
        };
        if file == INVALID_HANDLE_VALUE {
            return Err("CreateFileW(telemetry) returned INVALID_HANDLE_VALUE".to_string());
        }

        let mapping = unsafe {
            CreateFileMappingW(
                file,
                Some(&sa),
                PAGE_READWRITE,
                0,
                TELEMETRY_SHM_BYTES as u32,
                PCWSTR::null(),
            )
            .map_err(|e| {
                let _ = CloseHandle(file);
                format!("CreateFileMappingW(telemetry.shm) failed: {e:?}")
            })?
        };

        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, TELEMETRY_SHM_BYTES) };
        if view.Value.is_null() {
            let err = unsafe { GetLastError() };
            unsafe {
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
            }
            return Err(format!("MapViewOfFile(telemetry.shm) failed: {err:?}"));
        }

        unsafe {
            let hdr = &mut *(view.Value as *mut TelemetryHeader);
            hdr.magic = TELEMETRY_MAGIC;
            hdr.version = SHM_VERSION;
            hdr.consumer_count = AtomicU32::new(0);
            hdr.last_consumer_pid = AtomicU32::new(0);
            hdr.last_heartbeat_100ns = AtomicI64::new(0);
        }

        Ok(Self {
            file,
            mapping,
            view,
        })
    }

    pub fn snapshot(&self) -> Option<TelemetrySnapshot> {
        let hdr = unsafe { &*(self.view.Value as *const TelemetryHeader) };
        if hdr.validate().is_err() {
            return None;
        }
        Some(TelemetrySnapshot {
            consumer_count: hdr.consumer_count.load(Ordering::Acquire),
            last_consumer_pid: hdr.last_consumer_pid.load(Ordering::Acquire),
            last_heartbeat_100ns: hdr.last_heartbeat_100ns.load(Ordering::Acquire),
        })
    }
}

impl Drop for TelemetryHost {
    fn drop(&mut self) {
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
                self.view.Value = null_mut();
            }
            if !self.mapping.is_invalid() && !self.mapping.0.is_null() {
                let _ = CloseHandle(self.mapping);
            }
            if !self.file.is_invalid() && !self.file.0.is_null() {
                let _ = CloseHandle(self.file);
            }
        }
    }
}

/// DLL-side writer for `telemetry.shm` (`FrameServer`, Session 0).
pub struct TelemetryWriter {
    file: HANDLE,
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

unsafe impl Send for TelemetryWriter {}

impl TelemetryWriter {
    pub fn open() -> Result<Self, String> {
        let path_w = to_wide_null(TELEMETRY_SHM_FILE);
        let file = unsafe {
            CreateFileW(
                PCWSTR(path_w.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .map_err(|e| format!("Telemetry CreateFileW failed: {e:?}"))?
        };
        if file == INVALID_HANDLE_VALUE {
            return Err("Telemetry CreateFileW returned INVALID_HANDLE_VALUE".to_string());
        }

        let mapping = unsafe {
            CreateFileMappingW(file, None, PAGE_READWRITE, 0, 0, PCWSTR::null()).map_err(|e| {
                let _ = CloseHandle(file);
                format!("Telemetry CreateFileMappingW failed: {e:?}")
            })?
        };

        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, TELEMETRY_SHM_BYTES) };
        if view.Value.is_null() {
            let err = unsafe { GetLastError() };
            unsafe {
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
            }
            return Err(format!("Telemetry MapViewOfFile failed: {err:?}"));
        }

        let hdr = unsafe { &*(view.Value as *const TelemetryHeader) };
        if let Err(e) = hdr.validate() {
            unsafe {
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
            }
            return Err(e.to_string());
        }

        Ok(Self {
            file,
            mapping,
            view,
        })
    }

    pub fn increment_consumer(&self) {
        let hdr = unsafe { &*(self.view.Value as *const TelemetryHeader) };
        if hdr.validate().is_ok() {
            hdr.consumer_count.fetch_add(1, Ordering::AcqRel);
            let pid = unsafe { GetCurrentProcessId() };
            hdr.last_consumer_pid.store(pid, Ordering::Release);
            hdr.last_heartbeat_100ns
                .store(now_100ns(), Ordering::Release);
        }
    }

    pub fn decrement_consumer(&self) {
        let hdr = unsafe { &*(self.view.Value as *const TelemetryHeader) };
        if hdr.validate().is_ok() {
            let mut cur = hdr.consumer_count.load(Ordering::Acquire);
            while cur > 0 {
                match hdr.consumer_count.compare_exchange_weak(
                    cur,
                    cur - 1,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(next) => cur = next,
                }
            }
            hdr.last_heartbeat_100ns
                .store(now_100ns(), Ordering::Release);
        }
    }

    pub fn touch_heartbeat(&self) {
        let hdr = unsafe { &*(self.view.Value as *const TelemetryHeader) };
        if hdr.validate().is_ok() {
            hdr.last_heartbeat_100ns
                .store(now_100ns(), Ordering::Release);
        }
    }
}

impl Drop for TelemetryWriter {
    fn drop(&mut self) {
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
                self.view.Value = null_mut();
            }
            if !self.mapping.is_invalid() && !self.mapping.0.is_null() {
                let _ = CloseHandle(self.mapping);
            }
            if !self.file.is_invalid() && !self.file.0.is_null() {
                let _ = CloseHandle(self.file);
            }
        }
    }
}
