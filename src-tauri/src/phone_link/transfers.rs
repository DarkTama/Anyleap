//! The PC side of sharing, both directions. Files and text a phone sends arrive as streams the
//! phone opened (`streams.rs` accepts them); files this PC sends go out as streams it opens.
//! The bytes are copied by `anyleap_proto::transfer`; this file decides where they land, makes
//! sure a partial file is never visible under its final name, and tells the app.
//! File names and text are never logged: only counts and result codes.
use super::server::LinkServer;
use super::streams::{PhoneStream, StreamHandler};
use super::transfer_names::safe_name;
use super::PhoneLink;
use crate::transfer_paths::{fallback_notice_message, ResolvedReceiveDir};
use anyleap_proto::transfer::{
    self, Cancel, FromPc, FromPhone, Space, TransferAnswer, TransferState, MAX_TEXT_BYTES,
};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Semaphore;

/// Event with the progress and result of one file, in either direction.
pub const TRANSFER_EVENT: &str = "phone-link-transfer";
/// Event with the notice for a batch that arrived.
pub const RECEIVED_EVENT: &str = "phone-link-received";

/// A partial file is hidden, in the receive folder, and named so that nothing else matches.
pub const PART_PREFIX: &str = ".anyleap-part-";
pub const PART_SUFFIX: &str = ".part";

/// The last file of a batch is followed by this much quiet before the notice.
const QUIET: Duration = Duration::from_secs(2);
/// A send that moves no byte for this long ends as failed.
const STALL: Duration = Duration::from_secs(60);
/// Files sent to one phone at the same time.
const AT_ONCE: usize = 2;

/// Progress and result of one file. `name` is only set for what this PC sends.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TransferEvent {
    pub id: u64,
    pub device_id: String,
    pub outgoing: bool,
    pub batch: u64,
    pub index: u32,
    pub count: u32,
    pub name: Option<String>,
    pub size: Option<u64>,
    /// `waiting`, `running`, `saved`, `failed` or `cancelled`.
    pub state: &'static str,
    pub done: u64,
    /// For `failed`: `notAllowed`, `gone`, `noSpace`, `failed`, or `folder`.
    pub why: Option<&'static str>,
}

/// The notice for what a phone sent: one per batch, or one per text.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Received {
    pub device_id: String,
    pub phone_name: String,
    /// `files` or `text`.
    pub kind: &'static str,
    pub saved: u32,
    pub total: u32,
    pub folder: Option<String>,
    /// The first file saved, to be shown in its folder.
    pub first: Option<String>,
    /// Said when the receive folder could not be used and another one was.
    pub fallback: Option<String>,
}

/// What a file this PC sends to a phone is, as the command answers it.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingFile {
    pub id: u64,
    /// The batch this file belongs to; its events carry the same number.
    pub batch: u64,
    pub name: String,
    /// Set when the file was not sent at all (a folder).
    pub refused: Option<&'static str>,
}

/// Free bytes where a folder lives; `None` when unknown.
pub type FreeSpace = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;
/// Puts text on the clipboard; the flag marks it sensitive.
pub type SetText = Arc<dyn Fn(&str, bool) -> Result<(), String> + Send + Sync>;

/// Everything the receiver needs from the app, so tests give it temporary folders.
#[derive(Clone)]
pub struct Env {
    pub receive_dir: Arc<dyn Fn() -> Result<ResolvedReceiveDir, String> + Send + Sync>,
    pub free_space: FreeSpace,
    /// Puts text on the clipboard; the second argument says it is sensitive.
    pub set_text: SetText,
    pub phone_name: Arc<dyn Fn(&str) -> String + Send + Sync>,
    pub event: Arc<dyn Fn(TransferEvent) + Send + Sync>,
    pub received: Arc<dyn Fn(Received) + Send + Sync>,
}

/// Where a file went, or would have gone.
struct Landed {
    folder: String,
    fallback: Option<String>,
    /// The final path, when it was saved.
    path: Option<String>,
}

struct Acc {
    total: u32,
    saved: u32,
    first: Option<String>,
    folder: Option<String>,
    fallback: Option<String>,
    round: u64,
    /// Files of the batch that are being received now.
    running: u32,
}

pub struct TransferHub {
    env: Mutex<Option<Env>>,
    next_id: AtomicU64,
    active: Mutex<HashMap<u64, Cancel>>,
    batches: Mutex<HashMap<(String, u64), Acc>>,
    quiet: Mutex<Duration>,
    stall: Mutex<Duration>,
}

impl Default for TransferHub {
    fn default() -> Self {
        Self {
            env: Mutex::default(),
            next_id: AtomicU64::new(1),
            active: Mutex::default(),
            batches: Mutex::default(),
            quiet: Mutex::new(QUIET),
            stall: Mutex::new(STALL),
        }
    }
}

fn why_code(why: &TransferAnswer) -> &'static str {
    match why {
        TransferAnswer::NotAllowed => "notAllowed",
        TransferAnswer::Gone => "gone",
        TransferAnswer::NoSpace => "noSpace",
        _ => "failed",
    }
}

/// How a state is told to the app: its name, bytes so far, and for a failure the reason.
fn tell(state: &TransferState) -> (&'static str, u64, Option<&'static str>) {
    match state {
        TransferState::Waiting => ("waiting", 0, None),
        TransferState::Running { done } => ("running", *done, None),
        TransferState::Saved => ("saved", 0, None),
        TransferState::Failed { why } => ("failed", 0, Some(why_code(why))),
        TransferState::Cancelled => ("cancelled", 0, None),
    }
}

/// Free bytes on the volume of `dir` (what the user can use).
#[cfg(windows)]
pub fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }
        .ok()
        .map(|()| free)
}

#[cfg(not(windows))]
pub fn free_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// Folders whose crash leftovers were removed in this run.
fn cleaned() -> &'static Mutex<std::collections::HashSet<PathBuf>> {
    static CLEANED: std::sync::OnceLock<Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::OnceLock::new();
    CLEANED.get_or_init(Mutex::default)
}

/// Removes the crash leftovers of a folder once per run, if the folder exists (it is never
/// made for this). The check and the later creation of a partial file there share one lock,
/// so a partial file of this run is never taken for a leftover.
pub fn clean_once(dir: &Path) {
    let mut done = cleaned().lock().unwrap();
    if dir.is_dir() && done.insert(dir.to_path_buf()) {
        clean_partials(dir);
    }
}

/// At app start, and when the receive folder setting arrives: the configured folder's
/// leftovers go, on a thread of their own so nothing waits for the disk.
pub fn clean_configured_folder() {
    let dir = crate::transfer_paths::resolve_configured_receive_dir();
    std::thread::spawn(move || clean_once(&dir));
}

/// A new hidden partial file in `dir`, and its path.
pub(super) fn create_partial(dir: &Path) -> std::io::Result<(std::fs::File, PathBuf)> {
    let path = dir.join(format!(
        "{PART_PREFIX}{}{PART_SUFFIX}",
        uuid::Uuid::new_v4()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.attributes(0x2); // FILE_ATTRIBUTE_HIDDEN
    }
    options.open(&path).map(|f| (f, path))
}

/// The partial files a crash left in `dir`: only this feature's own pattern.
pub fn clean_partials(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let ours = name.starts_with(PART_PREFIX)
            && name.ends_with(PART_SUFFIX)
            && entry.file_type().is_ok_and(|t| t.is_file());
        if ours && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// `stem (n).ext` for the n-th try, the name itself for 0.
fn numbered(name: &str, n: u32) -> String {
    if n == 0 {
        return name.to_string();
    }
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({n}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

/// Moves `from` to a name in `dir` that nothing else has, and never over an existing file:
/// the move itself refuses to replace, so two files with one name finishing together get two
/// names. Returns the final path.
pub(super) fn place(from: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    clear_hidden(from);
    for n in 0..10_000 {
        let to = dir.join(numbered(name, n));
        match move_waiting(from, &to) {
            Ok(()) => return Ok(to),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free name"))
}

/// How long the move of a finished file waits for a program that holds it for a moment (a
/// scanner, an indexer) to let go: about six seconds in all. A file that took minutes to
/// arrive is worth the wait.
const HELD_WAITS_MS: [u64; 8] = [15, 30, 60, 120, 250, 500, 1000, 4000];

/// "Access denied" and "sharing violation": what a held file answers.
fn is_held(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(5 | 32))
}

fn move_waiting(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut waits = HELD_WAITS_MS.iter();
    loop {
        match move_no_replace(from, to) {
            Err(e) if is_held(&e) => match waits.next() {
                Some(ms) => std::thread::sleep(Duration::from_millis(*ms)),
                None => return Err(e),
            },
            other => return other,
        }
    }
}

#[cfg(windows)]
fn clear_hidden(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_NORMAL};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let _ = unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_ATTRIBUTE_NORMAL) };
}

#[cfg(not(windows))]
fn clear_hidden(_path: &Path) {}

/// A move that fails with `AlreadyExists` when `to` is there. `MoveFileExW` without the
/// replace flag, so there is no gap between a check and the move.
#[cfg(windows)]
fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(Some(0)).collect() };
    let (a, b) = (wide(from), wide(to));
    unsafe {
        MoveFileExW(
            PCWSTR(a.as_ptr()),
            PCWSTR(b.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| {
        // ERROR_FILE_EXISTS (80) and ERROR_ALREADY_EXISTS (183).
        let code = (e.code().0 as u32) & 0xFFFF;
        if code == 80 || code == 183 {
            std::io::ErrorKind::AlreadyExists.into()
        } else {
            std::io::Error::from_raw_os_error(code as i32)
        }
    })
}

#[cfg(not(windows))]
fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::hard_link(from, to)?;
    std::fs::remove_file(from)
}

impl TransferHub {
    pub fn set_env(&self, env: Env) {
        *self.env.lock().unwrap() = Some(env);
    }

    fn env(&self) -> Option<Env> {
        self.env.lock().unwrap().clone()
    }

    #[cfg(test)]
    pub fn set_timing(&self, quiet: Duration, stall: Duration) {
        *self.quiet.lock().unwrap() = quiet;
        *self.stall.lock().unwrap() = stall;
    }

    fn begin(&self) -> (u64, Cancel) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let cancel = Cancel::new();
        self.active.lock().unwrap().insert(id, cancel.clone());
        (id, cancel)
    }

    fn end(&self, id: u64) {
        self.active.lock().unwrap().remove(&id);
    }

    /// Cancels a transfer, either direction. `false` when it is not running.
    pub fn cancel(&self, id: u64) -> bool {
        match self.active.lock().unwrap().get(&id) {
            Some(cancel) => {
                cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// What the server calls for each stream a phone opened: hand over and return.
    pub fn handler(self: &Arc<Self>) -> StreamHandler {
        let hub = Arc::clone(self);
        Arc::new(move |stream| {
            let hub = Arc::clone(&hub);
            tokio::spawn(async move { hub.receive(stream).await });
        })
    }

    async fn receive(self: Arc<Self>, stream: PhoneStream) {
        let PhoneStream {
            device_id,
            head,
            mut send,
            mut recv,
            permit,
        } = stream;
        // The slot lives as long as the stream.
        let _permit = permit;
        let Some(env) = self.env() else {
            transfer::refuse(&mut send, &mut recv, TransferAnswer::NotAllowed).await;
            return;
        };
        match head {
            FromPhone::File {
                batch,
                index,
                count,
                name,
                size,
                ..
            } => {
                self.receive_file(
                    env,
                    device_id,
                    (batch, index, count),
                    name,
                    size,
                    send,
                    recv,
                )
                .await
            }
            FromPhone::Text { text, sensitive } => {
                self.receive_text(env, device_id, text, sensitive, send, recv)
                    .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn receive_file(
        self: &Arc<Self>,
        env: Env,
        device_id: String,
        (batch, index, count): (u64, u32, u32),
        name: String,
        size: Option<u64>,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
    ) {
        let (id, cancel) = self.begin();
        self.started(&device_id, batch, count);
        let event = |state: &TransferState| {
            let (state, done, why) = tell(state);
            (env.event)(TransferEvent {
                id,
                device_id: device_id.clone(),
                outgoing: false,
                batch,
                index,
                count,
                name: None,
                size,
                state,
                done,
                why,
            });
        };
        event(&TransferState::Waiting);
        let landed = self
            .land(&env, &mut send, &mut recv, &name, size, &cancel, &event)
            .await;
        event(&landed.0);
        self.end(id);
        self.count_in(&env, &device_id, batch, &landed);
    }

    /// Receives one file into the receive folder. Returns the final state and where it went.
    #[allow(clippy::too_many_arguments)]
    async fn land(
        &self,
        env: &Env,
        send: &mut quinn::SendStream,
        recv: &mut quinn::RecvStream,
        name: &str,
        size: Option<u64>,
        cancel: &Cancel,
        event: &impl Fn(&TransferState),
    ) -> (TransferState, Option<Landed>) {
        let failed = |why| TransferState::Failed { why };
        let prepare = env.receive_dir.clone();
        let dir = match tokio::task::spawn_blocking(move || prepare()).await {
            Ok(Ok(dir)) => dir,
            _ => {
                transfer::refuse(send, recv, TransferAnswer::Failed).await;
                return (failed(TransferAnswer::Failed), None);
            }
        };
        let fallback = dir
            .fallback_from
            .as_ref()
            .map(|bad| fallback_notice_message(bad, &dir.path));
        let folder = dir.path.clone();
        let target = dir.path.clone();
        let created = tokio::task::spawn_blocking(move || {
            // Once per folder and run, before this run's first partial file exists there.
            clean_once(&target);
            create_partial(&target)
        })
        .await;
        let Ok(Ok((file, partial))) = created else {
            transfer::refuse(send, recv, TransferAnswer::Failed).await;
            return (failed(TransferAnswer::Failed), None);
        };
        let mut file = tokio::fs::File::from_std(file);
        let space: Space = {
            let (free, at) = (env.free_space.clone(), folder.clone());
            Arc::new(move || free(&at))
        };
        let state =
            transfer::pull(recv, &mut file, size, &space, event_report(event), cancel).await;
        drop(file);
        let mut path = None;
        let state = if state == TransferState::Saved {
            let (from, dir, name) = (partial.clone(), folder.clone(), safe_name(name));
            match tokio::task::spawn_blocking(move || place(&from, &dir, &name)).await {
                Ok(Ok(to)) => {
                    path = Some(to.display().to_string());
                    TransferState::Saved
                }
                // A move that failed: the file is not there, so it is not `Saved`.
                _ => failed(TransferAnswer::Failed),
            }
        } else {
            state
        };
        if state != TransferState::Saved {
            let _ = tokio::fs::remove_file(&partial).await;
        }
        // Only now, with the file in place (or gone), is the sender told.
        transfer::conclude(send, &state).await;
        let landed = Landed {
            folder: folder.display().to_string(),
            fallback,
            path,
        };
        (state, Some(landed))
    }

    /// A file of a batch begins: the batch is open while any of its files runs.
    fn started(&self, device_id: &str, batch: u64, count: u32) {
        let mut batches = self.batches.lock().unwrap();
        let acc = batches
            .entry((device_id.to_string(), batch))
            .or_insert(Acc {
                total: count,
                saved: 0,
                first: None,
                folder: None,
                fallback: None,
                round: 0,
                running: 0,
            });
        acc.total = acc.total.max(count);
        acc.running += 1;
        acc.round += 1;
    }

    /// A file of a batch is over. The notice comes when none of its files runs and `quiet` has
    /// gone by without another; what it says is what was really saved.
    fn count_in(
        self: &Arc<Self>,
        env: &Env,
        device_id: &str,
        batch: u64,
        done: &(TransferState, Option<Landed>),
    ) {
        let key = (device_id.to_string(), batch);
        let round = {
            let mut batches = self.batches.lock().unwrap();
            let Some(acc) = batches.get_mut(&key) else {
                return;
            };
            acc.running = acc.running.saturating_sub(1);
            if done.0 == TransferState::Saved {
                acc.saved += 1;
            }
            if let Some(landed) = &done.1 {
                acc.folder = Some(landed.folder.clone());
                acc.fallback = landed.fallback.clone().or(acc.fallback.take());
                if acc.first.is_none() {
                    acc.first = landed.path.clone();
                }
            }
            acc.round += 1;
            acc.round
        };
        let (hub, env) = (Arc::clone(self), env.clone());
        let quiet = *self.quiet.lock().unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(quiet).await;
            let acc = {
                let mut batches = hub.batches.lock().unwrap();
                // A file began or ended since: its own timer speaks, once none runs.
                if batches
                    .get(&key)
                    .is_none_or(|a| a.round != round || a.running > 0)
                {
                    return;
                }
                batches.remove(&key)
            };
            if let Some(acc) = acc {
                (env.received)(Received {
                    phone_name: (env.phone_name)(&key.0),
                    device_id: key.0,
                    kind: "files",
                    saved: acc.saved,
                    total: acc.total,
                    folder: acc.folder,
                    first: acc.first,
                    fallback: acc.fallback,
                });
            }
        });
    }

    async fn receive_text(
        &self,
        env: Env,
        device_id: String,
        text: String,
        sensitive: bool,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
    ) {
        if text.len() > MAX_TEXT_BYTES {
            transfer::refuse(&mut send, &mut recv, TransferAnswer::Failed).await;
            return;
        }
        let set = env.set_text.clone();
        let done = tokio::task::spawn_blocking(move || set(&text, sensitive)).await;
        let state = if matches!(done, Ok(Ok(()))) {
            TransferState::Saved
        } else {
            TransferState::Failed {
                why: TransferAnswer::Failed,
            }
        };
        // Saved only after the clipboard was set.
        transfer::conclude(&mut send, &state).await;
        if state == TransferState::Saved {
            (env.received)(Received {
                phone_name: (env.phone_name)(&device_id),
                device_id,
                kind: "text",
                saved: 1,
                total: 1,
                folder: None,
                first: None,
                fallback: None,
            });
        }
    }
}

fn event_report<'a>(event: &'a impl Fn(&TransferState)) -> impl FnMut(TransferState) + 'a {
    move |state| event(&state)
}

/// A guess at the type of a file from its extension; the phone decides what to do with it.
fn mime_of(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

impl PhoneLink {
    /// Receives what phones send, into the folders and clipboard `env` names.
    pub fn start_transfers(&self, env: Env) {
        self.transfers.set_env(env);
        self.set_stream_handler(self.transfers.handler());
    }

    /// Cancels a file in either direction.
    pub fn cancel_transfer(&self, id: u64) -> bool {
        self.transfers.cancel(id)
    }

    /// Sends files to a connected Companion. Folders are not sent; each gets an answer of its
    /// own. Two files go at a time; the rest wait.
    pub async fn send_files(
        self: &Arc<Self>,
        serial: &str,
        paths: Vec<PathBuf>,
    ) -> Result<Vec<OutgoingFile>, String> {
        let device_id = self
            .connected_device_for(serial)
            .ok_or("The phone is not connected through the Companion")?;
        self.send_files_to(&device_id, paths).await
    }

    pub(crate) async fn send_files_to(
        self: &Arc<Self>,
        device_id: &str,
        paths: Vec<PathBuf>,
    ) -> Result<Vec<OutgoingFile>, String> {
        let server = self.server().ok_or("The phone is not connected")?;
        self.transfers.send_batch(&server, device_id, paths).await
    }
}

impl TransferHub {
    /// Starts sending `paths` to a phone of `server`; each file reports through the events.
    pub(crate) async fn send_batch(
        self: &Arc<Self>,
        server: &Arc<LinkServer>,
        device_id: &str,
        paths: Vec<PathBuf>,
    ) -> Result<Vec<OutgoingFile>, String> {
        if !server
            .peer_proto(device_id)
            .is_some_and(anyleap_proto::transfer::may_open)
        {
            return Err("Update the Companion on the phone to send files".to_string());
        }
        let Some(env) = self.env() else {
            return Err("Sharing is not ready yet".to_string());
        };
        let batch = crate::phone_link::store::now_ms() as u64;
        let mut files = Vec::new();
        let mut out = Vec::new();
        for path in paths {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if path.is_dir() {
                out.push(OutgoingFile {
                    id: 0,
                    batch,
                    name,
                    refused: Some("folder"),
                });
            } else {
                files.push((path, name));
            }
        }
        let count = files.len() as u32;
        let slots = Arc::new(Semaphore::new(AT_ONCE));
        for (index, (path, name)) in files.into_iter().enumerate() {
            let (id, cancel) = self.begin();
            out.push(OutgoingFile {
                id,
                batch,
                name: name.clone(),
                refused: None,
            });
            let sender = Sender {
                hub: Arc::clone(self),
                env: env.clone(),
                server: Arc::clone(server),
                device_id: device_id.to_string(),
                id,
                batch,
                index: index as u32,
                count,
                name,
                cancel,
            };
            let slots = Arc::clone(&slots);
            tokio::spawn(async move { sender.run(path, slots).await });
        }
        Ok(out)
    }
}

struct Sender {
    hub: Arc<TransferHub>,
    env: Env,
    server: Arc<LinkServer>,
    device_id: String,
    id: u64,
    batch: u64,
    index: u32,
    count: u32,
    name: String,
    cancel: Cancel,
}

impl Sender {
    fn tell(&self, state: &TransferState, size: Option<u64>) {
        let (state, done, why) = tell(state);
        (self.env.event)(TransferEvent {
            id: self.id,
            device_id: self.device_id.clone(),
            outgoing: true,
            batch: self.batch,
            index: self.index,
            count: self.count,
            name: Some(self.name.clone()),
            size,
            state,
            done,
            why,
        });
    }

    async fn run(self, path: PathBuf, slots: Arc<Semaphore>) {
        self.tell(&TransferState::Waiting, None);
        let (state, size) = self.send(path, &slots).await;
        self.tell(&state, size);
        self.hub.end(self.id);
    }

    async fn send(&self, path: PathBuf, slots: &Semaphore) -> (TransferState, Option<u64>) {
        let failed = |why| TransferState::Failed { why };
        // Waiting for one of the two places a phone gets at once.
        let _turn = tokio::select! {
            _ = self.cancel.cancelled() => return (TransferState::Cancelled, None),
            turn = slots.acquire() => match turn {
                Ok(turn) => turn,
                Err(_) => return (failed(TransferAnswer::Failed), None),
            },
        };
        let Ok(file) = tokio::fs::File::open(&path).await else {
            return (failed(TransferAnswer::Failed), None);
        };
        let size = file.metadata().await.ok().map(|m| m.len());
        let opened = tokio::select! {
            _ = self.cancel.cancelled() => return (TransferState::Cancelled, size),
            opened = self.server.open_stream(&self.device_id) => opened,
        };
        let Ok((_permit, send, recv)) = opened else {
            return (failed(TransferAnswer::Failed), size);
        };
        let head = FromPc::File {
            batch: self.batch,
            index: self.index,
            count: self.count,
            name: self.name.clone(),
            mime: mime_of(&self.name).to_string(),
            size,
        };
        // A send that moves no byte for a while ends as failed, whoever is to blame.
        let stall = *self.hub.stall.lock().unwrap();
        let last = Arc::new(Mutex::new(tokio::time::Instant::now()));
        let stalled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watchdog = {
            let (cancel, last, stalled) = (self.cancel.clone(), last.clone(), stalled.clone());
            tokio::spawn(async move {
                loop {
                    let due = *last.lock().unwrap() + stall;
                    tokio::time::sleep_until(due).await;
                    if *last.lock().unwrap() + stall <= tokio::time::Instant::now() {
                        stalled.store(true, Ordering::SeqCst);
                        cancel.cancel();
                        return;
                    }
                }
            })
        };
        let report = {
            let last = last.clone();
            move |state: TransferState| {
                *last.lock().unwrap() = tokio::time::Instant::now();
                self.tell(&state, size);
            }
        };
        let state = transfer::push(send, recv, &head, file, report, &self.cancel).await;
        watchdog.abort();
        let state = if stalled.load(Ordering::SeqCst) && state == TransferState::Cancelled {
            failed(TransferAnswer::Failed)
        } else {
            state
        };
        (state, size)
    }
}

/// The app's wiring: the receive folder, the clipboard, the events.
pub fn app_env(app: &AppHandle) -> Env {
    let phones = app.clone();
    let (events, notices) = (app.clone(), app.clone());
    Env {
        receive_dir: Arc::new(crate::transfer_paths::prepare_receive_dir),
        free_space: Arc::new(free_bytes),
        set_text: Arc::new(crate::kvm::clipboard::set_clipboard_text_from_phone),
        phone_name: Arc::new(move |device_id| {
            phones
                .try_state::<Arc<PhoneLink>>()
                .and_then(|link| {
                    link.phones()
                        .into_iter()
                        .find(|p| p.phone.device_id == device_id)
                        .map(|p| p.phone.name)
                })
                .unwrap_or_else(|| "Phone".to_string())
        }),
        event: Arc::new(move |e| {
            let _ = events.emit(TRANSFER_EVENT, e);
        }),
        received: Arc::new(move |r| {
            super::toasts::received(&notices, &r);
            crate::activity::add(&notices, crate::activity::received_entry(&r));
            let _ = notices.emit(RECEIVED_EVENT, r);
        }),
    }
}

#[tauri::command]
pub async fn phone_link_send_files(
    app: AppHandle,
    serial: String,
    paths: Vec<String>,
) -> Result<Vec<OutgoingFile>, String> {
    let link = super::state(&app)?;
    link.send_files(&serial, paths.into_iter().map(PathBuf::from).collect())
        .await
}

#[tauri::command]
pub fn phone_link_cancel_transfer(app: AppHandle, id: u64) -> Result<bool, String> {
    Ok(super::state(&app)?.cancel_transfer(id))
}

/// Whether files can be sent to this phone over the Companion now: connected, and new enough.
#[tauri::command]
pub fn phone_link_can_send_files(app: AppHandle, serial: String) -> bool {
    let Ok(link) = super::state(&app) else {
        return false;
    };
    link.connected_device_for(&serial).is_some_and(|device_id| {
        link.server()
            .and_then(|s| s.peer_proto(&device_id))
            .is_some_and(anyleap_proto::transfer::may_open)
    })
}
