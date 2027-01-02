//! Transfer streams of the phone link (SPEC-35 Phase 4): files, text, thumbnails, the media
//! list. Each transfer is its own bidirectional stream on the welcomed connection, so a slow
//! file never delays the control stream. This module is the whole stream protocol; the link
//! only decides who may open one.
//!
//! One stream = one head frame, then bytes, then the answer:
//! * push (`File`, `Text`): head, bytes, finish; the receiver answers `Saved` or why not.
//! * serve (`MediaThumb`, `MediaOriginal`, `AppIcon`): after the head the answer frame comes
//!   first and the bytes after it.
//! * list (`MediaList`): the answer `List`, then chunks of items until the stream ends.
//!
//! Logs carry counts, sizes and result codes only: never names or text.

use crate::framing::{read_frame_capped, write_frame};
use crate::video::{CameraWant, FlexAct, FlexWant, MirrorCodec, ScreenWant};
use quinn::{ReadError, RecvStream, SendStream, VarInt, WriteError};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::time::{timeout, Instant};

/// The first protocol version that has transfer streams. An older peer is never sent one.
pub const TRANSFER_PROTO: u32 = 7;
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
pub const LIST_CHUNK: usize = 500;
/// Open transfer streams per connection, both directions together.
pub const MAX_PC_REQUESTS: usize = 8;
/// A head is a small JSON frame; text rides in it, and JSON may escape every byte six-fold.
pub const MAX_HEAD: usize = 8 * 1024 * 1024;
/// A stream of unknown size stops when less than this is left on the receiving disk.
pub const MIN_FREE: u64 = 500_000_000;
const MAX_ANSWER: usize = 16 * 1024;
const CHUNK: usize = 64 * 1024;
const SPACE_EVERY: u64 = 1024 * 1024;
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
const ANSWER_WAIT: Duration = Duration::from_secs(60);
const REFUSAL_WAIT: Duration = Duration::from_secs(2);
/// Stream error codes: the other side cancelled, refused the transfer, or sent a bad head.
const CANCELLED: VarInt = VarInt::from_u32(1);
const REFUSED: VarInt = VarInt::from_u32(2);
const BAD_HEAD: VarInt = VarInt::from_u32(3);

/// What the phone sends first on a stream it opened.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum FromPhone {
    File {
        batch: u64,
        index: u32,
        count: u32,
        name: String,
        mime: String,
        size: Option<u64>,
    },
    Text {
        text: String,
        sensitive: bool,
    },
}

/// Where the phone helper connects directly to the PC's TLS 1.3 media server (SPEC-52).
/// `token` is 64 lowercase hex chars: its 32 raw bytes are written first on the TLS stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DirectTarget {
    pub port: u16,
    /// 64 lowercase hex chars (32-byte single-use CSPRNG token).
    pub token: String,
}

/// What the PC sends first on a stream it opened.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum FromPc {
    MediaList {
        known: Option<String>,
    },
    MediaThumb {
        id: String,
        max_px: u32,
    },
    MediaOriginal {
        id: String,
    },
    AppIcon {
        package: String,
        max_px: u32,
    },
    File {
        batch: u64,
        index: u32,
        count: u32,
        name: String,
        mime: String,
        size: Option<u64>,
    },
    /// The camera (`video.rs`, protocol `CAMERA_PROTO`): the list of them, one of them as a
    /// video stream, and that the user stopped it on the PC.
    Cameras {},
    Camera {
        want: CameraWant,
        /// The PC asks again by itself after a lost stream; a start by its user never does.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retry: bool,
    },
    CameraEnd {},
    /// The screen to look at (protocol `SCREEN_PROTO`), answered like `Camera`, and that the
    /// user closed its window on the PC.
    Screen {
        want: ScreenWant,
        /// As on `Camera`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retry: bool,
    },
    ScreenEnd {},
    /// PC sound played on the phone (protocol `PC_SOUND_PROTO`).
    PcSound {
        sample_rate: u32,
        channels: u16,
        frame_ms: u16,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retry: bool,
    },
    PcSoundEnd {},
    /// The phone's sound on the PC (SPEC-50, protocol 14). `mirror` attaches it to this PC's
    /// running mirror session through the helper; else it is Audio only. Answered `Ok` with
    /// `[DGRAM_CODEC_ID][session_id]` on the stream and the frames as QUIC datagrams, or
    /// `Bytes` with the phone's server audio stream on the stream (no datagrams).
    PhoneSound {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mirror: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retry: bool,
        /// Direct TLS media target (SPEC-52). Absent: through the Companion/QUIC path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direct: Option<DirectTarget>,
    },
    PhoneSoundEnd {},
    /// The phone's microphone on the PC (SPEC-51, protocol `PHONE_MIC_PROTO`): answered
    /// `Bytes` with raw PCM (48 kHz, stereo, 16-bit LE) on the stream, or `NotAllowed`,
    /// `Busy` or `Failed`.
    PhoneMic {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retry: bool,
    },
    PhoneMicEnd {},
    /// The screen through the phone helper (protocol `MIRROR_PROTO`, SPEC-45): answered like
    /// `Screen`, or `Gone` by a phone that has no helper for it. `ScreenEnd` ends it too.
    Mirror {
        want: ScreenWant,
        codec: MirrorCodec,
        /// As on `Camera`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retry: bool,
        /// Sound comes with this mirror (SPEC-50). Absent: none.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sound: bool,
        /// Keep the phone awake while plugged in (SPEC-45). Absent: off.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stay_awake: bool,
        /// Draw touches on the phone (SPEC-45). Absent: off.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        show_touches: bool,
        /// Turn the phone's screen off from the start (SPEC-45). Absent: off.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_off: bool,
        /// Direct TLS media target (SPEC-52). Absent: through the Companion/QUIC path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direct: Option<DirectTarget>,
    },
    /// Flex through the phone helper (SPEC-45 §4.6): answered like `Mirror`, with `NotAllowed`
    /// for a PC that may not control. Only for a phone whose `Control` names `flex`. `session`
    /// is the PC's number for it, never 0.
    Flex {
        session: u32,
        want: FlexWant,
        /// As on `Camera`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retry: bool,
        /// Direct TLS media target (SPEC-52). Absent: through the Companion/QUIC path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direct: Option<DirectTarget>,
    },
    /// Something in that Flex: answered `Saved` when done, else `Gone`, `NotAllowed` or
    /// `Failed`.
    FlexDo {
        session: u32,
        act: FlexAct,
    },
    /// The user closed that Flex on the PC.
    FlexEnd {
        session: u32,
    },
}

/// The answer frame: after a push it ends the transfer; before bytes it announces them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum TransferAnswer {
    Saved,
    Bytes {
        size: Option<u64>,
        mime: String,
    },
    Unchanged,
    List {
        version: String,
        total: u32,
    },
    NotAllowed,
    Gone,
    NoSpace,
    Failed,
    /// Another PC or another app has the camera. Only for a peer of `CAMERA_PROTO`.
    Busy,
    /// The request was accepted and carries no stream body: the phone sound comes as QUIC
    /// datagrams after the codec/session header on the stream.
    Ok,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MediaItemWire {
    pub id: String,
    pub video: bool,
    pub name: String,
    pub album: String,
    pub mime: String,
    pub taken_ms: i64,
    pub modified_ms: i64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub duration_ms: Option<u64>,
}

/// What the PC may browse on the phone.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum MediaMode {
    Off,
    All,
    Limited,
    Chosen,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum TransferState {
    Waiting,
    Running { done: u64 },
    Saved,
    Failed { why: TransferAnswer },
    Cancelled,
}

/// Cancels one transfer; cloning shares it.
#[derive(Clone)]
pub struct Cancel(Arc<watch::Sender<bool>>);

/// The room the receiving disk has left, `None` when it cannot be told.
pub type Space = Arc<dyn Fn() -> Option<u64> + Send + Sync>;

/// The open transfer streams of one connection, both directions together.
#[derive(Clone)]
pub struct Slots(Arc<Semaphore>);

/// Whether a peer that speaks `proto` may be sent a transfer stream.
pub fn may_open(proto: u32) -> bool {
    proto >= TRANSFER_PROTO
}

impl Cancel {
    pub fn new() -> Self {
        Cancel(Arc::new(watch::channel(false).0))
    }

    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub async fn cancelled(&self) {
        let mut seen = self.0.subscribe();
        let _ = seen.wait_for(|c| *c).await;
    }
}

impl Default for Cancel {
    fn default() -> Self {
        Self::new()
    }
}

impl Slots {
    pub fn new() -> Self {
        Slots(Arc::new(Semaphore::new(MAX_PC_REQUESTS)))
    }

    /// Waits while `MAX_PC_REQUESTS` streams are open.
    pub async fn take(&self) -> OwnedSemaphorePermit {
        // The semaphore is never closed.
        Arc::clone(&self.0).acquire_owned().await.unwrap()
    }
}

impl Default for Slots {
    fn default() -> Self {
        Self::new()
    }
}

/// Lets a progress report through at most four times a second.
struct Throttle(Option<Instant>);

impl Throttle {
    fn due(&mut self) -> bool {
        let now = Instant::now();
        if self
            .0
            .is_none_or(|t| now.duration_since(t) >= PROGRESS_EVERY)
        {
            self.0 = Some(now);
            return true;
        }
        false
    }
}

/// Reads the first frame of a stream someone else opened. `None`: not a head we accept (too
/// big or not JSON): the caller then calls `reject_head`.
pub async fn read_head<H: for<'a> Deserialize<'a>>(recv: &mut RecvStream) -> Option<H> {
    read_frame_capped(recv, MAX_HEAD).await.ok().flatten()
}

/// Ends a stream whose head was refused. Nothing else on the connection is touched.
pub fn reject_head(send: &mut SendStream, recv: &mut RecvStream) {
    let _ = recv.stop(BAD_HEAD);
    let _ = send.reset(BAD_HEAD);
}

fn failed(why: TransferAnswer) -> TransferState {
    TransferState::Failed { why }
}

/// Copies `body` into the stream. `Err` is how the transfer ended instead.
async fn copy_out<F: AsyncRead + Unpin>(
    send: &mut SendStream,
    mut body: F,
    report: &mut impl FnMut(TransferState),
    cancel: &Cancel,
) -> Result<(), CopyEnd> {
    let mut buf = vec![0u8; CHUNK];
    let (mut done, mut throttle) = (0u64, Throttle(None));
    loop {
        let n = tokio::select! {
            _ = cancel.cancelled() => return Err(CopyEnd::Cancelled),
            n = body.read(&mut buf) => n.map_err(|_| CopyEnd::Broken)?,
        };
        if n == 0 {
            return Ok(());
        }
        tokio::select! {
            _ = cancel.cancelled() => return Err(CopyEnd::Cancelled),
            w = send.write_all(&buf[..n]) => w.map_err(CopyEnd::Write)?,
        }
        done += n as u64;
        if throttle.due() {
            report(TransferState::Running { done });
        }
    }
}

enum CopyEnd {
    Cancelled,
    /// The source could not be read.
    Broken,
    Write(WriteError),
}

/// What the sender reports when its stream ended before the bytes were all sent.
async fn sender_ended(send: &mut SendStream, recv: &mut RecvStream, end: CopyEnd) -> TransferState {
    match end {
        CopyEnd::Cancelled => {
            let _ = send.reset(CANCELLED);
            TransferState::Cancelled
        }
        CopyEnd::Broken => {
            let _ = send.reset(VarInt::from_u32(0));
            failed(TransferAnswer::Failed)
        }
        // The receiver stopped us: it cancelled, or it refused and said why before stopping.
        CopyEnd::Write(WriteError::Stopped(code)) if code == CANCELLED => TransferState::Cancelled,
        CopyEnd::Write(WriteError::Stopped(_)) => {
            match timeout(REFUSAL_WAIT, read_answer(recv)).await {
                Ok(Some(why)) => failed(why),
                _ => failed(TransferAnswer::Failed),
            }
        }
        CopyEnd::Write(_) => failed(TransferAnswer::Failed),
    }
}

/// Sender of a push: head, the bytes of `file`, then waits for the answer. Reports progress
/// at most four times a second and ends in `Saved`, `Failed` or `Cancelled`.
pub async fn push<H, F>(
    mut send: SendStream,
    mut recv: RecvStream,
    head: &H,
    file: F,
    mut report: impl FnMut(TransferState),
    cancel: &Cancel,
) -> TransferState
where
    H: Serialize,
    F: AsyncRead + Unpin,
{
    let _ = send.set_priority(-1);
    if let Err(e) = write_frame(&mut send, head).await {
        // A head that cannot be written is a stream the other side already ended.
        let end = e
            .get_ref()
            .and_then(|e| e.downcast_ref::<WriteError>().cloned())
            .map_or(CopyEnd::Broken, CopyEnd::Write);
        return sender_ended(&mut send, &mut recv, end).await;
    }
    if let Err(end) = copy_out(&mut send, file, &mut report, cancel).await {
        return sender_ended(&mut send, &mut recv, end).await;
    }
    if send.finish().is_err() {
        return failed(TransferAnswer::Failed);
    }
    tokio::select! {
        _ = cancel.cancelled() => {
            let _ = recv.stop(CANCELLED);
            TransferState::Cancelled
        }
        answer = timeout(ANSWER_WAIT, read_answer(&mut recv)) => match answer {
            Ok(Some(TransferAnswer::Saved)) => TransferState::Saved,
            Ok(Some(why)) => failed(why),
            _ => failed(TransferAnswer::Failed),
        },
    }
}

/// Receiver of a push: reads the bytes into `file`, checks the size and room. `size` comes
/// from the head. It does not answer: the caller first makes the file permanent (the rename
/// to its final name, the publishing of a pending download) and then calls `conclude`, so the
/// sender is never told `Saved` for a file that is not there yet.
pub async fn pull<F>(
    recv: &mut RecvStream,
    mut file: F,
    size: Option<u64>,
    space: &Space,
    mut report: impl FnMut(TransferState),
    cancel: &Cancel,
) -> TransferState
where
    F: AsyncWrite + Unpin,
{
    pull_bytes(recv, &mut file, size, space, &mut report, cancel).await
}

/// Answers a push with how it ended. A cancelled one has nobody left to hear it.
pub async fn conclude(send: &mut SendStream, state: &TransferState) {
    let a = match state {
        TransferState::Saved => TransferAnswer::Saved,
        TransferState::Failed { why } => why.clone(),
        _ => return,
    };
    answer(send, &a).await;
}

async fn answer(send: &mut SendStream, a: &TransferAnswer) {
    if write_frame(send, a).await.is_ok() {
        let _ = send.finish();
    }
}

async fn pull_bytes<F: AsyncWrite + Unpin>(
    recv: &mut RecvStream,
    file: &mut F,
    size: Option<u64>,
    space: &Space,
    report: &mut impl FnMut(TransferState),
    cancel: &Cancel,
) -> TransferState {
    // A known size is checked before the first byte; an unknown one at once and while writing.
    let enough = |done: u64| match (space(), size) {
        (Some(free), Some(size)) => free >= size.saturating_sub(done),
        (Some(free), None) => free >= MIN_FREE,
        (None, _) => true,
    };
    if !enough(0) {
        let _ = recv.stop(REFUSED);
        return failed(TransferAnswer::NoSpace);
    }
    let mut buf = vec![0u8; CHUNK];
    let (mut done, mut checked, mut throttle) = (0u64, 0u64, Throttle(None));
    loop {
        let read = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = recv.stop(CANCELLED);
                return TransferState::Cancelled;
            }
            r = recv.read(&mut buf) => r,
        };
        let n = match read {
            Ok(Some(n)) => n,
            Ok(None) => break,
            Err(ReadError::Reset(code)) if code == CANCELLED => return TransferState::Cancelled,
            Err(_) => return failed(TransferAnswer::Failed),
        };
        done += n as u64;
        if size.is_some_and(|s| done > s) {
            let _ = recv.stop(REFUSED);
            return failed(TransferAnswer::Failed);
        }
        if file.write_all(&buf[..n]).await.is_err() {
            let _ = recv.stop(REFUSED);
            return failed(TransferAnswer::Failed);
        }
        if done - checked >= SPACE_EVERY {
            checked = done;
            if !enough(done) {
                let _ = recv.stop(REFUSED);
                return failed(TransferAnswer::NoSpace);
            }
        }
        if throttle.due() {
            report(TransferState::Running { done });
        }
    }
    if file.flush().await.is_err() || size.is_some_and(|s| s != done) {
        return failed(TransferAnswer::Failed);
    }
    TransferState::Saved
}

/// Refuses a push before any byte: the answer, then the stream is stopped.
pub async fn refuse(send: &mut SendStream, recv: &mut RecvStream, why: TransferAnswer) {
    answer(send, &why).await;
    let _ = recv.stop(REFUSED);
}

/// Answers a request with an answer frame and then the bytes of `body` (thumbnail, icon,
/// original). `body` is `None` for answers that carry no bytes.
pub async fn serve<F>(
    send: SendStream,
    answer: &TransferAnswer,
    body: Option<F>,
    report: impl FnMut(TransferState),
    cancel: &Cancel,
) -> TransferState
where
    F: AsyncRead + Unpin,
{
    serve_with_priority(send, answer, body, report, cancel, -1).await
}

/// `serve` with an explicit QUIC stream priority (`0` realtime for live audio).
pub async fn serve_with_priority<F>(
    mut send: SendStream,
    answer: &TransferAnswer,
    body: Option<F>,
    mut report: impl FnMut(TransferState),
    cancel: &Cancel,
    priority: i32,
) -> TransferState
where
    F: AsyncRead + Unpin,
{
    let _ = send.set_priority(priority);
    if write_frame(&mut send, answer).await.is_err() {
        return failed(TransferAnswer::Failed);
    }
    if let Some(body) = body {
        match copy_out(&mut send, body, &mut report, cancel).await {
            Ok(()) => {}
            Err(CopyEnd::Cancelled) => {
                let _ = send.reset(CANCELLED);
                return TransferState::Cancelled;
            }
            Err(CopyEnd::Write(WriteError::Stopped(code))) if code == CANCELLED => {
                return TransferState::Cancelled
            }
            Err(CopyEnd::Broken) => {
                let _ = send.reset(VarInt::from_u32(0));
                return failed(TransferAnswer::Failed);
            }
            Err(CopyEnd::Write(_)) => return failed(TransferAnswer::Failed),
        }
    }
    if send.finish().is_err() {
        return failed(TransferAnswer::Failed);
    }
    // The asker reads it to the end before the stream is let go.
    let _ = timeout(ANSWER_WAIT, send.stopped()).await;
    TransferState::Saved
}

/// The asking side of `serve`: the answer frame. The bytes, if any, are still on `recv`.
pub async fn read_answer(recv: &mut RecvStream) -> Option<TransferAnswer> {
    read_frame_capped(recv, MAX_ANSWER).await.ok().flatten()
}

/// Answers `MediaList`: the `List` answer, then the items in chunks of `LIST_CHUNK`.
pub async fn serve_list(
    mut send: SendStream,
    version: String,
    items: Vec<MediaItemWire>,
) -> std::io::Result<()> {
    let _ = send.set_priority(-1);
    let total = u32::try_from(items.len()).unwrap_or(u32::MAX);
    write_frame(&mut send, &TransferAnswer::List { version, total }).await?;
    for chunk in items.chunks(LIST_CHUNK) {
        write_frame(&mut send, &chunk).await?;
    }
    send.finish().map_err(std::io::Error::other)?;
    let _ = timeout(ANSWER_WAIT, send.stopped()).await;
    Ok(())
}

/// The asking side of `serve_list`. `None` when the stream was cut short or `total` items did
/// not arrive: the caller keeps its old list.
pub async fn read_list(recv: &mut RecvStream) -> Option<(String, Vec<MediaItemWire>)> {
    let Some(TransferAnswer::List { version, total }) = read_answer(recv).await else {
        return None;
    };
    Some((version, read_items(recv, total).await?))
}

/// The items after a `List` answer that the caller already took off the stream (as
/// `LinkServer::request` does): `total` of them in chunks. `None` when the stream was cut
/// short or sent more or other than it said.
pub async fn read_items(recv: &mut RecvStream, total: u32) -> Option<Vec<MediaItemWire>> {
    let total = total as usize;
    let mut items = Vec::with_capacity(total.min(LIST_CHUNK));
    while items.len() < total {
        let chunk: Vec<MediaItemWire> = read_frame_capped(recv, MAX_HEAD).await.ok().flatten()?;
        if chunk.is_empty() || chunk.len() > LIST_CHUNK || items.len() + chunk.len() > total {
            return None;
        }
        items.extend(chunk);
    }
    Some(items)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tls::{client_config, server_config, Identity};
    use std::future::Future;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::Mutex;

    const WAIT: Duration = Duration::from_secs(60);

    /// A real loopback connection; the endpoints live as long as this does.
    pub(crate) struct Pair {
        pub(crate) client: quinn::Connection,
        pub(crate) server: quinn::Connection,
        _ends: [quinn::Endpoint; 2],
    }

    pub(crate) async fn pair() -> Pair {
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let server_end =
            quinn::Endpoint::server(server_config(&a).unwrap(), "127.0.0.1:0".parse().unwrap())
                .unwrap();
        let client_end = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        let connecting = client_end
            .connect_with(
                client_config(&b).unwrap(),
                server_end.local_addr().unwrap(),
                "anyleap-phone",
            )
            .unwrap();
        let accepting = async { server_end.accept().await.unwrap().await };
        let (client, server) = timeout(WAIT, async { tokio::join!(connecting, accepting) })
            .await
            .expect("handshake timed out");
        Pair {
            client: client.unwrap(),
            server: server.unwrap(),
            _ends: [server_end, client_end],
        }
    }

    fn pattern(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    fn file_head(index: u32, size: Option<u64>) -> FromPhone {
        FromPhone::File {
            batch: 1,
            index,
            count: 3,
            name: "made-up.bin".into(),
            mime: "application/octet-stream".into(),
            size,
        }
    }

    fn roomy() -> Space {
        Arc::new(|| Some(u64::MAX))
    }

    type Landed = Arc<Mutex<Vec<(u32, Vec<u8>, TransferState)>>>;

    /// A receiver that keeps what arrives in memory, with a gate to hold streams still.
    #[derive(Clone)]
    struct Sink {
        landed: Landed,
        started: Arc<AtomicUsize>,
        gate: Arc<Semaphore>,
        space: Space,
        /// Cancels a stream once this many bytes are in.
        cancel_after: Option<u64>,
        /// Throws the bytes away instead of keeping them (for the memory measurement).
        discard: bool,
    }

    impl Sink {
        fn new() -> Self {
            Sink {
                landed: Landed::default(),
                started: Arc::default(),
                gate: Arc::new(Semaphore::new(Semaphore::MAX_PERMITS)),
                space: roomy(),
                cancel_after: None,
                discard: false,
            }
        }

        /// The accept loop of a receiving peer, limited to `MAX_PC_REQUESTS` open streams.
        fn run(&self, conn: quinn::Connection, slots: Slots) {
            let me = self.clone();
            tokio::spawn(async move {
                loop {
                    let permit = slots.take().await;
                    let Ok((mut send, mut recv)) = conn.accept_bi().await else {
                        return;
                    };
                    let me = me.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        let Some(head) = read_head::<FromPhone>(&mut recv).await else {
                            reject_head(&mut send, &mut recv);
                            return;
                        };
                        me.started.fetch_add(1, Ordering::SeqCst);
                        let _ = me.gate.acquire().await.unwrap();
                        let FromPhone::File { index, size, .. } = head else {
                            return;
                        };
                        let cancel = Cancel::new();
                        let (stop, limit) = (cancel.clone(), me.cancel_after);
                        let mut data = Vec::new();
                        let on_progress = |s: TransferState| {
                            if let (TransferState::Running { done }, Some(n)) = (&s, limit) {
                                if *done >= n {
                                    stop.cancel();
                                }
                            }
                        };
                        let state = if me.discard {
                            pull(
                                &mut recv,
                                tokio::io::sink(),
                                size,
                                &me.space,
                                on_progress,
                                &cancel,
                            )
                            .await
                        } else {
                            pull(&mut recv, &mut data, size, &me.space, on_progress, &cancel).await
                        };
                        conclude(&mut send, &state).await;
                        me.landed.lock().unwrap().push((index, data, state));
                    });
                }
            });
        }
    }

    async fn run_push<F: AsyncRead + Unpin>(
        conn: &quinn::Connection,
        head: &FromPhone,
        body: F,
        cancel: &Cancel,
    ) -> TransferState {
        let (send, recv) = conn.open_bi().await.unwrap();
        timeout(WAIT, push(send, recv, head, body, |_| {}, cancel))
            .await
            .expect("push timed out")
    }

    async fn landed_len(sink: &Sink, n: usize) {
        timeout(WAIT, async {
            while sink.landed.lock().unwrap().len() < n {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("nothing landed");
    }

    #[tokio::test]
    async fn file_of_known_size_arrives_whole() {
        let p = pair().await;
        let sink = Sink::new();
        sink.run(p.server.clone(), Slots::new());
        let data = pattern(300_000);
        let state = run_push(
            &p.client,
            &file_head(0, Some(data.len() as u64)),
            std::io::Cursor::new(data.clone()),
            &Cancel::new(),
        )
        .await;
        assert_eq!(state, TransferState::Saved);
        landed_len(&sink, 1).await;
        let landed = sink.landed.lock().unwrap();
        assert_eq!(landed[0].1, data);
        assert_eq!(landed[0].2, TransferState::Saved);
    }

    #[tokio::test]
    async fn file_of_unknown_size_ends_when_the_stream_does() {
        let p = pair().await;
        let sink = Sink::new();
        sink.run(p.server.clone(), Slots::new());
        let data = pattern(70_001);
        let state = run_push(
            &p.client,
            &file_head(0, None),
            std::io::Cursor::new(data.clone()),
            &Cancel::new(),
        )
        .await;
        assert_eq!(state, TransferState::Saved);
        landed_len(&sink, 1).await;
        assert_eq!(sink.landed.lock().unwrap()[0].1, data);
    }

    #[tokio::test]
    async fn a_file_on_disk_goes_through_tokio_files() {
        let dir = std::env::temp_dir().join(format!("anyleap-transfer-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("from.bin"), dir.join("to.bin"));
        std::fs::write(&from, pattern(200_000)).unwrap();
        let p = pair().await;
        let (mut send, mut recv) = {
            let c = p.client.clone();
            let (s, r) = c.open_bi().await.unwrap();
            // The server end answers through `pull` into a file.
            let server = p.server.clone();
            let out = to.clone();
            tokio::spawn(async move {
                let (mut s, mut r) = server.accept_bi().await.unwrap();
                let head = read_head::<FromPhone>(&mut r).await.unwrap();
                let FromPhone::File { size, .. } = head else {
                    panic!("not a file")
                };
                let file = tokio::fs::File::create(out).await.unwrap();
                let state = pull(&mut r, file, size, &roomy(), |_| {}, &Cancel::new()).await;
                assert_eq!(state, TransferState::Saved);
                conclude(&mut s, &state).await;
            });
            (s, r)
        };
        let file = tokio::fs::File::open(&from).await.unwrap();
        let state = push(
            std::mem::replace(&mut send, p.client.open_bi().await.unwrap().0),
            std::mem::replace(&mut recv, p.client.open_bi().await.unwrap().1),
            &file_head(0, Some(200_000)),
            file,
            |_| {},
            &Cancel::new(),
        )
        .await;
        assert_eq!(state, TransferState::Saved);
        assert_eq!(std::fs::read(&to).unwrap(), pattern(200_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn three_files_at_once_all_arrive() {
        let p = pair().await;
        let sink = Sink::new();
        sink.run(p.server.clone(), Slots::new());
        let mut jobs = Vec::new();
        for i in 0..3u32 {
            let conn = p.client.clone();
            jobs.push(tokio::spawn(async move {
                let data = pattern(100_000 + i as usize);
                run_push(
                    &conn,
                    &file_head(i, Some(data.len() as u64)),
                    std::io::Cursor::new(data),
                    &Cancel::new(),
                )
                .await
            }));
        }
        for j in jobs {
            assert_eq!(j.await.unwrap(), TransferState::Saved);
        }
        landed_len(&sink, 3).await;
        let mut sizes: Vec<_> = sink
            .landed
            .lock()
            .unwrap()
            .iter()
            .map(|(i, d, _)| (*i, d.len()))
            .collect();
        sizes.sort();
        assert_eq!(sizes, vec![(0, 100_000), (1, 100_001), (2, 100_002)]);
    }

    /// Yields `good` bytes, waits a moment so they reach the peer, then fails.
    struct Breaks(usize, Option<std::pin::Pin<Box<tokio::time::Sleep>>>);

    impl Breaks {
        fn after(good: usize) -> Self {
            Breaks(good, None)
        }
    }

    impl AsyncRead for Breaks {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            if self.0 == 0 {
                let wait = self.1.get_or_insert_with(|| {
                    Box::pin(tokio::time::sleep(Duration::from_millis(300)))
                });
                if wait.as_mut().poll(cx).is_pending() {
                    return std::task::Poll::Pending;
                }
                return std::task::Poll::Ready(Err(std::io::Error::other("broken")));
            }
            let n = self.0.min(buf.remaining()).min(10_000);
            buf.put_slice(&vec![7u8; n]);
            self.0 -= n;
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn a_sender_that_resets_halfway_is_a_failure_not_a_file() {
        let p = pair().await;
        let sink = Sink::new();
        sink.run(p.server.clone(), Slots::new());
        let state = run_push(
            &p.client,
            &file_head(0, None),
            Breaks::after(100_000),
            &Cancel::new(),
        )
        .await;
        assert!(matches!(state, TransferState::Failed { .. }), "{state:?}");
        landed_len(&sink, 1).await;
        let landed = sink.landed.lock().unwrap();
        assert!(
            matches!(landed[0].2, TransferState::Failed { .. }),
            "{:?}",
            landed[0].2
        );
    }

    #[tokio::test]
    async fn a_known_size_that_does_not_match_fails_on_both_sides() {
        let p = pair().await;
        let sink = Sink::new();
        sink.run(p.server.clone(), Slots::new());
        let state = run_push(
            &p.client,
            &file_head(0, Some(1000)),
            std::io::Cursor::new(pattern(900)),
            &Cancel::new(),
        )
        .await;
        assert_eq!(
            state,
            TransferState::Failed {
                why: TransferAnswer::Failed
            }
        );
        landed_len(&sink, 1).await;
        assert_eq!(
            sink.landed.lock().unwrap()[0].2,
            TransferState::Failed {
                why: TransferAnswer::Failed
            }
        );
    }

    #[tokio::test]
    async fn the_sender_can_cancel() {
        let p = pair().await;
        let sink = Sink::new();
        sink.run(p.server.clone(), Slots::new());
        let cancel = Cancel::new();
        let (send, recv) = p.client.open_bi().await.unwrap();
        let stop = cancel.clone();
        let state = timeout(
            WAIT,
            push(
                send,
                recv,
                &file_head(0, None),
                tokio::io::repeat(1).take(500_000_000),
                move |s| {
                    // Once some of it is on its way.
                    if matches!(s, TransferState::Running { done } if done >= 1_000_000) {
                        stop.cancel();
                    }
                },
                &cancel,
            ),
        )
        .await
        .unwrap();
        assert_eq!(state, TransferState::Cancelled);
        landed_len(&sink, 1).await;
        let landed = sink.landed.lock().unwrap();
        assert!(!matches!(landed[0].2, TransferState::Saved));
    }

    #[tokio::test]
    async fn the_receiver_can_cancel() {
        let p = pair().await;
        let mut sink = Sink::new();
        sink.cancel_after = Some(1);
        sink.run(p.server.clone(), Slots::new());
        let state = run_push(
            &p.client,
            &file_head(0, None),
            tokio::io::repeat(1).take(500_000_000),
            &Cancel::new(),
        )
        .await;
        assert_eq!(state, TransferState::Cancelled);
        landed_len(&sink, 1).await;
        assert_eq!(sink.landed.lock().unwrap()[0].2, TransferState::Cancelled);
    }

    #[tokio::test]
    async fn the_ninth_stream_waits_for_a_free_slot() {
        let p = pair().await;
        let sink = Sink::new();
        // Streams stay open while the gate is shut.
        let gate = sink.gate.clone();
        gate.forget_permits(Semaphore::MAX_PERMITS);
        sink.run(p.server.clone(), Slots::new());
        let mut jobs = Vec::new();
        for i in 0..9u32 {
            let conn = p.client.clone();
            jobs.push(tokio::spawn(async move {
                run_push(
                    &conn,
                    &file_head(i, Some(10)),
                    std::io::Cursor::new(pattern(10)),
                    &Cancel::new(),
                )
                .await
            }));
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(sink.started.load(Ordering::SeqCst), MAX_PC_REQUESTS);
        gate.add_permits(100);
        for j in jobs {
            assert_eq!(j.await.unwrap(), TransferState::Saved);
        }
        assert_eq!(sink.started.load(Ordering::SeqCst), 9);
    }

    /// An echo on the first stream the peer opens: the control stream of these tests.
    fn echo(conn: quinn::Connection) {
        tokio::spawn(async move {
            let Ok((mut send, mut recv)) = conn.accept_bi().await else {
                return;
            };
            let mut b = [0u8; 1];
            while recv.read_exact(&mut b).await.is_ok() {
                if send.write_all(&b).await.is_err() {
                    return;
                }
            }
        });
    }

    async fn ping(send: &mut SendStream, recv: &mut RecvStream) -> Duration {
        let t = Instant::now();
        let mut b = [0u8; 1];
        timeout(Duration::from_secs(5), async {
            send.write_all(&[1]).await.unwrap();
            recv.read_exact(&mut b).await.unwrap();
        })
        .await
        .expect("the control stream did not answer");
        t.elapsed()
    }

    #[tokio::test]
    async fn the_control_stream_answers_while_eight_streams_are_stuck() {
        let p = pair().await;
        echo(p.server.clone());
        let (mut csend, mut crecv) = p.client.open_bi().await.unwrap();
        ping(&mut csend, &mut crecv).await;
        // The server takes the control stream's partner streams but never reads them.
        let held = Arc::new(Mutex::new(Vec::new()));
        let (conn, keep) = (p.server.clone(), held.clone());
        tokio::spawn(async move {
            while let Ok(s) = conn.accept_bi().await {
                keep.lock().unwrap().push(s);
            }
        });
        let mut writers = Vec::new();
        for _ in 0..MAX_PC_REQUESTS {
            let (mut send, _recv) = p.client.open_bi().await.unwrap();
            send.set_priority(-1).unwrap();
            writers.push(tokio::spawn(async move {
                // Blocks for good: nobody reads.
                let _ = send.write_all(&vec![0u8; 8 * 1024 * 1024]).await;
                send
            }));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let took = ping(&mut csend, &mut crecv).await;
        assert!(took < Duration::from_secs(1), "{took:?}");
        for w in writers {
            w.abort();
        }
    }

    #[tokio::test]
    async fn the_control_stream_answers_while_200_mb_move() {
        let p = pair().await;
        echo(p.server.clone());
        let (mut csend, mut crecv) = p.client.open_bi().await.unwrap();
        ping(&mut csend, &mut crecv).await;
        let mut sink = Sink::new();
        sink.discard = true;
        sink.run(p.server.clone(), Slots::new());
        const TOTAL: u64 = 200_000_000;
        let conn = p.client.clone();
        let mover = tokio::spawn(async move {
            run_push(
                &conn,
                &file_head(0, Some(TOTAL)),
                tokio::io::repeat(5).take(TOTAL),
                &Cancel::new(),
            )
            .await
        });
        let mut worst = Duration::ZERO;
        let mut samples = 0;
        while !mover.is_finished() {
            worst = worst.max(ping(&mut csend, &mut crecv).await);
            samples += 1;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(mover.await.unwrap(), TransferState::Saved);
        println!("200 MB moved; {samples} control pings, worst {worst:?}");
        assert!(samples > 3);
        assert!(worst < Duration::from_secs(1), "{worst:?}");
    }

    #[test]
    fn an_older_peer_is_never_sent_a_stream() {
        assert!(!may_open(6));
        assert!(!may_open(1));
        assert!(may_open(TRANSFER_PROTO));
    }

    #[tokio::test]
    async fn a_head_over_the_limit_closes_that_stream_only() {
        let p = pair().await;
        let sink = Sink::new();
        sink.run(p.server.clone(), Slots::new());
        // A frame that claims one byte more than a head may have.
        let (mut send, mut recv) = p.client.open_bi().await.unwrap();
        send.write_all(&((MAX_HEAD + 1) as u32).to_be_bytes())
            .await
            .unwrap();
        let mut b = [0u8; 1];
        let ended = timeout(WAIT, recv.read(&mut b)).await.unwrap();
        assert!(ended.is_err() || matches!(ended, Ok(None)), "{ended:?}");
        // The connection and its other streams are fine.
        let state = run_push(
            &p.client,
            &file_head(0, Some(5)),
            std::io::Cursor::new(pattern(5)),
            &Cancel::new(),
        )
        .await;
        assert_eq!(state, TransferState::Saved);
        assert!(p.client.close_reason().is_none());
    }

    #[tokio::test]
    async fn too_little_room_stops_the_stream_with_no_space() {
        let p = pair().await;
        let mut sink = Sink::new();
        // Known size: refused before the first byte.
        sink.space = Arc::new(|| Some(10));
        sink.run(p.server.clone(), Slots::new());
        let state = run_push(
            &p.client,
            &file_head(0, Some(1000)),
            std::io::Cursor::new(pattern(1000)),
            &Cancel::new(),
        )
        .await;
        assert_eq!(
            state,
            TransferState::Failed {
                why: TransferAnswer::NoSpace
            }
        );
        // Unknown size: stops once less than `MIN_FREE` is left.
        let state = run_push(
            &p.client,
            &file_head(1, None),
            tokio::io::repeat(1).take(3_000_000),
            &Cancel::new(),
        )
        .await;
        assert_eq!(
            state,
            TransferState::Failed {
                why: TransferAnswer::NoSpace
            }
        );
        landed_len(&sink, 2).await;
        assert!(sink.landed.lock().unwrap().iter().all(|(_, _, s)| *s
            == TransferState::Failed {
                why: TransferAnswer::NoSpace
            }));
    }

    #[tokio::test]
    async fn room_that_runs_out_while_writing_stops_a_known_size_too() {
        let p = pair().await;
        let mut sink = Sink::new();
        let calls = Arc::new(AtomicU64::new(0));
        let c = calls.clone();
        // Enough room at the start, none a little later.
        sink.space = Arc::new(move || {
            Some(if c.fetch_add(1, Ordering::SeqCst) == 0 {
                u64::MAX
            } else {
                0
            })
        });
        sink.run(p.server.clone(), Slots::new());
        let state = run_push(
            &p.client,
            &file_head(0, Some(5_000_000)),
            tokio::io::repeat(1).take(5_000_000),
            &Cancel::new(),
        )
        .await;
        assert_eq!(
            state,
            TransferState::Failed {
                why: TransferAnswer::NoSpace
            }
        );
    }

    #[tokio::test]
    async fn a_served_answer_comes_before_its_bytes() {
        let p = pair().await;
        let server = p.server.clone();
        tokio::spawn(async move {
            let (send, mut recv) = server.accept_bi().await.unwrap();
            let head = read_head::<FromPc>(&mut recv).await.unwrap();
            assert!(matches!(head, FromPc::MediaThumb { .. }));
            let body = pattern(3000);
            let answer = TransferAnswer::Bytes {
                size: Some(body.len() as u64),
                mime: "image/jpeg".into(),
            };
            serve(
                send,
                &answer,
                Some(std::io::Cursor::new(body)),
                |_| {},
                &Cancel::new(),
            )
            .await;
        });
        let (mut send, mut recv) = p.client.open_bi().await.unwrap();
        write_frame(
            &mut send,
            &FromPc::MediaThumb {
                id: "x".into(),
                max_px: 256,
            },
        )
        .await
        .unwrap();
        send.finish().unwrap();
        let answer = timeout(WAIT, read_answer(&mut recv))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            answer,
            TransferAnswer::Bytes {
                size: Some(3000),
                mime: "image/jpeg".into()
            }
        );
        let mut got = Vec::new();
        recv.read_to_end(usize::MAX).await.map(|b| got = b).unwrap();
        assert_eq!(got, pattern(3000));
    }

    fn items(n: usize) -> Vec<MediaItemWire> {
        (0..n)
            .map(|i| MediaItemWire {
                id: format!("{i}"),
                video: i % 7 == 0,
                name: "n".into(),
                album: "a".into(),
                mime: "image/jpeg".into(),
                taken_ms: i as i64,
                modified_ms: i as i64,
                size: 10,
                width: 4,
                height: 3,
                duration_ms: None,
            })
            .collect()
    }

    #[tokio::test]
    async fn the_media_list_arrives_in_chunks() {
        let p = pair().await;
        let server = p.server.clone();
        tokio::spawn(async move {
            let (send, mut recv) = server.accept_bi().await.unwrap();
            read_head::<FromPc>(&mut recv).await.unwrap();
            serve_list(send, "v1".into(), items(1203)).await.unwrap();
        });
        let (mut send, mut recv) = p.client.open_bi().await.unwrap();
        write_frame(&mut send, &FromPc::MediaList { known: None })
            .await
            .unwrap();
        send.finish().unwrap();
        let (version, list) = timeout(WAIT, read_list(&mut recv)).await.unwrap().unwrap();
        assert_eq!(version, "v1");
        assert_eq!(list, items(1203));
    }

    #[tokio::test]
    async fn the_items_can_be_read_after_the_answer_was_taken_off_the_stream() {
        let p = pair().await;
        let server = p.server.clone();
        tokio::spawn(async move {
            let (send, mut recv) = server.accept_bi().await.unwrap();
            read_head::<FromPc>(&mut recv).await.unwrap();
            serve_list(send, "v9".into(), items(1203)).await.unwrap();
        });
        let (mut send, mut recv) = p.client.open_bi().await.unwrap();
        write_frame(&mut send, &FromPc::MediaList { known: None })
            .await
            .unwrap();
        send.finish().unwrap();
        // The caller reads the answer itself, then asks for the items it announced.
        let answer = timeout(WAIT, read_answer(&mut recv)).await.unwrap();
        let Some(TransferAnswer::List { version, total }) = answer else {
            panic!("not a list");
        };
        assert_eq!((version.as_str(), total), ("v9", 1203));
        let list = timeout(WAIT, read_items(&mut recv, total))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(list, items(1203));
    }

    #[tokio::test]
    async fn fewer_items_than_announced_are_not_taken_by_read_items() {
        let p = pair().await;
        let server = p.server.clone();
        tokio::spawn(async move {
            let (mut send, mut recv) = server.accept_bi().await.unwrap();
            read_head::<FromPc>(&mut recv).await.unwrap();
            write_frame(&mut send, &items(10)).await.unwrap();
            send.finish().unwrap();
            let _ = send.stopped().await;
        });
        let (mut send, mut recv) = p.client.open_bi().await.unwrap();
        write_frame(&mut send, &FromPc::MediaList { known: None })
            .await
            .unwrap();
        send.finish().unwrap();
        assert!(timeout(WAIT, read_items(&mut recv, 11))
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn a_list_that_was_cut_short_is_not_taken() {
        let p = pair().await;
        let server = p.server.clone();
        tokio::spawn(async move {
            let (mut send, mut recv) = server.accept_bi().await.unwrap();
            read_head::<FromPc>(&mut recv).await.unwrap();
            // Says 1200, sends one chunk of 500, then the stream ends.
            let answer = TransferAnswer::List {
                version: "v2".into(),
                total: 1200,
            };
            write_frame(&mut send, &answer).await.unwrap();
            write_frame(&mut send, &items(LIST_CHUNK)).await.unwrap();
            send.finish().unwrap();
            let _ = send.stopped().await;
        });
        let (mut send, mut recv) = p.client.open_bi().await.unwrap();
        write_frame(&mut send, &FromPc::MediaList { known: None })
            .await
            .unwrap();
        send.finish().unwrap();
        assert!(timeout(WAIT, read_list(&mut recv)).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_list_that_says_unchanged_has_no_items() {
        let p = pair().await;
        let server = p.server.clone();
        tokio::spawn(async move {
            let (mut send, mut recv) = server.accept_bi().await.unwrap();
            read_head::<FromPc>(&mut recv).await.unwrap();
            write_frame(&mut send, &TransferAnswer::Unchanged)
                .await
                .unwrap();
            send.finish().unwrap();
            let _ = send.stopped().await;
        });
        let (mut send, mut recv) = p.client.open_bi().await.unwrap();
        write_frame(
            &mut send,
            &FromPc::MediaList {
                known: Some("v".into()),
            },
        )
        .await
        .unwrap();
        send.finish().unwrap();
        assert_eq!(
            timeout(WAIT, read_answer(&mut recv)).await.unwrap(),
            Some(TransferAnswer::Unchanged)
        );
    }

    #[test]
    fn wire_names_stay_what_the_pc_expects() {
        let text = serde_json::to_string(&FromPhone::Text {
            text: "t".into(),
            sensitive: true,
        })
        .unwrap();
        assert_eq!(text, r#"{"kind":"text","text":"t","sensitive":true}"#);
        let answer = serde_json::to_string(&TransferAnswer::NoSpace).unwrap();
        assert_eq!(answer, r#"{"kind":"no_space"}"#);
        assert_eq!(MAX_TEXT_BYTES, 1024 * 1024);
        assert_eq!(LIST_CHUNK, 500);
        assert_eq!(MAX_PC_REQUESTS, 8);
    }

    /// `FromPc` as v1.4.0 has it.
    #[derive(Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    #[allow(dead_code)]
    enum FromPc140 {
        MediaList {
            known: Option<String>,
        },
        MediaThumb {
            id: String,
            max_px: u32,
        },
        MediaOriginal {
            id: String,
        },
        AppIcon {
            package: String,
            max_px: u32,
        },
        File {
            batch: u64,
            index: u32,
            count: u32,
            name: String,
            mime: String,
            size: Option<u64>,
        },
    }

    #[test]
    fn the_retry_mark_is_optional_in_both_directions() {
        let want = crate::video::tests::want();
        let start = FromPc::Camera {
            want: want.clone(),
            retry: false,
        };
        let again = FromPc::Camera {
            want: want.clone(),
            retry: true,
        };
        // A start is written as before there was a mark, and is read back without one.
        let old = serde_json::to_string(&start).unwrap();
        assert!(!old.contains("retry"), "{old}");
        assert_eq!(serde_json::from_str::<FromPc>(&old).unwrap(), start);
        let screen = r#"{"kind":"screen","want":{"max_side":1600,"fps":60,"bit_rate":8000000}}"#;
        assert!(matches!(
            serde_json::from_str::<FromPc>(screen).unwrap(),
            FromPc::Screen { retry: false, .. }
        ));
        // A phone from before the mark reads past it.
        #[allow(dead_code)]
        #[derive(serde::Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Before {
            Camera { want: CameraWant },
        }
        let marked = serde_json::to_string(&again).unwrap();
        let Before::Camera { want: read } = serde_json::from_str(&marked).unwrap();
        assert_eq!(read, want);
    }

    #[test]
    fn a_mirror_head_names_the_codec_by_a_fixed_word() {
        let head = FromPc::Mirror {
            want: crate::video::ScreenWant {
                max_side: 1600,
                fps: 60,
                bit_rate: 8_000_000,
            },
            codec: MirrorCodec::H264,
            retry: false,
            sound: false,
            stay_awake: false,
            show_touches: false,
            screen_off: false,
            direct: None,
        };
        let text = serde_json::to_string(&head).unwrap();
        assert_eq!(
            text,
            r#"{"kind":"mirror","want":{"max_side":1600,"fps":60,"bit_rate":8000000},"codec":"h264"}"#
        );
        assert_eq!(serde_json::from_str::<FromPc>(&text).unwrap(), head);
        let other = text.replace("h264", "h264 --x");
        assert!(serde_json::from_str::<FromPc>(&other).is_err());
    }

    /// The mirror settings are optional for phones and PCs from before them (SPEC-45).
    #[test]
    fn the_mirror_settings_are_optional_for_older_peers() {
        let plain = FromPc::Mirror {
            want: crate::video::ScreenWant {
                max_side: 1600,
                fps: 60,
                bit_rate: 8_000_000,
            },
            codec: MirrorCodec::H264,
            retry: false,
            sound: false,
            stay_awake: false,
            show_touches: false,
            screen_off: false,
            direct: None,
        };
        let json = serde_json::to_string(&plain).unwrap();
        for absent in ["stay_awake", "show_touches", "screen_off"] {
            assert!(!json.contains(absent), "{json}");
        }
        let with = FromPc::Mirror {
            want: crate::video::ScreenWant {
                max_side: 1600,
                fps: 60,
                bit_rate: 8_000_000,
            },
            codec: MirrorCodec::H264,
            retry: false,
            sound: false,
            stay_awake: true,
            show_touches: true,
            screen_off: true,
            direct: None,
        };
        let json = serde_json::to_string(&with).unwrap();
        for present in [
            r#""stay_awake":true"#,
            r#""show_touches":true"#,
            r#""screen_off":true"#,
        ] {
            assert!(json.contains(present), "{json}");
        }
        assert_eq!(serde_json::from_str::<FromPc>(&json).unwrap(), with);
        // A phone from before these settings reads the head and ignores them.
        #[allow(dead_code)]
        #[derive(serde::Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Before {
            Mirror {
                want: crate::video::ScreenWant,
                codec: MirrorCodec,
                #[serde(default)]
                retry: bool,
                #[serde(default)]
                sound: bool,
            },
        }
        let Before::Mirror { want, .. } = serde_json::from_str(&json).unwrap();
        assert_eq!(want.max_side, 1600);
        // A PC from before them sends a head without, and it reads as off.
        let old = json.replace(r#","stay_awake":true"#, "");
        let old = old.replace(r#","show_touches":true"#, "");
        let old = old.replace(r#","screen_off":true"#, "");
        assert_eq!(serde_json::from_str::<FromPc>(&old).unwrap(), plain);
    }

    /// The phone sound head is omitted when no sound is asked, and an older phone that
    /// does not know the kind refuses it (SPEC-50).
    #[test]
    fn the_phone_sound_head_and_mirror_sound_are_optional_for_older_phones() {
        let plain = FromPc::Mirror {
            want: crate::video::ScreenWant {
                max_side: 1600,
                fps: 60,
                bit_rate: 8_000_000,
            },
            codec: MirrorCodec::H264,
            retry: false,
            sound: false,
            stay_awake: false,
            show_touches: false,
            screen_off: false,
            direct: None,
        };
        assert!(!serde_json::to_string(&plain).unwrap().contains("sound"));
        let with = FromPc::Mirror {
            want: crate::video::ScreenWant {
                max_side: 1600,
                fps: 60,
                bit_rate: 8_000_000,
            },
            codec: MirrorCodec::H264,
            retry: false,
            sound: true,
            stay_awake: false,
            show_touches: false,
            screen_off: false,
            direct: None,
        };
        let json = serde_json::to_string(&with).unwrap();
        assert!(json.contains(r#""sound":true"#), "{json}");
        assert_eq!(serde_json::from_str::<FromPc>(&json).unwrap(), with);
        // A phone before sound reads the mirror head and takes no sound.
        #[allow(dead_code)]
        #[derive(serde::Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Before {
            Mirror {
                want: crate::video::ScreenWant,
                codec: MirrorCodec,
                #[serde(default)]
                retry: bool,
            },
        }
        assert!(matches!(
            serde_json::from_str::<Before>(&json).unwrap(),
            Before::Mirror { .. }
        ));
        for (head, text) in [
            (
                FromPc::PhoneSound {
                    mirror: false,
                    retry: false,
                    direct: None,
                },
                r#"{"kind":"phone_sound"}"#,
            ),
            (
                FromPc::PhoneSound {
                    mirror: true,
                    retry: true,
                    direct: None,
                },
                r#"{"kind":"phone_sound","mirror":true,"retry":true}"#,
            ),
            (FromPc::PhoneSoundEnd {}, r#"{"kind":"phone_sound_end"}"#),
        ] {
            assert_eq!(serde_json::to_string(&head).unwrap(), text);
            assert_eq!(serde_json::from_str::<FromPc>(text).unwrap(), head);
        }
        // The microphone heads keep `retry` only when set (SPEC-51).
        for (head, text) in [
            (FromPc::PhoneMic { retry: false }, r#"{"kind":"phone_mic"}"#),
            (
                FromPc::PhoneMic { retry: true },
                r#"{"kind":"phone_mic","retry":true}"#,
            ),
            (FromPc::PhoneMicEnd {}, r#"{"kind":"phone_mic_end"}"#),
        ] {
            assert_eq!(serde_json::to_string(&head).unwrap(), text);
            assert_eq!(serde_json::from_str::<FromPc>(text).unwrap(), head);
        }
        // A phone from before the microphone skips the new heads.
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum BeforeMic {
            PhoneSoundEnd {},
        }
        assert_eq!(
            serde_json::from_str::<BeforeMic>(r#"{"kind":"phone_mic_end"}"#).ok(),
            None
        );
        // A phone from before `retry` reads a retry head without it.
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum BeforeRetry {
            PhoneMic {},
        }
        assert_eq!(
            serde_json::from_str::<BeforeRetry>(r#"{"kind":"phone_mic"}"#).unwrap(),
            BeforeRetry::PhoneMic {}
        );
    }

    #[test]
    fn a_flex_head_and_its_commands_name_a_session_and_fixed_words_only() {
        let head = FromPc::Flex {
            session: 7,
            want: crate::video::tests::flex_want(),
            retry: false,
            direct: None,
        };
        let text = serde_json::to_string(&head).unwrap();
        assert!(!text.contains("screen_off"), "{text}");
        assert_eq!(serde_json::from_str::<FromPc>(&text).unwrap(), head);
        // The screen-off wish is optional; a phone from before it ignores it.
        let mut off = crate::video::tests::flex_want();
        off.screen_off = true;
        let off = FromPc::Flex {
            session: 7,
            want: off,
            retry: false,
            direct: None,
        };
        let json = serde_json::to_string(&off).unwrap();
        assert!(json.contains(r#""screen_off":true"#), "{json}");
        assert_eq!(serde_json::from_str::<FromPc>(&json).unwrap(), off);
        #[allow(dead_code)]
        #[derive(serde::Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Before {
            Flex {
                session: u32,
                want: crate::video::FlexWant,
                #[serde(default)]
                retry: bool,
            },
        }
        assert!(matches!(
            serde_json::from_str::<Before>(&json).unwrap(),
            Before::Flex { session: 7, .. }
        ));
        for (word, other) in [("h264", "h265"), ("anyflex", "/system/bin/sh")] {
            let changed = text.replace(word, other);
            assert!(serde_json::from_str::<FromPc>(&changed).is_err(), "{other}");
        }
        let home = FromPc::FlexDo {
            session: 7,
            act: FlexAct::Home {},
        };
        assert_eq!(
            serde_json::to_string(&home).unwrap(),
            r#"{"kind":"flex_do","session":7,"act":{"act":"home"}}"#
        );
        let other = r#"{"kind":"flex_do","session":7,"act":{"act":"shell","line":"id"}}"#;
        assert!(serde_json::from_str::<FromPc>(other).is_err());
        for (act, said) in [
            (FlexAct::Tasks {}, r#"{"act":"tasks"}"#),
            (
                FlexAct::Switch { task: 12 },
                r#"{"act":"switch","task":12}"#,
            ),
            (FlexAct::Close { task: 12 }, r#"{"act":"close","task":12}"#),
            (FlexAct::AllApps {}, r#"{"act":"all_apps"}"#),
            (
                FlexAct::Load { memory: true },
                r#"{"act":"load","memory":true}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&act).unwrap(), said);
            assert_eq!(serde_json::from_str::<FlexAct>(said).unwrap(), act);
        }
        // A task is a number, never a text that goes on to a command.
        let text = r#"{"act":"close","task":"12; id"}"#;
        assert!(serde_json::from_str::<FlexAct>(text).is_err());
    }

    #[tokio::test]
    async fn an_older_phone_refuses_the_camera_heads_and_stays_connected() {
        let p = pair().await;
        let want = crate::video::tests::want();
        for head in [
            FromPc::Cameras {},
            FromPc::Camera { want, retry: true },
            FromPc::CameraEnd {},
            FromPc::Screen {
                want: crate::video::ScreenWant {
                    max_side: 1600,
                    fps: 60,
                    bit_rate: 8_000_000,
                },
                retry: true,
            },
            FromPc::ScreenEnd {},
            FromPc::PcSound {
                sample_rate: 48_000,
                channels: 2,
                frame_ms: 5,
                retry: true,
            },
            FromPc::PcSoundEnd {},
            FromPc::PhoneSound {
                mirror: true,
                retry: true,
                direct: None,
            },
            FromPc::PhoneSoundEnd {},
            FromPc::PhoneMic { retry: true },
            FromPc::PhoneMicEnd {},
            FromPc::Mirror {
                want: crate::video::ScreenWant {
                    max_side: 1600,
                    fps: 60,
                    bit_rate: 8_000_000,
                },
                codec: MirrorCodec::H264,
                retry: false,
                sound: true,
                stay_awake: false,
                show_touches: false,
                screen_off: false,
                direct: None,
            },
            FromPc::Flex {
                session: 1,
                want: crate::video::tests::flex_want(),
                retry: false,
                direct: None,
            },
            FromPc::FlexDo {
                session: 1,
                act: FlexAct::Home {},
            },
            FromPc::FlexEnd { session: 1 },
        ] {
            let (mut send, mut recv) = p.client.open_bi().await.unwrap();
            write_frame(&mut send, &head).await.unwrap();
            let (mut s, mut r) = p.server.accept_bi().await.unwrap();
            assert!(read_head::<FromPc140>(&mut r).await.is_none());
            reject_head(&mut s, &mut r);
            assert!(timeout(WAIT, read_answer(&mut recv))
                .await
                .unwrap()
                .is_none());
        }
        let (mut send, _recv) = p.client.open_bi().await.unwrap();
        write_frame(&mut send, &FromPc::MediaList { known: None })
            .await
            .unwrap();
        let (_s, mut r) = p.server.accept_bi().await.unwrap();
        assert!(read_head::<FromPc140>(&mut r).await.is_some());
    }

    fn direct() -> DirectTarget {
        DirectTarget {
            port: 49152,
            token: "ab".repeat(32),
        }
    }

    #[test]
    fn a_direct_target_round_trips_and_stays_optional_on_media_heads() {
        let target = direct();
        let json = serde_json::to_string(&target).unwrap();
        assert_eq!(
            json,
            format!(r#"{{"port":49152,"token":"{}"}}"#, "ab".repeat(32))
        );
        assert_eq!(serde_json::from_str::<DirectTarget>(&json).unwrap(), target);

        let want = crate::video::ScreenWant {
            max_side: 1600,
            fps: 60,
            bit_rate: 8_000_000,
        };
        let heads = [
            (
                FromPc::PhoneSound {
                    mirror: false,
                    retry: false,
                    direct: None,
                },
                FromPc::PhoneSound {
                    mirror: false,
                    retry: false,
                    direct: Some(target.clone()),
                },
            ),
            (
                FromPc::Mirror {
                    want,
                    codec: MirrorCodec::H264,
                    retry: false,
                    sound: false,
                    stay_awake: false,
                    show_touches: false,
                    screen_off: false,
                    direct: None,
                },
                FromPc::Mirror {
                    want,
                    codec: MirrorCodec::H264,
                    retry: false,
                    sound: false,
                    stay_awake: false,
                    show_touches: false,
                    screen_off: false,
                    direct: Some(target.clone()),
                },
            ),
            (
                FromPc::Flex {
                    session: 7,
                    want: crate::video::tests::flex_want(),
                    retry: false,
                    direct: None,
                },
                FromPc::Flex {
                    session: 7,
                    want: crate::video::tests::flex_want(),
                    retry: false,
                    direct: Some(target.clone()),
                },
            ),
        ];
        #[allow(dead_code)]
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum BeforeDirect {
            PhoneSound {
                #[serde(default)]
                mirror: bool,
                #[serde(default)]
                retry: bool,
            },
            Mirror {
                want: crate::video::ScreenWant,
                codec: MirrorCodec,
            },
            Flex {
                session: u32,
                want: crate::video::FlexWant,
                #[serde(default)]
                retry: bool,
            },
        }
        for (plain, with) in heads {
            let plain_json = serde_json::to_string(&plain).unwrap();
            assert!(!plain_json.contains("direct"), "{plain_json}");
            assert_eq!(serde_json::from_str::<FromPc>(&plain_json).unwrap(), plain);
            // An older peer ignores the field it does not know.
            assert!(serde_json::from_str::<BeforeDirect>(&plain_json).is_ok());

            let with_json = serde_json::to_string(&with).unwrap();
            assert!(
                with_json.contains(r#""direct":{"port":49152"#),
                "{with_json}"
            );
            assert_eq!(serde_json::from_str::<FromPc>(&with_json).unwrap(), with);
            assert!(serde_json::from_str::<BeforeDirect>(&with_json).is_ok());
        }
    }

    #[test]
    fn direct_media_constants_are_the_wire_contract() {
        assert_eq!(
            crate::audio::DIRECT_MEDIA_MAGIC,
            u32::from_be_bytes(*b"DIRC")
        );
        assert_eq!(crate::audio::DIRECT_MEDIA_MAGIC, 0x4449_5243);
        assert_eq!(crate::video::DIRECT_VIDEO_MIME, "video/h264;direct");
        assert_eq!(
            crate::video::DIRECT_CONTROL_MIME,
            "video/h264;control;direct"
        );
    }
}
