//! The camera of the phone over the link (SPEC-42): what a PC may ask for, the packets of the
//! video stream, and dropping pictures when the PC falls behind.
//!
//! The answer to `FromPc::Camera` is `Bytes` without a size, then packets
//! `[pts_flags: u64 BE][size: u32 BE][Annex-B]`. The PC keeps its half of the stream open and
//! writes the `pts` (u64 BE) of the newest packet it has read. Logs carry counts and result
//! codes only.
//!
//! The screen (`FromPc::Screen`, SPEC-43) is the same stream from another source, and so is the
//! screen through the phone helper (`FromPc::Mirror`, SPEC-45).
//!
//! A mirror the phone lets the PC control (answered with `CONTROL_MIME`) also carries input on
//! the PC's half, between the receipts: `[u64 BE: top bit | length][JSON ScreenInput]`. No
//! picture travels that way, so input never waits behind one.

use crate::framing::write_frame;
use crate::transfer::TransferAnswer;
use quinn::{RecvStream, SendStream, VarInt};
use serde::{Deserialize, Serialize};
use std::io;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, watch, Notify};
use tokio::time::{sleep, timeout, Instant};

/// The first protocol version that has the camera. An older peer is never sent its heads.
pub const CAMERA_PROTO: u32 = 11;
/// The first protocol version that shows the screen (SPEC-43).
pub const SCREEN_PROTO: u32 = 12;
/// The first protocol version that shows the screen through the phone helper (SPEC-45).
pub const MIRROR_PROTO: u32 = 14;
/// The largest payload of one packet.
pub const MAX_PACKET: usize = 4 * 1024 * 1024;
/// The answer's type of a stream that only shows.
const VIDEO_MIME: &str = "video/h264";
/// The answer's type of a mirror that takes input, and what the app answers it with.
pub const CONTROL_MIME: &str = "video/h264;control";
/// The answer's type of a stream that comes directly over the helper's TLS socket (SPEC-52).
pub const DIRECT_VIDEO_MIME: &str = "video/h264;direct";
/// The same for a direct stream that takes input (SPEC-52).
pub const DIRECT_CONTROL_MIME: &str = "video/h264;control;direct";
/// Set in a word of the PC's half that is not a receipt: the length of an input follows.
const INPUT_FLAG: u64 = 1 << 63;
/// Of one input's JSON: room for the longest text with every character escaped.
const MAX_INPUT: usize = 32 * 1024;
const FLAG_SESSION: u64 = 1 << 63;
const FLAG_CONFIG: u64 = 1 << 62;
const FLAG_KEY: u64 = 1 << 61;

const MAX_CAMERAS: usize = 16;
const MAX_SIZES: usize = 64;
const MAX_RATES: usize = 32;
const MAX_ID: usize = 64;
const MAX_WORD: usize = 16;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct CameraWant {
    pub camera_id: Option<String>,
    pub facing: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bit_rate: Option<u32>,
    pub torch: bool,
}

/// How big, how often and how much a PC wants the screen (SPEC-43).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ScreenWant {
    pub max_side: u32,
    pub fps: u32,
    pub bit_rate: u32,
}

/// What a mirror through the phone helper asks of the phone besides its picture (SPEC-45).
/// Every field is optional on the wire; an absent one is off.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct MirrorSettings {
    /// Keep the phone awake while it is plugged in.
    pub stay_awake: bool,
    /// Draw a mark where a finger or click lands on the phone.
    pub show_touches: bool,
    /// Turn the phone's physical screen off from the start; it is put back at every end.
    pub screen_off: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum InputAction {
    Down,
    Up,
    Move,
    Hover,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum InputPanel {
    Notifications,
    Rotate,
}

/// A point on the picture it was made on: `w` x `h` is that picture's size.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct InputPoint {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// What a PC does to a mirrored phone (SPEC-45 §4.4). The phone checks every field; what it
/// does not know arrives as `Other`. It has no `Debug` of its own contents: text and keys never
/// reach a log.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum ScreenInput {
    /// One of ten fingers; `pressure` is 0 to 1000.
    Touch {
        finger: u32,
        action: InputAction,
        at: InputPoint,
        pressure: u32,
    },
    /// The mouse pointer. `button` is the one that changed (0 for a move or a hover), `buttons`
    /// those held afterwards: 1 left, 2 right, 4 middle.
    Mouse {
        action: InputAction,
        button: u32,
        buttons: u32,
        at: InputPoint,
    },
    Wheel {
        at: InputPoint,
        dx: f32,
        dy: f32,
        buttons: u32,
    },
    /// Back that also wakes a dark screen: the right click.
    Back {
        down: bool,
    },
    Key {
        down: bool,
        code: u32,
        repeat: u32,
        meta: u32,
    },
    Text {
        text: String,
    },
    Panel {
        what: InputPanel,
    },
    /// The phone's display, while the mirror goes on.
    Screen {
        on: bool,
    },
    /// Let go of everything.
    Lift {},
    /// Something is still held down.
    Held {},
    /// The size of a Flex display (SPEC-45 §4.6). A phone takes it on a Flex only.
    Resize {
        width: u32,
        height: u32,
    },
    #[serde(other)]
    Other,
}

impl std::fmt::Debug for ScreenInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScreenInput(..)")
    }
}

/// The codec of a mirror: a fixed word.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum MirrorCodec {
    H264,
}

/// The home of a Flex display: a fixed word.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum FlexHomeWant {
    /// AnyFlex (SPEC-46).
    Anyflex,
    /// The phone's own home.
    Phone,
}

/// The display and the settings of a Flex through the phone helper (SPEC-45 §4.6).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct FlexWant {
    pub width: u32,
    pub height: u32,
    /// 0: the mirror server's own for a Flex.
    pub density: u32,
    pub fps: u32,
    pub bit_rate: u32,
    pub codec: MirrorCodec,
    pub home: FlexHomeWant,
    /// The system's decorations on the phone's own home.
    pub taskbar: bool,
    /// The display stays on while the phone is locked.
    pub keep_on: bool,
    /// The phone's launcher is restarted when the Flex ends.
    pub restore_launcher: bool,
    /// Turn the phone's physical screen off from the start (SPEC-45). Absent: off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen_off: bool,
}

/// What a PC does in its running Flex, besides input. It names no display or process, and a task
/// only by the number the phone listed it with. Those from `Tasks` on are answered with JSON.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "act", rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum FlexAct {
    Home {},
    Open {
        package: String,
    },
    /// The open apps on the display, and the one on top.
    Tasks {},
    Switch {
        task: u32,
    },
    Close {
        task: u32,
    },
    AllApps {},
    /// What the Flex costs the phone; `memory`: the slow figures too.
    Load {
        memory: bool,
    },
}

/// The sides of a Flex display.
pub const FLEX_SIDE: std::ops::RangeInclusive<u32> = 320..=4096;

/// `None`: refuse it.
pub fn check_flex(want: FlexWant) -> Option<FlexWant> {
    let ok = FLEX_SIDE.contains(&want.width)
        && FLEX_SIDE.contains(&want.height)
        && (want.density == 0 || (72..=640).contains(&want.density))
        && (1..=60).contains(&want.fps)
        && (500_000..=20_000_000).contains(&want.bit_rate);
    ok.then_some(want)
}

/// The one text of a Flex command: a package name (SPEC-45 §4.6).
pub fn is_package(name: &str) -> bool {
    (1..=255).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct CameraWire {
    pub id: String,
    pub facing: String,
    pub sizes: Vec<String>,
    pub fps: Vec<u32>,
    pub torch: bool,
    /// The zoom ratio, below 1, at which this entry opens its camera; absent for the camera
    /// as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f32>,
    /// Sizes this camera records at 60 frames a second in a high-speed session, which `fps`
    /// does not name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub high_speed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub config: bool,
    pub key: bool,
    pub pts_us: u64,
    pub payload: Vec<u8>,
    /// Which round of timestamps this packet belongs to; a new round starts at a PTS reset.
    pub epoch: u64,
}

impl Packet {
    /// The first eight bytes of the packet as it is sent: the timestamp with the flags.
    pub fn pts_flags(&self) -> u64 {
        let config = if self.config { FLAG_CONFIG } else { 0 };
        let key = if self.key { FLAG_KEY } else { 0 };
        self.pts_us | config | key
    }
}

/// `None`: refuse it.
pub fn check_screen(want: ScreenWant) -> Option<ScreenWant> {
    let ok = (640..=1920).contains(&want.max_side)
        && (1..=60).contains(&want.fps)
        && (500_000..=20_000_000).contains(&want.bit_rate);
    ok.then_some(want)
}

/// What a PC asked for, within the limits; `None`: refuse it. A bit rate it did not name is
/// filled in.
pub fn check_want(mut want: CameraWant) -> Option<CameraWant> {
    let side = |v: u32, min, max| (min..=max).contains(&v) && v.is_multiple_of(2);
    let rate = want.bit_rate.unwrap_or(if want.height >= 1080 {
        8_000_000
    } else {
        4_000_000
    });
    want.bit_rate = Some(rate);
    let ok = side(want.width, 160, 1920)
        && side(want.height, 120, 1080)
        && (1..=60).contains(&want.fps)
        && (500_000..=20_000_000).contains(&rate)
        && want.camera_id.as_ref().is_none_or(|id| id.len() <= MAX_ID)
        && matches!(want.facing.as_str(), "" | "front" | "back" | "external");
    ok.then_some(want)
}

/// `text` cut to `max` bytes, at a character border.
fn cut(text: &mut String, max: usize) {
    let end = (0..=max.min(text.len()))
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    text.truncate(end);
}

/// The list of cameras as it goes to a PC. A camera whose id `check_want` would refuse is
/// left out.
pub fn cap_cameras(mut list: Vec<CameraWire>) -> Vec<CameraWire> {
    list.retain(|c| c.id.len() <= MAX_ID);
    list.truncate(MAX_CAMERAS);
    for c in &mut list {
        cut(&mut c.facing, MAX_WORD);
        c.sizes.retain(|s| s.len() <= MAX_WORD);
        c.sizes.truncate(MAX_SIZES);
        c.high_speed.retain(|s| s.len() <= MAX_WORD);
        c.high_speed.truncate(MAX_SIZES);
        c.fps.truncate(MAX_RATES);
        c.zoom = c.zoom.filter(|&z| z > 0.0 && z < 1.0);
    }
    list
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// The next packet; `None` when the stream ended between two packets. Not cancel-safe.
pub async fn read_packet<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Option<Packet>> {
    let mut head = [0u8; 12];
    let mut got = 0;
    while got < head.len() {
        match r.read(&mut head[got..]).await? {
            0 if got == 0 => return Ok(None),
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => got += n,
        }
    }
    let flags = u64::from_be_bytes(head[..8].try_into().unwrap());
    let size = u32::from_be_bytes(head[8..].try_into().unwrap()) as usize;
    if flags & FLAG_SESSION != 0 {
        return Err(bad("unknown packet"));
    }
    if size > MAX_PACKET {
        return Err(bad("packet too large"));
    }
    let mut payload = vec![0; size];
    r.read_exact(&mut payload).await?;
    Ok(Some(Packet {
        config: flags & FLAG_CONFIG != 0,
        key: flags & FLAG_KEY != 0,
        pts_us: flags & !(FLAG_CONFIG | FLAG_KEY),
        payload,
        epoch: 0,
    }))
}

/// Pictures are dropped above this much between the newest one and what the PC has read.
const DROP_ABOVE_US: u64 = 300_000;
/// Dropping ends at a key frame once the sent and read are closer than this.
const GO_ON_UNDER_US: u64 = 200_000;

/// Which packets still go out, told by the timestamps alone.
#[derive(Default)]
struct Pace {
    /// Which round of timestamps this is: bumped when a PTS reset starts a new one.
    epoch: u64,
    /// The first and the newest picture let through.
    first: Option<u64>,
    passed: u64,
    /// The first one let through while the PC had read all before it.
    since: u64,
    /// The newest one handed to the stream: the PC cannot have read a later one.
    sent: u64,
    read: Option<u64>,
    /// The newest one seen, dropped ones too.
    newest: u64,
    dropping: bool,
}

impl Pace {
    fn sent(&mut self, epoch: u64, pts_us: u64) {
        // A packet of an older clock cannot vouch for one of the new clock.
        if epoch != self.epoch {
            return;
        }
        self.sent = self.sent.max(pts_us);
    }

    /// A receipt. One for a picture that was never sent is ignored.
    fn read(&mut self, pts_us: u64) {
        if self.first.is_some_and(|f| pts_us >= f) && pts_us <= self.sent {
            self.read = self.read.max(Some(pts_us));
        }
    }

    fn passes(&mut self, packet: &Packet) -> bool {
        if packet.config {
            return true;
        }
        let pts = packet.pts_us;
        if pts < self.newest {
            let epoch = self.epoch.wrapping_add(1);
            *self = Pace {
                epoch,
                ..Default::default()
            };
        }
        self.newest = pts;
        if let Some(first) = self.first {
            // Without a receipt the first picture counts as the last one read.
            let waiting = self.read.is_none_or(|r| self.passed > r);
            if !waiting {
                self.since = pts;
            }
            // A source that stood still made no pictures: that time is no delay.
            let anchor = self.read.unwrap_or(first).max(self.since);
            if !self.dropping {
                self.dropping = waiting && pts - anchor > DROP_ABOVE_US;
            } else if packet.key
                && self
                    .read
                    .is_some_and(|r| self.passed.saturating_sub(r) < GO_ON_UNDER_US)
            {
                // Only a receipt ends it: a PC that never sends one gets nothing more.
                self.dropping = false;
            }
        }
        if self.dropping {
            return false;
        }
        self.first.get_or_insert(pts);
        self.passed = pts;
        true
    }

    /// Pictures are being dropped and the PC has caught up: the next key frame would go out.
    fn wants_key(&self) -> bool {
        self.dropping
            && self
                .read
                .is_some_and(|r| self.passed.saturating_sub(r) < GO_ON_UNDER_US)
    }
}

/// How often the source is asked for a key frame at most.
const KEY_ASK_EVERY: Duration = Duration::from_secs(1);

/// The rate of the asking.
#[derive(Default)]
struct KeyAsk(Option<Instant>);

impl KeyAsk {
    fn due(&mut self, wanted: bool, now: Instant) -> bool {
        let due = wanted && self.0.is_none_or(|last| now - last >= KEY_ASK_EVERY);
        if due {
            self.0 = Some(now);
        }
        due
    }
}

/// How a video stream of the phone ended.
#[derive(Debug, PartialEq, Eq)]
pub enum VideoEnd {
    /// The pipe ended between two packets and the PC has the rest: a clean end.
    Ended,
    /// The PC gave up, or the link is gone.
    Stopped,
    /// The pipe did not hold whole packets; the PC sees a broken stream.
    Broken,
}

/// How long the end of a stream may take to reach the PC.
const END_WAIT: Duration = Duration::from_secs(5);

/// The mime of the answer: what the app said when it names a lowered frame rate (SPEC-42),
/// otherwise the plain one.
fn answer_mime(said: &str) -> String {
    let lowered = said
        .strip_prefix("video/h264;fps=")
        .and_then(|rate| rate.parse::<u32>().ok())
        .is_some_and(|rate| (1..60).contains(&rate));
    if lowered { said } else { VIDEO_MIME }.into()
}

/// Phone side: answers `FromPc::Camera`, `Screen` or `Mirror` with the packets of `body` until it
/// ends or the PC gives up. `body` is dropped on return, which is how its writer learns of it.
///
/// `behind` is called when pictures are being dropped and the PC has caught up again, at most
/// once a second until a key frame ends it: a source that stands still sends none by itself.
///
/// With `control` the answer says that input is taken, and each one goes to `input`, which must
/// not block. Without it every word of the PC's half is a receipt, as before protocol 14.
///
/// Reading the pipe, writing the stream and reading the receipts run side by side, so a write
/// that waits for the network never stops the pipe being read. What waits in between is
/// bounded by `Pace`: it lets nothing more through 300 ms after the newest picture the PC
/// has read.
pub async fn serve_video<R: AsyncRead + Unpin>(
    mut send: SendStream,
    mut recv: RecvStream,
    mut body: R,
    mime: &str,
    behind: impl Fn(),
    control: bool,
    input: impl Fn(ScreenInput),
) -> VideoEnd {
    // Above files and lists (-1), level with the control stream.
    let _ = send.set_priority(0);
    let pace = Mutex::new(Pace::default());
    let (queue, mut queued) = mpsc::unbounded_channel::<Packet>();
    let stopped = send.stopped();
    let pipe = async {
        // Owns `queue`: when this ends, the writer drains what is left and finishes.
        let queue = queue;
        loop {
            match read_packet(&mut body).await {
                Ok(Some(mut packet)) => {
                    let mut pace = pace.lock().unwrap();
                    if pace.passes(&packet) {
                        packet.epoch = pace.epoch;
                        drop(pace);
                        let _ = queue.send(packet);
                    }
                }
                Ok(None) => return VideoEnd::Ended,
                Err(_) => return VideoEnd::Broken,
            }
        }
    };
    let taken = Notify::new();
    let receipts = async {
        let mut word = [0u8; 8];
        while recv.read_exact(&mut word).await.is_ok() {
            let value = u64::from_be_bytes(word);
            if !control || value & INPUT_FLAG == 0 {
                pace.lock().unwrap().read(value);
                taken.notify_one();
                continue;
            }
            let length = value & !INPUT_FLAG;
            // No PC of this protocol sends such a thing: the stream ends.
            if length > MAX_INPUT as u64 {
                return;
            }
            let mut body = vec![0; length as usize];
            if recv.read_exact(&mut body).await.is_err() {
                break;
            }
            input(serde_json::from_slice(&body).unwrap_or(ScreenInput::Other));
        }
        // The PC finished its half: it still takes the pictures.
        std::future::pending::<()>().await
    };
    // Looked at on each receipt, and each second for when none comes any more.
    let asking = async {
        let mut ask = KeyAsk::default();
        loop {
            tokio::select! {
                _ = taken.notified() => {}
                _ = sleep(KEY_ASK_EVERY) => {}
            }
            let wanted = pace.lock().unwrap().wants_key();
            if ask.due(wanted, Instant::now()) {
                behind();
            }
        }
    };
    let end = {
        let writer = async {
            let answer = TransferAnswer::Bytes {
                size: None,
                mime: if control {
                    CONTROL_MIME.into()
                } else {
                    answer_mime(mime)
                },
            };
            write_frame(&mut send, &answer).await?;
            while let Some(p) = queued.recv().await {
                // Pictures of a clock that was reset while they waited are stale. A config packet
                // is kept: the encoder restart sends one before the PTS reset is seen.
                if !p.config && p.epoch != pace.lock().unwrap().epoch {
                    continue;
                }
                let mut head = [0u8; 12];
                head[..8].copy_from_slice(&p.pts_flags().to_be_bytes());
                head[8..].copy_from_slice(&(p.payload.len() as u32).to_be_bytes());
                send.write_all(&head).await?;
                send.write_all(&p.payload).await?;
                if !p.config {
                    pace.lock().unwrap().sent(p.epoch, p.pts_us);
                }
            }
            send.finish().map_err(io::Error::other)?;
            Ok::<_, io::Error>(())
        };
        tokio::pin!(writer, stopped);
        let end = tokio::select! {
            _ = &mut stopped => VideoEnd::Stopped,
            _ = receipts => VideoEnd::Stopped,
            // Never ends.
            _ = asking => VideoEnd::Stopped,
            // Only an error ends the writer while the pipe is open.
            _ = &mut writer => VideoEnd::Stopped,
            end = pipe => end,
        };
        if end == VideoEnd::Ended {
            let delivered = timeout(END_WAIT, async {
                writer.await.is_ok() && stopped.await.is_ok()
            })
            .await;
            match delivered {
                Ok(true) => end,
                _ => VideoEnd::Stopped,
            }
        } else {
            end
        }
    };
    if end != VideoEnd::Ended {
        let _ = send.reset(VarInt::from_u32(u32::from(end == VideoEnd::Stopped)));
    }
    end
}

/// How often the PC reports at most.
const RECEIPT_EVERY: Duration = Duration::from_millis(100);

/// PC side: the PC's half of a video stream. It tells the phone how far this PC has read, and
/// carries the input of a mirror that takes it.
pub struct Receipts {
    read: watch::Sender<u64>,
    input: mpsc::UnboundedSender<ScreenInput>,
}

/// One input as it goes on the wire.
fn input_frame(input: &ScreenInput) -> Vec<u8> {
    // Plain numbers and strings: it always serializes.
    let body = serde_json::to_vec(input).unwrap_or_default();
    let mut frame = (INPUT_FLAG | body.len() as u64).to_be_bytes().to_vec();
    frame.extend(body);
    frame
}

impl Receipts {
    /// `send` is the PC's half of the camera stream, after the head. Needs a tokio runtime.
    pub fn new(mut send: SendStream) -> Self {
        // Above files and the control stream: it carries a few bytes at a time.
        let _ = send.set_priority(1);
        Self::with_writer(send)
    }

    /// The same over any writer: the write half of a direct TLS media stream (SPEC-52).
    pub fn with_writer<W: AsyncWrite + Unpin + Send + 'static>(mut send: W) -> Self {
        let (newest, mut latest) = watch::channel(0u64);
        let (input, mut inputs) = mpsc::unbounded_channel::<ScreenInput>();
        tokio::spawn(async move {
            // A task of its own, so the last value goes out even when no packet follows it:
            // the phone waits for it before it sends again. Input does not wait for its turn.
            let mut next = Instant::now();
            let mut owed = false;
            loop {
                let out = tokio::select! {
                    input = inputs.recv() => match input {
                        Some(input) => input_frame(&input),
                        None => return,
                    },
                    changed = latest.changed(), if !owed => {
                        if changed.is_err() {
                            return;
                        }
                        owed = true;
                        continue;
                    }
                    _ = tokio::time::sleep_until(next), if owed => {
                        owed = false;
                        next = Instant::now() + RECEIPT_EVERY;
                        latest.borrow_and_update().to_be_bytes().to_vec()
                    }
                };
                if send.write_all(&out).await.is_err() {
                    return;
                }
            }
        });
        Receipts {
            read: newest,
            input,
        }
    }

    /// The `pts` of the newest packet read. Never waits.
    pub async fn read(&mut self, pts_us: u64) {
        self.note(pts_us);
    }

    /// `read`, for a caller that is not async.
    pub fn note(&self, pts_us: u64) {
        self.read.send_replace(pts_us);
    }

    /// Sends one input, in order. Never waits. Only for a stream answered with `CONTROL_MIME`.
    pub fn input(&self, input: ScreenInput) {
        let _ = self.input.send(input);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::framing::write_frame;
    use crate::transfer::tests::{pair, Pair};
    use crate::transfer::{read_answer, read_head, TransferAnswer};
    use quinn::VarInt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncWriteExt, DuplexStream};
    use tokio::time::{timeout, Instant};

    pub(crate) fn want() -> CameraWant {
        CameraWant {
            camera_id: None,
            facing: "back".into(),
            width: 1280,
            height: 720,
            fps: 30,
            bit_rate: Some(4_000_000),
            torch: false,
        }
    }

    /// One packet as the phone's app writes it into the pipe.
    pub(crate) fn frame(config: bool, key: bool, pts_us: u64, payload: &[u8]) -> Vec<u8> {
        let flags = if config { FLAG_CONFIG } else { 0 } | if key { FLAG_KEY } else { 0 };
        let mut out = (pts_us | flags).to_be_bytes().to_vec();
        out.extend((payload.len() as u32).to_be_bytes());
        out.extend(payload);
        out
    }

    struct Cam {
        /// The PC's two halves of the stream, after the head.
        send: quinn::SendStream,
        recv: quinn::RecvStream,
        /// The app's end of the pipe.
        pipe: DuplexStream,
        phone: tokio::task::JoinHandle<VideoEnd>,
        /// How often a key frame was asked for.
        asked: Arc<AtomicUsize>,
        _pair: Pair,
    }

    /// A phone that serves its camera to a PC which has read the answer frame.
    async fn camera_on() -> Cam {
        served(false).await.0
    }

    /// The same, `control` saying whether it takes input, and what it takes.
    async fn served(control: bool) -> (Cam, mpsc::UnboundedReceiver<ScreenInput>) {
        let p = pair().await;
        let (mut send, mut recv) = p.client.open_bi().await.unwrap();
        write_frame(&mut send, &"camera").await.unwrap();
        let (s, mut r) = p.server.accept_bi().await.unwrap();
        read_head::<String>(&mut r).await.unwrap();
        let (pipe, body) = tokio::io::duplex(64 * 1024);
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let (took, taken) = mpsc::unbounded_channel();
        let phone = tokio::spawn(serve_video(
            s,
            r,
            body,
            "video/h264",
            move || {
                count.fetch_add(1, Ordering::SeqCst);
            },
            control,
            move |input| {
                let _ = took.send(input);
            },
        ));
        assert_eq!(
            read_answer(&mut recv).await,
            Some(TransferAnswer::Bytes {
                size: None,
                mime: if control { CONTROL_MIME } else { VIDEO_MIME }.into()
            })
        );
        let cam = Cam {
            send,
            recv,
            pipe,
            phone,
            asked,
            _pair: p,
        };
        (cam, taken)
    }

    fn key(code: u32) -> ScreenInput {
        ScreenInput::Key {
            down: true,
            code,
            repeat: 0,
            meta: 0,
        }
    }

    #[tokio::test]
    async fn input_arrives_in_order_between_the_receipts_which_still_count() {
        let (mut cam, mut taken) = served(true).await;
        let mut receipts = Receipts::new(cam.send);
        let text = ScreenInput::Text {
            text: "\u{1}".repeat(4000),
        };
        receipts.input(key(29));
        receipts.note(1);
        receipts.input(text.clone());
        receipts.input(ScreenInput::Lift {});
        for want in [key(29), text, ScreenInput::Lift {}] {
            assert!(soon(taken.recv()).await == Some(want));
        }
        // Receipts keep the pictures coming while input travels with them.
        let app = async {
            record(&mut cam.pipe, 70, 20, 2_000).await;
            drop(cam.pipe);
        };
        let pc = async {
            let mut n = 0;
            while let Some(p) = read_packet(&mut cam.recv).await.unwrap() {
                receipts.read(p.pts_us).await;
                receipts.input(ScreenInput::Held {});
                n += 1;
            }
            n
        };
        let (_, n) = soon(async { tokio::join!(app, pc) }).await;
        assert_eq!(n, 70);
    }

    #[tokio::test]
    async fn input_goes_out_while_a_receipt_waits_for_its_turn() {
        let (cam, mut taken) = served(true).await;
        let receipts = Receipts::new(cam.send);
        receipts.note(1);
        tokio::time::sleep(Duration::from_millis(10)).await;
        // The next receipt is held back now; input is not.
        receipts.note(2);
        receipts.input(key(29));
        let got = timeout(RECEIPT_EVERY / 2, taken.recv()).await;
        assert!(got.expect("at once") == Some(key(29)));
    }

    #[tokio::test]
    async fn what_is_no_input_arrives_as_other_and_the_stream_goes_on() {
        let (mut cam, mut taken) = served(true).await;
        for body in [
            &br#"{"kind":"shell","line":"reboot"}"#[..],
            br#"{"kind":"key","down":true,"code":-1,"repeat":0,"meta":0}"#,
            b"not json",
        ] {
            let word = INPUT_FLAG | body.len() as u64;
            cam.send.write_all(&word.to_be_bytes()).await.unwrap();
            cam.send.write_all(body).await.unwrap();
            assert!(soon(taken.recv()).await == Some(ScreenInput::Other));
        }
        assert!(!cam.phone.is_finished());
    }

    #[tokio::test]
    async fn an_input_longer_than_any_ends_the_stream() {
        let (mut cam, mut taken) = served(true).await;
        let word = INPUT_FLAG | (MAX_INPUT as u64 + 1);
        cam.send.write_all(&word.to_be_bytes()).await.unwrap();
        assert_eq!(soon(cam.phone).await.unwrap(), VideoEnd::Stopped);
        assert!(soon(taken.recv()).await.is_none());
    }

    /// The shapes the screen window sends (`src/lib/screenInput.ts`), as literal text.
    #[test]
    fn the_shapes_of_the_screen_window_are_read() {
        let at = r#""at":{"x":1,"y":2,"w":720,"h":1600}"#;
        let shapes = [
            format!(r#"{{"kind":"touch","finger":0,"action":"down",{at},"pressure":1000}}"#),
            format!(r#"{{"kind":"mouse","action":"hover","button":0,"buttons":0,{at}}}"#),
            format!(r#"{{"kind":"wheel",{at},"dx":0.5,"dy":-1,"buttons":0}}"#),
            r#"{"kind":"back","down":true}"#.into(),
            r#"{"kind":"key","down":true,"code":29,"repeat":0,"meta":65}"#.into(),
            r#"{"kind":"text","text":"a"}"#.into(),
            r#"{"kind":"panel","what":"notifications"}"#.into(),
            r#"{"kind":"panel","what":"rotate"}"#.into(),
            r#"{"kind":"screen","on":false}"#.into(),
            r#"{"kind":"lift"}"#.into(),
            r#"{"kind":"held"}"#.into(),
        ];
        for json in shapes {
            let input: ScreenInput = serde_json::from_str(&json).expect(&json);
            assert_ne!(input, ScreenInput::Other, "{json}");
        }
    }

    #[test]
    fn debug_shows_nothing_of_what_was_typed() {
        let text = ScreenInput::Text {
            text: "typed".into(),
        };
        let key = ScreenInput::Key {
            down: true,
            code: 29,
            repeat: 0,
            meta: 0,
        };
        assert_eq!(
            format!("{text:?} {key:?}"),
            "ScreenInput(..) ScreenInput(..)"
        );
    }

    #[tokio::test]
    async fn a_view_only_stream_takes_no_input() {
        let (mut cam, mut taken) = served(false).await;
        let frame = input_frame(&key(29));
        cam.send.write_all(&frame).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(taken.try_recv().is_err());
        assert!(!cam.phone.is_finished());
    }

    /// Writes `n` pictures, one each `every` of real time, with a key frame every tenth.
    async fn record(pipe: &mut DuplexStream, n: u64, every_ms: u64, size: usize) {
        let start = Instant::now();
        let payload = vec![5; size];
        for i in 0..n {
            tokio::time::sleep_until(start + Duration::from_millis(i * every_ms)).await;
            let pts = start.elapsed().as_micros() as u64;
            let f = frame(false, i % 10 == 0, pts, &payload);
            pipe.write_all(&f).await.unwrap();
        }
    }

    /// `n` pictures at once, their timestamps `every_ms` apart.
    async fn dump(pipe: &mut DuplexStream, n: u64, every_ms: u64, size: usize) {
        let payload = vec![5; size];
        for i in 0..n {
            let f = frame(false, i % 10 == 0, i * every_ms * 1000, &payload);
            pipe.write_all(&f).await.unwrap();
        }
    }

    /// Reads to the clean end, sending receipts.
    async fn watch_all(recv: &mut quinn::RecvStream, receipts: &mut Receipts) -> Vec<Packet> {
        let mut got = Vec::new();
        while let Some(p) = read_packet(recv).await.unwrap() {
            receipts.read(p.pts_us).await;
            got.push(p);
        }
        got
    }

    async fn soon<T>(f: impl std::future::Future<Output = T>) -> T {
        timeout(Duration::from_secs(5), f).await.expect("in time")
    }

    #[tokio::test]
    async fn a_pc_that_keeps_up_gets_every_packet_and_a_clean_end() {
        let mut cam = camera_on().await;
        let mut receipts = Receipts::new(cam.send);
        let app = async {
            record(&mut cam.pipe, 70, 20, 2_000).await;
            drop(cam.pipe);
        };
        let (_, got) =
            soon(async { tokio::join!(app, watch_all(&mut cam.recv, &mut receipts)) }).await;
        assert_eq!(got.len(), 70);
        assert_eq!(soon(cam.phone).await.unwrap(), VideoEnd::Ended);
    }

    #[tokio::test]
    async fn a_pc_that_paused_gets_no_old_pictures_and_starts_again_at_a_key_frame() {
        let mut cam = camera_on().await;
        let mut receipts = Receipts::new(cam.send);
        let app = async {
            record(&mut cam.pipe, 130, 30, 2_000).await;
            drop(cam.pipe);
        };
        let pc = async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            watch_all(&mut cam.recv, &mut receipts).await
        };
        let (_, got) = soon(async { tokio::join!(app, pc) }).await;
        // What waited for the PC: 300 ms of pictures, whatever the length of the pause.
        let gap = got
            .windows(2)
            .position(|w| w[1].pts_us - w[0].pts_us > 500_000)
            .expect("pictures were dropped");
        assert!(got[gap].pts_us < 400_000, "{}", got[gap].pts_us);
        let after = &got[gap + 1];
        assert!(after.key && after.pts_us > 2_900_000, "{}", after.pts_us);
        // It goes on from there without another gap.
        assert!(got[gap + 1..]
            .windows(2)
            .all(|w| w[1].pts_us - w[0].pts_us < 500_000));
    }

    /// The pipe is read although the stream takes no more: 13 MB go in, far above what QUIC
    /// buffers for a PC that reads nothing.
    #[tokio::test]
    async fn a_pc_that_reads_nothing_never_blocks_the_app() {
        let mut cam = camera_on().await;
        soon(dump(&mut cam.pipe, 200, 33, 64 * 1024)).await;
        assert!(!cam.phone.is_finished());
        // Big enough pictures that the first 300 ms alone fill the stream window.
        soon(dump(&mut cam.pipe, 60, 33, 256 * 1024)).await;
        cam.recv.stop(VarInt::from_u32(1)).unwrap();
        assert_eq!(soon(cam.phone).await.unwrap(), VideoEnd::Stopped);
        // The writer of the pipe learns it.
        assert!(cam.pipe.write_all(&[0; 12]).await.is_err());
    }

    #[tokio::test]
    async fn a_pc_that_stops_while_nothing_is_sent_ends_the_stream() {
        let mut cam = camera_on().await;
        cam.recv.stop(VarInt::from_u32(1)).unwrap();
        assert_eq!(soon(cam.phone).await.unwrap(), VideoEnd::Stopped);
        assert!(cam.pipe.write_all(&[0; 12]).await.is_err());
    }

    #[tokio::test]
    async fn after_a_drop_the_source_is_asked_for_a_key_frame_once_the_pc_has_caught_up() {
        let mut cam = camera_on().await;
        let mut receipts = Receipts::new(cam.send);
        // Three seconds of a screen that sends one key frame and then none.
        for i in 0..90u64 {
            let f = frame(false, i == 0, i * 33_000, &[5; 100]);
            cam.pipe.write_all(&f).await.unwrap();
        }
        assert_eq!(cam.asked.load(Ordering::SeqCst), 0);
        // The PC reads what passed, and says so.
        while let Ok(p) = timeout(Duration::from_millis(500), read_packet(&mut cam.recv)).await {
            receipts.read(p.unwrap().unwrap().pts_us).await;
        }
        soon(async {
            while cam.asked.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
    }

    /// 61 pictures over two seconds; only those of the first 300 ms may pass.
    async fn pictures_without_real_receipts(receipts: &[u8], finish: bool) -> usize {
        let mut cam = camera_on().await;
        cam.send.write_all(receipts).await.unwrap();
        if finish {
            cam.send.finish().unwrap();
        }
        // The receipts are there before the first picture.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let app = async {
            dump(&mut cam.pipe, 61, 33, 100).await;
            drop(cam.pipe);
        };
        let pc = async {
            let mut n = 0;
            while read_packet(&mut cam.recv).await.unwrap().is_some() {
                n += 1;
            }
            n
        };
        let (_, n) = soon(async { tokio::join!(app, pc) }).await;
        assert_eq!(soon(cam.phone).await.unwrap(), VideoEnd::Ended);
        n
    }

    #[tokio::test]
    async fn a_pc_that_sends_no_receipts_does_not_break_the_phone() {
        assert_eq!(pictures_without_real_receipts(&[], false).await, 10);
        assert_eq!(pictures_without_real_receipts(&[], true).await, 10);
    }

    #[tokio::test]
    async fn a_pc_that_lies_in_its_receipts_does_not_break_the_phone() {
        let mut lies = u64::MAX.to_be_bytes().to_vec();
        lies.extend(10_000_000u64.to_be_bytes());
        lies.extend([1, 2, 3]);
        assert_eq!(pictures_without_real_receipts(&lies, false).await, 10);
        assert_eq!(pictures_without_real_receipts(&lies, true).await, 10);
    }

    #[tokio::test]
    async fn a_pipe_that_breaks_is_not_a_clean_end_for_the_pc() {
        let mut cam = camera_on().await;
        let f = frame(false, true, 1, b"picture");
        cam.pipe.write_all(&f[..f.len() - 1]).await.unwrap();
        drop(cam.pipe);
        assert!(soon(read_packet(&mut cam.recv)).await.is_err());
        assert_eq!(soon(cam.phone).await.unwrap(), VideoEnd::Broken);
    }

    #[tokio::test]
    async fn packets_keep_their_flags_and_the_end_between_two_is_clean() {
        let mut bytes = frame(true, false, 0, b"sps");
        bytes.extend(frame(false, true, 1_000, b"key"));
        bytes.extend(frame(false, false, 34_000, b""));
        let mut r = bytes.as_slice();
        for (config, key, pts_us, payload) in [
            (true, false, 0, &b"sps"[..]),
            (false, true, 1_000, b"key"),
            (false, false, 34_000, b""),
        ] {
            let p = read_packet(&mut r).await.unwrap().unwrap();
            assert_eq!(
                (p.config, p.key, p.pts_us, &p.payload[..]),
                (config, key, pts_us, payload)
            );
        }
        assert!(read_packet(&mut r).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_cut_or_impossible_packet_is_an_error() {
        let whole = frame(false, true, 7, b"picture");
        for cut in [1, 11, 12, whole.len() - 1] {
            let mut r = &whole[..cut];
            assert!(read_packet(&mut r).await.is_err(), "cut at {cut}");
        }
        // Over the limit: refused from the header alone, nothing is allocated for it.
        let mut big = 7u64.to_be_bytes().to_vec();
        big.extend((MAX_PACKET as u32 + 1).to_be_bytes());
        let e = read_packet(&mut big.as_slice()).await.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        let full = frame(false, false, 1, &vec![0; MAX_PACKET]);
        let p = read_packet(&mut full.as_slice()).await.unwrap().unwrap();
        assert_eq!(p.payload.len(), MAX_PACKET);
        let mut session = frame(false, false, 7, b"x");
        session[0] |= 0x80;
        let e = read_packet(&mut session.as_slice()).await.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    }

    fn checked(change: impl FnOnce(&mut CameraWant)) -> Option<CameraWant> {
        let mut w = want();
        change(&mut w);
        check_want(w)
    }

    #[test]
    fn what_a_pc_wants_is_held_to_the_limits() {
        assert_eq!(check_want(want()), Some(want()));
        for width in [160, 1920] {
            assert!(checked(|w| w.width = width).is_some(), "{width}");
        }
        for width in [0, 158, 161, 1922] {
            assert!(checked(|w| w.width = width).is_none(), "{width}");
        }
        for height in [120, 1080] {
            assert!(checked(|w| w.height = height).is_some(), "{height}");
        }
        for height in [118, 121, 1082] {
            assert!(checked(|w| w.height = height).is_none(), "{height}");
        }
        for fps in [1, 60] {
            assert!(checked(|w| w.fps = fps).is_some(), "{fps}");
        }
        for fps in [0, 61] {
            assert!(checked(|w| w.fps = fps).is_none(), "{fps}");
        }
        for rate in [500_000, 20_000_000] {
            assert!(checked(|w| w.bit_rate = Some(rate)).is_some(), "{rate}");
        }
        for rate in [0, 499_999, 20_000_001] {
            assert!(checked(|w| w.bit_rate = Some(rate)).is_none(), "{rate}");
        }
        assert!(checked(|w| w.camera_id = Some("x".repeat(64))).is_some());
        assert!(checked(|w| w.camera_id = Some("x".repeat(65))).is_none());
        for facing in ["", "front", "back", "external"] {
            assert!(checked(|w| w.facing = facing.into()).is_some(), "{facing}");
        }
        assert!(checked(|w| w.facing = "up".into()).is_none());
    }

    #[test]
    fn a_bit_rate_that_is_not_named_follows_the_height() {
        let rate = |width, height| {
            checked(|w| {
                (w.width, w.height, w.bit_rate) = (width, height, None);
            })
            .and_then(|w| w.bit_rate)
        };
        assert_eq!(rate(1920, 1080), Some(8_000_000));
        assert_eq!(rate(1920, 1078), Some(4_000_000));
        assert_eq!(rate(1280, 720), Some(4_000_000));
    }

    fn camera(id: &str) -> CameraWire {
        CameraWire {
            id: id.into(),
            facing: "back".into(),
            sizes: vec!["1280x720".into()],
            fps: vec![30],
            torch: true,
            zoom: None,
            high_speed: Vec::new(),
        }
    }

    #[test]
    fn high_speed_sizes_are_optional_both_ways_and_capped() {
        let plain = serde_json::to_string(&camera("0")).unwrap();
        assert!(!plain.contains("highSpeed"));
        assert_eq!(
            serde_json::from_str::<CameraWire>(&plain).unwrap(),
            camera("0")
        );

        let mut fast = camera("0");
        fast.high_speed = vec!["1280x720".into()];
        let json = serde_json::to_string(&fast).unwrap();
        assert!(json.contains(r#""highSpeed":["1280x720"]"#), "{json}");
        assert_eq!(serde_json::from_str::<CameraWire>(&json).unwrap(), fast);

        fast.high_speed = vec!["1280x720".into(); 65];
        fast.high_speed.insert(0, "s".repeat(17));
        assert_eq!(cap_cameras(vec![fast])[0].high_speed, vec!["1280x720"; 64]);
    }

    #[test]
    fn zoom_on_a_camera_is_optional_both_ways_and_capped_below_one() {
        let old_json = r#"{"id":"0","facing":"back","sizes":["1280x720"],"fps":[30],"torch":true}"#;
        let from_old: CameraWire = serde_json::from_str(old_json).unwrap();
        assert_eq!(from_old, camera("0"));
        assert!(!serde_json::to_string(&from_old).unwrap().contains("zoom"));

        let mut wide = camera("0@0.6");
        wide.zoom = Some(0.6);
        let json = serde_json::to_string(&wide).unwrap();
        assert!(json.contains(r#""zoom":0.6"#), "{json}");
        assert_eq!(serde_json::from_str::<CameraWire>(&json).unwrap(), wide);

        // An older PC reads the synthetic id without knowing `zoom` and sends it back as it is.
        #[derive(Deserialize)]
        struct OldCameraWire {
            id: String,
            facing: String,
            sizes: Vec<String>,
            fps: Vec<u32>,
            torch: bool,
        }
        // The high-speed sizes are unknown to it too.
        let fast = json.replace(r#""zoom":0.6"#, r#""zoom":0.6,"highSpeed":["1280x720"]"#);
        assert!(serde_json::from_str::<OldCameraWire>(&fast).is_ok());
        let seen_by_old: OldCameraWire = serde_json::from_str(&json).unwrap();
        assert_eq!(seen_by_old.id, "0@0.6");
        assert_eq!(seen_by_old.facing, "back");
        assert_eq!(seen_by_old.sizes, ["1280x720"]);
        assert_eq!(seen_by_old.fps, [30]);
        assert!(seen_by_old.torch);
        assert!(checked(|w| w.camera_id = Some(seen_by_old.id)).is_some());

        for bad in [0.0, -0.5, 1.0, 1.5, f32::NAN, f32::INFINITY] {
            let mut c = camera("0");
            c.zoom = Some(bad);
            assert_eq!(cap_cameras(vec![c])[0].zoom, None, "{bad}");
        }
        assert_eq!(cap_cameras(vec![wide])[0].zoom, Some(0.6));
    }

    #[test]
    fn only_a_lowered_frame_rate_changes_the_answer() {
        assert_eq!(answer_mime("video/h264;fps=30"), "video/h264;fps=30");
        for said in [
            "video/h264",
            "video/h264;fps=60",
            "video/h264;fps=0",
            "video/h264;fps=x",
            "text/plain",
        ] {
            assert_eq!(answer_mime(said), "video/h264", "{said}");
        }
    }

    #[test]
    fn the_list_of_cameras_is_capped() {
        assert_eq!(cap_cameras(vec![camera("0")]), vec![camera("0")]);
        let many = |n: usize| (0..n).map(|i| camera(&i.to_string())).collect::<Vec<_>>();
        assert_eq!(cap_cameras(many(16)).len(), 16);
        assert_eq!(cap_cameras(many(17)), many(16));
        // An id that could not be asked for is not offered.
        let ids = |list: Vec<CameraWire>| cap_cameras(list).into_iter().map(|c| c.id).collect();
        let kept: Vec<String> = ids(vec![camera(&"x".repeat(65)), camera(&"y".repeat(64))]);
        assert_eq!(kept, ["y".repeat(64)]);
        let mut c = camera("0");
        c.sizes = vec!["1280x720".into(); 65];
        c.sizes.insert(0, "s".repeat(17));
        c.fps = vec![30; 33];
        c.facing = "é".repeat(20);
        let got = cap_cameras(vec![c]).remove(0);
        assert_eq!(got.sizes, vec!["1280x720"; 64]);
        assert_eq!(got.fps, vec![30; 32]);
        assert_eq!(got.facing, "é".repeat(8));
    }

    fn pic(ms: u64, key: bool) -> Packet {
        Packet {
            config: false,
            key,
            pts_us: ms * 1000,
            payload: Vec::new(),
            epoch: 0,
        }
    }

    /// `passes`, and the packet counts as written in the current epoch when it does.
    fn feed(pace: &mut Pace, ms: u64, key: bool) -> bool {
        let mut p = pic(ms, key);
        let passed = pace.passes(&p);
        if passed {
            p.epoch = pace.epoch;
            pace.sent(p.epoch, p.pts_us);
        }
        passed
    }

    #[test]
    fn a_key_frame_is_wanted_only_while_dropping_for_a_pc_that_has_caught_up() {
        let mut pace = Pace::default();
        assert!(feed(&mut pace, 0, true));
        let mut last = 0;
        for i in 1..60 {
            if feed(&mut pace, i * 33, false) {
                last = i * 33;
            }
        }
        // Dropping, but what was let through has not been read.
        assert!(!pace.wants_key());
        pace.read(last * 1000);
        assert!(pace.wants_key());
        assert!(feed(&mut pace, 2_000, true));
        assert!(!pace.wants_key());
    }

    #[test]
    fn a_key_frame_is_asked_for_at_most_once_a_second() {
        let t = Instant::now();
        let mut ask = KeyAsk::default();
        assert!(!ask.due(false, t));
        assert!(ask.due(true, t));
        assert!(!ask.due(true, t + Duration::from_millis(999)));
        assert!(ask.due(true, t + Duration::from_secs(1)));
        assert!(!ask.due(false, t + Duration::from_secs(5)));
    }

    #[test]
    fn without_a_receipt_300_ms_of_pictures_pass() {
        let mut pace = Pace::default();
        assert!(feed(&mut pace, 5_000, true));
        assert!(feed(&mut pace, 5_300, false));
        assert!(!feed(&mut pace, 5_301, false));
        // Nothing was read: not even a key frame goes on.
        assert!(!feed(&mut pace, 9_000, true));
    }

    #[test]
    fn it_goes_on_at_a_key_frame_once_the_pc_has_caught_up() {
        let mut pace = Pace::default();
        assert!(feed(&mut pace, 0, true));
        assert!(feed(&mut pace, 250, false));
        pace.read(0);
        assert!(!feed(&mut pace, 301, false));
        // Still 250 ms between sent and read.
        assert!(!feed(&mut pace, 1_000, true));
        pace.read(50_000);
        assert!(!feed(&mut pace, 1_500, true), "200 ms is not under 200 ms");
        pace.read(50_001);
        assert!(!feed(&mut pace, 1_600, false), "not a key frame");
        assert!(feed(&mut pace, 2_000, true));
        pace.read(2_000_000);
        assert!(feed(&mut pace, 2_100, false));
    }

    #[test]
    fn a_config_packet_always_passes_and_counts_for_nothing() {
        let mut pace = Pace::default();
        let config = Packet {
            config: true,
            ..pic(0, false)
        };
        assert!(pace.passes(&config));
        assert!(feed(&mut pace, 5_000, true));
        assert!(!feed(&mut pace, 6_000, false));
        // Its timestamp of zero is no restart of the clock, and no receipt either.
        assert!(pace.passes(&config));
        pace.read(0);
        assert!(!feed(&mut pace, 6_100, true));
    }

    #[test]
    fn receipts_for_what_was_never_sent_change_nothing() {
        let mut pace = Pace::default();
        assert!(feed(&mut pace, 0, true));
        pace.read(u64::MAX);
        pace.read(10_000_000);
        assert!(!feed(&mut pace, 301, false));
        // Passed but not yet written counts as not sent.
        let mut pace = Pace::default();
        assert!(feed(&mut pace, 0, true));
        assert!(pace.passes(&pic(250, false)));
        pace.read(250_000);
        assert!(!feed(&mut pace, 301, false));
    }

    #[test]
    fn a_pause_of_the_camera_is_not_a_slow_pc() {
        let mut pace = Pace::default();
        assert!(feed(&mut pace, 0, true));
        pace.read(0);
        assert!(feed(&mut pace, 5_000, false), "the PC had read everything");
        // Its receipt takes a moment: the pictures right behind the first one are not late.
        assert!(feed(&mut pace, 5_016, false));
        assert!(feed(&mut pace, 5_300, false));
        assert!(!feed(&mut pace, 5_301, false), "now it is slow");
    }

    #[test]
    fn a_clock_that_starts_again_is_taken_as_new() {
        let mut pace = Pace::default();
        assert!(feed(&mut pace, 60_000, true));
        assert!(!feed(&mut pace, 61_000, false));
        assert!(feed(&mut pace, 10, false), "the old backlog is gone");
        // A receipt of the old clock says nothing about the new one.
        pace.read(60_000_000);
        assert!(!feed(&mut pace, 811, false));
    }

    /// A PC whose Wi-Fi carries `link` bytes a second, pictures of `rate` bytes a second at
    /// 30 a second with a key frame each second, receipts as the PC reads. Returns the worst
    /// age in milliseconds of a picture when it arrives. Simulated time: nothing is flaky.
    fn worst_age_ms(rate: u64, link: u64) -> u64 {
        let size = rate / 30;
        let mut pace = Pace::default();
        // When the link is free again, and what is on its way: (arrival, pts).
        let (mut free, mut worst) = (0u64, 0u64);
        let mut flying = std::collections::VecDeque::new();
        for i in 0..1_800u64 {
            let now = i * 33;
            while flying.front().is_some_and(|&(at, _)| at <= now) {
                let (_, pts): (u64, u64) = flying.pop_front().unwrap();
                pace.read(pts);
            }
            if feed(&mut pace, now, i % 30 == 0) {
                free = free.max(now) + size * 1000 / link;
                flying.push_back((free, now * 1000));
                worst = worst.max(free - now);
            }
        }
        worst
    }

    #[test]
    fn at_500_kbit_the_delay_grows_with_the_bit_rate_over_the_throughput() {
        let link = 500_000 / 8;
        // Encoded no faster than the link carries: under a second.
        assert!(worst_age_ms(link, link) < 1_000);
        // Eight times as much: what was let through in 300 ms takes eight times as long.
        let worst = worst_age_ms(8 * link, link);
        assert!((2_000..3_000).contains(&worst), "{worst}");
    }

    #[test]
    fn a_screen_wish_is_held_to_the_limits() {
        let want = |max_side, fps, bit_rate| ScreenWant {
            max_side,
            fps,
            bit_rate,
        };
        for ok in [
            want(640, 1, 500_000),
            want(1920, 60, 20_000_000),
            want(1600, 60, 8_000_000),
            want(641, 30, 8_000_000),
        ] {
            assert_eq!(check_screen(ok), Some(ok), "{ok:?}");
        }
        for bad in [
            want(639, 60, 8_000_000),
            want(1921, 60, 8_000_000),
            want(1600, 0, 8_000_000),
            want(1600, 61, 8_000_000),
            want(1600, 60, 499_999),
            want(1600, 60, 20_000_001),
        ] {
            assert_eq!(check_screen(bad), None, "{bad:?}");
        }
    }

    pub(crate) fn flex_want() -> FlexWant {
        FlexWant {
            width: 1280,
            height: 720,
            density: 0,
            fps: 60,
            bit_rate: 8_000_000,
            codec: MirrorCodec::H264,
            home: FlexHomeWant::Anyflex,
            taskbar: true,
            keep_on: true,
            restore_launcher: true,
            screen_off: false,
        }
    }

    #[test]
    fn every_number_of_a_flex_is_held_to_its_limits() {
        type Field = fn(&mut FlexWant) -> &mut u32;
        let fields: [(Field, u32, u32); 5] = [
            (|w| &mut w.width, 320, 4096),
            (|w| &mut w.height, 320, 4096),
            (|w| &mut w.density, 72, 640),
            (|w| &mut w.fps, 1, 60),
            (|w| &mut w.bit_rate, 500_000, 20_000_000),
        ];
        for (i, (field, low, high)) in fields.into_iter().enumerate() {
            let with = |value: u32| {
                let mut want = flex_want();
                *field(&mut want) = value;
                check_flex(want)
            };
            for ok in [low, low + 1, high - 1, high] {
                assert!(with(ok).is_some(), "field {i} at {ok}");
            }
            for bad in [low - 1, high + 1, u32::MAX] {
                // 0 is the density that was not named.
                if bad != 0 {
                    assert_eq!(with(bad), None, "field {i} at {bad}");
                }
            }
        }
        let mut none = flex_want();
        none.density = 0;
        assert!(check_flex(none).is_some());
        none.fps = 0;
        assert_eq!(check_flex(none), None);
    }

    #[test]
    fn a_package_name_is_letters_digits_underscores_and_dots() {
        assert!(is_package("com.example.app_2"));
        assert!(is_package(&"a".repeat(255)));
        for bad in [
            "",
            &"a".repeat(256),
            "a b",
            "a;reboot",
            "a|b",
            "a&b",
            "$(id)",
            "a`b`",
            "a\nb",
            "a/b",
            "a'b",
            "a$b",
            "-n",
            "é.app",
        ] {
            assert!(!is_package(bad), "{bad:?}");
        }
    }

    fn picture(key: bool, pts_us: u64) -> Packet {
        Packet {
            config: false,
            key,
            pts_us,
            payload: vec![],
            epoch: 0,
        }
    }

    /// A phone with its screen off sends nothing, for as long as it likes (SPEC-43).
    #[test]
    fn a_silence_after_a_picture_the_pc_has_read_drops_nothing() {
        let mut pace = Pace::default();
        assert!(pace.passes(&picture(true, 1_000)));
        pace.sent(pace.epoch, 1_000);
        pace.read(1_000);
        assert!(pace.passes(&picture(false, 60_001_000)));
    }

    #[test]
    fn a_picture_dropped_before_a_silence_is_made_up_by_the_next_key_frame() {
        let mut pace = Pace::default();
        assert!(pace.passes(&picture(true, 0)));
        pace.sent(pace.epoch, 0);
        // Not read yet, and more than 300 ms on: dropped.
        assert!(!pace.passes(&picture(false, 900_000)));
        // The receipt comes, then nothing for a minute, then the key frame the phone asks for.
        pace.read(0);
        assert!(pace.passes(&picture(true, 60_000_000)));
    }

    #[test]
    fn a_stale_queued_packet_after_a_reset_cannot_disable_the_300_ms_cap() {
        let mut pace = Pace::default();
        // Old clock: this packet passed and waits in the queue.
        let old = pic(60_000, true);
        assert!(pace.passes(&old));
        let old_epoch = pace.epoch;
        // The encoder restarts with its clock at zero.
        assert!(feed(&mut pace, 0, true));
        assert!(feed(&mut pace, 300, false));
        assert!(!feed(&mut pace, 301, false));
        // The writer sends the stale queued packet and its receipt comes back.
        pace.sent(old_epoch, old.pts_us);
        pace.read(old.pts_us);
        // Neither may satisfy the new epoch: the 300 ms cap still holds.
        assert!(!feed(&mut pace, 301, false));
    }

    #[test]
    fn a_receipt_for_the_old_clock_cannot_disable_the_cap_after_a_reset() {
        let mut pace = Pace::default();
        // Old clock: sent and read normally.
        let old = pic(60_000, true);
        assert!(pace.passes(&old));
        pace.sent(pace.epoch, old.pts_us);
        pace.read(old.pts_us);
        // A reset starts a new round; the old receipt value is larger than anything sent now.
        assert!(feed(&mut pace, 0, true));
        assert!(feed(&mut pace, 300, false));
        assert!(!feed(&mut pace, 301, false));
        pace.read(old.pts_us);
        assert!(!feed(&mut pace, 301, false));
    }
}
