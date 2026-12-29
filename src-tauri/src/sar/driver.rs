//! The SAR control handle: the three requests, the shared section and one
//! period of the host's side (behavior.md sections 5, 6, 9, Appendix A).
//! Ported from the MIT-licensed trial host; only fields AnyLeap needs remain.

use std::ffi::c_void;
use std::sync::atomic::{fence, AtomicU32, Ordering};

use windows::core::{GUID, HRESULT, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW,
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CR_SUCCESS,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE,
    WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Memory::{
    VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResultEx, OVERLAPPED};

use super::proto::*;

/// Every wait on the driver is bounded by this.
const BOUND_MS: u32 = 5000;
const EVENT_BATCH: usize = 32;

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetLastNtStatus() -> i32;
}

/// The names of A.4 (status codes only, never data).
fn status_name(status: u32) -> &'static str {
    match status {
        0x0000_0000 => "STATUS_SUCCESS",
        0x0000_0103 => "STATUS_PENDING",
        0x4000_0000 => "STATUS_OBJECT_NAME_EXISTS",
        0x8000_0002 => "STATUS_DATATYPE_MISALIGNMENT",
        0x8000_0005 => "STATUS_BUFFER_OVERFLOW",
        0xC000_0001 => "STATUS_UNSUCCESSFUL",
        0xC000_0005 => "STATUS_ACCESS_VIOLATION",
        0xC000_000D => "STATUS_INVALID_PARAMETER",
        0xC000_0010 => "STATUS_INVALID_DEVICE_REQUEST",
        0xC000_0022 => "STATUS_ACCESS_DENIED",
        0xC000_0023 => "STATUS_BUFFER_TOO_SMALL",
        0xC000_0034 => "STATUS_OBJECT_NAME_NOT_FOUND",
        0xC000_009A => "STATUS_INSUFFICIENT_RESOURCES",
        0xC000_00BB => "STATUS_NOT_SUPPORTED",
        0xC000_0120 => "STATUS_CANCELLED",
        0xC000_0128 => "STATUS_FILE_CLOSED",
        0xC000_0225 => "STATUS_NOT_FOUND",
        0xC000_0272 => "STATUS_NO_MATCH",
        0xC000_0708 => "STATUS_RESOURCE_IN_USE",
        0xC000_A003 => "STATUS_INVALID_STATE_TRANSITION",
        _ => "unlisted status",
    }
}

fn describe(what: &str, error: &windows::core::Error, status: u32) -> String {
    format!(
        "{what}: HRESULT {:#010x} ({}), NTSTATUS {status:#010x} ({})",
        error.code().0 as u32,
        error.message(),
        status_name(status)
    )
}

/// Full paths of the control interfaces that are present (A.1).
pub fn find_interfaces() -> Result<Vec<String>, String> {
    let class = GUID::from_u128(INTERFACE_CLASS);
    let mut length = 0u32;
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    let code =
        unsafe { CM_Get_Device_Interface_List_SizeW(&mut length, &class, PCWSTR::null(), flags) };
    if code != CR_SUCCESS {
        return Err(format!(
            "sizing the interface list: CONFIGRET {:#x}",
            code.0
        ));
    }
    let mut list = vec![0u16; length as usize];
    if list.is_empty() {
        return Ok(Vec::new());
    }
    let code = unsafe { CM_Get_Device_Interface_ListW(&class, PCWSTR::null(), &mut list, flags) };
    if code != CR_SUCCESS {
        return Err(format!("listing the interfaces: CONFIGRET {:#x}", code.0));
    }
    let reference = REFERENCE_STRING.to_ascii_lowercase();
    let (ours, other): (Vec<String>, Vec<String>) = list
        .split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .partition(|s| s.to_ascii_lowercase().ends_with(&reference));
    if ours.is_empty() && !other.is_empty() {
        return Err(format!(
            "the interface class is present but no path ends with {REFERENCE_STRING}"
        ));
    }
    Ok(ours)
}

/// Opens a control interface for reading and writing (section 5).
pub fn open(path: &str) -> Result<HANDLE, String> {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .map_err(|e| {
        describe("opening the control interface", &e, unsafe {
            RtlGetLastNtStatus() as u32
        })
    })
}

/// One overlapped request and the memory the driver may touch until it ends.
struct Io<I, O> {
    overlapped: OVERLAPPED,
    input: I,
    output: O,
}

fn new_io<I, O>(input: I, output: O) -> Result<Box<Io<I, O>>, String> {
    let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map_err(|e| format!("CreateEventW: {e}"))?;
    Ok(Box::new(Io {
        overlapped: OVERLAPPED {
            hEvent: event,
            ..Default::default()
        },
        input,
        output,
    }))
}

/// Sends one request. `Ok` means it completed or is pending.
///
/// # Safety
/// `io` must stay where it is until the request has completed.
unsafe fn issue<I, O>(
    handle: HANDLE,
    code: u32,
    io: &mut Io<I, O>,
    input_length: usize,
    output_length: usize,
    what: &str,
) -> Result<(), String> {
    let input = (input_length != 0).then_some((&raw const io.input).cast::<c_void>());
    let output = (output_length != 0).then_some((&raw mut io.output).cast::<c_void>());
    match DeviceIoControl(
        handle,
        code,
        input,
        input_length as u32,
        output,
        output_length as u32,
        None,
        Some(&raw mut io.overlapped),
    ) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => Ok(()),
        Err(e) => Err(describe(what, &e, RtlGetLastNtStatus() as u32)),
    }
}

/// Sends one request and waits for it, at most [`BOUND_MS`]. A request that does
/// not come back keeps its memory for the life of the process.
fn call<I, O: Copy>(
    handle: HANDLE,
    code: u32,
    input: I,
    output: O,
    output_length: usize,
    what: &str,
) -> Result<(O, u32), String> {
    let mut io = new_io(input, output)?;
    let input_length = size_of::<I>();
    if let Err(e) = unsafe { issue(handle, code, &mut io, input_length, output_length, what) } {
        let _ = unsafe { CloseHandle(io.overlapped.hEvent) };
        return Err(e);
    }
    let mut bytes = 0u32;
    let waited =
        unsafe { GetOverlappedResultEx(handle, &io.overlapped, &mut bytes, BOUND_MS, false) };
    let result = match waited {
        Ok(()) => Ok((io.output, bytes)),
        Err(e) if is_still_pending(e.code()) => {
            let _ = unsafe { CancelIoEx(handle, Some(&io.overlapped)) };
            std::mem::forget(io);
            return Err(format!("{what}: no answer within {BOUND_MS} ms"));
        }
        Err(e) => Err(describe(what, &e, io.overlapped.Internal as u32)),
    };
    let _ = unsafe { CloseHandle(io.overlapped.hEvent) };
    result
}

pub struct Host {
    handle: HANDLE,
    base: *mut u8,
    register_base: u32,
    period_size_bytes: u32,
    wait: Option<Box<Io<(), [EventRecord; EVENT_BATCH]>>>,
    armed: bool,
    /// Events received, with the stream counter each belongs to (A.5).
    events: Vec<(HANDLE, u32)>,
    scratch: Vec<u8>,
    /// Driver wait error, None while healthy.
    pub error: Option<String>,
}

// The raw pointer and handles are used by whichever one thread owns the Host.
unsafe impl Send for Host {}

impl Host {
    /// Takes over an open control handle: sets the layout and checks the reply.
    /// Every failure closes the handle (through `Drop`).
    pub fn new(handle: HANDLE, period_frames: u32, min_periods: u32) -> Result<Self, String> {
        let period_size_bytes = period_frames * SAMPLE_SIZE;
        let mut host = Self {
            handle,
            base: std::ptr::null_mut(),
            register_base: 0,
            period_size_bytes,
            wait: None,
            armed: false,
            events: Vec::with_capacity(64),
            scratch: vec![0; (period_size_bytes * CHANNELS) as usize],
            error: None,
        };
        let layout = LayoutIn {
            buffer_size: BUFFER_SIZE,
            period_size_bytes,
            sample_rate: RATE,
            sample_size: SAMPLE_SIZE,
            minimum_frame_count: min_periods,
        };
        let (reply, bytes) = call(
            handle,
            IOCTL_SET_LAYOUT,
            layout,
            LayoutOut::default(),
            size_of::<LayoutOut>(),
            "set buffer layout",
        )?;
        if bytes as usize != size_of::<LayoutOut>() {
            return Err(format!("set buffer layout returned {bytes} bytes, not 16"));
        }
        check_layout_reply(&reply, BUFFER_SIZE).map_err(|e| format!("layout reply: {e}"))?;
        let base_address = usize::try_from(reply.virtual_address).map_err(|_| {
            format!(
                "layout reply: virtualAddress {:#x} does not fit in memory",
                reply.virtual_address
            )
        })?;
        let actual_size = usize::try_from(reply.actual_size).map_err(|_| {
            format!(
                "layout reply: actualSize {} does not fit",
                reply.actual_size
            )
        })?;
        check_mapping(base_address, actual_size).map_err(|e| format!("layout reply: {e}"))?;
        host.base = base_address as *mut u8;
        host.register_base = reply.register_base;
        host.wait = Some(new_io((), [EventRecord::default(); EVENT_BATCH])?);
        Ok(host)
    }

    /// Creates the playback endpoint; returns when it has been published.
    pub fn create_endpoint(&self, id: &str, name: &str) -> Result<(), String> {
        let request = CreateIn {
            kind: ENDPOINT_PLAYBACK,
            index: INDEX,
            channel_count: CHANNELS,
            id: wide_field(id)?,
            name: wide_field(name)?,
        };
        call(
            self.handle,
            IOCTL_CREATE_ENDPOINT,
            request,
            (),
            0,
            "create endpoint",
        )
        .map(|_| ())
    }

    /// Collects registered events (section 9), keeping one wait parked. Never
    /// blocks.
    pub fn poll_events(&mut self) {
        if self.error.is_some() {
            return;
        }
        // Bounded: a zero-byte wake-up is followed by a collect, no more.
        for _ in 0..4 {
            let Some(wait) = self.wait.as_mut() else {
                return;
            };
            if !self.armed {
                let length = size_of::<[EventRecord; EVENT_BATCH]>();
                let sent = unsafe {
                    issue(
                        self.handle,
                        IOCTL_WAIT_EVENTS,
                        wait,
                        0,
                        length,
                        "wait for events",
                    )
                };
                if let Err(e) = sent {
                    self.error = Some(e);
                    return;
                }
                self.armed = true;
            }
            let mut bytes = 0u32;
            match unsafe {
                GetOverlappedResultEx(self.handle, &wait.overlapped, &mut bytes, 0, false)
            } {
                Err(e) if is_still_pending(e.code()) => return,
                Err(e) => {
                    self.armed = false;
                    self.error = Some(describe(
                        "wait for events",
                        &e,
                        wait.overlapped.Internal as u32,
                    ));
                    return;
                }
                Ok(()) => self.armed = false,
            }
            let count = (bytes as usize / size_of::<EventRecord>()).min(EVENT_BATCH);
            for record in &wait.output[..count] {
                if record.handle == 0 {
                    continue;
                }
                let event = HANDLE(record.handle as usize as *mut c_void);
                // Low half: `generation` at registration; bit 0 is the running
                // bit, the rest identifies the stream. High half: the index.
                self.events.push((event, (record.data as u32) >> 1));
            }
        }
    }

    fn word(&self, field: usize) -> *mut u32 {
        // In bounds: checked in `new` (registerBase + 65536 == actualSize).
        unsafe {
            self.base
                .add((self.register_base + INDEX * size_of::<Record>() as u32) as usize + field)
                .cast()
        }
    }

    fn generation(&self) -> u32 {
        unsafe { AtomicU32::from_ptr(self.word(0)) }.load(Ordering::Acquire)
    }

    fn read_record(&self) -> Record {
        let generation = self.generation();
        let read = |offset| unsafe { self.word(offset).read_volatile() };
        Record {
            generation,
            position: read(std::mem::offset_of!(Record, position)),
            reserved: 0,
            buffer_offset: read(std::mem::offset_of!(Record, buffer_offset)),
            buffer_size: read(std::mem::offset_of!(Record, buffer_size)),
            notification_count: read(std::mem::offset_of!(Record, notification_count)),
            active_channel_count: read(std::mem::offset_of!(Record, active_channel_count)),
        }
    }

    /// One period. `out` receives stereo frames and is silence when there is no
    /// running stream. The only thing written to the section is our record's
    /// `positionRegister`.
    pub fn period(&mut self, out: &mut [i16]) {
        out.fill(0);
        let record = self.read_record();
        let counter = record.generation >> 1;
        self.events.retain(|&(event, stream)| {
            if stream != counter {
                let _ = unsafe { CloseHandle(event) };
            }
            stream == counter
        });
        let Ok(Some(stream)) = check_record(&record, self.register_base, self.period_size_bytes)
        else {
            return;
        };
        let bytes = &mut self.scratch[..stream.step as usize];
        unsafe {
            ring_copy(
                self.base.add(stream.offset as usize),
                stream.size as usize,
                stream.position as usize,
                bytes,
            );
        }
        fence(Ordering::AcqRel);
        if self.generation() != record.generation {
            return;
        }
        let (position, signal) = advance(&stream);
        let target = self.word(std::mem::offset_of!(Record, position));
        unsafe { AtomicU32::from_ptr(target) }.store(position, Ordering::Release);
        if signal {
            for &(event, _) in &self.events {
                let _ = unsafe { SetEvent(event) };
            }
        }
        let channels = stream.channels as usize;
        for (frame, stereo) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let at = frame * channels * 2;
            if at + channels * 2 > stream.step as usize {
                break;
            }
            let left = i16::from_le_bytes([self.scratch[at], self.scratch[at + 1]]);
            let right = if channels == 2 {
                i16::from_le_bytes([self.scratch[at + 2], self.scratch[at + 3]])
            } else {
                left
            };
            stereo[0] = left;
            stereo[1] = right;
        }
    }
}

fn is_still_pending(code: HRESULT) -> bool {
    code == ERROR_IO_INCOMPLETE.to_hresult() || code == HRESULT::from_win32(WAIT_TIMEOUT.0)
}

/// The driver says the section is mapped at `address`; ask Windows whether
/// `size` bytes there really are readable and writable.
fn check_mapping(address: usize, size: usize) -> Result<(), String> {
    let end = mapping_end(address, size).ok_or_else(|| {
        format!("the section at {address:#x} with {size} bytes wraps the address space")
    })?;
    let mut at = address;
    while at < end {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let got = unsafe {
            VirtualQuery(
                Some(at as *const c_void),
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if got == 0
            || info.State != MEM_COMMIT
            || info.Protect != PAGE_READWRITE
            || info.AllocationBase as usize != address
        {
            return Err(format!(
                "the section at {address:#x} is not mapped read/write for {size} bytes (stops at {at:#x}, state {:#x}, protect {:#x})",
                info.State.0, info.Protect.0
            ));
        }
        at = next_mapping_region(info.BaseAddress as usize, info.RegionSize, at).map_err(|e| {
            format!("the section at {address:#x} has an invalid mapping region at {at:#x}: {e}")
        })?;
    }
    Ok(())
}

impl Drop for Host {
    /// Ends the parked wait, closes the events, then the control handle, which
    /// withdraws the endpoint and unmaps the section (section 11).
    fn drop(&mut self) {
        if let Some(wait) = self.wait.take() {
            let mut ended = true;
            if self.armed {
                unsafe {
                    let _ = CancelIoEx(self.handle, Some(&wait.overlapped));
                    let mut bytes = 0;
                    ended = match GetOverlappedResultEx(
                        self.handle,
                        &wait.overlapped,
                        &mut bytes,
                        BOUND_MS,
                        false,
                    ) {
                        Ok(()) => {
                            // The wait completed just before the cancel took
                            // effect: close the events it delivered.
                            let count =
                                (bytes as usize / size_of::<EventRecord>()).min(wait.output.len());
                            for record in &wait.output[..count] {
                                if record.handle != 0 {
                                    let event = HANDLE(record.handle as usize as *mut c_void);
                                    let _ = CloseHandle(event);
                                }
                            }
                            true
                        }
                        Err(e) if is_still_pending(e.code()) => false,
                        Err(_) => true,
                    };
                }
            }
            if ended {
                let _ = unsafe { CloseHandle(wait.overlapped.hEvent) };
            } else {
                std::mem::forget(wait);
            }
        }
        for &(event, _) in &self.events {
            let _ = unsafe { CloseHandle(event) };
        }
        let _ = unsafe { CloseHandle(self.handle) };
    }
}
