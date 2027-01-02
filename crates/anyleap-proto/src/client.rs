//! The phone side of the link (runs inside the Companion through UniFFI).

use crate::audio::{
    decode_ping_datagram, encode_phone_sound_datagram, encode_pong_datagram, read_audio_packet,
    read_audio_start, serve_sound, PcSoundPlayer, PcmFramer, PingWaiter, AUDIO_CHANNELS,
    AUDIO_FRAME_MS, AUDIO_SAMPLE_RATE, DGRAM_CODEC_ID, PHONE_MIC_PROTO, PHONE_SOUND_DATAGRAM_BYTES,
    PING_DATAGRAM_KIND, PONG_DATAGRAM_KIND, RAW_CODEC_ID, RTT_PING_TIMEOUT,
};
use crate::beacon::{PcBeacon, BEACON_PORT};
use crate::dnd::DndWire;
use crate::framing::{read_frame_capped, read_frame_skip_unknown, write_frame};
use crate::money::types::MoneySourceConfig;
use crate::money::wire::{
    cap_money_config, cap_op, cap_sources, within_batch_limits, MoneyBatch, MoneyConfigWire,
    MoneyOp, MoneyRecord,
};
use crate::notif::{cap_snapshot, truncate_chars, ActionResult, NotifWire, MAX_REPLY_CHARS};
use crate::phone::{
    AdbTransport, AppVersion, DataRulesWire, DebugStateWire, PairingProof, PhoneMsg,
    PhoneOverviewWire, QrPayload, RefuseReason, DATA_RULES_PROTO, PHONE_PROTO_MIN,
    PHONE_PROTO_VERSION,
};
use crate::settings::{cap_apps, ForwardingAppWire, MAX_PACKAGE_BYTES};
use crate::tls::{client_config, fingerprint, peer_fingerprint, Identity};
use crate::transfer::{
    self, may_open, Cancel, FromPc, FromPhone, MediaItemWire, MediaMode, Slots, Space,
    TransferAnswer, TransferState, MAX_TEXT_BYTES,
};
use crate::video::{
    self, cap_cameras, check_flex, check_screen, check_want, is_package, CameraWire, FlexAct,
    ScreenInput, VideoEnd, MIRROR_PROTO,
};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncRead;
use tokio::runtime::Runtime;
use tokio::sync::{broadcast, mpsc, watch, Notify, OwnedSemaphorePermit};
use tokio::task::JoinHandle;
use tokio::time::{timeout, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const FIRST_BACKOFF: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(300);
const MAX_REPLY: usize = 16 * 1024;
/// How often `on_rtt` repeats while reporting is on.
const RTT_INTERVAL: Duration = Duration::from_secs(5);
/// A PC's book id is a short random string; anything longer is not one.
const MAX_EPOCH_CHARS: usize = 64;
const SERVER_NAME: &str = "anyleap-phone";
/// A PC's beacons start at most one try in this time: foreign or repeated datagrams must
/// not drain the battery. It doubles while those tries fail, up to the maximum.
const BEACON_TRY_INTERVAL: Duration = Duration::from_secs(5);
const MAX_BEACON_TRY_INTERVAL: Duration = Duration::from_secs(60);
/// How soon the beacon port is tried again when it could not be bound.
const REBIND_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PcTarget {
    pub pc_id: String,
    pub name: String,
    pub hosts: Vec<String>,
    pub port: u16,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum PairProof {
    Pin { pin: String },
    QrToken { token: String },
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum LinkState {
    Connecting,
    Online,
    Offline { reason: String },
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
pub enum LinkError {
    Refused { reason: String },
    Unreachable { detail: String },
    FingerprintMismatch,
    Protocol { detail: String },
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::Refused { reason } => write!(f, "refused: {reason}"),
            LinkError::Unreachable { detail } => write!(f, "unreachable: {detail}"),
            LinkError::FingerprintMismatch => write!(f, "fingerprint mismatch"),
            LinkError::Protocol { detail } => write!(f, "protocol error: {detail}"),
        }
    }
}

impl std::error::Error for LinkError {}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PcBeaconInfo {
    pub pc_id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
}

/// Where a connected PC is reached directly and the certificate pinned for it (SPEC-52).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DirectPeer {
    pub host: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct QrPairing {
    pub target: PcTarget,
    pub token: String,
}

/// What one PC is sent. A PC the app does not name gets none of it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PcSharing {
    pub pc_id: String,
    pub notifications: bool,
    pub money: bool,
    pub photos: bool,
}

#[cfg_attr(feature = "ffi", uniffi::export(callback_interface))]
pub trait LinkListener: Send + Sync {
    /// Anything but `Online` voids what `on_adb_presence` and `on_watch` said about this PC.
    fn on_state(&self, pc_id: String, state: LinkState);
    /// A beacon's address led to the pinned certificate: store it for this PC.
    fn on_address(&self, pc_id: String, host: String, port: u16);
    /// A line for the app's log. It holds no name and no address.
    fn on_note(&self, note: String);
    /// Only while `set_rtt_reporting(true)`: at once, then every 5 s.
    fn on_rtt(&self, pc_id: String, rtt_ms: u32);
    /// How this PC currently reaches the phone over adb.
    fn on_adb_presence(&self, pc_id: String, transport: Option<AdbTransport>);
    /// This PC started or stopped showing the Overview: repeat it periodically only while
    /// at least one online PC is watching.
    fn on_watch(&self, pc_id: String, overview: bool);
    /// This PC asks to clear a notification: answer with `send_action_result`.
    fn on_dismiss(&self, pc_id: String, id: u32, key: String);
    /// This PC asks to send an inline reply: answer with `send_action_result`.
    fn on_reply(&self, pc_id: String, id: u32, key: String, text: String);
    /// This PC asks to turn forwarding of an app on or off: answer with `send_action_result`.
    fn on_set_forwarding(&self, pc_id: String, id: u32, package: String, forwarded: bool);
    /// This PC asks to turn Do Not Disturb on or off: answer with `send_action_result`.
    fn on_set_dnd(&self, pc_id: String, id: u32, on: bool, ask_user: bool);
    /// This PC has stored everything of `epoch` up to `seq` and wants what follows: answer
    /// with `send_money_batch` (`MoneyBook::since`), also when there is nothing new.
    fn on_money_since(&self, pc_id: String, epoch: Option<String>, seq: u64);
    /// This PC asks to replace the Money sources of an app. It was checked for size, not for
    /// the right to do it: answer with `send_action_result`.
    fn on_set_money_sources(
        &self,
        pc_id: String,
        id: u32,
        package: String,
        sources: Vec<MoneySourceConfig>,
    );
    /// This PC asks for a correction in the Money book: answer with `send_action_result`.
    fn on_correct_money(&self, pc_id: String, id: u32, op: MoneyOp);
    /// This PC sends older rows of this phone for the Money book (protocol 9), checked for
    /// size only: answer with `send_action_result`.
    fn on_add_money(&self, pc_id: String, id: u32, records: Vec<MoneyRecord>);
    /// Progress and the end of a transfer started with `send_file` or `send_text`; at most
    /// four reports a second, then exactly one of `Saved`, `Failed` or `Cancelled`.
    fn on_transfer(&self, transfer: u64, state: TransferState);
    /// This PC asks for something: answer with `answer_file`, `answer_bytes`, `answer_list`,
    /// `answer_not` or, for `FromPc::File`, `accept_file` (an `fd` open for writing).
    fn on_pc_request(&self, pc_id: String, request: u64, what: FromPc);
    /// The bytes of an accepted file are in (`complete`) or the copy ended early: make the
    /// file permanent or delete it, then call `confirm_file`.
    fn on_file_copied(&self, request: u64, complete: bool);
    /// The PC gave up on a request that was not answered yet.
    fn on_request_gone(&self, request: u64);
    /// Pictures of this video request are being dropped and the PC has caught up: ask the
    /// source for a key frame. At most once a second until one goes out.
    fn on_video_behind(&self, request: u64);
    /// The video stream of this request ended without its source having ended it: the PC
    /// gave up, the link broke or the pipe held no whole packets.
    fn on_video_lost(&self, request: u64);
    /// The PC does something to the mirror of this request, one whose answer said it takes
    /// input. Nothing in it is checked yet. Must not block: the stream is served beside it.
    fn on_screen_input(&self, request: u64, input: ScreenInput);
}

#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn parse_pairing_qr(uri: String) -> Option<QrPairing> {
    let qr = QrPayload::parse(&uri)?;
    Some(QrPairing {
        target: PcTarget {
            pc_id: qr.pc_fingerprint.get(..16)?.to_string(),
            name: qr.pc_name,
            hosts: qr.hosts,
            port: qr.port,
            fingerprint: qr.pc_fingerprint,
        },
        token: qr.token,
    })
}

/// What the user compares on both screens: the first 20 hex characters, `XXXX-XXXX-XXXX-XXXX-XXXX`.
/// 80 bits: too many to grind a second certificate that shows the same code.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn short_code(fingerprint: String) -> String {
    let hex: Vec<char> = fingerprint
        .chars()
        .take(20)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    hex.chunks(4)
        .map(String::from_iter)
        .collect::<Vec<_>>()
        .join("-")
}

type SharedSend = Arc<tokio::sync::Mutex<quinn::SendStream>>;

/// The live control stream of an online PC.
///
/// Whoever sends the last frame waits for the peer to close, so the frame is not discarded.
#[derive(Clone)]
struct Session {
    conn: quinn::Connection,
    send: SharedSend,
    /// The protocol version the PC said it speaks.
    proto: u32,
    /// The open transfer streams of this connection, both directions together.
    slots: Slots,
}

type ControlState = Option<(HashSet<String>, bool, bool, bool, bool)>;

/// What the app last handed over. Kept so that a new connection gets it at once.
#[derive(Clone, Default)]
struct Outbox {
    overview: watch::Sender<Option<PhoneOverviewWire>>,
    debug: watch::Sender<Option<DebugStateWire>>,
    dnd: watch::Sender<Option<DndWire>>,
    notifications: watch::Sender<Option<Vec<NotifWire>>>,
    forwarding: watch::Sender<Option<Vec<ForwardingAppWire>>>,
    money_config: watch::Sender<Option<MoneyConfigWire>>,
    /// The PCs that may change settings; `None` until the app says.
    managers: watch::Sender<Option<HashSet<String>>>,
    /// The PCs that may control the phone, whether the helper runs, whether it can send the
    /// phone's sound (SPEC-50) and its microphone (SPEC-51); `None` until the app says.
    control: watch::Sender<ControlState>,
    rtt_reporting: watch::Sender<bool>,
    /// What PCs may browse of the media; `None` until the app says (v7 PCs only).
    media: watch::Sender<Option<MediaMode>>,
    rules: watch::Sender<Rules>,
}

/// What the app chose to send to whom. Read at the moment of sending, never kept by a
/// session, so a switch turned off stops the very next frame.
#[derive(Default)]
struct Rules {
    /// Per PC id; `None` until the app says. Everything off until then.
    sharing: Option<HashMap<String, PcSharing>>,
    history_days: Option<u16>,
}

impl Rules {
    /// `None` while the app has said nothing. A PC it does not name gets all off.
    fn for_pc(&self, pc_id: &str) -> Option<DataRulesWire> {
        let sharing = self.sharing.as_ref()?;
        let pc = sharing.get(pc_id);
        Some(DataRulesWire {
            notifications: pc.is_some_and(|p| p.notifications),
            money: pc.is_some_and(|p| p.money),
            photos: pc.is_some_and(|p| p.photos),
            history_days: self.history_days,
        })
    }
}

impl Outbox {
    fn allows(&self, pc_id: &str, what: fn(&DataRulesWire) -> bool) -> bool {
        self.rules.borrow().for_pc(pc_id).is_some_and(|r| what(&r))
    }

    /// Returns once `pc_id` may no longer see photos.
    async fn photos_off(&self, pc_id: &str) {
        let mut rules = self.rules.subscribe();
        let _ = rules
            .wait_for(|r| !r.for_pc(pc_id).is_some_and(|r| r.photos))
            .await;
    }
}

/// Aborts the task when dropped, so it cannot keep a connection open.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What the beacon listener and one PC's loop share.
#[derive(Default)]
struct Waiting {
    /// No live session: a beacon may start a try.
    offline: AtomicBool,
    /// The announced address, for the next try only. Never stored from here.
    hint: Mutex<Option<(String, u16)>>,
    wake: Notify,
    throttle: Mutex<Throttle>,
}

type Pcs = Arc<Mutex<HashMap<String, PcLoop>>>;

/// How often one PC's beacons may start a try. A PC that beacons but cannot be reached (an
/// inbound firewall) is dialled less and less.
#[derive(Default)]
struct Throttle {
    /// When a beacon last started a try.
    tried: Option<Instant>,
    /// Times the interval has doubled.
    doubled: u32,
    /// Where the last failed one went.
    failed: Option<(String, u16)>,
}

impl Throttle {
    /// Whether a beacon from `from` may start a try now.
    fn start(&mut self, now: Instant, from: &(String, u16)) -> bool {
        if self.failed.as_ref().is_some_and(|f| f != from) {
            self.reset();
        }
        let start = self.tried.is_none_or(|t| now >= t + self.wait());
        if start {
            self.tried = Some(now);
        }
        start
    }

    fn failed(&mut self, at: (String, u16)) {
        if self.wait() < MAX_BEACON_TRY_INTERVAL {
            self.doubled += 1;
        }
        self.failed = Some(at);
    }

    /// A session came up, a nudge, or another address: the shortest interval again.
    fn reset(&mut self) {
        self.doubled = 0;
        self.failed = None;
    }

    fn wait(&self) -> Duration {
        (BEACON_TRY_INTERVAL * (1 << self.doubled)).min(MAX_BEACON_TRY_INTERVAL)
    }
}

/// The one socket on the beacon port: open while a PC is offline or `discover` runs.
struct Lan {
    port: AtomicU16,
    /// Poked whenever the answer to "is the socket wanted" may have changed.
    changed: watch::Sender<u64>,
    heard: broadcast::Sender<PcBeaconInfo>,
    discovering: AtomicUsize,
}

impl Default for Lan {
    fn default() -> Self {
        Self {
            // Any free port in test builds, so parallel tests do not hear each other.
            port: AtomicU16::new(if BIND_IP.is_loopback() {
                0
            } else {
                BEACON_PORT
            }),
            changed: watch::channel(0).0,
            heard: broadcast::channel(16).0,
            discovering: AtomicUsize::new(0),
        }
    }
}

impl Lan {
    fn poke(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
}

/// Keeps the socket wanted while a `discover` runs.
struct Discovering<'a>(&'a Lan);

impl<'a> Discovering<'a> {
    fn new(lan: &'a Lan) -> Self {
        lan.discovering.fetch_add(1, Ordering::SeqCst);
        lan.poke();
        Self(lan)
    }
}

impl Drop for Discovering<'_> {
    fn drop(&mut self) {
        self.0.discovering.fetch_sub(1, Ordering::SeqCst);
        self.0.poke();
    }
}

struct PcLoop {
    waiting: Arc<Waiting>,
    /// Read by the loop before every attempt, so new hosts apply to the next one.
    target: Arc<Mutex<PcTarget>>,
    task: JoinHandle<()>,
    session: Arc<Mutex<Option<Session>>>,
}

impl Drop for PcLoop {
    fn drop(&mut self) {
        // Dropping the task's connection handles closes the connection.
        self.task.abort();
        self.session.lock().unwrap().take();
    }
}

/// Everything a connection attempt needs; shared with the reconnect loops.
struct Dialer {
    cert: Vec<u8>,
    key: Vec<u8>,
    device_name: String,
    app: AppVersion,
    listener: Box<dyn LinkListener>,
    outbox: Outbox,
    endpoint: Mutex<Option<quinn::Endpoint>>,
    transfers: Transfers,
    lan: Lan,
}

/// `true` once the PC has read the `Unpair`: it closes then, and closing first would
/// discard the frame.
async fn send_unpair(session: &Session) -> bool {
    let told = timeout(CLOSE_TIMEOUT, async {
        let mut send = session.send.lock().await;
        write_frame(&mut *send, &PhoneMsg::Unpair {}).await?;
        let _ = send.finish();
        std::io::Result::Ok(session.conn.closed().await)
    })
    .await;
    session.conn.close(0u32.into(), b"unpaired");
    matches!(told, Ok(Ok(quinn::ConnectionError::ApplicationClosed(_))))
}

/// Echoes Ping datagrams and resolves Pong waiters of one live session.
async fn datagram_reader(conn: quinn::Connection, pings: Arc<PingWaiter>) {
    while let Ok(bytes) = conn.read_datagram().await {
        match decode_ping_datagram(&bytes) {
            Some((PING_DATAGRAM_KIND, seq)) => {
                let _ = conn.send_datagram(Vec::from(encode_pong_datagram(seq)).into());
            }
            Some((PONG_DATAGRAM_KIND, seq)) => pings.resolve_pong(seq),
            _ => {}
        }
    }
}

/// A failed write means a dead link, which the read loop notices.
async fn send_result(session: &Session, id: u32, result: ActionResult) {
    let msg = PhoneMsg::ActionResult { id, result };
    let _ = write_frame(&mut *session.send.lock().await, &msg).await;
}

struct Welcomed {
    session: Session,
    recv: quinn::RecvStream,
    target: PcTarget,
}

/// 64 lowercase hex characters, the form `tls::fingerprint` produces.
fn is_fingerprint(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn unreachable_err(e: impl std::fmt::Display) -> LinkError {
    LinkError::Unreachable {
        detail: e.to_string(),
    }
}

/// All interfaces; loopback in test builds, where each new test binary would raise a firewall prompt.
const BIND_IP: Ipv4Addr = if cfg!(any(test, feature = "loopback")) {
    Ipv4Addr::LOCALHOST
} else {
    Ipv4Addr::UNSPECIFIED
};

fn protocol_err(e: impl std::fmt::Display) -> LinkError {
    LinkError::Protocol {
        detail: e.to_string(),
    }
}

impl Dialer {
    /// Must run inside the runtime that owns the link.
    fn endpoint(&self) -> Result<quinn::Endpoint, LinkError> {
        let mut slot = self.endpoint.lock().unwrap();
        if let Some(e) = slot.as_ref() {
            return Ok(e.clone());
        }
        let identity = Identity::from_der(self.cert.clone(), self.key.clone());
        let mut endpoint =
            quinn::Endpoint::client(SocketAddr::from((BIND_IP, 0))).map_err(unreachable_err)?;
        endpoint.set_default_client_config(client_config(&identity).map_err(protocol_err)?);
        *slot = Some(endpoint.clone());
        Ok(endpoint)
    }

    /// TLS handshake only; nothing is written on the connection.
    async fn handshake(&self, host: &str, port: u16) -> Result<quinn::Connection, LinkError> {
        let endpoint = self.endpoint()?;
        let attempt = async {
            let addr = tokio::net::lookup_host((host, port))
                .await
                .map_err(unreachable_err)?
                .find(SocketAddr::is_ipv4)
                .ok_or_else(|| unreachable_err("no IPv4 address"))?;
            endpoint
                .connect(addr, SERVER_NAME)
                .map_err(unreachable_err)?
                .await
                .map_err(unreachable_err)
        };
        timeout(CONNECT_TIMEOUT, attempt)
            .await
            .unwrap_or_else(|_| Err(unreachable_err("timed out")))
    }

    /// The first host whose certificate matches the pinned fingerprint.
    async fn reach(&self, target: &PcTarget) -> Result<quinn::Connection, LinkError> {
        // Nothing to pin means nothing can be trusted: do not even dial.
        if !is_fingerprint(&target.fingerprint) {
            return Err(LinkError::FingerprintMismatch);
        }
        let mut error = unreachable_err("no address");
        for host in &target.hosts {
            match self.handshake(host, target.port).await {
                Ok(conn) => {
                    if peer_fingerprint(&conn).as_ref() == Some(&target.fingerprint) {
                        return Ok(conn);
                    }
                    // Rejected before `Hello`: neither the proof nor the name leaves the phone.
                    conn.close(3u32.into(), b"fingerprint mismatch");
                    error = LinkError::FingerprintMismatch;
                }
                // A mismatch says more than a later timeout does.
                Err(e) if error != LinkError::FingerprintMismatch => error = e,
                Err(_) => {}
            }
        }
        Err(error)
    }

    async fn hello(
        &self,
        target: &PcTarget,
        proof: Option<PairingProof>,
    ) -> Result<Welcomed, LinkError> {
        let conn = self.reach(target).await?;
        let (mut send, mut recv) = conn.open_bi().await.map_err(unreachable_err)?;
        let hello = PhoneMsg::Hello {
            proto: PHONE_PROTO_VERSION,
            device_id: fingerprint(&self.cert).chars().take(16).collect(),
            name: self.device_name.clone(),
            proof,
            app: Some(self.app.clone()),
        };
        write_frame(&mut send, &hello)
            .await
            .map_err(unreachable_err)?;
        let reply = timeout(
            REPLY_TIMEOUT,
            read_frame_capped::<_, PhoneMsg>(&mut recv, MAX_REPLY),
        )
        .await
        .map_err(|_| unreachable_err("no reply"))?
        .map_err(protocol_err)?;
        match reply {
            Some(PhoneMsg::Welcome { proto, pc_name, .. }) if proto >= PHONE_PROTO_MIN => {
                let fingerprint = peer_fingerprint(&conn).unwrap_or_default();
                let target = PcTarget {
                    // From the certificate, not from what the PC says: it must not take
                    // the place of another paired PC.
                    pc_id: fingerprint.chars().take(16).collect(),
                    name: pc_name,
                    fingerprint,
                    ..target.clone()
                };
                let session = Session {
                    conn,
                    send: Arc::new(tokio::sync::Mutex::new(send)),
                    proto,
                    slots: Slots::new(),
                };
                Ok(Welcomed {
                    session,
                    recv,
                    target,
                })
            }
            Some(PhoneMsg::Refused { reason }) => {
                let reason = match reason {
                    RefuseReason::NotPaired => "not_paired",
                    RefuseReason::BadProof => "bad_proof",
                    RefuseReason::LockedOut => "locked_out",
                    RefuseReason::ProtocolTooOld => "protocol_too_old",
                };
                Err(LinkError::Refused {
                    reason: reason.into(),
                })
            }
            _ => Err(protocol_err("unexpected reply")),
        }
    }

    /// Everything the phone sends on one live session, plus the RTT samples.
    async fn feed(self: Arc<Self>, pc_id: String, session: Session, pings: Arc<PingWaiter>) {
        let mut overview = self.outbox.overview.subscribe();
        let mut debug = self.outbox.debug.subscribe();
        let mut dnd = self.outbox.dnd.subscribe();
        let mut notifications = self.outbox.notifications.subscribe();
        let mut forwarding = self.outbox.forwarding.subscribe();
        let mut money_config = self.outbox.money_config.subscribe();
        let mut managers = self.outbox.managers.subscribe();
        let mut control = self.outbox.control.subscribe();
        // What this session was last told about control.
        let mut told_control = None;
        let mut media = self.outbox.media.subscribe();
        let mut reporting = self.outbox.rtt_reporting.subscribe();
        let mut rules = self.outbox.rules.subscribe();
        // The rules this session acts on; a PC that speaks v8 has been told them.
        let mut told: Option<DataRulesWire> = None;
        // What this session was last told, so an unchanged right is not repeated.
        let mut told_access = None;
        forwarding.mark_changed();
        money_config.mark_changed();
        managers.mark_changed();
        control.mark_changed();
        media.mark_changed();
        overview.mark_changed();
        debug.mark_changed();
        dnd.mark_changed();
        notifications.mark_changed();
        reporting.mark_changed();
        rules.mark_changed();
        let mut ticks = tokio::time::interval(RTT_INTERVAL);
        loop {
            let msg = tokio::select! {
                // In this order: the rules are told before the data they allow.
                biased;
                Ok(()) = rules.changed() => {
                    let new = rules.borrow_and_update().for_pc(&pc_id);
                    let Some(new) = new.filter(|new| told != Some(*new)) else {
                        continue;
                    };
                    let old = told.replace(new);
                    let turned = |what: fn(&DataRulesWire) -> bool| {
                        old.map(|old| what(&old)) != Some(what(&new))
                    };
                    let mut frames = Vec::new();
                    if session.proto >= DATA_RULES_PROTO {
                        frames.push(PhoneMsg::DataRules(new));
                    }
                    // Turned on: the data is sent again. Off: the PC is told it has none.
                    if turned(|r| r.notifications) {
                        if new.notifications {
                            notifications.mark_changed();
                        } else {
                            frames.push(PhoneMsg::Notifications { items: Vec::new() });
                        }
                    }
                    if turned(|r| r.money) && new.money {
                        money_config.mark_changed();
                    }
                    if turned(|r| r.photos) {
                        if new.photos {
                            media.mark_changed();
                        } else if may_open(session.proto) {
                            frames.push(PhoneMsg::MediaAccess { mode: MediaMode::Off });
                        }
                    }
                    let mut send = session.send.lock().await;
                    for frame in frames {
                        if write_frame(&mut *send, &frame).await.is_err() {
                            return;
                        }
                    }
                    None
                }
                Ok(()) = overview.changed() => overview
                    .borrow_and_update()
                    .clone()
                    .map(|ov| PhoneMsg::Overview { ov }),
                Ok(()) = debug.changed() => (*debug.borrow_and_update()).map(PhoneMsg::DebugState),
                Ok(()) = dnd.changed() => (*dnd.borrow_and_update()).map(PhoneMsg::Dnd),
                Ok(()) = notifications.changed() => notifications
                    .borrow_and_update()
                    .clone()
                    .map(|items| PhoneMsg::Notifications { items }),
                Ok(()) = forwarding.changed() => forwarding
                    .borrow_and_update()
                    .clone()
                    .map(|apps| PhoneMsg::ForwardingApps { apps }),
                Ok(()) = money_config.changed() => money_config
                    .borrow_and_update()
                    .clone()
                    .map(PhoneMsg::MoneyConfig),
                Ok(()) = managers.changed() => {
                    let can_manage = managers
                        .borrow_and_update()
                        .as_ref()
                        .map(|m| m.contains(&pc_id));
                    if can_manage.is_some() && can_manage != told_access {
                        told_access = can_manage;
                        can_manage.map(|can_manage| PhoneMsg::Access { can_manage })
                    } else {
                        None
                    }
                }
                Ok(()) = control.changed() => {
                    let now = control
                        .borrow_and_update()
                        .as_ref()
                        .map(|(allowed, helper, flex, sound, mic)| {
                            (
                                allowed.contains(&pc_id),
                                *helper,
                                *flex,
                                *sound,
                                *mic && session.proto >= PHONE_MIC_PROTO,
                            )
                        });
                    // An older PC does not know the message. A companion without the helper
                    // says nothing of control to a protocol-14 PC, where Control only named
                    // helper capabilities it does not have.
                    let speaks_control = session.proto >= MIRROR_PROTO
                        && (session.proto >= PHONE_MIC_PROTO
                            || now.is_some_and(|(_, helper, ..)| helper));
                    if now != told_control && speaks_control {
                        told_control = now;
                        now.map(|(allowed, helper, flex, sound, mic)| PhoneMsg::Control {
                            allowed,
                            helper,
                            flex,
                            sound,
                            mic,
                        })
                    } else {
                        None
                    }
                }
                Ok(()) = media.changed() => {
                    let mode = *media.borrow_and_update();
                    // An older PC does not know the message.
                    mode.filter(|_| may_open(session.proto))
                        .map(|mode| PhoneMsg::MediaAccess { mode })
                }
                Ok(()) = reporting.changed() => {
                    reporting.borrow_and_update();
                    ticks.reset_immediately();
                    None
                }
                _ = ticks.tick(), if *reporting.borrow() => {
                    let ms = match pings.measure(&session.conn, RTT_PING_TIMEOUT).await {
                        Some(ms) => ms,
                        None => session.conn.rtt().as_millis().min(u32::MAX.into()) as u32,
                    };
                    self.listener.on_rtt(pc_id.clone(), ms);
                    None
                }
                else => return,
            };
            if let Some(msg) = msg {
                let mut send = session.send.lock().await;
                // Both what the PC was told and what holds now must allow it.
                let allowed = |what: fn(&DataRulesWire) -> bool| {
                    told.is_some_and(|r| what(&r)) && self.outbox.allows(&pc_id, what)
                };
                let pass = match msg {
                    PhoneMsg::Notifications { .. } => allowed(|r| r.notifications),
                    PhoneMsg::MoneyConfig(_) => allowed(|r| r.money),
                    PhoneMsg::MediaAccess { .. } => allowed(|r| r.photos),
                    _ => true,
                };
                if pass && write_frame(&mut *send, &msg).await.is_err() {
                    return;
                }
            }
        }
    }

    /// Tell a PC the user removed while it was unreachable. Reports only `Removed`, once
    /// the PC has forgotten this phone.
    async fn deliver_unpair(self: Arc<Self>, target: PcTarget, mut nudge: watch::Receiver<u64>) {
        let mut backoff = FIRST_BACKOFF;
        loop {
            nudge.borrow_and_update();
            match self.hello(&target, None).await {
                Ok(Welcomed { session, .. }) => {
                    if send_unpair(&session).await {
                        break;
                    }
                }
                Err(LinkError::Refused { reason }) if reason == "not_paired" => break,
                Err(_) => {}
            }
            tokio::select! {
                _ = tokio::time::sleep(backoff) => backoff = (backoff * 2).min(MAX_BACKOFF),
                changed = nudge.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    backoff = FIRST_BACKOFF;
                }
            }
        }
        self.listener.on_state(target.pc_id, LinkState::Removed);
    }

    /// One PC's reconnect loop. Returns only once the PC has removed this phone.
    async fn keep_linked(
        self: Arc<Self>,
        shared: Arc<Mutex<PcTarget>>,
        slot: Arc<Mutex<Option<Session>>>,
        waiting: Arc<Waiting>,
        mut nudge: watch::Receiver<u64>,
    ) {
        let pc_id = shared.lock().unwrap().pc_id.clone();
        let report = |state| self.listener.on_state(pc_id.clone(), state);
        let set_offline = |offline: bool| {
            waiting.offline.store(offline, Ordering::SeqCst);
            self.lan.poke();
        };
        let mut backoff = FIRST_BACKOFF;
        // When the next try by the clock is due; a beacon's try does not move it.
        let mut due = Instant::now();
        let mut woken = false;
        let mut retried_at_once: Option<Instant> = None;
        loop {
            // A nudge from here on cuts the next wait short.
            nudge.borrow_and_update();
            let target = shared.lock().unwrap().clone();
            let hint = woken.then(|| waiting.hint.lock().unwrap().take()).flatten();
            let dialled = match &hint {
                Some((host, port)) => PcTarget {
                    hosts: vec![host.clone()],
                    port: *port,
                    ..target.clone()
                },
                None => target.clone(),
            };
            report(LinkState::Connecting);
            if hint.is_some() {
                self.listener.on_note("beacon: try started".into());
            }
            let mut lost = false;
            let reason = match self.hello(&dialled, None).await {
                Ok(Welcomed {
                    session, mut recv, ..
                }) => {
                    *slot.lock().unwrap() = Some(session.clone());
                    backoff = FIRST_BACKOFF;
                    waiting.hint.lock().unwrap().take();
                    waiting.throttle.lock().unwrap().reset();
                    set_offline(false);
                    // Only now, behind the pinned certificate, is the announced address kept.
                    if let Some((host, port)) = hint.clone() {
                        let moved = {
                            let mut kept = shared.lock().unwrap();
                            let moved = kept.hosts != [host.clone()] || kept.port != port;
                            if moved {
                                kept.hosts = vec![host.clone()];
                                kept.port = port;
                            }
                            moved
                        };
                        if moved {
                            self.listener.on_address(pc_id.clone(), host, port);
                        }
                    }
                    report(LinkState::Online);
                    let pings = Arc::new(PingWaiter::new());
                    let datagrams = AbortOnDrop(tokio::spawn(datagram_reader(
                        session.conn.clone(),
                        Arc::clone(&pings),
                    )));
                    let feeder = AbortOnDrop(tokio::spawn(Arc::clone(&self).feed(
                        pc_id.clone(),
                        session.clone(),
                        pings,
                    )));
                    // Only a PC that speaks the transfer version may open streams.
                    let acceptor = may_open(session.proto).then(|| {
                        AbortOnDrop(tokio::spawn(
                            Arc::clone(&self).accept_pc_streams(pc_id.clone(), session.clone()),
                        ))
                    });
                    let allows = |what| self.outbox.allows(&pc_id, what);
                    let notifications: fn(&DataRulesWire) -> bool = |r| r.notifications;
                    let money: fn(&DataRulesWire) -> bool = |r| r.money;
                    loop {
                        match read_frame_skip_unknown::<_, PhoneMsg>(&mut recv).await {
                            Ok(Some(PhoneMsg::Unpair {})) => {
                                slot.lock().unwrap().take();
                                set_offline(false);
                                session.conn.close(0u32.into(), b"unpaired");
                                return report(LinkState::Removed);
                            }
                            Ok(Some(PhoneMsg::AdbPresence { transport })) => {
                                self.listener.on_adb_presence(pc_id.clone(), transport)
                            }
                            Ok(Some(PhoneMsg::Watch { overview })) => {
                                self.listener.on_watch(pc_id.clone(), overview)
                            }
                            Ok(Some(PhoneMsg::Dismiss { id, .. } | PhoneMsg::Reply { id, .. }))
                                if !allows(notifications) =>
                            {
                                send_result(&session, id, ActionResult::NotAllowed).await
                            }
                            Ok(Some(
                                PhoneMsg::SetMoneySources { id, .. }
                                | PhoneMsg::CorrectMoney { id, .. }
                                | PhoneMsg::AddMoney { id, .. },
                            )) if !allows(money) => {
                                send_result(&session, id, ActionResult::NotAllowed).await
                            }
                            Ok(Some(PhoneMsg::Dismiss { id, key })) => {
                                self.listener.on_dismiss(pc_id.clone(), id, key)
                            }
                            Ok(Some(PhoneMsg::Reply { id, key, mut text })) => {
                                truncate_chars(&mut text, MAX_REPLY_CHARS);
                                self.listener.on_reply(pc_id.clone(), id, key, text)
                            }
                            Ok(Some(PhoneMsg::SetForwarding {
                                id,
                                package,
                                forwarded,
                            })) => {
                                if package.len() > MAX_PACKAGE_BYTES {
                                    send_result(&session, id, ActionResult::NotAllowed).await;
                                } else {
                                    self.listener.on_set_forwarding(
                                        pc_id.clone(),
                                        id,
                                        package,
                                        forwarded,
                                    )
                                }
                            }
                            Ok(Some(PhoneMsg::SetDnd { id, on, ask_user })) => {
                                self.listener.on_set_dnd(pc_id.clone(), id, on, ask_user)
                            }
                            Ok(Some(PhoneMsg::MoneySince { mut epoch, seq })) if allows(money) => {
                                if let Some(e) = &mut epoch {
                                    truncate_chars(e, MAX_EPOCH_CHARS);
                                }
                                self.listener.on_money_since(pc_id.clone(), epoch, seq)
                            }
                            Ok(Some(PhoneMsg::SetMoneySources {
                                id,
                                package,
                                sources,
                            })) => {
                                if package.is_empty() || package.len() > MAX_PACKAGE_BYTES {
                                    send_result(&session, id, ActionResult::NotAllowed).await;
                                } else {
                                    self.listener.on_set_money_sources(
                                        pc_id.clone(),
                                        id,
                                        package,
                                        cap_sources(sources),
                                    )
                                }
                            }
                            Ok(Some(PhoneMsg::CorrectMoney { id, op })) => match cap_op(op) {
                                Some(op) => self.listener.on_correct_money(pc_id.clone(), id, op),
                                None => send_result(&session, id, ActionResult::NotAllowed).await,
                            },
                            Ok(Some(PhoneMsg::AddMoney { id, records })) => {
                                if within_batch_limits(&records) {
                                    self.listener.on_add_money(pc_id.clone(), id, records)
                                } else {
                                    send_result(&session, id, ActionResult::NotAllowed).await
                                }
                            }
                            Ok(Some(_)) => {}
                            _ => break,
                        }
                    }
                    drop(feeder);
                    drop(acceptor);
                    drop(datagrams);
                    slot.lock().unwrap().take();
                    set_offline(true);
                    lost = true;
                    "connection lost".to_string()
                }
                Err(LinkError::Refused { reason }) if reason == "not_paired" => {
                    set_offline(false);
                    return report(LinkState::Removed);
                }
                Err(e) => e.to_string(),
            };
            // Before the report, so whoever hears it sees the new interval.
            if let Some(at) = hint.clone().filter(|_| !lost) {
                waiting.throttle.lock().unwrap().failed(at);
            }
            report(LinkState::Offline { reason });
            // A link that was up is tried again at once. Not twice within the first backoff,
            // so a PC that welcomes and drops at once cannot spin the phone.
            if lost && retried_at_once.is_none_or(|t| t.elapsed() >= FIRST_BACKOFF) {
                retried_at_once = Some(Instant::now());
                woken = false;
                continue;
            }
            if hint.is_none() || due <= Instant::now() {
                due = Instant::now() + backoff;
            }
            woken = false;
            tokio::select! {
                _ = tokio::time::sleep_until(due) => backoff = (backoff * 2).min(MAX_BACKOFF),
                changed = nudge.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    backoff = FIRST_BACKOFF;
                    due = Instant::now();
                    waiting.throttle.lock().unwrap().reset();
                }
                _ = waiting.wake.notified() => woken = true,
            }
        }
    }

    /// One datagram on the beacon port. It is a hint: it can only start a try at the address
    /// it came from, for a paired PC that has no session.
    fn hear(&self, pcs: &Pcs, datagram: &[u8], from: SocketAddr) {
        let Some(b) = PcBeacon::decode(datagram) else {
            return;
        };
        let info = PcBeaconInfo {
            pc_id: b.pc_id,
            name: b.name,
            host: from.ip().to_string(),
            port: b.port,
            fingerprint: b.fingerprint,
        };
        // No `discover` waiting is fine.
        let _ = self.lan.heard.send(info.clone());
        let start = pcs.lock().unwrap().get(&info.pc_id).is_some_and(|l| {
            let w = &l.waiting;
            let from = (info.host.clone(), info.port);
            let start = w.offline.load(Ordering::SeqCst)
                && l.target.lock().unwrap().fingerprint == info.fingerprint
                && w.throttle.lock().unwrap().start(Instant::now(), &from);
            if start {
                *w.hint.lock().unwrap() = Some(from);
                w.wake.notify_one();
            }
            start
        });
        if start {
            self.listener
                .on_note("beacon heard for an offline PC".into());
        }
    }

    /// Owns the beacon socket: bound only while somebody wants to hear.
    async fn listen_for_pcs(self: Arc<Self>, pcs: Pcs) {
        let mut changed = self.lan.changed.subscribe();
        let mut socket: Option<(u16, tokio::net::UdpSocket)> = None;
        let mut buf = [0u8; 1024];
        loop {
            changed.borrow_and_update();
            let port = self.lan.port.load(Ordering::SeqCst);
            let wanted = self.lan.discovering.load(Ordering::SeqCst) > 0
                || pcs
                    .lock()
                    .unwrap()
                    .values()
                    .any(|l| l.waiting.offline.load(Ordering::SeqCst));
            if !wanted || socket.as_ref().is_some_and(|s| s.0 != port) {
                socket = None;
            }
            if wanted && socket.is_none() {
                socket = tokio::net::UdpSocket::bind((BIND_IP, port))
                    .await
                    .ok()
                    .map(|s| (port, s));
            }
            let open = socket.as_ref();
            tokio::select! {
                c = changed.changed() => if c.is_err() {
                    return;
                },
                r = async { open.unwrap().1.recv_from(&mut buf).await }, if open.is_some() => {
                    if let Ok((n, from)) = r {
                        self.hear(&pcs, &buf[..n], from);
                    }
                }
                _ = tokio::time::sleep(REBIND_AFTER), if wanted && open.is_none() => {}
            }
        }
    }
}

/// What the app answered to a request of a PC.
enum Reply {
    Not(TransferAnswer),
    Bytes {
        bytes: Vec<u8>,
        mime: String,
    },
    File {
        file: tokio::fs::File,
        size: Option<u64>,
        mime: String,
    },
    List {
        version: String,
        items: Vec<MediaItemWire>,
    },
    Accept {
        file: tokio::fs::File,
    },
    Confirm {
        saved: bool,
    },
    Sound {
        player: Arc<PcSoundPlayer>,
    },
}

/// The transfers in flight: the ones the phone started (to cancel) and the requests of PCs
/// that wait for the app's answer.
#[derive(Default)]
struct Transfers {
    cancels: Mutex<HashMap<u64, Cancel>>,
    requests: Mutex<HashMap<u64, mpsc::UnboundedSender<Reply>>>,
    next_request: AtomicU64,
}

/// The requests that show the phone's photos and videos.
fn is_media(head: &FromPc) -> bool {
    matches!(
        head,
        FromPc::MediaList { .. } | FromPc::MediaThumb { .. } | FromPc::MediaOriginal { .. }
    )
}

/// QUIC stream priority for an answer: live audio is realtime (`0`), the rest bulk (`-1`).
fn stream_priority(head: &FromPc) -> i32 {
    match head {
        FromPc::PhoneSound { .. } | FromPc::PhoneMic { .. } => 0,
        _ => -1,
    }
}

/// Session ids of phone sound datagram streams; never 0.
static NEXT_DGRAM_SESSION: AtomicU32 = AtomicU32::new(1);

fn next_dgram_session() -> u32 {
    loop {
        let id = NEXT_DGRAM_SESSION.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            return id;
        }
    }
}

/// Answers a `PhoneSound` request whose 5 ms PCM frames travel as QUIC datagrams (SPEC-50).
/// Writes `Ok` on `send`. A phone that cannot capture audio sends its 4-byte codec id instead
/// (so the PC still reports that there is no sound); otherwise `[DGRAM_CODEC_ID][session_id]`
/// follows and the stream stays open until the sound ends, finished cleanly or reset.
async fn serve_phone_sound_datagrams<F: AsyncRead + Unpin>(
    mut send: quinn::SendStream,
    mut body: F,
    conn: &quinn::Connection,
    cancel: &Cancel,
) -> TransferState {
    let failed = || TransferState::Failed {
        why: TransferAnswer::Failed,
    };
    let _ = send.set_priority(0);
    if write_frame(&mut send, &TransferAnswer::Ok).await.is_err() {
        return failed();
    }
    let codec = match read_audio_start(&mut body).await {
        Ok(Some(id)) => id,
        Ok(None) => {
            let _ = send.finish();
            return TransferState::Saved;
        }
        Err(_) => {
            let _ = send.reset(quinn::VarInt::from_u32(0));
            return failed();
        }
    };
    if codec != RAW_CODEC_ID {
        if send.write_all(&codec.to_be_bytes()).await.is_err() {
            return failed();
        }
        let _ = send.finish();
        return TransferState::Saved;
    }
    let session_id = next_dgram_session();
    let mut head = [0u8; 8];
    head[..4].copy_from_slice(&DGRAM_CODEC_ID.to_be_bytes());
    head[4..].copy_from_slice(&session_id.to_be_bytes());
    if send.write_all(&head).await.is_err() {
        return failed();
    }
    let stopped = send.stopped();
    tokio::pin!(stopped);
    let mut framer = PcmFramer::new();
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = send.reset(quinn::VarInt::from_u32(1));
                return TransferState::Cancelled;
            }
            _ = &mut stopped => return TransferState::Cancelled,
            packet = read_audio_packet(&mut body) => match packet {
                Ok(Some((pts, config, payload))) => {
                    if config {
                        continue;
                    }
                    for (seq, pcm) in framer.push(pts, &payload) {
                        if let Some(bytes) = encode_phone_sound_datagram(session_id, seq, &pcm) {
                            // A full queue drops this frame instead of blocking the capture.
                            let _ = conn.send_datagram(bytes.into());
                        }
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    let _ = send.reset(quinn::VarInt::from_u32(0));
                    return failed();
                }
            }
        }
    }
    let _ = send.finish();
    TransferState::Saved
}

/// How long a PC may take to send the head of a stream it opened.
const HEAD_WAIT: Duration = Duration::from_secs(10);
/// How long a request of a PC waits for the app before it is let go.
const REQUEST_WAIT: Duration = Duration::from_secs(120);
/// How long a copied file waits for the app to make it permanent.
const CONFIRM_WAIT: Duration = Duration::from_secs(60);

/// Takes over a descriptor the app handed over. Rust owns it from here: it is closed when
/// the file is dropped, whatever happens next.
#[cfg(unix)]
fn file_from_fd(fd: i32) -> Option<tokio::fs::File> {
    use std::os::fd::FromRawFd;
    if fd < 0 {
        return None;
    }
    // SAFETY: the app detached this descriptor and gives up its ownership with this call.
    Some(tokio::fs::File::from_std(unsafe {
        std::fs::File::from_raw_fd(fd)
    }))
}

#[cfg(not(unix))]
fn file_from_fd(_fd: i32) -> Option<tokio::fs::File> {
    None
}

/// The room the disk of `file` has left, `None` where it cannot be told.
#[cfg(unix)]
fn space_of(file: &tokio::fs::File) -> Space {
    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    Arc::new(move || {
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is open while the transfer holds the file; `st` is ours.
        if unsafe { libc::fstatvfs(fd, &mut st) } != 0 {
            return None;
        }
        Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
    })
}

#[cfg(not(unix))]
fn space_of(_file: &tokio::fs::File) -> Space {
    Arc::new(|| None)
}

impl Dialer {
    fn report(&self, transfer: u64, state: TransferState) {
        self.listener.on_transfer(transfer, state);
    }

    /// Makes a transfer cancellable from now on: before its task even starts, so a cancel
    /// that comes right behind the start is not lost.
    fn begin(&self, transfer: u64) -> Cancel {
        let cancel = Cancel::new();
        self.transfers
            .cancels
            .lock()
            .unwrap()
            .insert(transfer, cancel.clone());
        cancel
    }

    /// A transfer the phone starts: a file from `file`, or a text (no file, an empty body).
    async fn run_push<F: tokio::io::AsyncRead + Unpin>(
        self: Arc<Self>,
        session: Session,
        transfer: u64,
        head: FromPhone,
        body: F,
        cancel: Cancel,
    ) {
        self.report(transfer, TransferState::Waiting);
        let state = self.push_on(&session, transfer, &head, body, &cancel).await;
        self.transfers.cancels.lock().unwrap().remove(&transfer);
        self.report(transfer, state);
    }

    async fn push_on<F: tokio::io::AsyncRead + Unpin>(
        &self,
        session: &Session,
        transfer: u64,
        head: &FromPhone,
        body: F,
        cancel: &Cancel,
    ) -> TransferState {
        if !may_open(session.proto) {
            return TransferState::Failed {
                why: TransferAnswer::NotAllowed,
            };
        }
        // Waits while eight streams are open; a cancel in the meantime ends the wait.
        let permit = tokio::select! {
            p = session.slots.take() => p,
            _ = cancel.cancelled() => return TransferState::Cancelled,
        };
        let Ok((send, recv)) = session.conn.open_bi().await else {
            return TransferState::Failed {
                why: TransferAnswer::Failed,
            };
        };
        let state =
            transfer::push(send, recv, head, body, |s| self.report(transfer, s), cancel).await;
        drop(permit);
        state
    }

    /// Takes the streams a PC opens: only on this welcomed connection, at most eight open at
    /// once (a ninth waits for a free slot before its head is read). Each becomes a request
    /// for the app to answer.
    async fn accept_pc_streams(self: Arc<Self>, pc_id: String, session: Session) {
        while let Ok((send, recv)) = session.conn.accept_bi().await {
            tokio::spawn(Arc::clone(&self).take_pc_stream(
                pc_id.clone(),
                session.conn.clone(),
                session.slots.clone(),
                send,
                recv,
            ));
        }
    }

    async fn take_pc_stream(
        self: Arc<Self>,
        pc_id: String,
        conn: quinn::Connection,
        slots: Slots,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
    ) {
        let permit = slots.take().await;
        // A head that does not come ends this stream, not the ones behind it.
        let head = timeout(HEAD_WAIT, transfer::read_head::<FromPc>(&mut recv)).await;
        let Ok(Some(mut head)) = head else {
            transfer::reject_head(&mut send, &mut recv);
            return;
        };
        if is_media(&head) && !self.outbox.allows(&pc_id, |r| r.photos) {
            transfer::refuse(&mut send, &mut recv, TransferAnswer::NotAllowed).await;
            return;
        }
        if let FromPc::Camera { want, .. } = &mut head {
            // The app is only ever asked for what is within the limits.
            let Some(checked) = check_want(want.clone()) else {
                transfer::refuse(&mut send, &mut recv, TransferAnswer::Failed).await;
                return;
            };
            *want = checked;
        }
        if matches!(&head, FromPc::Screen { want, .. } | FromPc::Mirror { want, .. }
            if check_screen(*want).is_none())
        {
            transfer::refuse(&mut send, &mut recv, TransferAnswer::Failed).await;
            return;
        }
        // A Flex names a session, and its one text is a package name (SPEC-45 §4.6).
        let bad = match &head {
            FromPc::Flex { session, want, .. } => *session == 0 || check_flex(*want).is_none(),
            FromPc::FlexDo {
                act: FlexAct::Open { package },
                ..
            } => !is_package(package),
            _ => false,
        };
        if bad {
            transfer::refuse(&mut send, &mut recv, TransferAnswer::Failed).await;
            return;
        }
        if matches!(
            &head,
            FromPc::PcSound {
                sample_rate,
                channels,
                frame_ms,
                ..
            } if *sample_rate != AUDIO_SAMPLE_RATE
                || *channels != AUDIO_CHANNELS
                || *frame_ms != AUDIO_FRAME_MS
        ) {
            transfer::refuse(&mut send, &mut recv, TransferAnswer::Failed).await;
            return;
        }
        let request = self.transfers.next_request.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::unbounded_channel();
        self.transfers.requests.lock().unwrap().insert(request, tx);
        self.serve_request(pc_id, request, head, (send, recv), conn, permit, rx)
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn serve_request(
        &self,
        pc_id: String,
        request: u64,
        head: FromPc,
        (mut send, mut recv): (quinn::SendStream, quinn::RecvStream),
        conn: quinn::Connection,
        _permit: OwnedSemaphorePermit,
        mut replies: mpsc::UnboundedReceiver<Reply>,
    ) {
        let priority = stream_priority(&head);
        let _ = send.set_priority(priority);
        let size = match &head {
            FromPc::File { size, .. } => *size,
            _ => None,
        };
        let media = is_media(&head);
        let video = matches!(
            head,
            FromPc::Camera { .. }
                | FromPc::Screen { .. }
                | FromPc::Mirror { .. }
                | FromPc::Flex { .. }
        );
        let sound = matches!(head, FromPc::PcSound { .. });
        let phone_sound = matches!(&head, FromPc::PhoneSound { .. });
        // The streams that may take input: the phone's screen through the helper, and a Flex.
        let mirror = matches!(head, FromPc::Mirror { .. } | FromPc::Flex { .. });
        self.listener.on_pc_request(pc_id.clone(), request, head);
        let mut switched_off = false;
        let first = tokio::select! {
            r = replies.recv() => r,
            // The PC gave up: it stopped reading our side.
            _ = send.stopped() => None,
            _ = tokio::time::sleep(REQUEST_WAIT) => None,
            _ = self.outbox.photos_off(&pc_id), if media => {
                switched_off = true;
                None
            }
        };
        let cancel = Cancel::new();
        // The switch may have turned while the app was answering.
        let first = match first {
            Some(_) if media && !self.outbox.allows(&pc_id, |r| r.photos) => {
                Some(Reply::Not(TransferAnswer::NotAllowed))
            }
            first => first,
        };
        match first {
            None => {
                self.transfers.requests.lock().unwrap().remove(&request);
                self.listener.on_request_gone(request);
                if switched_off {
                    transfer::refuse(&mut send, &mut recv, TransferAnswer::NotAllowed).await;
                } else {
                    let _ = send.reset(quinn::VarInt::from_u32(1));
                    let _ = recv.stop(quinn::VarInt::from_u32(1));
                }
            }
            Some(Reply::Not(why)) => {
                transfer::refuse(&mut send, &mut recv, why).await;
            }
            Some(Reply::Bytes { bytes, mime }) => {
                let answer = TransferAnswer::Bytes {
                    size: Some(bytes.len() as u64),
                    mime,
                };
                let body = Some(std::io::Cursor::new(bytes));
                let serving =
                    transfer::serve_with_priority(send, &answer, body, |_| {}, &cancel, priority);
                self.while_allowed(&pc_id, media, &cancel, serving).await;
            }
            // The app's pipe: framed pictures until the camera or the screen stops.
            Some(Reply::File { file, mime, .. }) if video => {
                let behind = || self.listener.on_video_behind(request);
                // Only a mirror can be controlled, and only when the app says so.
                let control = mirror && mime == video::CONTROL_MIME;
                let input = |input| self.listener.on_screen_input(request, input);
                let served = video::serve_video(send, recv, file, &mime, behind, control, input);
                if served.await != VideoEnd::Ended {
                    self.listener.on_video_lost(request);
                }
            }
            Some(Reply::Sound { player }) if sound => {
                serve_sound(send, recv, player).await;
            }
            // Sound for a request that did not ask for it.
            Some(Reply::Sound { .. }) => {
                transfer::refuse(&mut send, &mut recv, TransferAnswer::Failed).await;
            }
            Some(Reply::File { file, size, mime }) => {
                let answer = TransferAnswer::Bytes { size, mime };
                let datagrams = phone_sound
                    && conn
                        .max_datagram_size()
                        .is_some_and(|m| m >= PHONE_SOUND_DATAGRAM_BYTES);
                let serving = async {
                    if datagrams {
                        serve_phone_sound_datagrams(send, file, &conn, &cancel).await
                    } else {
                        transfer::serve_with_priority(
                            send,
                            &answer,
                            Some(file),
                            |_| {},
                            &cancel,
                            priority,
                        )
                        .await
                    }
                };
                self.while_allowed(&pc_id, media, &cancel, serving).await;
            }
            Some(Reply::List { version, items }) => {
                let serving = transfer::serve_list(send, version, items);
                self.while_allowed(&pc_id, media, &cancel, serving).await;
            }
            Some(Reply::Accept { file }) => {
                let space = space_of(&file);
                let state = transfer::pull(&mut recv, file, size, &space, |_| {}, &cancel).await;
                self.listener
                    .on_file_copied(request, state == TransferState::Saved);
                // The app makes the file permanent, then tells us; only then is the PC told.
                let state = match state {
                    TransferState::Saved => {
                        let saved = timeout(CONFIRM_WAIT, async {
                            while let Some(r) = replies.recv().await {
                                if let Reply::Confirm { saved } = r {
                                    return saved;
                                }
                            }
                            false
                        })
                        .await
                        .unwrap_or(false);
                        if saved {
                            TransferState::Saved
                        } else {
                            TransferState::Failed {
                                why: TransferAnswer::Failed,
                            }
                        }
                    }
                    other => other,
                };
                transfer::conclude(&mut send, &state).await;
                let _ = timeout(REFUSAL_WAIT_FOR_PEER, send.stopped()).await;
            }
            Some(Reply::Confirm { .. }) => {}
        }
        self.transfers.requests.lock().unwrap().remove(&request);
    }

    /// Runs `serving`; for media, cancels it as soon as photos go off for this PC. A list
    /// takes no cancel, so it is dropped instead: the PC refuses a short one.
    async fn while_allowed<T>(
        &self,
        pc_id: &str,
        media: bool,
        cancel: &Cancel,
        serving: impl std::future::Future<Output = T>,
    ) {
        tokio::pin!(serving);
        tokio::select! {
            biased;
            _ = self.outbox.photos_off(pc_id), if media => {
                cancel.cancel();
                let _ = timeout(CLOSE_TIMEOUT, serving).await;
            }
            _ = &mut serving => {}
        }
    }

    fn reply(&self, request: u64, reply: Reply) {
        if let Some(tx) = self.transfers.requests.lock().unwrap().get(&request) {
            let _ = tx.send(reply);
        }
    }
}

/// How long a concluded answer waits to be read before the stream is let go.
const REFUSAL_WAIT_FOR_PEER: Duration = Duration::from_secs(5);

/// The phone's links to all its paired PCs. Blocking methods must not be called from an
/// async runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct PhoneLink {
    /// `None` after `shutdown`.
    runtime: Mutex<Option<Runtime>>,
    dialer: Arc<Dialer>,
    pcs: Pcs,
    /// PCs removed while unreachable; each is dialled only to be told.
    pending: Mutex<HashMap<String, AbortOnDrop>>,
    nudge: watch::Sender<u64>,
}

impl PhoneLink {
    fn handle(&self) -> Option<tokio::runtime::Handle> {
        self.runtime
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.handle().clone())
    }

    /// `send_file` once the descriptor is a file: what the tests drive on every platform.
    fn start_file(
        &self,
        pc_id: String,
        transfer: u64,
        head: FromPhone,
        file: Option<tokio::fs::File>,
    ) {
        let fail = |why| self.dialer.report(transfer, TransferState::Failed { why });
        // A head that is not a file is wrong whatever the state of the link.
        if !matches!(head, FromPhone::File { .. }) {
            return fail(TransferAnswer::NotAllowed);
        }
        // No PC, no descriptor or a closed link: it can be tried again.
        let (Some(handle), Some(session), Some(file)) =
            (self.handle(), self.session_of(&pc_id), file)
        else {
            return fail(TransferAnswer::Failed);
        };
        let cancel = self.dialer.begin(transfer);
        handle.spawn(Arc::clone(&self.dialer).run_push(session, transfer, head, file, cancel));
    }

    fn answer_file_from(
        &self,
        request: u64,
        file: Option<tokio::fs::File>,
        size: Option<u64>,
        mime: String,
    ) {
        let reply = match file {
            Some(file) => Reply::File { file, size, mime },
            None => Reply::Not(TransferAnswer::Failed),
        };
        self.dialer.reply(request, reply);
    }

    fn accept_file_from(&self, request: u64, file: Option<tokio::fs::File>) {
        let reply = match file {
            Some(file) => Reply::Accept { file },
            None => Reply::Not(TransferAnswer::Failed),
        };
        self.dialer.reply(request, reply);
    }

    fn session_of(&self, pc_id: &str) -> Option<Session> {
        self.pcs
            .lock()
            .unwrap()
            .get(pc_id)
            .and_then(|l| l.session.lock().unwrap().clone())
    }

    fn spawn_loop(&self, handle: &tokio::runtime::Handle, target: PcTarget) -> PcLoop {
        let session = Arc::new(Mutex::new(None));
        let target = Arc::new(Mutex::new(target));
        let waiting = Arc::new(Waiting {
            offline: AtomicBool::new(true),
            ..Waiting::default()
        });
        let task = handle.spawn(Arc::clone(&self.dialer).keep_linked(
            target.clone(),
            session.clone(),
            waiting.clone(),
            self.nudge.subscribe(),
        ));
        PcLoop {
            waiting,
            target,
            task,
            session,
        }
    }

    #[cfg(test)]
    pub(crate) fn beacon_wait(&self, pc_id: &str) -> Duration {
        let pcs = self.pcs.lock().unwrap();
        let wait = pcs[pc_id].waiting.throttle.lock().unwrap().wait();
        wait
    }

    /// Where the PCs' beacons arrive (tests).
    pub fn set_beacon_port(&self, port: u16) {
        self.dialer.lan.port.store(port, Ordering::SeqCst);
        self.dialer.lan.poke();
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl PhoneLink {
    #[cfg_attr(feature = "ffi", uniffi::constructor)]
    pub fn new(
        cert_der: Vec<u8>,
        key_der: Vec<u8>,
        device_name: String,
        app_version_code: u32,
        app_version_name: String,
        listener: Box<dyn LinkListener>,
    ) -> Arc<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("link runtime");
        let pcs = Pcs::default();
        let dialer = Arc::new(Dialer {
            cert: cert_der,
            key: key_der,
            device_name,
            app: AppVersion {
                code: app_version_code,
                name: app_version_name,
            },
            listener,
            outbox: Outbox::default(),
            endpoint: Mutex::new(None),
            transfers: Transfers::default(),
            lan: Lan::default(),
        });
        runtime.spawn(Arc::clone(&dialer).listen_for_pcs(pcs.clone()));
        Arc::new(Self {
            runtime: Mutex::new(Some(runtime)),
            dialer,
            pcs,
            pending: Mutex::default(),
            nudge: watch::channel(0).0,
        })
    }

    /// Blocking. Returns the target with the id and name the PC reported; add it with `set_pcs`.
    pub fn pair(&self, target: PcTarget, proof: PairProof) -> Result<PcTarget, LinkError> {
        let handle = self.handle().ok_or_else(|| unreachable_err("shut down"))?;
        // A leftover removal must not undo the pairing being made.
        self.pending.lock().unwrap().remove(&target.pc_id);
        let proof = match proof {
            PairProof::Pin { pin } => PairingProof::Pin { pin },
            PairProof::QrToken { token } => PairingProof::QrToken { token },
        };
        handle.block_on(async {
            let welcomed = self.dialer.hello(&target, Some(proof)).await?;
            welcomed.session.conn.close(0u32.into(), b"paired");
            Ok(welcomed.target)
        })
    }

    /// Replace the set of PCs; each gets its own reconnect loop. A live link to the same
    /// certificate is kept when only its address or name changed.
    pub fn set_pcs(&self, pcs: Vec<PcTarget>) {
        let Some(handle) = self.handle() else { return };
        let mut pending = self.pending.lock().unwrap();
        for target in &pcs {
            pending.remove(&target.pc_id);
        }
        drop(pending);
        let mut current = self.pcs.lock().unwrap();
        let mut next = HashMap::new();
        for target in pcs {
            let kept = current.remove(&target.pc_id).filter(|l| {
                let mut old = l.target.lock().unwrap();
                if l.task.is_finished() {
                    return false;
                }
                let live =
                    old.fingerprint == target.fingerprint && l.session.lock().unwrap().is_some();
                if live {
                    *old = target.clone();
                }
                live || *old == target
            });
            let pc_loop = kept.unwrap_or_else(|| self.spawn_loop(&handle, target.clone()));
            next.insert(target.pc_id, pc_loop);
        }
        // Whatever was left over is dropped, which stops it.
        *current = next;
        drop(current);
        self.dialer.lan.poke();
    }

    /// Retry every offline PC now (network change, screen on).
    pub fn nudge(&self) {
        self.nudge.send_modify(|n| *n += 1);
    }

    /// Blocking (up to 2 s). Tells an online PC to forget this phone, then drops it.
    /// `false` when the PC could not be told: keep it and pass it to `set_pending_unpairs`.
    pub fn unpair(&self, pc_id: String) -> bool {
        let Some(pc_loop) = self.pcs.lock().unwrap().remove(&pc_id) else {
            return false;
        };
        self.dialer.lan.poke();
        let session = pc_loop.session.lock().unwrap().clone();
        let (Some(handle), Some(session)) = (self.handle(), session) else {
            return false;
        };
        // Stop the loop first so the PC's close is not reported or retried.
        pc_loop.task.abort();
        handle.block_on(send_unpair(&session))
    }

    /// Replace the PCs still to be told about their removal. Each is dialled until it has
    /// been told, then reported as `Removed`; a PC that is paired (`set_pcs`) is skipped.
    /// The caller stores the list and drops entries after 30 days.
    pub fn set_pending_unpairs(&self, pcs: Vec<PcTarget>) {
        let Some(handle) = self.handle() else { return };
        let paired = self.pcs.lock().unwrap();
        let mut pending = self.pending.lock().unwrap();
        let mut next = HashMap::new();
        for target in pcs {
            if paired.contains_key(&target.pc_id) {
                continue;
            }
            let id = target.pc_id.clone();
            let kept = pending.remove(&id).filter(|t| !t.0.is_finished());
            let task =
                kept.unwrap_or_else(|| {
                    AbortOnDrop(handle.spawn(
                        Arc::clone(&self.dialer).deliver_unpair(target, self.nudge.subscribe()),
                    ))
                });
            next.insert(id, task);
        }
        *pending = next;
    }

    /// Send to every online PC, and to each PC again when it reconnects. Never blocks.
    pub fn send_overview(&self, ov: PhoneOverviewWire) {
        self.dialer.outbox.overview.send_replace(Some(ov));
    }

    /// Whether Do Not Disturb is on. Like `set_forwarding_apps`: an unchanged state is not
    /// sent again to a PC that has it.
    pub fn set_dnd_state(&self, state: DndWire) {
        let state = Some(state);
        self.dialer.outbox.dnd.send_if_modified(|current| {
            let changed = *current != state;
            if changed {
                *current = state;
            }
            changed
        });
    }

    /// Like `send_overview`.
    pub fn send_debug_state(&self, state: DebugStateWire) {
        self.dialer.outbox.debug.send_replace(Some(state));
    }

    /// The phone's active notifications, capped. Like `send_overview`, but an unchanged
    /// set is not sent again to a PC that has it.
    pub fn set_notifications(&self, items: Vec<NotifWire>) {
        let items = Some(cap_snapshot(items));
        self.dialer
            .outbox
            .notifications
            .send_if_modified(|current| {
                let changed = *current != items;
                if changed {
                    *current = items;
                }
                changed
            });
    }

    /// Every app and whether it is forwarded, capped. Like `set_notifications`: an unchanged
    /// list is not sent again to a PC that has it.
    pub fn set_forwarding_apps(&self, apps: Vec<ForwardingAppWire>) {
        let apps = Some(cap_apps(apps));
        self.dialer.outbox.forwarding.send_if_modified(|current| {
            let changed = *current != apps;
            if changed {
                *current = apps;
            }
            changed
        });
    }

    /// The phone's Money settings, capped. Like `set_notifications`: an unchanged set is not
    /// sent again to a PC that has it.
    pub fn set_money_config(&self, cfg: MoneyConfigWire) {
        let cfg = Some(cap_money_config(cfg));
        self.dialer.outbox.money_config.send_if_modified(|current| {
            let changed = *current != cfg;
            if changed {
                *current = cfg;
            }
            changed
        });
    }

    /// Answer `on_money_since`. Dropped if that PC is no longer connected; it asks again
    /// when it reconnects. Never blocks.
    pub fn send_money_batch(&self, pc_id: String, batch: MoneyBatch) {
        let session = self
            .pcs
            .lock()
            .unwrap()
            .get(&pc_id)
            .and_then(|l| l.session.lock().unwrap().clone());
        let (Some(handle), Some(session)) = (self.handle(), session) else {
            return;
        };
        let dialer = Arc::clone(&self.dialer);
        let msg = PhoneMsg::MoneyBatch {
            epoch: batch.epoch,
            from: batch.from,
            items: batch.items,
            up_to: batch.up_to,
            more: batch.more,
            removed: batch.removed,
        };
        handle.spawn(async move {
            let mut send = session.send.lock().await;
            if dialer.outbox.allows(&pc_id, |r| r.money) {
                let _ = write_frame(&mut *send, &msg).await;
            }
        });
    }

    /// What each PC is sent; replaces what was said before. A PC that is not named, and
    /// every PC before the first call, is sent no notifications, Money or photos.
    pub fn set_sharing(&self, sharing: Vec<PcSharing>) {
        let sharing = Some(
            sharing
                .into_iter()
                .map(|p| (p.pc_id.clone(), p))
                .collect::<HashMap<_, _>>(),
        );
        self.dialer.outbox.rules.send_if_modified(|current| {
            let changed = current.sharing != sharing;
            if changed {
                current.sharing = sharing;
            }
            changed
        });
    }

    /// The notification history the phone asks of its PCs (`DataRulesWire::history_days`).
    pub fn set_history_days(&self, days: Option<u16>) {
        self.dialer.outbox.rules.send_if_modified(|current| {
            let changed = current.history_days != days;
            current.history_days = days;
            changed
        });
    }

    /// The PCs that may control the phone, whether the helper runs, whether this build can do
    /// Flex through it, and whether this phone can send its sound and its microphone, for what
    /// those PCs show (SPEC-45, SPEC-50, SPEC-51).
    pub fn set_control(
        &self,
        pc_ids: Vec<String>,
        helper: bool,
        flex: bool,
        sound: bool,
        mic: bool,
    ) {
        let control = Some((
            pc_ids.into_iter().collect::<HashSet<_>>(),
            helper,
            flex,
            sound,
            mic,
        ));
        self.dialer.outbox.control.send_if_modified(|current| {
            let changed = *current != control;
            if changed {
                *current = control;
            }
            changed
        });
    }

    /// The PCs that may change settings. Each online PC is told its own right; before the
    /// first call nothing is sent.
    pub fn set_managers(&self, pc_ids: Vec<String>) {
        let managers = Some(pc_ids.into_iter().collect::<HashSet<_>>());
        self.dialer.outbox.managers.send_if_modified(|current| {
            let changed = *current != managers;
            if changed {
                *current = managers;
            }
            changed
        });
    }

    /// Answer `on_dismiss` or `on_reply`. Dropped if that PC is no longer connected.
    /// Never blocks.
    pub fn send_action_result(&self, pc_id: String, id: u32, result: ActionResult) {
        let session = self
            .pcs
            .lock()
            .unwrap()
            .get(&pc_id)
            .and_then(|l| l.session.lock().unwrap().clone());
        let (Some(handle), Some(session)) = (self.handle(), session) else {
            return;
        };
        handle.spawn(async move { send_result(&session, id, result).await });
    }

    /// Send a file to a PC. `fd` is a detached descriptor open for reading: Rust owns it from
    /// this call on and closes it in every case. Progress and the end come through
    /// `on_transfer`; a `size` of `None` means the length is not known beforehand.
    pub fn send_file(&self, pc_id: String, transfer: u64, head: FromPhone, fd: i32) {
        // Taken first, so it is closed on every path.
        self.start_file(pc_id, transfer, head, file_from_fd(fd));
    }

    /// Send a text (the clipboard) to a PC, at most `MAX_TEXT_BYTES`.
    pub fn send_text(&self, pc_id: String, transfer: u64, text: String, sensitive: bool) {
        let session = self.session_of(&pc_id);
        let (Some(handle), Some(session)) = (self.handle(), session) else {
            return self.dialer.report(
                transfer,
                TransferState::Failed {
                    why: TransferAnswer::Failed,
                },
            );
        };
        if text.len() > MAX_TEXT_BYTES {
            return self.dialer.report(
                transfer,
                TransferState::Failed {
                    why: TransferAnswer::NotAllowed,
                },
            );
        }
        let cancel = self.dialer.begin(transfer);
        handle.spawn(Arc::clone(&self.dialer).run_push(
            session,
            transfer,
            FromPhone::Text { text, sensitive },
            tokio::io::empty(),
            cancel,
        ));
    }

    /// Whether `pc_id` is connected and speaks the transfer version. Ask again on every
    /// state change of that PC and only while it is `Online`.
    pub fn can_transfer(&self, pc_id: String) -> bool {
        self.session_of(&pc_id).is_some_and(|s| may_open(s.proto))
    }

    /// The connected address and pinned certificate fingerprint of `pc_id` if online, else
    /// `None` (SPEC-52).
    pub fn direct_peer(&self, pc_id: String) -> Option<DirectPeer> {
        let pcs = self.pcs.lock().unwrap();
        let pc = pcs.get(&pc_id)?;
        let fingerprint = pc.target.lock().unwrap().fingerprint.clone();
        let session = pc.session.lock().unwrap().clone()?;
        if session.conn.close_reason().is_some() {
            return None;
        }
        let ip = match session.conn.remote_address().ip() {
            std::net::IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .map(std::net::IpAddr::V4)
                .unwrap_or(std::net::IpAddr::V6(v6)),
            v4 => v4,
        };
        Some(DirectPeer {
            host: ip.to_string(),
            fingerprint,
        })
    }

    /// Stop a transfer the phone started. Nothing happens when it has ended already.
    pub fn cancel_transfer(&self, transfer: u64) {
        if let Some(c) = self.dialer.transfers.cancels.lock().unwrap().get(&transfer) {
            c.cancel();
        }
    }

    /// Answer `on_pc_request` for an original (`MediaOriginal`): `fd` is open for reading and
    /// is closed by Rust in every case. `size` is `None` for a pipe.
    pub fn answer_file(&self, request: u64, fd: i32, size: Option<u64>, mime: String) {
        self.answer_file_from(request, file_from_fd(fd), size, mime);
    }

    /// Answer a thumbnail or icon request with its bytes.
    pub fn answer_bytes(&self, request: u64, bytes: Vec<u8>, mime: String) {
        self.dialer.reply(request, Reply::Bytes { bytes, mime });
    }

    /// Answer `MediaList` with the current `version` and all items. When the version equals
    /// the PC's `known`, call `answer_not(Unchanged)` instead.
    pub fn answer_list(&self, request: u64, version: String, items: Vec<MediaItemWire>) {
        self.dialer.reply(request, Reply::List { version, items });
    }

    /// Answer `FromPc::Cameras`. A camera request (`FromPc::Camera`) is answered with
    /// `answer_file`: the read end of the pipe the encoder writes packets into.
    pub fn answer_cameras(&self, request: u64, cameras: Vec<CameraWire>) {
        // Strings, numbers and booleans: this cannot fail.
        let bytes = serde_json::to_vec(&cap_cameras(cameras)).unwrap_or_default();
        self.answer_bytes(request, bytes, "application/json".into());
    }

    /// Answer `FromPc::PcSound`: streams incoming PCM frames into `player`.
    pub fn answer_sound(&self, request: u64, player: Arc<PcSoundPlayer>) {
        self.dialer.reply(request, Reply::Sound { player });
    }

    /// Refuse or end a request: `NotAllowed`, `Gone`, `Unchanged`, `NoSpace` or `Failed`.
    pub fn answer_not(&self, request: u64, why: TransferAnswer) {
        self.dialer.reply(request, Reply::Not(why));
    }

    /// Take a file a PC wants to send (`FromPc::File`): `fd` is open for writing, ideally on a
    /// pending download. `on_file_copied` follows when the bytes are in.
    pub fn accept_file(&self, request: u64, fd: i32) {
        self.accept_file_from(request, file_from_fd(fd));
    }

    /// The app made the copied file permanent (or could not): now the PC is told.
    pub fn confirm_file(&self, request: u64, saved: bool) {
        self.dialer.reply(request, Reply::Confirm { saved });
    }

    /// What the PCs may browse of this phone's media; each online PC is told.
    pub fn set_media_access(&self, mode: MediaMode) {
        self.dialer.outbox.media.send_replace(Some(mode));
    }

    /// Turn `on_rtt` on while the UI is visible. Sends no traffic of its own.
    pub fn set_rtt_reporting(&self, on: bool) {
        self.dialer.outbox.rtt_reporting.send_replace(on);
    }

    /// Blocking. Listens for PC beacons, one entry per PC. Fed by the standing socket, so
    /// it works while that one is open.
    pub fn discover(&self, seconds: u32) -> Vec<PcBeaconInfo> {
        let Some(handle) = self.handle() else {
            return Vec::new();
        };
        handle.block_on(async {
            let lan = &self.dialer.lan;
            let mut heard = lan.heard.subscribe();
            let _listening = Discovering::new(lan);
            let deadline = Instant::now() + Duration::from_secs(seconds.into());
            let mut found: HashMap<String, PcBeaconInfo> = HashMap::new();
            loop {
                match tokio::time::timeout_at(deadline, heard.recv()).await {
                    Ok(Ok(b)) => {
                        found.insert(b.pc_id.clone(), b);
                    }
                    Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                    _ => break,
                }
            }
            found.into_values().collect()
        })
    }

    /// Blocking. The certificate fingerprint at an address; no frame is sent.
    pub fn fetch_fingerprint(&self, host: String, port: u16) -> Result<String, LinkError> {
        let handle = self.handle().ok_or_else(|| unreachable_err("shut down"))?;
        handle.block_on(async {
            let conn = self.dialer.handshake(&host, port).await?;
            let fp = peer_fingerprint(&conn);
            conn.close(0u32.into(), b"fingerprint only");
            fp.ok_or_else(|| protocol_err("no certificate"))
        })
    }

    /// New addresses for a PC, typically from a matching beacon; offline PCs retry at once.
    pub fn update_hosts(&self, pc_id: String, hosts: Vec<String>) {
        if let Some(pc_loop) = self.pcs.lock().unwrap().get(&pc_id) {
            pc_loop.target.lock().unwrap().hosts = hosts;
        }
        self.nudge();
    }

    pub fn shutdown(&self) {
        self.pcs.lock().unwrap().clear();
        self.pending.lock().unwrap().clear();
        let runtime = self.runtime.lock().unwrap().take();
        let endpoint = self.dialer.endpoint.lock().unwrap().take();
        let Some(runtime) = runtime else { return };
        // The runtime sends the QUIC close frames, so let it do that before it stops. On its
        // own thread: this may be called from an async context, and the caller need not wait.
        std::thread::spawn(move || {
            if let Some(endpoint) = endpoint {
                endpoint.close(0u32.into(), b"shutdown");
                runtime.block_on(async {
                    let _ = timeout(CLOSE_TIMEOUT, endpoint.wait_idle()).await;
                });
            }
        });
    }
}

impl Drop for PhoneLink {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod throttle_tests {
    use super::*;

    fn at(port: u16) -> (String, u16) {
        ("10.0.0.2".into(), port)
    }

    #[test]
    fn the_interval_doubles_to_a_minute_and_comes_back() {
        let start = Instant::now();
        let mut t = Throttle::default();
        assert!(t.start(start, &at(1)));
        let mut waits = vec![t.wait().as_secs()];
        for _ in 0..5 {
            t.failed(at(1));
            waits.push(t.wait().as_secs());
        }
        assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
        assert!(!t.start(start + Duration::from_secs(59), &at(1)));
        assert!(t.start(start + Duration::from_secs(60), &at(1)));

        // A nudge or a session.
        t.reset();
        assert_eq!(t.wait(), Duration::from_secs(5));

        // Another address or port than the last failed one, still not within 5 s.
        t.failed(at(1));
        t.failed(at(1));
        let later = start + Duration::from_secs(61);
        assert!(!t.start(later, &at(2)));
        assert_eq!(t.wait(), Duration::from_secs(5));
        assert!(t.start(start + Duration::from_secs(65), &at(2)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dnd::DndWire;
    use crate::money::wire::{MoneyRecord, MAX_BATCH_ITEMS};
    use crate::phone::{DataRulesWire, QrPayload, PHONE_LINK_PORT};
    use crate::settings::ForwardingAppWire;
    use crate::video::{CameraWant, ScreenWant};

    #[derive(Debug, PartialEq)]
    enum Asked {
        Dismiss(String, u32, String),
        Reply(String, u32, String, usize),
        SetForwarding(String, u32, String, bool),
        SetDnd(String, u32, bool, bool),
        MoneySince(String, Option<String>, u64),
        SetMoneySources(String, u32, String, usize),
        CorrectMoney(String, u32, MoneyOp),
        AddMoney(String, u32, usize),
        Transfer(u64, TransferState),
        PcRequest(String, u64, FromPc),
        Copied(u64, bool),
        Gone(u64),
        Behind(u64),
        Lost(u64),
        Input(u64, ScreenInput),
    }

    struct Actions(std::sync::mpsc::Sender<Asked>);

    impl LinkListener for Actions {
        fn on_state(&self, _: String, _: LinkState) {}
        fn on_address(&self, _: String, _: String, _: u16) {}
        fn on_note(&self, _: String) {}
        fn on_rtt(&self, _: String, _: u32) {}
        fn on_adb_presence(&self, _: String, _: Option<AdbTransport>) {}
        fn on_watch(&self, _: String, _: bool) {}
        fn on_dismiss(&self, pc_id: String, id: u32, key: String) {
            let _ = self.0.send(Asked::Dismiss(pc_id, id, key));
        }
        fn on_reply(&self, pc_id: String, id: u32, key: String, text: String) {
            let _ = self
                .0
                .send(Asked::Reply(pc_id, id, key, text.chars().count()));
        }
        fn on_set_dnd(&self, pc_id: String, id: u32, on: bool, ask_user: bool) {
            let _ = self.0.send(Asked::SetDnd(pc_id, id, on, ask_user));
        }
        fn on_set_forwarding(&self, pc_id: String, id: u32, package: String, forwarded: bool) {
            let _ = self
                .0
                .send(Asked::SetForwarding(pc_id, id, package, forwarded));
        }
        fn on_money_since(&self, pc_id: String, epoch: Option<String>, seq: u64) {
            let _ = self.0.send(Asked::MoneySince(pc_id, epoch, seq));
        }
        fn on_set_money_sources(
            &self,
            pc_id: String,
            id: u32,
            package: String,
            sources: Vec<MoneySourceConfig>,
        ) {
            let _ = self
                .0
                .send(Asked::SetMoneySources(pc_id, id, package, sources.len()));
        }
        fn on_transfer(&self, transfer: u64, state: TransferState) {
            let _ = self.0.send(Asked::Transfer(transfer, state));
        }
        fn on_pc_request(&self, pc_id: String, request: u64, what: FromPc) {
            let _ = self.0.send(Asked::PcRequest(pc_id, request, what));
        }
        fn on_file_copied(&self, request: u64, complete: bool) {
            let _ = self.0.send(Asked::Copied(request, complete));
        }
        fn on_request_gone(&self, request: u64) {
            let _ = self.0.send(Asked::Gone(request));
        }
        fn on_video_behind(&self, request: u64) {
            let _ = self.0.send(Asked::Behind(request));
        }
        fn on_video_lost(&self, request: u64) {
            let _ = self.0.send(Asked::Lost(request));
        }
        fn on_screen_input(&self, request: u64, input: ScreenInput) {
            let _ = self.0.send(Asked::Input(request, input));
        }
        fn on_correct_money(&self, pc_id: String, id: u32, op: MoneyOp) {
            let _ = self.0.send(Asked::CorrectMoney(pc_id, id, op));
        }
        fn on_add_money(&self, pc_id: String, id: u32, records: Vec<MoneyRecord>) {
            let _ = self.0.send(Asked::AddMoney(pc_id, id, records.len()));
        }
    }

    fn pc_endpoint(rt: &tokio::runtime::Runtime) -> (Identity, quinn::Endpoint) {
        let pc = Identity::generate().unwrap();
        let _guard = rt.enter();
        let any = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let endpoint =
            quinn::Endpoint::server(crate::tls::server_config(&pc).unwrap(), any).unwrap();
        (pc, endpoint)
    }

    /// A PC endpoint whose transport parameters advertise no QUIC datagrams.
    fn pc_endpoint_without_datagrams(rt: &tokio::runtime::Runtime) -> (Identity, quinn::Endpoint) {
        let pc = Identity::generate().unwrap();
        let _guard = rt.enter();
        let mut cfg = crate::tls::server_config(&pc).unwrap();
        let mut t = quinn::TransportConfig::default();
        t.datagram_receive_buffer_size(None);
        cfg.transport_config(Arc::new(t));
        let any = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let endpoint = quinn::Endpoint::server(cfg, any).unwrap();
        (pc, endpoint)
    }

    /// A read end for the phone's pipe and its write end; the body becomes a `tokio::fs::File`.
    fn pipe_file() -> (tokio::fs::File, impl std::io::Write) {
        let (read, write) = std::io::pipe().unwrap();
        #[cfg(unix)]
        let read = std::fs::File::from(std::os::fd::OwnedFd::from(read));
        #[cfg(windows)]
        let read = std::fs::File::from(std::os::windows::io::OwnedHandle::from(read));
        (tokio::fs::File::from_std(read), write)
    }

    /// One server audio packet: flags (pts_us = 0) + size + PCM.
    fn raw_audio_body(pcm: &[u8]) -> Vec<u8> {
        let mut raw = Vec::new();
        raw.extend_from_slice(&crate::audio::RAW_CODEC_ID.to_be_bytes());
        raw.extend_from_slice(&0u64.to_be_bytes());
        raw.extend_from_slice(&(pcm.len() as u32).to_be_bytes());
        raw.extend_from_slice(pcm);
        raw
    }

    fn target_of(id: &str, pc: &Identity, endpoint: &quinn::Endpoint) -> PcTarget {
        PcTarget {
            pc_id: id.into(),
            name: id.into(),
            hosts: vec!["127.0.0.1".into()],
            port: endpoint.local_addr().unwrap().port(),
            fingerprint: fingerprint(&pc.cert),
        }
    }

    fn new_link() -> (Arc<PhoneLink>, std::sync::mpsc::Receiver<Asked>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let phone = Identity::generate().unwrap();
        let link = PhoneLink::new(
            phone.cert.to_vec(),
            phone.key,
            "Phone".into(),
            10302,
            "1.3.2".into(),
            Box::new(Actions(tx)),
        );
        (link, rx)
    }

    fn one_app(package: &str, forwarded: bool) -> ForwardingAppWire {
        ForwardingAppWire {
            package: package.into(),
            label: "App".into(),
            forwarded,
            launcher: false,
        }
    }

    /// `true` when nothing arrives within a short time.
    async fn silent(recv: &mut quinn::RecvStream) -> bool {
        timeout(
            Duration::from_millis(600),
            read_frame_skip_unknown::<_, PhoneMsg>(recv),
        )
        .await
        .is_err()
    }

    #[test]
    fn access_is_per_pc() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, _asked) = new_link();
        link.set_managers(vec!["a".into()]);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        let (_cb, _sb, mut rb) = rt.block_on(welcome(&eb));
        assert_eq!(
            rt.block_on(next(&mut ra)),
            PhoneMsg::Access { can_manage: true }
        );
        assert_eq!(
            rt.block_on(next(&mut rb)),
            PhoneMsg::Access { can_manage: false }
        );
        link.shutdown();
    }

    /// The `Control` a PC is told among what it is sent first, if any.
    fn told_control(
        rt: &tokio::runtime::Runtime,
        recv: &mut quinn::RecvStream,
    ) -> Option<PhoneMsg> {
        rt.block_on(async {
            loop {
                let next = read_frame_skip_unknown::<_, PhoneMsg>(recv);
                match timeout(Duration::from_millis(600), next).await {
                    Ok(Ok(Some(msg @ PhoneMsg::Control { .. }))) => return Some(msg),
                    Ok(Ok(Some(_))) => {}
                    _ => return None,
                }
            }
        })
    }

    #[test]
    fn control_is_told_per_pc_and_follows_each_change() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, _asked) = new_link();
        link.set_control(vec!["a".into()], false, true, false, false);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        let (_cb, _sb, mut rb) = rt.block_on(welcome(&eb));
        let control = |allowed, helper, sound, mic| {
            Some(PhoneMsg::Control {
                allowed,
                helper,
                flex: true,
                sound,
                mic,
            })
        };
        assert_eq!(
            told_control(&rt, &mut ra),
            control(true, false, false, false)
        );
        assert_eq!(
            told_control(&rt, &mut rb),
            control(false, false, false, false)
        );
        link.set_control(vec!["a".into()], true, true, true, true);
        assert_eq!(told_control(&rt, &mut ra), control(true, true, true, true));
        assert_eq!(told_control(&rt, &mut rb), control(false, true, true, true));
        link.set_control(Vec::new(), true, true, true, true);
        assert_eq!(told_control(&rt, &mut ra), control(false, true, true, true));
        // Nothing changed for the other one.
        assert_eq!(told_control(&rt, &mut rb), None);
        link.shutdown();
    }

    /// A protocol 14 PC is told of control, sound and Flex as before and nothing of the
    /// microphone (SPEC-51).
    #[test]
    fn a_pc_below_15_is_not_told_of_the_microphone() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, _asked) = new_link();
        link.set_control(vec!["a".into()], true, true, true, true);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        let (_cb, _sb, mut rb) = rt.block_on(welcome_as(&eb, MIRROR_PROTO));
        let told = |allowed, helper, sound, mic| {
            Some(PhoneMsg::Control {
                allowed,
                helper,
                flex: true,
                sound,
                mic,
            })
        };
        assert_eq!(told_control(&rt, &mut ra), told(true, true, true, true));
        assert_eq!(told_control(&rt, &mut rb), told(false, true, true, false));
        // And the wire to the protocol 14 PC carries no microphone field at all.
        assert_eq!(
            serde_json::to_string(&PhoneMsg::Control {
                allowed: true,
                helper: true,
                flex: true,
                sound: true,
                mic: false,
            })
            .unwrap(),
            r#"{"kind":"control","allowed":true,"helper":true,"flex":true,"sound":true}"#
        );
        link.shutdown();
    }

    #[test]
    fn a_pc_below_14_and_a_companion_without_the_helper_say_nothing_of_control() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, _asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        assert_eq!(told_control(&rt, &mut ra), None);
        link.set_control(vec!["b".into()], true, true, false, true);
        link.set_pcs(vec![target_of("b", &pb, &eb)]);
        let (_cb, _sb, mut rb) = rt.block_on(welcome_as(&eb, MIRROR_PROTO - 1));
        assert_eq!(told_control(&rt, &mut rb), None);
        link.shutdown();
    }

    #[test]
    fn a_non_flex_companion_tells_flex_false() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        link.set_control(vec!["a".into()], false, false, false, false);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        assert_eq!(
            told_control(&rt, &mut ra),
            Some(PhoneMsg::Control {
                allowed: true,
                helper: false,
                flex: false,
                sound: false,
                mic: false,
            })
        );
        link.shutdown();
    }

    /// A companion without the helper says nothing of control to a protocol 14 PC, while a
    /// protocol 15 PC still learns of the microphone only.
    #[test]
    fn a_non_helper_companion_says_nothing_of_control_to_a_protocol_14_pc() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, _asked) = new_link();
        link.set_control(Vec::new(), false, false, false, true);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome_as(&ea, MIRROR_PROTO));
        let (_cb, _sb, mut rb) = rt.block_on(welcome_as(&eb, PHONE_MIC_PROTO));
        assert_eq!(told_control(&rt, &mut ra), None);
        assert_eq!(
            told_control(&rt, &mut rb),
            Some(PhoneMsg::Control {
                allowed: false,
                helper: false,
                flex: false,
                sound: false,
                mic: true,
            })
        );
        link.shutdown();
    }

    #[test]
    fn live_audio_answers_use_realtime_stream_priority() {
        assert_eq!(
            stream_priority(&FromPc::PhoneSound {
                mirror: false,
                retry: false,
                direct: None,
            }),
            0
        );
        assert_eq!(stream_priority(&FromPc::PhoneMic { retry: false }), 0);
        assert_eq!(stream_priority(&FromPc::PhoneSoundEnd {}), -1);
    }

    #[test]
    fn phone_sound_uses_datagrams_when_the_pc_negotiates_them() {
        use std::io::Write;
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_pc_send, mut pc_recv) = rt.block_on(async {
            let (mut send, recv) = conn.open_bi().await.unwrap();
            write_frame(
                &mut send,
                &FromPc::PhoneSound {
                    mirror: false,
                    retry: false,
                    direct: None,
                },
            )
            .await
            .unwrap();
            (send, recv)
        });
        let (request, head) = pc_request(&asked);
        assert_eq!(
            head,
            FromPc::PhoneSound {
                mirror: false,
                retry: false,
                direct: None
            }
        );
        let pcm: Vec<u8> = (0..crate::audio::AUDIO_PACKET_BYTES)
            .map(|i| (i % 251) as u8)
            .collect();
        let raw = raw_audio_body(&pcm);
        let (body, mut writer) = pipe_file();
        writer.write_all(&raw).unwrap();
        writer.flush().unwrap();
        drop(writer);
        link.answer_file_from(request, Some(body), None, "audio/pcm".into());

        let answer = rt.block_on(transfer::read_answer(&mut pc_recv));
        assert_eq!(answer, Some(TransferAnswer::Ok));
        let (codec, session_id) = rt.block_on(async {
            let mut head = [0u8; 8];
            timeout(Duration::from_secs(3), pc_recv.read_exact(&mut head))
                .await
                .expect("header in time")
                .unwrap();
            (
                u32::from_be_bytes(head[..4].try_into().unwrap()),
                u32::from_be_bytes(head[4..].try_into().unwrap()),
            )
        });
        assert_eq!(codec, DGRAM_CODEC_ID);
        assert_ne!(session_id, 0);

        let datagram = rt.block_on(async {
            timeout(Duration::from_secs(3), conn.read_datagram())
                .await
                .expect("datagram in time")
                .unwrap()
        });
        let (got_session, seq, got_pcm) =
            crate::audio::decode_phone_sound_datagram(&datagram).unwrap();
        assert_eq!((got_session, seq), (session_id, 0));
        assert_eq!(got_pcm, pcm);

        // The stream stays open as the lifecycle channel and ends cleanly with the sound.
        let mut eof = [0u8; 1];
        let end =
            rt.block_on(async { timeout(Duration::from_secs(3), pc_recv.read(&mut eof)).await });
        assert!(matches!(end, Ok(Ok(None))), "clean stream end");
        link.shutdown();
    }

    #[test]
    fn phone_sound_falls_back_to_the_stream_when_datagrams_are_disabled() {
        use std::io::Write;
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint_without_datagrams(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_pc_send, mut pc_recv) = rt.block_on(async {
            let (mut send, recv) = conn.open_bi().await.unwrap();
            write_frame(
                &mut send,
                &FromPc::PhoneSound {
                    mirror: false,
                    retry: false,
                    direct: None,
                },
            )
            .await
            .unwrap();
            (send, recv)
        });
        let (request, _head) = pc_request(&asked);
        let pcm: Vec<u8> = (0..crate::audio::AUDIO_PACKET_BYTES)
            .map(|i| (i % 251) as u8)
            .collect();
        let raw = raw_audio_body(&pcm);
        let (body, mut writer) = pipe_file();
        writer.write_all(&raw).unwrap();
        writer.flush().unwrap();
        drop(writer);
        link.answer_file_from(request, Some(body), None, "audio/pcm".into());

        let answer = rt.block_on(transfer::read_answer(&mut pc_recv));
        assert_eq!(
            answer,
            Some(TransferAnswer::Bytes {
                size: None,
                mime: "audio/pcm".into()
            })
        );
        let got = rt.block_on(async {
            timeout(Duration::from_secs(3), pc_recv.read_to_end(4096))
                .await
                .expect("bytes in time")
                .unwrap()
        });
        assert_eq!(got, raw);
        link.shutdown();
    }

    /// Asks with `head`, answers with a pipe that stays open and `mime`, sends one input on the
    /// PC's half. The answer the PC got, and whether the app was told that input.
    fn input_through(head: FromPc, mime: &str) -> (TransferAnswer, bool) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (send, mut recv) = rt.block_on(async {
            let (mut send, recv) = conn.open_bi().await.unwrap();
            write_frame(&mut send, &head).await.unwrap();
            (send, recv)
        });
        let (request, _) = pc_request(&asked);
        let (read, write) = std::io::pipe().unwrap();
        #[cfg(unix)]
        let read = std::fs::File::from(std::os::fd::OwnedFd::from(read));
        #[cfg(windows)]
        let read = std::fs::File::from(std::os::windows::io::OwnedHandle::from(read));
        let read = tokio::fs::File::from_std(read);
        link.answer_file_from(request, Some(read), None, mime.into());
        let answer = rt.block_on(transfer::read_answer(&mut recv)).unwrap();
        let _guard = rt.enter();
        let receipts = video::Receipts::new(send);
        receipts.input(ScreenInput::Back { down: true });
        let told = std::iter::from_fn(|| asked.recv_timeout(Duration::from_secs(1)).ok())
            .any(|a| a == Asked::Input(request, ScreenInput::Back { down: true }));
        // Ends the source, so that no read is left waiting.
        drop(write);
        link.shutdown();
        (answer, told)
    }

    #[test]
    fn input_reaches_the_app_only_for_a_mirror_it_answered_with_control() {
        let answer = |mime: &str| TransferAnswer::Bytes {
            size: None,
            mime: mime.into(),
        };
        let control = video::CONTROL_MIME;
        assert_eq!(
            input_through(mirror(screen_want()), control),
            (answer(control), true)
        );
        let screen = FromPc::Screen {
            want: screen_want(),
            retry: false,
        };
        for (head, mime) in [(mirror(screen_want()), "video/h264"), (screen, control)] {
            assert_eq!(input_through(head, mime), (answer("video/h264"), false));
        }
    }

    fn flex(session: u32, width: u32) -> FromPc {
        FromPc::Flex {
            session,
            want: video::FlexWant {
                width,
                ..video::tests::flex_want()
            },
            retry: false,
            direct: None,
        }
    }

    #[test]
    fn input_reaches_the_app_for_a_flex_it_answered_with_control() {
        let answer = TransferAnswer::Bytes {
            size: None,
            mime: video::CONTROL_MIME.into(),
        };
        assert_eq!(
            input_through(flex(1, 1280), video::CONTROL_MIME),
            (answer, true)
        );
    }

    #[test]
    fn a_flex_outside_the_limits_never_reaches_the_app() {
        let open = |package: &str| FromPc::FlexDo {
            session: 1,
            act: FlexAct::Open {
                package: package.into(),
            },
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        for head in [flex(0, 1280), flex(1, 319), open("a;reboot"), open("")] {
            let answer = rt.block_on(async {
                let (mut send, mut recv) = conn.open_bi().await.unwrap();
                write_frame(&mut send, &head).await.unwrap();
                transfer::read_answer(&mut recv).await
            });
            assert_eq!(answer, Some(TransferAnswer::Failed), "{head:?}");
        }
        // The next one that is within them is the first the app hears of.
        rt.block_on(async {
            let (mut send, _recv) = conn.open_bi().await.unwrap();
            write_frame(&mut send, &open("com.example.app"))
                .await
                .unwrap();
            send
        });
        assert_eq!(pc_request(&asked).1, open("com.example.app"));
        link.shutdown();
    }

    #[test]
    fn hello_carries_the_app_version() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let hello = rt.block_on(async {
            let conn = ea.accept().await.unwrap().await.unwrap();
            let (_send, mut recv) = conn.accept_bi().await.unwrap();
            next(&mut recv).await
        });
        let PhoneMsg::Hello { app, .. } = hello else {
            panic!("{hello:?}");
        };
        assert_eq!(
            app,
            Some(AppVersion {
                code: 10302,
                name: "1.3.2".into()
            })
        );
        link.shutdown();
    }

    #[test]
    fn direct_peer_is_the_connected_address_and_pinned_fingerprint() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        assert!(link.direct_peer("a".into()).is_none());
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_conn, _s, _r) = rt.block_on(welcome(&ea));
        let peer = rt
            .block_on(async {
                timeout(Duration::from_secs(5), async {
                    loop {
                        if let Some(peer) = link.direct_peer("a".into()) {
                            return peer;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
            })
            .expect("the peer came online");
        assert_eq!(peer.host, "127.0.0.1");
        assert_eq!(peer.fingerprint, fingerprint(&pa.cert));
        assert!(link.direct_peer("b".into()).is_none());
        link.shutdown();
    }

    #[test]
    fn nothing_is_sent_before_set_managers() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        assert!(rt.block_on(silent(&mut ra)));
        link.shutdown();
    }

    #[test]
    fn access_change_reaches_only_the_changed_pc() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, _asked) = new_link();
        link.set_managers(vec!["a".into()]);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        let (_cb, _sb, mut rb) = rt.block_on(welcome(&eb));
        rt.block_on(next(&mut ra));
        rt.block_on(next(&mut rb));
        link.set_managers(vec!["a".into(), "b".into()]);
        assert_eq!(
            rt.block_on(next(&mut rb)),
            PhoneMsg::Access { can_manage: true }
        );
        assert!(rt.block_on(silent(&mut ra)));
        link.shutdown();
    }

    #[test]
    fn apps_and_access_are_resent_on_reconnect() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        link.set_forwarding_apps(vec![one_app("p.one", false)]);
        link.set_managers(vec!["a".into()]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let expect = |recv: &mut quinn::RecvStream| {
            let got = [rt.block_on(next(recv)), rt.block_on(next(recv))];
            assert!(
                got.contains(&PhoneMsg::Access { can_manage: true }),
                "{got:?}"
            );
            assert!(
                got.contains(&PhoneMsg::ForwardingApps {
                    apps: vec![one_app("p.one", false)]
                }),
                "{got:?}"
            );
        };
        let (conn, _send, mut recv) = rt.block_on(welcome(&ea));
        expect(&mut recv);
        conn.close(0u32.into(), b"test");
        link.nudge();
        let (_conn, _send, mut recv) = rt.block_on(async {
            tokio::select! {
                c = welcome(&ea) => c,
                _ = async { loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    link.nudge();
                } } => unreachable!(),
            }
        });
        expect(&mut recv);
        link.shutdown();
    }

    #[test]
    fn unchanged_apps_are_not_resent() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        link.set_forwarding_apps(vec![one_app("p.one", true)]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_c, _s, mut recv) = rt.block_on(welcome(&ea));
        rt.block_on(next(&mut recv));
        link.set_forwarding_apps(vec![one_app("p.one", true)]);
        assert!(rt.block_on(silent(&mut recv)));
        link.shutdown();
    }

    #[test]
    fn dnd_is_sent_on_connect_and_change_only() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        let state = |on| DndWire { on, can_set: true };
        link.set_dnd_state(state(false));
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _send, mut recv) = rt.block_on(welcome(&ea));
        assert_eq!(rt.block_on(next(&mut recv)), PhoneMsg::Dnd(state(false)));
        link.set_dnd_state(state(false));
        assert!(rt.block_on(silent(&mut recv)));
        link.set_dnd_state(state(true));
        assert_eq!(rt.block_on(next(&mut recv)), PhoneMsg::Dnd(state(true)));
        // A new session is told the current state again.
        conn.close(0u32.into(), b"test");
        link.nudge();
        let (_conn, _send, mut recv) = rt.block_on(async {
            tokio::select! {
                c = welcome(&ea) => c,
                _ = async { loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    link.nudge();
                } } => unreachable!(),
            }
        });
        assert_eq!(rt.block_on(next(&mut recv)), PhoneMsg::Dnd(state(true)));
        link.shutdown();
    }

    #[test]
    fn set_dnd_reaches_listener() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_c, mut send, _recv) = rt.block_on(welcome(&ea));
        rt.block_on(async {
            let ask = PhoneMsg::SetDnd {
                id: 3,
                on: false,
                ask_user: true,
            };
            write_frame(&mut send, &ask).await.unwrap();
        });
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            Asked::SetDnd("a".into(), 3, false, true)
        );
        link.shutdown();
    }

    #[test]
    fn set_forwarding_reaches_listener() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_c, mut send, mut recv) = rt.block_on(welcome(&ea));
        rt.block_on(async {
            let long = PhoneMsg::SetForwarding {
                id: 8,
                package: "p".repeat(257),
                forwarded: false,
            };
            write_frame(&mut send, &long).await.unwrap();
            let ok = PhoneMsg::SetForwarding {
                id: 9,
                package: "p.one".into(),
                forwarded: false,
            };
            write_frame(&mut send, &ok).await.unwrap();
        });
        // The over-long package is answered without the listener ever hearing of it.
        assert_eq!(
            rt.block_on(next(&mut recv)),
            PhoneMsg::ActionResult {
                id: 8,
                result: ActionResult::NotAllowed
            }
        );
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            Asked::SetForwarding("a".into(), 9, "p.one".into(), false)
        );
        assert!(asked.try_recv().is_err());
        link.shutdown();
    }

    fn source(id: &str) -> MoneySourceConfig {
        use crate::money::types::MoneySourceType;
        MoneySourceConfig {
            id: id.into(),
            source_type: MoneySourceType::Bank,
            rule_template: "generic_bank".into(),
            enabled: true,
            label: None,
        }
    }

    #[test]
    fn money_asks_reach_the_listener_within_limits() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_c, mut send, mut recv) = rt.block_on(welcome(&ea));
        assert_eq!(rt.block_on(next(&mut recv)), rules(true, true, true));
        rt.block_on(async {
            for msg in [
                PhoneMsg::MoneySince {
                    epoch: Some("e".into()),
                    seq: 4,
                },
                PhoneMsg::SetMoneySources {
                    id: 1,
                    package: "p.one".into(),
                    sources: (0..30).map(|i| source(&format!("s{i}"))).collect(),
                },
                PhoneMsg::SetMoneySources {
                    id: 2,
                    package: "p".repeat(257),
                    sources: vec![],
                },
                PhoneMsg::CorrectMoney {
                    id: 3,
                    op: MoneyOp::Classify {
                        tx: "t".repeat(513),
                        class: None,
                    },
                },
                PhoneMsg::CorrectMoney {
                    id: 4,
                    op: MoneyOp::Nickname {
                        sub_account: "sa_1".into(),
                        name: None,
                    },
                },
            ] {
                write_frame(&mut send, &msg).await.unwrap();
            }
        });
        let get = || asked.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(get(), Asked::MoneySince("a".into(), Some("e".into()), 4));
        // Sources from the PC are cut to the limit.
        assert_eq!(
            get(),
            Asked::SetMoneySources("a".into(), 1, "p.one".into(), 20)
        );
        // An over-long package and an over-long id never reach the listener.
        for id in [2, 3] {
            assert_eq!(
                rt.block_on(next(&mut recv)),
                PhoneMsg::ActionResult {
                    id,
                    result: ActionResult::NotAllowed
                }
            );
        }
        assert_eq!(
            get(),
            Asked::CorrectMoney(
                "a".into(),
                4,
                MoneyOp::Nickname {
                    sub_account: "sa_1".into(),
                    name: None
                }
            )
        );
        // Rows to add arrive whole or not at all.
        let big = |records| PhoneMsg::AddMoney { id: 6, records };
        rt.block_on(async {
            let two = vec![money_row("a"), money_row("b")];
            for msg in [
                PhoneMsg::AddMoney {
                    id: 5,
                    records: two,
                },
                big((0..=MAX_BATCH_ITEMS).map(|_| money_row("c")).collect()),
            ] {
                write_frame(&mut send, &msg).await.unwrap();
            }
        });
        assert_eq!(get(), Asked::AddMoney("a".into(), 5, 2));
        assert_eq!(
            rt.block_on(next(&mut recv)),
            PhoneMsg::ActionResult {
                id: 6,
                result: ActionResult::NotAllowed
            }
        );
        assert!(asked.try_recv().is_err());
        link.shutdown();
    }

    fn money_row(key: &str) -> MoneyRecord {
        MoneyRecord::Event(crate::money::types::LiabilityEvent {
            id: key.into(),
            dedupe_id: key.into(),
            hw_serial: String::new(),
            package: "p".into(),
            source_id: "s".into(),
            app_label: "A".into(),
            source_type: crate::money::types::MoneySourceType::Paylater,
            event_type: crate::money::types::LiabilityEventType::BillPaid,
            sub_account: None,
            status: crate::money::types::LiabilityEventStatus::UnmatchedNeedsReview,
            linked_tx_id: None,
            resolved_amount_minor: None,
            resolved_currency: None,
            scale: None,
            manual_locked: false,
            duplicate_of: None,
            timestamp_ms: 1,
            rule_id: "r".into(),
        })
    }

    #[test]
    fn rows_by_hand_pass_the_limits_with_real_ids_only() {
        use crate::money::manual::ManualTx;
        let put = |id: String| MoneyOp::Put {
            tx: ManualTx {
                id,
                direction: crate::money::types::TxDirection::Out,
                amount_minor: 1,
                currency: "IDR".into(),
                category: "x".repeat(65),
                note: Some("x".repeat(201)),
                timestamp_ms: 1,
            },
        };
        let remove = |tx: String| MoneyOp::Remove { tx };
        // Text is not cut here: the book refuses it, so nothing is silently changed.
        assert_eq!(cap_op(put("manual-1".into())), Some(put("manual-1".into())));
        assert_eq!(
            cap_op(remove("manual-1".into())),
            Some(remove("manual-1".into()))
        );
        for bad in [String::new(), "x".repeat(4000)] {
            assert_eq!(cap_op(put(bad.clone())), None);
            assert_eq!(cap_op(remove(bad)), None);
        }
    }

    #[test]
    fn a_batch_of_a_peer_cannot_grow_the_list_of_deleted_ids() {
        let mut removed: Vec<String> = (0..600).map(|n| format!("manual-{n}")).collect();
        removed.push("x".repeat(4000));
        let batch = crate::money::wire::cap_batch(MoneyBatch {
            epoch: "e".into(),
            from: 0,
            items: Vec::new(),
            up_to: 1,
            more: false,
            removed,
        });
        assert_eq!(batch.removed.len(), 500);
        assert_eq!(
            batch.removed.first().map(String::as_str),
            Some("manual-100")
        );
        assert_eq!(batch.removed.last().map(String::as_str), Some("manual-599"));
    }

    #[test]
    fn money_config_is_sent_on_connect_and_change_only() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        let cfg = |revision| MoneyConfigWire {
            revision,
            ..Default::default()
        };
        link.set_money_config(cfg(1));
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_conn, _send, mut recv) = rt.block_on(welcome(&ea));
        assert_eq!(rt.block_on(next(&mut recv)), rules(true, true, true));
        assert_eq!(rt.block_on(next(&mut recv)), PhoneMsg::MoneyConfig(cfg(1)));
        link.set_money_config(cfg(1));
        assert!(rt.block_on(silent(&mut recv)));
        link.set_money_config(cfg(2));
        assert_eq!(rt.block_on(next(&mut recv)), PhoneMsg::MoneyConfig(cfg(2)));
        link.shutdown();
    }

    #[test]
    fn a_money_batch_goes_to_the_pc_that_asked() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, _asked) = new_link();
        allow(&link, &["a", "b"]);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        assert_eq!(rt.block_on(next(&mut ra)), rules(true, true, true));
        let (_cb, _sb, mut rb) = rt.block_on(welcome(&eb));
        assert_eq!(rt.block_on(next(&mut rb)), rules(true, true, true));
        let batch = MoneyBatch {
            epoch: "e".into(),
            from: 3,
            items: vec![],
            up_to: 5,
            more: false,
            removed: vec!["manual-1".into()],
        };
        link.send_money_batch("a".into(), batch);
        assert_eq!(
            rt.block_on(next(&mut ra)),
            PhoneMsg::MoneyBatch {
                epoch: "e".into(),
                from: 3,
                items: vec![],
                up_to: 5,
                more: false,
                removed: vec!["manual-1".into()],
            }
        );
        assert!(rt.block_on(silent(&mut rb)));
        link.shutdown();
    }

    /// Accepts one phone connection and welcomes it.
    async fn welcome(
        endpoint: &quinn::Endpoint,
    ) -> (quinn::Connection, quinn::SendStream, quinn::RecvStream) {
        welcome_as(endpoint, PHONE_PROTO_VERSION).await
    }

    /// The same for a PC that speaks `proto`.
    async fn welcome_as(
        endpoint: &quinn::Endpoint,
        proto: u32,
    ) -> (quinn::Connection, quinn::SendStream, quinn::RecvStream) {
        let conn = endpoint.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = conn.accept_bi().await.unwrap();
        next(&mut recv).await;
        let msg = PhoneMsg::Welcome {
            proto,
            pc_id: "pc".into(),
            pc_name: "PC".into(),
        };
        write_frame(&mut send, &msg).await.unwrap();
        (conn, send, recv)
    }

    async fn next(recv: &mut quinn::RecvStream) -> PhoneMsg {
        timeout(Duration::from_secs(10), read_frame_skip_unknown(recv))
            .await
            .expect("a frame in time")
            .unwrap()
            .expect("an open stream")
    }

    fn sharing(pc_id: &str, notifications: bool, money: bool, photos: bool) -> PcSharing {
        PcSharing {
            pc_id: pc_id.into(),
            notifications,
            money,
            photos,
        }
    }

    /// Everything on for these PCs.
    fn allow(link: &PhoneLink, pc_ids: &[&str]) {
        link.set_sharing(
            pc_ids
                .iter()
                .map(|id| sharing(id, true, true, true))
                .collect(),
        );
    }

    fn rules(notifications: bool, money: bool, photos: bool) -> PhoneMsg {
        PhoneMsg::DataRules(DataRulesWire {
            notifications,
            money,
            photos,
            history_days: None,
        })
    }

    fn no_notifications() -> PhoneMsg {
        PhoneMsg::Notifications { items: Vec::new() }
    }

    fn media(mode: MediaMode) -> PhoneMsg {
        PhoneMsg::MediaAccess { mode }
    }

    fn note(key: &str) -> NotifWire {
        NotifWire {
            key: key.into(),
            package: "com.example.chat".into(),
            app_label: None,
            title: "T".into(),
            text: "B".into(),
            posted_ms: 1,
            when_ms: 0,
            shortcut: None,
            conversation_title: None,
            is_group: false,
            is_messaging: false,
            messages: Vec::new(),
            can_reply: true,
            clearable: true,
        }
    }

    fn money_cfg(revision: u64) -> MoneyConfigWire {
        MoneyConfigWire {
            revision,
            ..Default::default()
        }
    }

    fn a_batch() -> MoneyBatch {
        MoneyBatch {
            epoch: "e".into(),
            from: 0,
            items: vec![],
            up_to: 1,
            more: false,
            removed: Vec::new(),
        }
    }

    /// Everything that arrives until the link is quiet, in order.
    async fn drain(recv: &mut quinn::RecvStream) -> Vec<PhoneMsg> {
        let mut got = Vec::new();
        while let Ok(msg) = timeout(
            Duration::from_millis(600),
            read_frame_skip_unknown::<_, PhoneMsg>(recv),
        )
        .await
        {
            got.push(msg.unwrap().expect("an open stream"));
        }
        got
    }

    async fn say(send: &mut quinn::SendStream, msg: PhoneMsg) {
        write_frame(send, &msg).await.unwrap();
    }

    fn not_allowed(id: u32) -> PhoneMsg {
        PhoneMsg::ActionResult {
            id,
            result: ActionResult::NotAllowed,
        }
    }

    fn dismiss(id: u32) -> PhoneMsg {
        PhoneMsg::Dismiss {
            id,
            key: "k".into(),
        }
    }

    fn reply_to(id: u32) -> PhoneMsg {
        PhoneMsg::Reply {
            id,
            key: "k".into(),
            text: "t".into(),
        }
    }

    fn since() -> PhoneMsg {
        PhoneMsg::MoneySince {
            epoch: None,
            seq: 0,
        }
    }

    fn set_sources(id: u32) -> PhoneMsg {
        PhoneMsg::SetMoneySources {
            id,
            package: "p.one".into(),
            sources: vec![],
        }
    }

    fn correct(id: u32) -> PhoneMsg {
        PhoneMsg::CorrectMoney {
            id,
            op: MoneyOp::Nickname {
                sub_account: "sa_1".into(),
                name: None,
            },
        }
    }

    fn refused(rt: &tokio::runtime::Runtime, recv: &mut quinn::RecvStream) {
        assert_eq!(
            rt.block_on(transfer::read_answer(recv)),
            Some(TransferAnswer::NotAllowed)
        );
    }

    #[test]
    fn without_sharing_everything_is_off() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_notifications(vec![note("k")]);
        link.set_money_config(money_cfg(1));
        link.set_media_access(MediaMode::Limited);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, mut send, mut recv) = rt.block_on(welcome(&ea));
        // The app has not said anything yet: nothing leaves, requests are refused.
        assert!(rt.block_on(silent(&mut recv)));
        rt.block_on(say(&mut send, dismiss(1)));
        assert_eq!(rt.block_on(next(&mut recv)), not_allowed(1));
        let (_s, mut answer) = rt.block_on(ask(&conn, &thumb()));
        refused(&rt, &mut answer);
        // A PC the app does not name is told so, and gets nothing.
        allow(&link, &["other"]);
        assert_eq!(
            rt.block_on(drain(&mut recv)),
            [
                rules(false, false, false),
                no_notifications(),
                media(MediaMode::Off)
            ]
        );
        assert!(asked.try_recv().is_err());
        link.shutdown();
    }

    #[test]
    fn notifications_off_empties_the_pc_and_refuses_actions() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_notifications(vec![note("k")]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_c, mut send, mut recv) = rt.block_on(welcome(&ea));
        let set = |key: &str| PhoneMsg::Notifications {
            items: vec![note(key)],
        };
        assert_eq!(
            rt.block_on(drain(&mut recv)),
            [rules(true, true, true), set("k")]
        );
        link.set_sharing(vec![sharing("a", false, true, true)]);
        assert_eq!(
            rt.block_on(drain(&mut recv)),
            [rules(false, true, true), no_notifications()]
        );
        link.set_notifications(vec![note("later")]);
        assert!(rt.block_on(silent(&mut recv)));
        rt.block_on(say(&mut send, dismiss(1)));
        assert_eq!(rt.block_on(next(&mut recv)), not_allowed(1));
        rt.block_on(say(&mut send, reply_to(2)));
        assert_eq!(rt.block_on(next(&mut recv)), not_allowed(2));
        assert!(asked.try_recv().is_err());
        allow(&link, &["a"]);
        assert_eq!(
            rt.block_on(drain(&mut recv)),
            [rules(true, true, true), set("later")]
        );
        link.shutdown();
    }

    #[test]
    fn money_off_sends_and_accepts_nothing() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_sharing(vec![sharing("a", true, false, true)]);
        link.set_money_config(money_cfg(1));
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_c, mut send, mut recv) = rt.block_on(welcome(&ea));
        assert_eq!(rt.block_on(drain(&mut recv)), [rules(true, false, true)]);
        link.set_money_config(money_cfg(2));
        link.send_money_batch("a".into(), a_batch());
        assert!(rt.block_on(silent(&mut recv)));
        rt.block_on(say(&mut send, since()));
        rt.block_on(say(&mut send, set_sources(3)));
        assert_eq!(rt.block_on(next(&mut recv)), not_allowed(3));
        rt.block_on(say(&mut send, correct(4)));
        let add = PhoneMsg::AddMoney {
            id: 9,
            records: vec![money_row("a")],
        };
        rt.block_on(say(&mut send, add));
        assert_eq!(rt.block_on(next(&mut recv)), not_allowed(4));
        assert_eq!(rt.block_on(next(&mut recv)), not_allowed(9));
        assert!(asked.try_recv().is_err());
        allow(&link, &["a"]);
        assert_eq!(
            rt.block_on(drain(&mut recv)),
            [rules(true, true, true), PhoneMsg::MoneyConfig(money_cfg(2))]
        );
        rt.block_on(say(&mut send, since()));
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            Asked::MoneySince("a".into(), None, 0)
        );
        // Off again with an unchanged config, then on: the config is sent again.
        link.set_sharing(vec![sharing("a", true, false, true)]);
        assert_eq!(rt.block_on(drain(&mut recv)), [rules(true, false, true)]);
        allow(&link, &["a"]);
        assert_eq!(
            rt.block_on(drain(&mut recv)),
            [rules(true, true, true), PhoneMsg::MoneyConfig(money_cfg(2))]
        );
        link.shutdown();
    }

    #[test]
    fn photos_off_says_off_and_refuses_media_requests() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_sharing(vec![sharing("a", true, true, false)]);
        link.set_media_access(MediaMode::Limited);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, mut recv) = rt.block_on(welcome(&ea));
        assert_eq!(
            rt.block_on(drain(&mut recv)),
            [rules(true, true, false), media(MediaMode::Off)]
        );
        link.set_media_access(MediaMode::Chosen);
        assert!(rt.block_on(silent(&mut recv)));
        for head in [
            FromPc::MediaList { known: None },
            thumb(),
            FromPc::MediaOriginal { id: "m".into() },
        ] {
            let (_s, mut answer) = rt.block_on(ask(&conn, &head));
            refused(&rt, &mut answer);
        }
        assert!(asked.try_recv().is_err());
        // App icons are not photos.
        let icon = FromPc::AppIcon {
            package: "p.one".into(),
            max_px: 64,
        };
        let _open = rt.block_on(ask(&conn, &icon));
        assert_eq!(pc_request(&asked).1, icon);
        allow(&link, &["a"]);
        assert_eq!(
            rt.block_on(drain(&mut recv)),
            [rules(true, true, true), media(MediaMode::Chosen)]
        );
        link.shutdown();
    }

    #[test]
    fn photos_off_ends_a_request_that_is_under_way() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        let off = || link.set_sharing(vec![sharing("a", true, true, false)]);
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        // Not answered yet: refused at once, and the app is told to drop it.
        let (_send, mut recv) = rt.block_on(ask(&conn, &thumb()));
        let (request, _) = pc_request(&asked);
        off();
        refused(&rt, &mut recv);
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            Asked::Gone(request)
        );
        // Under way: the rest of the bytes never comes.
        allow(&link, &["a"]);
        let (_send, mut recv) = rt.block_on(ask(&conn, &FromPc::MediaOriginal { id: "m".into() }));
        let (request, _) = pc_request(&asked);
        let from = scratch("orig.bin");
        std::fs::write(&from, vec![6u8; 20_000_000]).unwrap();
        let file = tokio::fs::File::from_std(std::fs::File::open(&from).unwrap());
        link.answer_file_from(request, Some(file), Some(20_000_000), "video/mp4".into());
        rt.block_on(async { transfer::read_answer(&mut recv).await.unwrap() });
        off();
        let rest = rt.block_on(async { recv.read_to_end(usize::MAX).await });
        assert!(rest.is_err(), "the whole file was sent");
        link.shutdown();
    }

    #[test]
    fn one_pcs_choice_sends_nothing_to_another() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, _asked) = new_link();
        allow(&link, &["a", "b"]);
        link.set_notifications(vec![note("k")]);
        link.set_money_config(money_cfg(1));
        link.set_media_access(MediaMode::Limited);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (_ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        let (_cb, _sb, mut rb) = rt.block_on(welcome(&eb));
        rt.block_on(drain(&mut ra));
        rt.block_on(drain(&mut rb));
        link.set_sharing(vec![
            sharing("a", true, true, true),
            sharing("b", false, false, false),
        ]);
        assert_eq!(
            rt.block_on(drain(&mut rb)),
            [
                rules(false, false, false),
                no_notifications(),
                media(MediaMode::Off)
            ]
        );
        assert!(rt.block_on(silent(&mut ra)));
        link.shutdown();
    }

    #[test]
    fn data_rules_come_first_and_never_to_an_older_pc() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ((pa, ea), (pb, eb)) = (pc_endpoint(&rt), pc_endpoint(&rt));
        let (link, asked) = new_link();
        allow(&link, &["a", "b"]);
        link.set_history_days(Some(30));
        link.set_notifications(vec![note("k")]);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (ca, _sa, mut ra) = rt.block_on(welcome(&ea));
        let (_cb, mut sb, mut rb) = rt.block_on(welcome_as(&eb, 7));
        let with_days = |history_days| {
            PhoneMsg::DataRules(DataRulesWire {
                notifications: true,
                money: true,
                photos: true,
                history_days,
            })
        };
        let set = PhoneMsg::Notifications {
            items: vec![note("k")],
        };
        assert_eq!(
            rt.block_on(drain(&mut ra)),
            [with_days(Some(30)), set.clone()]
        );
        assert_eq!(rt.block_on(drain(&mut rb)), std::slice::from_ref(&set));
        link.set_history_days(Some(0));
        assert_eq!(rt.block_on(drain(&mut ra)), [with_days(Some(0))]);
        assert!(rt.block_on(silent(&mut rb)));
        // An older PC still gets nothing of what is off.
        link.set_sharing(vec![
            sharing("a", true, true, true),
            sharing("b", false, false, false),
        ]);
        assert_eq!(
            rt.block_on(drain(&mut rb)),
            [no_notifications(), media(MediaMode::Off)]
        );
        rt.block_on(say(&mut sb, dismiss(1)));
        assert_eq!(rt.block_on(next(&mut rb)), not_allowed(1));
        assert!(asked.try_recv().is_err());
        // A new session hears the rules first again.
        ca.close(0u32.into(), b"test");
        link.nudge();
        let (_c, _s, mut ra) = rt.block_on(async {
            tokio::select! {
                c = welcome(&ea) => c,
                _ = async { loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    link.nudge();
                } } => unreachable!(),
            }
        });
        assert_eq!(rt.block_on(next(&mut ra)), with_days(Some(0)));
        link.shutdown();
    }

    #[test]
    fn a_pc_cannot_choose_its_id_at_pairing() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pc, endpoint) = pc_endpoint(&rt);
        let target = target_of("chosen", &pc, &endpoint);
        let (link, _asked) = new_link();
        // `welcome` answers with the id "pc", as a PC that claims another one's would.
        let serve = rt.spawn(async move {
            let (conn, _send, _recv) = welcome(&endpoint).await;
            conn.closed().await;
        });
        let paired = link
            .pair(
                target,
                PairProof::Pin {
                    pin: "000000".into(),
                },
            )
            .unwrap();
        assert_eq!(paired.pc_id, fingerprint(&pc.cert)[..16]);
        rt.block_on(serve).unwrap();
    }

    #[test]
    fn snapshot_and_actions_over_a_link() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pc = Identity::generate().unwrap();
        let endpoint = {
            let _guard = rt.enter();
            let any = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
            quinn::Endpoint::server(crate::tls::server_config(&pc).unwrap(), any).unwrap()
        };
        let (asked_tx, asked) = std::sync::mpsc::channel();
        let phone = Identity::generate().unwrap();
        let link = PhoneLink::new(
            phone.cert.to_vec(),
            phone.key,
            "Phone".into(),
            10302,
            "1.3.2".into(),
            Box::new(Actions(asked_tx)),
        );
        let item = NotifWire {
            key: "k".into(),
            package: "com.example.chat".into(),
            app_label: None,
            title: "T".into(),
            text: "B".repeat(5000),
            posted_ms: 1,
            when_ms: 0,
            shortcut: None,
            conversation_title: None,
            is_group: false,
            is_messaging: false,
            messages: Vec::new(),
            can_reply: true,
            clearable: true,
        };
        // Handed over before any PC is connected.
        link.set_notifications(vec![item]);
        allow(&link, &["pc"]);
        link.set_pcs(vec![PcTarget {
            pc_id: "pc".into(),
            name: "PC".into(),
            hosts: vec!["127.0.0.1".into()],
            port: endpoint.local_addr().unwrap().port(),
            fingerprint: fingerprint(&pc.cert),
        }]);
        let items_of = |msg: PhoneMsg| match msg {
            PhoneMsg::Notifications { items } => items,
            other => panic!("not a snapshot: {other:?}"),
        };

        let (conn, mut send, mut recv) = rt.block_on(welcome(&endpoint));
        assert_eq!(rt.block_on(next(&mut recv)), rules(true, true, true));
        let items = items_of(rt.block_on(next(&mut recv)));
        assert_eq!(items[0].text.len(), 4096);

        rt.block_on(async {
            let dismiss = PhoneMsg::Dismiss {
                id: 7,
                key: "k".into(),
            };
            write_frame(&mut send, &dismiss).await.unwrap();
            let reply = PhoneMsg::Reply {
                id: 8,
                key: "k".into(),
                text: "r".repeat(5000),
            };
            write_frame(&mut send, &reply).await.unwrap();
        });
        let wait = || asked.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(wait(), Asked::Dismiss("pc".into(), 7, "k".into()));
        assert_eq!(wait(), Asked::Reply("pc".into(), 8, "k".into(), 4096));

        link.send_action_result("nobody".into(), 1, ActionResult::Ok);
        link.send_action_result("pc".into(), 7, ActionResult::Gone);
        assert_eq!(
            rt.block_on(next(&mut recv)),
            PhoneMsg::ActionResult {
                id: 7,
                result: ActionResult::Gone
            }
        );

        // An emptied set is still a snapshot.
        link.set_notifications(Vec::new());
        assert!(items_of(rt.block_on(next(&mut recv))).is_empty());

        // A new connection gets the current set at once.
        conn.close(0u32.into(), b"test");
        link.nudge();
        let (_conn, _send, mut recv) = rt.block_on(async {
            tokio::select! {
                c = welcome(&endpoint) => c,
                _ = async { loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    link.nudge();
                } } => unreachable!(),
            }
        });
        assert_eq!(rt.block_on(next(&mut recv)), rules(true, true, true));
        assert!(items_of(rt.block_on(next(&mut recv))).is_empty());
        link.shutdown();
    }

    #[test]
    fn short_code_format() {
        let fp = format!("0123456789abcdef0123{}", "0".repeat(44));
        assert_eq!(short_code(fp), "0123-4567-89AB-CDEF-0123");
        assert_eq!(short_code("ab".into()), "AB");
    }

    #[test]
    fn parse_pairing_qr_matches_desktop_uri() {
        let uri = QrPayload {
            hosts: vec!["192.168.1.10".into()],
            port: PHONE_LINK_PORT,
            pc_fingerprint: "a1".repeat(32),
            token: "0f".repeat(32),
            pc_name: "Desk PC".into(),
        }
        .to_uri();
        let qr = parse_pairing_qr(uri).unwrap();
        assert_eq!(
            qr.target,
            PcTarget {
                pc_id: "a1".repeat(8),
                name: "Desk PC".into(),
                hosts: vec!["192.168.1.10".into()],
                port: PHONE_LINK_PORT,
                fingerprint: "a1".repeat(32),
            }
        );
        assert_eq!(qr.token, "0f".repeat(32));
        assert!(parse_pairing_qr("https://example.com".into()).is_none());
    }

    /// Waits until the link holds the live session of `pc_id`: sends need it.
    fn online(link: &PhoneLink, pc_id: &str) {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while link.session_of(pc_id).is_none() {
            assert!(std::time::Instant::now() < until, "never online");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    const QUIET: Duration = Duration::from_millis(800);

    /// The next report about a transfer that is not progress.
    fn ended(asked: &std::sync::mpsc::Receiver<Asked>) -> (u64, TransferState) {
        loop {
            match asked.recv_timeout(Duration::from_secs(10)).unwrap() {
                Asked::Transfer(_, TransferState::Running { .. } | TransferState::Waiting) => {}
                Asked::Transfer(t, state) => return (t, state),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn media_access_goes_to_a_current_pc_and_not_to_an_older_one() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (pb, eb) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        link.set_media_access(MediaMode::Limited);
        allow(&link, &["a", "b"]);
        link.set_pcs(vec![target_of("a", &pa, &ea), target_of("b", &pb, &eb)]);
        let (_c, _s, mut recv) = rt.block_on(welcome(&ea));
        assert_eq!(rt.block_on(next(&mut recv)), rules(true, true, true));
        assert_eq!(
            rt.block_on(next(&mut recv)),
            PhoneMsg::MediaAccess {
                mode: MediaMode::Limited
            }
        );
        link.set_media_access(MediaMode::Off);
        assert_eq!(
            rt.block_on(next(&mut recv)),
            PhoneMsg::MediaAccess {
                mode: MediaMode::Off
            }
        );
        let (_c, _s, mut old) = rt.block_on(welcome_as(&eb, 6));
        assert!(rt.block_on(silent(&mut old)));
        link.shutdown();
    }

    /// A descriptor given for a request the PC already gave up is closed, not kept.
    #[cfg(unix)]
    #[test]
    fn a_descriptor_for_a_request_that_is_gone_is_closed() {
        use std::io::Read;
        use std::os::fd::IntoRawFd;
        use std::os::unix::net::UnixStream;
        let (link, _asked) = new_link();
        for answer in 0..2 {
            let (mine, theirs) = UnixStream::pair().unwrap();
            let fd = theirs.into_raw_fd();
            if answer == 0 {
                link.answer_file(4242, fd, None, "x/y".into());
            } else {
                link.accept_file(4243, fd);
            }
            // The other end sees the descriptor closed: end of file, not a hang.
            let mut mine = mine;
            mine.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut buf = [0u8; 1];
            assert_eq!(mine.read(&mut buf).unwrap(), 0, "answer {answer}");
        }
        link.shutdown();
    }

    /// What a PC may see can change while the mode stays (a picture picked or removed): the app
    /// says it again and the PC is told again, so it asks for the list anew.
    #[test]
    fn the_same_media_mode_is_sent_again_when_the_app_says_it_again() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, _asked) = new_link();
        link.set_media_access(MediaMode::Chosen);
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_c, _s, mut recv) = rt.block_on(welcome(&ea));
        assert_eq!(rt.block_on(next(&mut recv)), rules(true, true, true));
        let told = PhoneMsg::MediaAccess {
            mode: MediaMode::Chosen,
        };
        assert_eq!(rt.block_on(next(&mut recv)), told);
        link.set_media_access(MediaMode::Chosen);
        assert_eq!(rt.block_on(next(&mut recv)), told);
        link.set_media_access(MediaMode::Chosen);
        assert_eq!(rt.block_on(next(&mut recv)), told);
        link.shutdown();
    }

    #[test]
    fn a_text_goes_to_the_pc_on_a_stream_of_its_own() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        online(&link, "a");
        link.send_text("a".into(), 7, "made-up text".into(), true);
        let head = rt.block_on(async {
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let head = transfer::read_head::<FromPhone>(&mut recv).await.unwrap();
            let mut rest = Vec::new();
            tokio::io::AsyncReadExt::read_to_end(&mut recv, &mut rest)
                .await
                .unwrap();
            assert!(rest.is_empty());
            transfer::conclude(&mut send, &TransferState::Saved).await;
            head
        });
        assert_eq!(
            head,
            FromPhone::Text {
                text: "made-up text".into(),
                sensitive: true
            }
        );
        assert_eq!(ended(&asked), (7, TransferState::Saved));
        link.shutdown();
    }

    #[test]
    fn a_text_over_the_limit_is_not_sent() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        online(&link, "a");
        link.send_text("a".into(), 1, "x".repeat(MAX_TEXT_BYTES + 1), false);
        assert_eq!(
            ended(&asked),
            (
                1,
                TransferState::Failed {
                    why: TransferAnswer::NotAllowed
                }
            )
        );
        assert!(rt
            .block_on(async { timeout(QUIET, conn.accept_bi()).await })
            .is_err());
        link.shutdown();
    }

    #[test]
    fn an_older_pc_is_never_sent_a_stream() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome_as(&ea, 6));
        online(&link, "a");
        link.send_text("a".into(), 2, "t".into(), false);
        assert_eq!(
            ended(&asked),
            (
                2,
                TransferState::Failed {
                    why: TransferAnswer::NotAllowed
                }
            )
        );
        assert!(rt
            .block_on(async { timeout(QUIET, conn.accept_bi()).await })
            .is_err());
        link.shutdown();
    }

    /// Opens a stream as the PC and writes `head` on it.
    async fn ask(
        conn: &quinn::Connection,
        head: &FromPc,
    ) -> (quinn::SendStream, quinn::RecvStream) {
        let (mut send, recv) = conn.open_bi().await.unwrap();
        write_frame(&mut send, head).await.unwrap();
        send.finish().unwrap();
        (send, recv)
    }

    fn thumb() -> FromPc {
        FromPc::MediaThumb {
            id: "m1".into(),
            max_px: 256,
        }
    }

    fn pc_request(asked: &std::sync::mpsc::Receiver<Asked>) -> (u64, FromPc) {
        match asked.recv_timeout(Duration::from_secs(10)).unwrap() {
            Asked::PcRequest(pc, request, what) => {
                assert_eq!(pc, "a");
                (request, what)
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_request_of_the_pc_reaches_the_app_and_its_bytes_come_back() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask(&conn, &thumb()));
        let (request, what) = pc_request(&asked);
        assert_eq!(what, thumb());
        link.answer_bytes(request, vec![9; 3000], "image/jpeg".into());
        let (answer, bytes) = rt.block_on(async {
            let answer = transfer::read_answer(&mut recv).await.unwrap();
            let bytes = recv.read_to_end(usize::MAX).await.unwrap();
            (answer, bytes)
        });
        assert_eq!(
            answer,
            TransferAnswer::Bytes {
                size: Some(3000),
                mime: "image/jpeg".into()
            }
        );
        assert_eq!(bytes, vec![9; 3000]);
        link.shutdown();
    }

    /// The PC's side of a camera stream: the head, with its half left open.
    async fn ask_camera(
        conn: &quinn::Connection,
        want: CameraWant,
    ) -> (quinn::SendStream, quinn::RecvStream) {
        let (mut send, recv) = conn.open_bi().await.unwrap();
        write_frame(&mut send, &FromPc::Camera { want, retry: false })
            .await
            .unwrap();
        (send, recv)
    }

    #[test]
    fn a_camera_request_answered_with_a_pipe_becomes_the_video_stream() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let mut want = crate::video::tests::want();
        want.bit_rate = None;
        let (_send, mut recv) = rt.block_on(ask_camera(&conn, want.clone()));
        let (request, what) = pc_request(&asked);
        // The app is given the wish with the limits applied.
        want.bit_rate = Some(4_000_000);
        assert_eq!(what, FromPc::Camera { want, retry: false });
        let from = scratch("camera.bin");
        let mut pictures = crate::video::tests::frame(true, false, 0, b"sps");
        pictures.extend(crate::video::tests::frame(false, true, 5_000, b"key"));
        std::fs::write(&from, pictures).unwrap();
        let file = tokio::fs::File::from_std(std::fs::File::open(&from).unwrap());
        link.answer_file_from(request, Some(file), None, "video/h264".into());
        rt.block_on(async {
            assert_eq!(
                transfer::read_answer(&mut recv).await,
                Some(TransferAnswer::Bytes {
                    size: None,
                    mime: "video/h264".into()
                })
            );
            let config = video::read_packet(&mut recv).await.unwrap().unwrap();
            assert!(config.config && config.payload == b"sps");
            let key = video::read_packet(&mut recv).await.unwrap().unwrap();
            assert!(key.key && key.pts_us == 5_000 && key.payload == b"key");
            assert!(video::read_packet(&mut recv).await.unwrap().is_none());
        });
        link.shutdown();
    }

    #[test]
    fn a_lowered_frame_rate_of_the_app_reaches_the_pc() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask_camera(&conn, crate::video::tests::want()));
        let (request, _) = pc_request(&asked);
        let from = scratch("camera-30.bin");
        std::fs::write(&from, crate::video::tests::frame(false, true, 0, b"key")).unwrap();
        let file = tokio::fs::File::from_std(std::fs::File::open(&from).unwrap());
        link.answer_file_from(request, Some(file), None, "video/h264;fps=30".into());
        rt.block_on(async {
            assert_eq!(
                transfer::read_answer(&mut recv).await,
                Some(TransferAnswer::Bytes {
                    size: None,
                    mime: "video/h264;fps=30".into()
                })
            );
        });
        link.shutdown();
    }

    #[test]
    fn a_camera_wish_over_the_limits_fails_without_asking_the_app() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let mut want = crate::video::tests::want();
        want.width = 4096;
        let (_send, mut recv) = rt.block_on(ask_camera(&conn, want));
        assert_eq!(
            rt.block_on(transfer::read_answer(&mut recv)),
            Some(TransferAnswer::Failed)
        );
        assert!(asked.try_recv().is_err());
        link.shutdown();
    }

    fn screen_want() -> ScreenWant {
        ScreenWant {
            max_side: 1600,
            fps: 60,
            bit_rate: 8_000_000,
        }
    }

    #[test]
    fn a_screen_request_answered_with_a_pipe_becomes_the_video_stream() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let want = screen_want();
        let (_send, mut recv) = rt.block_on(ask(&conn, &FromPc::Screen { want, retry: false }));
        let (request, what) = pc_request(&asked);
        assert_eq!(what, FromPc::Screen { want, retry: false });
        let from = scratch("screen.bin");
        std::fs::write(
            &from,
            crate::video::tests::frame(false, true, 5_000, b"key"),
        )
        .unwrap();
        let file = tokio::fs::File::from_std(std::fs::File::open(&from).unwrap());
        link.answer_file_from(request, Some(file), None, "video/h264".into());
        rt.block_on(async {
            assert_eq!(
                transfer::read_answer(&mut recv).await,
                Some(TransferAnswer::Bytes {
                    size: None,
                    mime: "video/h264".into()
                })
            );
            // Packets, not the bytes of a file.
            let key = video::read_packet(&mut recv).await.unwrap().unwrap();
            assert!(key.key && key.pts_us == 5_000 && key.payload == b"key");
            assert!(video::read_packet(&mut recv).await.unwrap().is_none());
        });
        // A source that ended its pipe itself loses nothing.
        assert!(asked.recv_timeout(Duration::from_millis(300)).is_err());
        link.shutdown();
    }

    #[test]
    fn a_screen_wish_over_the_limits_fails_without_asking_the_app() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let mut want = screen_want();
        want.max_side = 4096;
        let (_send, mut recv) = rt.block_on(ask(&conn, &FromPc::Screen { want, retry: false }));
        assert_eq!(
            rt.block_on(transfer::read_answer(&mut recv)),
            Some(TransferAnswer::Failed)
        );
        assert!(asked.try_recv().is_err());
        link.shutdown();
    }

    fn mirror(want: ScreenWant) -> FromPc {
        FromPc::Mirror {
            want,
            codec: video::MirrorCodec::H264,
            retry: false,
            sound: false,
            stay_awake: false,
            show_touches: false,
            screen_off: false,
            direct: None,
        }
    }

    #[test]
    fn a_mirror_that_ends_without_its_source_ending_it_is_reported_lost() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask(&conn, &mirror(screen_want())));
        let (request, what) = pc_request(&asked);
        assert_eq!(what, mirror(screen_want()));
        // Half a packet head.
        let from = scratch("mirror.bin");
        std::fs::write(&from, [0u8; 5]).unwrap();
        let file = tokio::fs::File::from_std(std::fs::File::open(&from).unwrap());
        link.answer_file_from(request, Some(file), None, "video/h264".into());
        rt.block_on(async {
            // The end of the broken stream may overtake the answer.
            let _ = transfer::read_answer(&mut recv).await;
        });
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(5)).unwrap(),
            Asked::Lost(request)
        );
        link.shutdown();
    }

    #[test]
    fn a_mirror_wish_over_the_limits_fails_without_asking_the_app() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        for bad in [
            ScreenWant {
                max_side: u32::MAX,
                ..screen_want()
            },
            ScreenWant {
                fps: 0,
                ..screen_want()
            },
            ScreenWant {
                bit_rate: u32::MAX,
                ..screen_want()
            },
        ] {
            let (_send, mut recv) = rt.block_on(ask(&conn, &mirror(bad)));
            assert_eq!(
                rt.block_on(transfer::read_answer(&mut recv)),
                Some(TransferAnswer::Failed)
            );
        }
        assert!(asked.try_recv().is_err());
        link.shutdown();
    }

    #[test]
    fn a_camera_request_the_pc_gives_up_is_reported_gone() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask_camera(&conn, crate::video::tests::want()));
        let (request, _) = pc_request(&asked);
        recv.stop(quinn::VarInt::from_u32(1)).unwrap();
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(5)).unwrap(),
            Asked::Gone(request)
        );
        link.shutdown();
    }

    #[test]
    fn the_cameras_go_back_capped_as_json() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask(&conn, &FromPc::Cameras {}));
        let (request, what) = pc_request(&asked);
        assert_eq!(what, FromPc::Cameras {});
        let camera = CameraWire {
            id: "0".into(),
            facing: "back".into(),
            sizes: vec!["1280x720".into()],
            fps: vec![30],
            torch: true,
            zoom: None,
            high_speed: Vec::new(),
        };
        link.answer_cameras(request, vec![camera.clone(); 20]);
        let (answer, bytes) = rt.block_on(async {
            let answer = transfer::read_answer(&mut recv).await.unwrap();
            (answer, recv.read_to_end(usize::MAX).await.unwrap())
        });
        assert_eq!(
            answer,
            TransferAnswer::Bytes {
                size: Some(bytes.len() as u64),
                mime: "application/json".into()
            }
        );
        let got: Vec<CameraWire> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(got, vec![camera; 16]);
        link.shutdown();
    }

    #[test]
    fn a_refused_request_is_answered_without_bytes() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask(&conn, &thumb()));
        let (request, _) = pc_request(&asked);
        link.answer_not(request, TransferAnswer::NotAllowed);
        assert_eq!(
            rt.block_on(transfer::read_answer(&mut recv)),
            Some(TransferAnswer::NotAllowed)
        );
        link.shutdown();
    }

    #[test]
    fn a_request_the_pc_gave_up_is_reported_gone() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask(&conn, &thumb()));
        let (request, _) = pc_request(&asked);
        recv.stop(1u32.into()).unwrap();
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            Asked::Gone(request)
        );
        link.shutdown();
    }

    #[test]
    fn a_bad_head_ends_that_stream_and_the_next_request_still_arrives() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        rt.block_on(async {
            let (mut send, _recv) = conn.open_bi().await.unwrap();
            let too_big = (transfer::MAX_HEAD + 1) as u32;
            send.write_all(&too_big.to_be_bytes()).await.unwrap();
        });
        let (_send, _recv) = rt.block_on(ask(&conn, &thumb()));
        let (_, what) = pc_request(&asked);
        assert_eq!(what, thumb());
        assert!(conn.close_reason().is_none());
        link.shutdown();
    }

    #[test]
    fn an_older_pc_cannot_make_requests() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome_as(&ea, 6));
        let _ = rt.block_on(ask(&conn, &thumb()));
        assert!(asked.recv_timeout(QUIET).is_err());
        link.shutdown();
    }

    #[test]
    fn a_file_needs_a_descriptor_to_start() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        online(&link, "a");
        let head = FromPhone::File {
            batch: 1,
            index: 0,
            count: 1,
            name: "n".into(),
            mime: "text/plain".into(),
            size: None,
        };
        // -1 is no descriptor: failed at once, nothing opened.
        link.send_file("a".into(), 3, head, -1);
        assert_eq!(
            ended(&asked),
            (
                3,
                TransferState::Failed {
                    why: TransferAnswer::Failed
                }
            )
        );
        assert!(rt
            .block_on(async { timeout(QUIET, conn.accept_bi()).await })
            .is_err());
        link.shutdown();
    }

    #[test]
    fn a_file_for_a_pc_that_is_not_connected_is_failed_and_a_wrong_head_not_allowed() {
        let (link, asked) = new_link();
        let file = || {
            let path = scratch("x.bin");
            std::fs::write(&path, b"x").unwrap();
            tokio::fs::File::from_std(std::fs::File::open(path).unwrap())
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (a, b) = rt.block_on(async { (file(), file()) });
        link.start_file("nobody".into(), 1, file_head(None), Some(a));
        let failed = TransferState::Failed {
            why: TransferAnswer::Failed,
        };
        assert_eq!(ended(&asked), (1, failed.clone()));
        link.send_text("nobody".into(), 2, "t".into(), false);
        assert_eq!(ended(&asked), (2, failed));
        // A head that is not a file is wrong whatever the state of the link.
        let text = FromPhone::Text {
            text: "t".into(),
            sensitive: false,
        };
        let (pa, ea) = pc_endpoint(&rt);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_conn, _s, _r) = rt.block_on(welcome(&ea));
        online(&link, "a");
        link.start_file("a".into(), 3, text, Some(b));
        assert_eq!(
            ended(&asked),
            (
                3,
                TransferState::Failed {
                    why: TransferAnswer::NotAllowed
                }
            )
        );
        link.shutdown();
    }

    /// A listener that reports link states and asks the link at that moment.
    struct Probe(std::sync::mpsc::Sender<(String, LinkState)>);

    impl LinkListener for Probe {
        fn on_address(&self, _: String, _: String, _: u16) {}
        fn on_note(&self, _: String) {}
        fn on_state(&self, pc_id: String, state: LinkState) {
            let _ = self.0.send((pc_id, state));
        }
        fn on_rtt(&self, _: String, _: u32) {}
        fn on_adb_presence(&self, _: String, _: Option<AdbTransport>) {}
        fn on_watch(&self, _: String, _: bool) {}
        fn on_dismiss(&self, _: String, _: u32, _: String) {}
        fn on_reply(&self, _: String, _: u32, _: String, _: String) {}
        fn on_set_dnd(&self, _: String, _: u32, _: bool, _: bool) {}
        fn on_set_forwarding(&self, _: String, _: u32, _: String, _: bool) {}
        fn on_money_since(&self, _: String, _: Option<String>, _: u64) {}
        fn on_set_money_sources(&self, _: String, _: u32, _: String, _: Vec<MoneySourceConfig>) {}
        fn on_correct_money(&self, _: String, _: u32, _: MoneyOp) {}
        fn on_add_money(&self, _: String, _: u32, _: Vec<MoneyRecord>) {}
        fn on_transfer(&self, _: u64, _: TransferState) {}
        fn on_pc_request(&self, _: String, _: u64, _: FromPc) {}
        fn on_file_copied(&self, _: u64, _: bool) {}
        fn on_request_gone(&self, _: u64) {}
        fn on_video_behind(&self, _: u64) {}
        fn on_video_lost(&self, _: u64) {}
        fn on_screen_input(&self, _: u64, _: ScreenInput) {}
    }

    /// `can_transfer` the moment `Online` is reported, for a PC that speaks `proto`.
    fn can_transfer_when_online(proto: u32) -> (bool, bool) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (tx, states) = std::sync::mpsc::channel();
        let phone = Identity::generate().unwrap();
        let link = PhoneLink::new(
            phone.cert.to_vec(),
            phone.key,
            "Phone".into(),
            10302,
            "1.3.2".into(),
            Box::new(Probe(tx)),
        );
        assert!(!link.can_transfer("a".into()));
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome_as(&ea, proto));
        loop {
            let (_, state) = states.recv_timeout(Duration::from_secs(10)).unwrap();
            if state == LinkState::Online {
                break;
            }
        }
        let online = link.can_transfer("a".into());
        // The link is lost: the PC closes and the phone reports that.
        conn.close(0u32.into(), b"gone");
        let (_, state) = states.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(state, LinkState::Offline { .. }));
        let after = link.can_transfer("a".into());
        link.shutdown();
        (online, after)
    }

    #[test]
    fn can_transfer_is_true_as_soon_as_a_current_pc_is_online_and_never_for_an_older_one() {
        assert_eq!(can_transfer_when_online(PHONE_PROTO_VERSION), (true, false));
        assert_eq!(can_transfer_when_online(6), (false, false));
    }

    /// A file path in a folder of its own; the folder is removed when this drops, also after a panic.
    struct Scratch(std::path::PathBuf, std::path::PathBuf);

    impl std::ops::Deref for Scratch {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.1
        }
    }

    impl AsRef<std::path::Path> for Scratch {
        fn as_ref(&self) -> &std::path::Path {
            &self.1
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("anyleap-client-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir.clone(), dir.join(name))
    }

    fn file_head(size: Option<u64>) -> FromPhone {
        FromPhone::File {
            batch: 1,
            index: 0,
            count: 1,
            name: "n".into(),
            mime: "application/octet-stream".into(),
            size,
        }
    }

    #[test]
    fn a_file_goes_to_the_pc_and_ends_saved() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        online(&link, "a");
        let (from, data) = (scratch("from.bin"), vec![3u8; 250_000]);
        std::fs::write(&from, &data).unwrap();
        let file = tokio::fs::File::from_std(std::fs::File::open(&from).unwrap());
        link.start_file("a".into(), 4, file_head(Some(250_000)), Some(file));
        let got = rt.block_on(async {
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let head = transfer::read_head::<FromPhone>(&mut recv).await.unwrap();
            assert!(matches!(
                head,
                FromPhone::File {
                    size: Some(250_000),
                    ..
                }
            ));
            let mut got = Vec::new();
            let space: Space = Arc::new(|| None);
            let state = transfer::pull(
                &mut recv,
                &mut got,
                Some(250_000),
                &space,
                |_| {},
                &Cancel::new(),
            )
            .await;
            transfer::conclude(&mut send, &state).await;
            got
        });
        assert_eq!(got, data);
        assert_eq!(ended(&asked), (4, TransferState::Saved));
        link.shutdown();
    }

    #[test]
    fn a_cancel_right_behind_the_start_is_not_lost() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (_conn, _s, _r) = rt.block_on(welcome(&ea));
        online(&link, "a");
        let from = scratch("big.bin");
        std::fs::write(&from, vec![1u8; 20_000_000]).unwrap();
        let file = tokio::fs::File::from_std(std::fs::File::open(&from).unwrap());
        link.start_file("a".into(), 5, file_head(None), Some(file));
        link.cancel_transfer(5);
        assert_eq!(ended(&asked), (5, TransferState::Cancelled));
        link.shutdown();
    }

    /// A PC sends `data` as a file of `size`; the app accepts it into a file; the app then
    /// says `saved`. Returns what the PC heard after the bytes, and whether it heard
    /// anything before the app confirmed.
    fn accepted_file(saved: bool) -> (Option<TransferAnswer>, bool) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let head = FromPc::File {
            batch: 1,
            index: 0,
            count: 1,
            name: "n".into(),
            mime: "text/plain".into(),
            size: Some(100_000),
        };
        let (mut send, mut recv) = rt.block_on(async {
            let (mut send, recv) = conn.open_bi().await.unwrap();
            write_frame(&mut send, &head).await.unwrap();
            send.write_all(&vec![8u8; 100_000]).await.unwrap();
            send.finish().unwrap();
            (send, recv)
        });
        let _ = &mut send;
        let (request, _) = pc_request(&asked);
        let to = scratch("to.bin");
        let out = tokio::fs::File::from_std(std::fs::File::create(&to).unwrap());
        link.accept_file_from(request, Some(out));
        assert_eq!(
            asked.recv_timeout(Duration::from_secs(10)).unwrap(),
            Asked::Copied(request, true)
        );
        assert_eq!(std::fs::read(&to).unwrap(), vec![8u8; 100_000]);
        // The app has not made the file permanent yet: the PC is not told it is saved.
        let early = rt
            .block_on(async { timeout(QUIET, transfer::read_answer(&mut recv)).await })
            .is_ok();
        link.confirm_file(request, saved);
        let answer = rt.block_on(async {
            timeout(Duration::from_secs(10), transfer::read_answer(&mut recv))
                .await
                .unwrap()
        });
        link.shutdown();
        (answer, early)
    }

    #[test]
    fn an_accepted_file_is_saved_for_the_pc_only_once_the_app_confirms() {
        assert_eq!(accepted_file(true), (Some(TransferAnswer::Saved), false));
    }

    #[test]
    fn an_accepted_file_the_app_could_not_keep_fails_for_the_pc() {
        assert_eq!(accepted_file(false), (Some(TransferAnswer::Failed), false));
    }

    #[test]
    fn a_file_with_no_descriptor_is_answered_failed() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask(&conn, &FromPc::MediaOriginal { id: "m".into() }));
        let (request, _) = pc_request(&asked);
        link.answer_file(request, -1, None, "video/mp4".into());
        assert_eq!(
            rt.block_on(transfer::read_answer(&mut recv)),
            Some(TransferAnswer::Failed)
        );
        link.shutdown();
    }

    #[test]
    fn an_original_is_answered_from_a_file() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask(&conn, &FromPc::MediaOriginal { id: "m".into() }));
        let (request, _) = pc_request(&asked);
        let from = scratch("orig.bin");
        std::fs::write(&from, vec![6u8; 400_000]).unwrap();
        let file = tokio::fs::File::from_std(std::fs::File::open(&from).unwrap());
        link.answer_file_from(request, Some(file), Some(400_000), "video/mp4".into());
        let (answer, bytes) = rt.block_on(async {
            let answer = transfer::read_answer(&mut recv).await.unwrap();
            (answer, recv.read_to_end(usize::MAX).await.unwrap())
        });
        assert_eq!(
            answer,
            TransferAnswer::Bytes {
                size: Some(400_000),
                mime: "video/mp4".into()
            }
        );
        assert_eq!(bytes, vec![6u8; 400_000]);
        link.shutdown();
    }

    #[test]
    fn the_media_list_comes_back_in_chunks() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (pa, ea) = pc_endpoint(&rt);
        let (link, asked) = new_link();
        allow(&link, &["a"]);
        link.set_pcs(vec![target_of("a", &pa, &ea)]);
        let (conn, _s, _r) = rt.block_on(welcome(&ea));
        let (_send, mut recv) = rt.block_on(ask(&conn, &FromPc::MediaList { known: None }));
        let (request, _) = pc_request(&asked);
        let items: Vec<MediaItemWire> = (0..1203)
            .map(|i| MediaItemWire {
                id: i.to_string(),
                video: false,
                name: "n".into(),
                album: "a".into(),
                mime: "image/jpeg".into(),
                taken_ms: i,
                modified_ms: i,
                size: 1,
                width: 1,
                height: 1,
                duration_ms: None,
            })
            .collect();
        link.answer_list(request, "v9".into(), items.clone());
        let got = rt.block_on(async { transfer::read_list(&mut recv).await });
        assert_eq!(got, Some(("v9".to_string(), items)));
        link.shutdown();
    }
}
