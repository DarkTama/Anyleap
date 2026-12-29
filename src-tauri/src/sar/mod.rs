//! Windows virtual output devices via Synchronous Audio Router 0.14.0 (SPEC-49).
//!
//! The user-mode host creates a named 48 kHz stereo 16-bit render endpoint on a
//! SAR control handle, reads its periods on a QPC clock, delivers 5 ms PCM
//! chunks and closes the handle on stop (which withdraws the endpoint). Before
//! an endpoint is created the default render endpoints are snapshotted and put
//! back as soon as Windows switches to the new one. Everything Win32/COM lives
//! behind `#[cfg(windows)]`; other platforms get clean stubs.

pub mod proto;

#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod driver;

#[cfg(test)]
mod tests;

use serde::Serialize;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub use proto::{
    resolve_audio_output_device, resolve_pc_sound_mode, EndpointKind, EndpointNaming, PcSoundMode,
    SYNC_DELAY_MS,
};

/// Whether the SAR driver is installed and its control interface can be opened
/// by this process (SPEC-49 §4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SarStatus {
    pub installed: bool,
    pub accessible: bool,
}

/// Callback receiving each 5 ms (960-byte) stereo 16-bit little-endian PCM chunk.
pub type FrameCallback = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// Callback returning whether captured frames should be replayed locally.
pub type ReplayFlag = Arc<dyn Fn() -> bool + Send + Sync>;

/// What the host should create and stream.
pub struct EndpointRequest {
    /// Stable SAR id (`AnyLeap-Phone-<id>` / `AnyLeap-PC-<id>`).
    pub id: String,
    /// Friendly name shown by Windows (`<Phone name>` / `<Main PC name>`).
    pub name: String,
    /// Receives each 5 ms (960-byte) stereo 16-bit little-endian PCM chunk.
    pub on_frame: FrameCallback,
    /// When this returns `true`, frames are replayed to the PC's physical
    /// output after `SYNC_DELAY_MS`.
    pub replay_local: Option<ReplayFlag>,
    /// Leave the new endpoint as the Windows default (user's choice).
    pub keep_default: bool,
}

/// `{ installed, accessible }`; never panics and logs nothing.
pub fn probe() -> SarStatus {
    #[cfg(windows)]
    {
        audio::probe()
    }
    #[cfg(not(windows))]
    {
        SarStatus::default()
    }
}

/// Runs one virtual render endpoint, calling `on_frame` per 5 ms chunk, until
/// `stop` is set or the host fails. Blocks; run it on a worker thread.
pub fn run_endpoint(request: EndpointRequest, stop: Arc<AtomicBool>) -> Result<(), String> {
    #[cfg(windows)]
    {
        audio::run_endpoint(request, stop)
    }
    #[cfg(not(windows))]
    {
        let _ = (request, stop);
        Err("Windows output devices are only supported on Windows.".to_string())
    }
}

/// SPEC-49: whether SAR is installed and accessible right now.
#[tauri::command]
pub fn get_sar_status() -> SarStatus {
    probe()
}
