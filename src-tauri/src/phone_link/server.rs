//! QUIC endpoint for paired phones. A connection is either welcomed (paired certificate,
//! or a valid pairing proof) or gets exactly one `Refused` and is closed.
use super::direct::{AsyncTlsStream, DirectMediaServer};
use super::install;
use super::pairing::PairingWindow;
use super::store::{now_ms, LinkIdentity, PairedPhone, PhoneTrustStore};
use super::streams::{accept_streams, StreamHook};
use anyleap_proto::audio::{
    decode_phone_sound_datagram, decode_ping_datagram, encode_pong_datagram, PingWaiter,
    AUDIO_CHANNELS, AUDIO_FRAME_MS, AUDIO_SAMPLE_RATE, PC_SOUND_PROTO, PHONE_MIC_PROTO,
    PING_DATAGRAM_KIND, PONG_DATAGRAM_KIND, RTT_PING_TIMEOUT,
};
use anyleap_proto::dnd::DndWire;
use anyleap_proto::framing::{read_frame_capped, read_frame_skip_unknown, write_frame};
use anyleap_proto::money::wire::{cap_batch, cap_money_config, MoneyBatch, MoneyConfigWire};
use anyleap_proto::notif::{cap_snapshot, ActionResult, NotifWire};
use anyleap_proto::phone::{
    DataRulesWire, DebugStateWire, PhoneMsg, PhoneOverviewWire, RefuseReason, PHONE_PROTO_MIN,
    PHONE_PROTO_VERSION,
};
use anyleap_proto::settings::{cap_apps, ForwardingAppWire};
use anyleap_proto::tls::{peer_fingerprint, server_endpoint};
use anyleap_proto::transfer::{
    self, may_open, DirectTarget, FromPc, MediaMode, Slots, TransferAnswer,
};
use anyleap_proto::video::{
    cap_cameras, CameraWant, CameraWire, FlexAct, FlexWant, MirrorCodec, MirrorSettings,
    ScreenWant, CAMERA_PROTO, CONTROL_MIME, DIRECT_CONTROL_MIME, DIRECT_VIDEO_MIME, MIRROR_PROTO,
    SCREEN_PROTO,
};
use serde::Serialize;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_HELLO: usize = 16 * 1024;
const MAX_NAME_CHARS: usize = 64;
/// Unpaired connections that may be waiting in the handshake at once.
const MAX_PENDING: usize = 8;
const RTT_INTERVAL: Duration = Duration::from_secs(5);

/// A phone connected or disconnected.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LinkStatus {
    pub device_id: String,
    pub name: String,
    pub connected: bool,
    /// Only on the periodic latency samples.
    pub rtt_ms: Option<u32>,
}

/// What the server reports, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum ServerEvent {
    Status(LinkStatus),
    /// A latency sample of a connected phone; sends no traffic of its own.
    Rtt(LinkStatus),
    Overview {
        device_id: String,
        ov: Box<PhoneOverviewWire>,
    },
    Debug {
        device_id: String,
        state: DebugStateWire,
    },
    /// The full active set, replacing the previous one.
    Notifications {
        device_id: String,
        items: Vec<NotifWire>,
    },
    ActionResult {
        device_id: String,
        id: u32,
        result: ActionResult,
    },
    /// The phone's full app list, capped again on receipt.
    ForwardingApps {
        device_id: String,
        apps: Vec<ForwardingAppWire>,
    },
    /// Whether the phone is in Do Not Disturb.
    Dnd {
        device_id: String,
        state: DndWire,
    },
    /// Whether this PC may change the phone's settings.
    Access {
        device_id: String,
        can_manage: bool,
    },
    /// A phone that had sent its notifications is gone (reported by `PhoneLink`).
    NotificationsLost {
        device_id: String,
    },
    /// A phone's adb identity became known (reported by `PhoneLink`).
    Linked {
        device_id: String,
        hw_serial: String,
    },
    /// A removed phone has now been told, so nothing waits for it any more.
    Forgotten,
    /// A batch of the phone's Money, capped again on receipt.
    MoneyBatch {
        device_id: String,
        batch: Box<MoneyBatch>,
    },
    /// The phone's Money settings, capped again on receipt.
    MoneyConfig {
        device_id: String,
        cfg: Box<MoneyConfigWire>,
    },
    /// The phone's Money in this PC's vault changed (reported by `PhoneLink`).
    MoneyStored {
        device_id: String,
    },
    /// What the phone lets this PC see of its photos. The same mode again means the allowed
    /// set changed.
    MediaAccess {
        device_id: String,
        mode: MediaMode,
    },
    /// What the phone lets this PC have, the whole set each time.
    DataRules {
        device_id: String,
        rules: DataRulesWire,
    },
    /// What the phone says of being controlled changed; read it with `LinkServer::control`.
    Control {
        device_id: String,
    },
}

/// What a phone with a phone helper in it says of this PC controlling it (SPEC-45).
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhoneControl {
    /// **May control this phone** is on for this PC.
    pub allowed: bool,
    /// The phone helper is running.
    pub helper: bool,
    /// This phone can do Flex through the helper; an older one says nothing of it.
    pub flex: bool,
    /// This phone can send its sound through the helper (SPEC-50).
    pub sound: bool,
    /// This phone can send its microphone over the Companion (SPEC-51).
    pub mic: bool,
}

/// How long a request waits for a free transfer slot, for the stream to open, for the answer.
const SLOT_WAIT: Duration = Duration::from_secs(30);
const OPEN_WAIT: Duration = Duration::from_secs(10);
const REQUEST_WAIT: Duration = Duration::from_secs(30);

/// How long the user has to tap "Start camera" on the phone.
pub const CAMERA_TAP_WAIT: Duration = Duration::from_secs(60);
/// How long the user has for the tap and then Android's own question (SPEC-43).
pub const SCREEN_TAP_WAIT: Duration = Duration::from_secs(90);
/// How long the user has to tap Allow on the phone for PC sound (SPEC-48).
pub const SOUND_ASK_WAIT: Duration = Duration::from_secs(60);
/// The waits before a lost camera or screen stream is asked for again.
pub const RETRY_SECS: [u64; 4] = [2, 5, 10, 20];
/// How long telling the phone that the camera or the screen was stopped may hold things up.
const VIDEO_END_WAIT: Duration = Duration::from_secs(1);
const MAX_CAMERA_LIST: usize = 256 * 1024;
/// A command of the Flex taskbar or load panel: the phone takes 8 s at most, its helper's
/// caller 10 s. And the longest answer, as the helper's caller takes it.
const FLEX_WAIT: Duration = Duration::from_secs(15);
const MAX_FLEX_REPLY: usize = 32 * 1024;

/// The PC sound stream after the phone accepted. PC writes audio frames on `send`;
/// phone keeps `send` open until Stop, then closes it cleanly.
pub struct SoundStream {
    pub send: quinn::SendStream,
    pub recv: quinn::RecvStream,
    pub permit: OwnedSemaphorePermit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundRefusal {
    TooOld,
    Offline,
    Declined,
    NobodyAnswered,
    Busy,
    Failed,
}

/// The phone's sound stream after the phone accepted (SPEC-50). The phone's server audio bytes
/// come on `recv`; the PC's half is finished after the head.
pub struct PhoneSoundStream {
    pub send: quinn::SendStream,
    pub recv: quinn::RecvStream,
    pub permit: OwnedSemaphorePermit,
    /// Sound datagrams of the same connection.
    pub dgrams: SoundDatagramHub,
    /// The direct TLS media stream registered on this head (SPEC-52), when the phone answers it.
    pub direct: Option<oneshot::Receiver<AsyncTlsStream>>,
}

/// Routes the phone's QUIC datagrams for one connected phone: RTT Ping/Pong and Phone Sound
/// frames (SPEC-50). Datagrams never wait behind a stream and never block the reader loop.
#[derive(Clone)]
pub struct SoundDatagramHub {
    inner: Arc<SoundDatagramInner>,
}

type SoundDatagramMap = HashMap<u32, mpsc::Sender<(u32, Vec<u8>)>>;

struct SoundDatagramInner {
    conn: quinn::Connection,
    /// Active Phone Sound datagram sessions, keyed by their random session id.
    sound: Mutex<SoundDatagramMap>,
    pings: Arc<PingWaiter>,
    /// The spawned datagram reader task, kept so it can be aborted on shutdown. A live clone of
    /// `conn` inside a detached task would keep the endpoint's UDP socket bound.
    reader: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl SoundDatagramHub {
    pub fn new(conn: quinn::Connection) -> Self {
        Self {
            inner: Arc::new(SoundDatagramInner {
                conn,
                sound: Mutex::default(),
                pings: Arc::new(PingWaiter::new()),
                reader: Mutex::default(),
            }),
        }
    }

    /// Spawns the connection's datagram reader: echoes Ping, resolves Pong waiters and routes
    /// Phone Sound frames to the matching subscriber.
    pub fn spawn_reader(&self) {
        let inner = Arc::clone(&self.inner);
        let handle = tokio::spawn(async move {
            loop {
                let bytes = tokio::select! {
                    biased;
                    _ = inner.conn.closed() => break,
                    res = inner.conn.read_datagram() => match res {
                        Ok(bytes) => bytes,
                        Err(_) => break,
                    },
                };
                match decode_ping_datagram(&bytes) {
                    Some((PING_DATAGRAM_KIND, seq)) => {
                        let _ = inner
                            .conn
                            .send_datagram(Vec::from(encode_pong_datagram(seq)).into());
                    }
                    Some((PONG_DATAGRAM_KIND, seq)) => inner.pings.resolve_pong(seq),
                    _ => {
                        let Some((session_id, seq, pcm)) = decode_phone_sound_datagram(&bytes)
                        else {
                            continue;
                        };
                        let sender = inner.sound.lock().unwrap().get(&session_id).cloned();
                        if let Some(tx) = sender {
                            // Full queue drops the frame; the jitter buffer conceals it.
                            let _ = tx.try_send((seq, pcm));
                        }
                    }
                }
            }
        });
        if let Some(old) = self.inner.reader.lock().unwrap().replace(handle) {
            old.abort();
        }
    }

    /// Stops the datagram reader task and releases its connection handle right away.
    pub fn shutdown(&self) {
        if let Some(handle) = self.inner.reader.lock().unwrap().take() {
            handle.abort();
        }
    }

    /// Subscribes to sound datagrams of `session_id`. Dropping the guard unsubscribes.
    pub fn subscribe(
        &self,
        session_id: u32,
    ) -> (SoundDatagramGuard, mpsc::Receiver<(u32, Vec<u8>)>) {
        let (tx, rx) = mpsc::channel(64);
        self.inner.sound.lock().unwrap().insert(session_id, tx);
        (
            SoundDatagramGuard {
                hub: self.clone(),
                session_id,
            },
            rx,
        )
    }

    /// Fresh instant RTT measured with a Ping/Pong datagram pair; `None` when datagrams are
    /// unavailable or no Pong arrives in time.
    pub async fn measure_rtt(&self, wait: Duration) -> Option<u32> {
        tokio::select! {
            biased;
            _ = self.inner.conn.closed() => None,
            rtt = self.inner.pings.measure(&self.inner.conn, wait) => rtt,
        }
    }
}

/// Removes a sound datagram subscription when its stream ends.
pub struct SoundDatagramGuard {
    hub: SoundDatagramHub,
    session_id: u32,
}

impl Drop for SoundDatagramGuard {
    fn drop(&mut self) {
        self.hub
            .inner
            .sound
            .lock()
            .unwrap()
            .remove(&self.session_id);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneSoundRefusal {
    TooOld,
    Offline,
    Declined,
    NobodyAnswered,
    Busy,
    NoHelper,
    Failed,
}

/// The phone's microphone stream after the phone accepted (SPEC-51). Raw PCM comes on `recv`;
/// the PC's half is finished after the head.
pub struct PhoneMicStream {
    pub send: quinn::SendStream,
    pub recv: quinn::RecvStream,
    pub permit: OwnedSemaphorePermit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneMicRefusal {
    TooOld,
    Offline,
    Declined,
    NobodyAnswered,
    Busy,
    Failed,
}

/// The camera's or the screen's stream after the phone said yes. The video comes on `recv`; receipts go on
/// `send`, which stays open. The permit is the stream's slot.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
pub struct VideoStream {
    pub send: quinn::SendStream,
    pub recv: quinn::RecvStream,
    pub permit: OwnedSemaphorePermit,
    /// Set when the phone records slower than it was asked to.
    pub lowered_fps: Option<u32>,
    /// The phone takes this PC's input on this stream (SPEC-45).
    pub control: bool,
    /// The direct TLS media stream registered on this head (SPEC-52), when the phone answers it.
    pub direct: Option<oneshot::Receiver<AsyncTlsStream>>,
}

/// The phone names the rate in its answer (`video/h264;fps=30`) when its camera refused the
/// high-speed session (SPEC-42).
fn lowered_rate(mime: &str) -> Option<u32> {
    let rate = mime.split_once(";fps=")?.1.parse().ok()?;
    (1..60).contains(&rate).then_some(rate)
}

/// Why the phone's camera or screen did not start. `message` speaks of the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoRefusal {
    TooOld,
    Offline,
    Declined,
    NobodyTapped,
    Busy,
    /// Only for the screen: the phone has no helper that could show it (SPEC-45).
    NoHelper,
    /// The phone lets this PC control it and still said no: Stop was tapped there, or it
    /// cannot show its notification (SPEC-45).
    ControlRefused,
    Failed,
}

impl VideoRefusal {
    /// What happened and what to do, for the user.
    pub fn message(self) -> &'static str {
        match self {
            Self::TooOld => "Update the Companion on the phone to use its camera.",
            Self::Offline => "The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC.",
            Self::Declined => "The camera was declined on the phone. Press Start Camera again and tap Start camera on the phone.",
            Self::NobodyTapped => "Nobody tapped Start camera on the phone in time. Press Start Camera to ask again.",
            Self::Busy => "Another computer or app is using the phone's camera. Stop it there, then press Start Camera.",
            Self::NoHelper | Self::ControlRefused | Self::Failed => "The phone could not start the camera. Open AnyLeap Companion on the phone, then press Start Camera.",
        }
    }
}

/// Device id, name, protocol and Companion version of an admitted phone.
type Admitted = (String, String, u32, Option<(u32, String)>);

struct Peer {
    conn: quinn::Connection,
    name: String,
    /// The protocol version the phone said it speaks.
    proto: u32,
    /// The Companion's version as this connection told it, already cleaned.
    app: Option<(u32, String)>,
    /// The control stream; held while `Welcome` is written so nothing overtakes it.
    send: Arc<tokio::sync::Mutex<quinn::SendStream>>,
    /// The transfer streams open on this connection, both directions together.
    slots: Slots,
    /// `None` until told: a phone below 14, or one without the helper in its build.
    control: Option<PhoneControl>,
    /// Datagram routes (Phone Sound and RTT) of this connection.
    dgrams: SoundDatagramHub,
}

pub struct LinkServer {
    endpoint: quinn::Endpoint,
    port: u16,
    identity: Arc<LinkIdentity>,
    store: Arc<PhoneTrustStore>,
    window: Arc<PairingWindow>,
    connected: Mutex<HashMap<String, Peer>>,
    events: broadcast::Sender<ServerEvent>,
    pending: Semaphore,
    /// Who takes the streams a phone opens; set by `PhoneLink`.
    streams: Mutex<StreamHook>,
    /// Direct TLS 1.3 media listener for the phone helper (SPEC-52).
    direct: DirectMediaServer,
}

impl LinkServer {
    /// Must be called inside a tokio runtime.
    pub async fn start(
        bind: SocketAddr,
        identity: Arc<LinkIdentity>,
        store: Arc<PhoneTrustStore>,
        window: Arc<PairingWindow>,
    ) -> Result<Arc<Self>, String> {
        let endpoint = server_endpoint(&identity.id, bind).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AddrInUse {
                format!("Port {} is in use", bind.port())
            } else {
                format!("Could not listen on UDP port {}: {e}", bind.port())
            }
        })?;
        let port = endpoint.local_addr().map_err(|e| e.to_string())?.port();
        let direct = DirectMediaServer::start(identity.as_ref())?;
        let server = Arc::new(Self {
            endpoint: endpoint.clone(),
            port,
            identity,
            store,
            window,
            connected: Mutex::default(),
            events: broadcast::channel(32).0,
            pending: Semaphore::new(MAX_PENDING),
            streams: Mutex::default(),
            direct,
        });
        let accepting = Arc::clone(&server);
        tokio::spawn(async move {
            // Ends when the endpoint is closed by `stop`.
            while let Some(incoming) = endpoint.accept().await {
                tokio::spawn(Arc::clone(&accepting).handle(incoming));
            }
        });
        Ok(server)
    }

    /// Hands the phones' transfer streams to this hook's handler (refused while none is set).
    pub fn use_stream_hook(&self, hook: StreamHook) {
        *self.streams.lock().unwrap() = hook;
    }

    /// The slots of a connected phone's transfer streams, for streams this PC opens.
    pub fn slots(&self, device_id: &str) -> Option<Slots> {
        self.connected
            .lock()
            .unwrap()
            .get(device_id)
            .map(|p| p.slots.clone())
    }

    /// Opens a stream towards a connected phone that speaks transfer streams. It takes one of
    /// the connection's eight slots first (waiting for one, but not for ever) and the permit
    /// must be kept until the stream is over. Nothing is written to the stream.
    pub async fn open_stream(
        &self,
        device_id: &str,
    ) -> Result<(OwnedSemaphorePermit, quinn::SendStream, quinn::RecvStream), String> {
        let (conn, proto, slots) = {
            let connected = self.connected.lock().unwrap();
            let peer = connected
                .get(device_id)
                .ok_or("The phone is not connected")?;
            (peer.conn.clone(), peer.proto, peer.slots.clone())
        };
        if !may_open(proto) {
            return Err("The phone needs a newer AnyLeap".to_string());
        }
        let permit = timeout(SLOT_WAIT, slots.take())
            .await
            .map_err(|_| "The phone is busy with other transfers".to_string())?;
        let (send, recv) = timeout(OPEN_WAIT, conn.open_bi())
            .await
            .map_err(|_| "The phone did not answer".to_string())?
            .map_err(|_| "The phone is not connected".to_string())?;
        Ok((permit, send, recv))
    }

    /// A request to the phone: its head, then its answer frame. For answers that announce bytes
    /// the bytes follow on the returned stream; the permit is kept until it is dropped.
    pub async fn request(
        &self,
        device_id: &str,
        head: FromPc,
    ) -> Result<(TransferAnswer, quinn::RecvStream, OwnedSemaphorePermit), String> {
        self.request_within(device_id, head, REQUEST_WAIT).await
    }

    /// `request` with its own limit for the answer, for what takes the phone longer to make
    /// (the first list of a big gallery).
    pub async fn request_within(
        &self,
        device_id: &str,
        head: FromPc,
        wait: Duration,
    ) -> Result<(TransferAnswer, quinn::RecvStream, OwnedSemaphorePermit), String> {
        let (permit, mut send, mut recv) = self.open_stream(device_id).await?;
        write_frame(&mut send, &head)
            .await
            .map_err(|_| "The phone is not connected".to_string())?;
        let _ = send.set_priority(-1);
        let _ = send.finish();
        match timeout(wait, transfer::read_answer(&mut recv)).await {
            Ok(Some(answer)) => Ok((answer, recv, permit)),
            _ => Err("The phone did not answer".to_string()),
        }
    }

    /// Asks the phone for its camera and waits for the tap. Dropping the future while it
    /// waits gives the request up, which the phone learns.
    #[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
    pub async fn open_camera(
        &self,
        device_id: &str,
        want: CameraWant,
        retry: bool,
    ) -> Result<VideoStream, VideoRefusal> {
        self.open_camera_within(device_id, want, retry, CAMERA_TAP_WAIT)
            .await
    }

    #[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
    pub(crate) async fn open_camera_within(
        &self,
        device_id: &str,
        want: CameraWant,
        retry: bool,
        wait: Duration,
    ) -> Result<VideoStream, VideoRefusal> {
        let head = FromPc::Camera { want, retry };
        self.open_video(device_id, head, CAMERA_PROTO, wait, None)
            .await
    }

    /// Asks the phone to show its screen and waits for the tap and Android's question.
    /// Dropping the future while it waits gives the request up, which the phone learns.
    pub async fn open_screen(
        &self,
        device_id: &str,
        want: ScreenWant,
        retry: bool,
    ) -> Result<VideoStream, VideoRefusal> {
        let head = FromPc::Screen { want, retry };
        self.open_video(device_id, head, SCREEN_PROTO, SCREEN_TAP_WAIT, None)
            .await
    }

    /// The screen through the phone helper (SPEC-45): no question of Android's. `NoHelper`
    /// means the phone has none for this and takes `open_screen`. `sound` asks for the phone's
    /// sound with it (SPEC-50); a phone that does not say it can sends none.
    pub async fn open_mirror(
        &self,
        device_id: &str,
        want: ScreenWant,
        retry: bool,
    ) -> Result<VideoStream, VideoRefusal> {
        self.open_mirror_with(device_id, want, retry, false, MirrorSettings::default())
            .await
    }

    /// `open_mirror` with sound (SPEC-50) and the phone-side settings of the window (SPEC-45).
    /// Sound is sent only to a phone whose `Control` names it; otherwise the mirror goes on
    /// without.
    pub(crate) async fn open_mirror_with(
        &self,
        device_id: &str,
        want: ScreenWant,
        retry: bool,
        want_sound: bool,
        settings: MirrorSettings,
    ) -> Result<VideoStream, VideoRefusal> {
        let sound = want_sound && self.control(device_id).is_some_and(|c| c.sound);
        let (direct, direct_rx) = self.direct_target(device_id);
        let head = FromPc::Mirror {
            want,
            codec: MirrorCodec::H264,
            retry,
            sound,
            stay_awake: settings.stay_awake,
            show_touches: settings.show_touches,
            screen_off: settings.screen_off,
            direct,
        };
        self.open_video(device_id, head, MIRROR_PROTO, SCREEN_TAP_WAIT, direct_rx)
            .await
    }

    /// The phone's sound alone or attached to a running helper mirror (SPEC-50). Nothing is
    /// sent to a phone whose `Control` does not name `sound`.
    pub(crate) async fn open_phone_sound(
        &self,
        device_id: &str,
        mirror: bool,
        retry: bool,
    ) -> Result<PhoneSoundStream, PhoneSoundRefusal> {
        match self.peer_proto(device_id) {
            None => return Err(PhoneSoundRefusal::Offline),
            Some(proto) if proto < MIRROR_PROTO => return Err(PhoneSoundRefusal::TooOld),
            Some(_) => {}
        }
        if !self.control(device_id).is_some_and(|c| c.sound) {
            return Err(PhoneSoundRefusal::TooOld);
        }
        let dgrams = self.dgrams(device_id).ok_or(PhoneSoundRefusal::Offline)?;
        self.speaks(device_id, MIRROR_PROTO)
            .map_err(|_| PhoneSoundRefusal::Offline)?;
        let (permit, mut send, mut recv) = self
            .open_stream(device_id)
            .await
            .map_err(|_| PhoneSoundRefusal::Offline)?;
        let (direct, direct_rx) = self.direct_target(device_id);
        let head = FromPc::PhoneSound {
            mirror,
            retry,
            direct,
        };
        write_frame(&mut send, &head)
            .await
            .map_err(|_| PhoneSoundRefusal::Offline)?;
        let _ = send.finish();
        let wait = if retry || mirror {
            REQUEST_WAIT
        } else {
            SCREEN_TAP_WAIT
        };
        let Ok(answer) = timeout(wait, transfer::read_answer(&mut recv)).await else {
            return Err(PhoneSoundRefusal::NobodyAnswered);
        };
        match answer {
            Some(TransferAnswer::Bytes { .. }) | Some(TransferAnswer::Ok) => Ok(PhoneSoundStream {
                send,
                recv,
                permit,
                dgrams,
                direct: direct_rx,
            }),
            Some(TransferAnswer::NotAllowed) => Err(PhoneSoundRefusal::Declined),
            Some(TransferAnswer::Busy) => Err(PhoneSoundRefusal::Busy),
            Some(TransferAnswer::Gone) => Err(PhoneSoundRefusal::NoHelper),
            None if !self.is_live(device_id) => Err(PhoneSoundRefusal::Offline),
            _ => Err(PhoneSoundRefusal::Failed),
        }
    }

    /// Best effort: tells the phone the phone's sound stopped.
    pub(crate) async fn end_phone_sound(&self, device_id: &str) {
        if self.control(device_id).is_some_and(|c| c.sound)
            && self.speaks(device_id, MIRROR_PROTO).is_ok()
        {
            let end = self.request(device_id, FromPc::PhoneSoundEnd {});
            let _ = timeout(VIDEO_END_WAIT, end).await;
        }
    }

    /// The phone's microphone on the PC (SPEC-51). Nothing is sent to a phone below protocol 15
    /// or whose `Control` does not name `mic`.
    pub(crate) async fn open_phone_mic(
        &self,
        device_id: &str,
        retry: bool,
    ) -> Result<PhoneMicStream, PhoneMicRefusal> {
        match self.peer_proto(device_id) {
            None => return Err(PhoneMicRefusal::Offline),
            Some(proto) if proto < PHONE_MIC_PROTO => return Err(PhoneMicRefusal::TooOld),
            Some(_) => {}
        }
        if !self.control(device_id).is_some_and(|c| c.mic) {
            return Err(PhoneMicRefusal::TooOld);
        }
        if !self.is_live(device_id) {
            return Err(PhoneMicRefusal::Offline);
        }
        let head = FromPc::PhoneMic { retry };
        let (permit, mut send, mut recv) = self
            .open_stream(device_id)
            .await
            .map_err(|_| PhoneMicRefusal::Offline)?;
        write_frame(&mut send, &head)
            .await
            .map_err(|_| PhoneMicRefusal::Offline)?;
        let _ = send.finish();
        let wait = if retry { REQUEST_WAIT } else { SCREEN_TAP_WAIT };
        let Ok(answer) = timeout(wait, transfer::read_answer(&mut recv)).await else {
            return Err(PhoneMicRefusal::NobodyAnswered);
        };
        match answer {
            Some(TransferAnswer::Bytes { .. }) => Ok(PhoneMicStream { send, recv, permit }),
            Some(TransferAnswer::NotAllowed) => Err(PhoneMicRefusal::Declined),
            Some(TransferAnswer::Busy) => Err(PhoneMicRefusal::Busy),
            None if !self.is_live(device_id) => Err(PhoneMicRefusal::Offline),
            _ => Err(PhoneMicRefusal::Failed),
        }
    }

    /// Best effort: tells the phone the microphone stopped.
    pub(crate) async fn end_phone_mic(&self, device_id: &str) {
        if self.control(device_id).is_some_and(|c| c.mic)
            && self.speaks(device_id, PHONE_MIC_PROTO).is_ok()
        {
            let end = self.request(device_id, FromPc::PhoneMicEnd {});
            let _ = timeout(VIDEO_END_WAIT, end).await;
        }
    }

    /// Flex through the phone helper (SPEC-45 §8). A phone that does not say it can do it is
    /// sent nothing of it: an older Companion does not know the head.
    pub(crate) async fn open_flex(
        &self,
        device_id: &str,
        session: u32,
        want: FlexWant,
        retry: bool,
    ) -> Result<VideoStream, VideoRefusal> {
        self.speaks_flex(device_id)?;
        let (direct, direct_rx) = self.direct_target(device_id);
        let head = FromPc::Flex {
            session,
            want,
            retry,
            direct,
        };
        self.open_video(device_id, head, MIRROR_PROTO, SCREEN_TAP_WAIT, direct_rx)
            .await
    }

    /// One command for the Flex of `session`: what the phone answered.
    pub(crate) async fn flex_do(
        &self,
        device_id: &str,
        session: u32,
        act: FlexAct,
    ) -> Result<TransferAnswer, String> {
        self.speaks_flex(device_id)
            .map_err(|_| "This phone cannot do that without debugging.".to_string())?;
        let head = FromPc::FlexDo { session, act };
        self.request(device_id, head)
            .await
            .map(|(answer, _, _)| answer)
    }

    /// A command of the taskbar or the load panel: the JSON the phone answered, or the word for
    /// why there is none.
    pub(crate) async fn flex_read(
        &self,
        device_id: &str,
        session: u32,
        act: FlexAct,
    ) -> Result<Result<Vec<u8>, TransferAnswer>, String> {
        self.speaks_flex(device_id)
            .map_err(|_| "This phone cannot do that without debugging.".to_string())?;
        let head = FromPc::FlexDo { session, act };
        let (answer, mut recv, _permit) = self.request_within(device_id, head, FLEX_WAIT).await?;
        if !matches!(answer, TransferAnswer::Bytes { .. }) {
            return Ok(Err(answer));
        }
        match timeout(FLEX_WAIT, recv.read_to_end(MAX_FLEX_REPLY)).await {
            Ok(Ok(bytes)) => Ok(Ok(bytes)),
            _ => Err("The phone's answer could not be read.".to_string()),
        }
    }

    /// The user closed the Flex window. Best effort, like `end_screen`.
    pub(crate) async fn end_flex(&self, device_id: &str, session: u32) {
        if self.speaks_flex(device_id).is_ok() {
            let end = self.request(device_id, FromPc::FlexEnd { session });
            let _ = timeout(VIDEO_END_WAIT, end).await;
        }
    }

    fn speaks_flex(&self, device_id: &str) -> Result<(), VideoRefusal> {
        self.speaks(device_id, MIRROR_PROTO)?;
        match self.control(device_id) {
            Some(control) if control.flex => Ok(()),
            _ => Err(VideoRefusal::TooOld),
        }
    }

    async fn open_video(
        &self,
        device_id: &str,
        head: FromPc,
        since: u32,
        wait: Duration,
        direct_rx: Option<oneshot::Receiver<AsyncTlsStream>>,
    ) -> Result<VideoStream, VideoRefusal> {
        self.speaks(device_id, since)?;
        let lost = |_| VideoRefusal::Offline;
        // Both halves stay as they are: the PC's carries the receipts.
        let (permit, mut send, mut recv) = self.open_stream(device_id).await.map_err(lost)?;
        write_frame(&mut send, &head)
            .await
            .map_err(|_| VideoRefusal::Offline)?;
        let Ok(answer) = timeout(wait, transfer::read_answer(&mut recv)).await else {
            return Err(VideoRefusal::NobodyTapped);
        };
        match answer {
            Some(TransferAnswer::Bytes { mime, .. }) => {
                let direct_mime = matches!(mime.as_str(), DIRECT_VIDEO_MIME | DIRECT_CONTROL_MIME);
                if direct_mime && direct_rx.is_none() {
                    return Err(VideoRefusal::Failed);
                }
                let control_mime = matches!(mime.as_str(), CONTROL_MIME | DIRECT_CONTROL_MIME);
                Ok(VideoStream {
                    send,
                    recv,
                    permit,
                    lowered_fps: lowered_rate(&mime),
                    control: matches!(head, FromPc::Mirror { .. } | FromPc::Flex { .. })
                        && control_mime,
                    direct: if direct_mime { direct_rx } else { None },
                })
            }
            Some(TransferAnswer::NotAllowed) => Err(VideoRefusal::Declined),
            Some(TransferAnswer::Busy) => Err(VideoRefusal::Busy),
            Some(TransferAnswer::Gone)
                if matches!(head, FromPc::Mirror { .. } | FromPc::Flex { .. }) =>
            {
                Err(VideoRefusal::NoHelper)
            }
            None if !self.is_live(device_id) => Err(VideoRefusal::Offline),
            _ => Err(VideoRefusal::Failed),
        }
    }

    /// The phone's cameras, for a phone whose Companion can stream one.
    pub async fn camera_list(&self, device_id: &str) -> Result<Vec<CameraWire>, VideoRefusal> {
        self.speaks(device_id, CAMERA_PROTO)?;
        let (answer, mut recv, _permit) = self
            .request(device_id, FromPc::Cameras {})
            .await
            .map_err(|_| VideoRefusal::Offline)?;
        let TransferAnswer::Bytes { .. } = answer else {
            return Err(VideoRefusal::Failed);
        };
        let bytes = timeout(REQUEST_WAIT, recv.read_to_end(MAX_CAMERA_LIST))
            .await
            .map_err(|_| VideoRefusal::Failed)?
            .map_err(|_| VideoRefusal::Failed)?;
        serde_json::from_slice(&bytes)
            .map(cap_cameras)
            .map_err(|_| VideoRefusal::Failed)
    }

    /// The user stopped the camera on this PC. Best effort: a phone that does not answer
    /// ends its service by itself.
    #[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
    pub async fn end_camera(&self, device_id: &str) {
        self.end_video(device_id, FromPc::CameraEnd {}, CAMERA_PROTO)
            .await;
    }

    /// The user closed the screen's window. Best effort, like `end_camera`.
    pub async fn end_screen(&self, device_id: &str) {
        self.end_video(device_id, FromPc::ScreenEnd {}, SCREEN_PROTO)
            .await;
    }

    async fn end_video(&self, device_id: &str, head: FromPc, since: u32) {
        if self.speaks(device_id, since).is_ok() {
            let end = self.request(device_id, head);
            let _ = timeout(VIDEO_END_WAIT, end).await;
        }
    }

    /// Asks the phone to play PC sound (SPEC-48). An older Companion (`proto < 13`) is never sent one.
    pub async fn open_sound(
        &self,
        device_id: &str,
        retry: bool,
    ) -> Result<SoundStream, SoundRefusal> {
        self.speaks_sound(device_id)?;
        let head = FromPc::PcSound {
            sample_rate: AUDIO_SAMPLE_RATE,
            channels: AUDIO_CHANNELS,
            frame_ms: AUDIO_FRAME_MS,
            retry,
        };
        let (permit, mut send, mut recv) = self
            .open_stream(device_id)
            .await
            .map_err(|_| SoundRefusal::Offline)?;
        write_frame(&mut send, &head)
            .await
            .map_err(|_| SoundRefusal::Offline)?;
        let wait = if retry { REQUEST_WAIT } else { SOUND_ASK_WAIT };
        let Ok(answer) = timeout(wait, transfer::read_answer(&mut recv)).await else {
            return Err(SoundRefusal::NobodyAnswered);
        };
        match answer {
            Some(TransferAnswer::Bytes { .. }) => Ok(SoundStream { send, recv, permit }),
            Some(TransferAnswer::NotAllowed) => Err(SoundRefusal::Declined),
            Some(TransferAnswer::Busy) => Err(SoundRefusal::Busy),
            None if !self.is_live(device_id) => Err(SoundRefusal::Offline),
            _ => Err(SoundRefusal::Failed),
        }
    }

    /// Best effort: tells the phone PC sound stopped.
    pub async fn end_sound(&self, device_id: &str) {
        if self.speaks_sound(device_id).is_ok() {
            let end = self.request(device_id, FromPc::PcSoundEnd {});
            let _ = timeout(VIDEO_END_WAIT, end).await;
        }
    }

    fn speaks_sound(&self, device_id: &str) -> Result<(), SoundRefusal> {
        match self.peer_proto(device_id) {
            None => Err(SoundRefusal::Offline),
            Some(proto) if proto < PC_SOUND_PROTO => Err(SoundRefusal::TooOld),
            Some(_) => Ok(()),
        }
    }

    /// Datagram routes of a connected phone's session.
    fn dgrams(&self, device_id: &str) -> Option<SoundDatagramHub> {
        self.connected
            .lock()
            .unwrap()
            .get(device_id)
            .map(|p| p.dgrams.clone())
    }

    /// What a connected phone last said of being controlled by this PC.
    pub(crate) fn control(&self, device_id: &str) -> Option<PhoneControl> {
        self.connected.lock().unwrap().get(device_id)?.control
    }

    pub(crate) fn speaks(&self, device_id: &str, since: u32) -> Result<(), VideoRefusal> {
        match self.peer_proto(device_id) {
            None => Err(VideoRefusal::Offline),
            Some(proto) if proto < since => Err(VideoRefusal::TooOld),
            Some(_) => Ok(()),
        }
    }

    fn is_live(&self, device_id: &str) -> bool {
        let connected = self.connected.lock().unwrap();
        connected
            .get(device_id)
            .is_some_and(|p| p.conn.close_reason().is_none())
    }

    pub fn local_port(&self) -> u16 {
        self.port
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.events.subscribe()
    }

    pub fn connected_device_ids(&self) -> Vec<String> {
        self.connected.lock().unwrap().keys().cloned().collect()
    }

    /// The protocol version a connected phone speaks.
    pub fn peer_proto(&self, device_id: &str) -> Option<u32> {
        self.connected
            .lock()
            .unwrap()
            .get(device_id)
            .map(|p| p.proto)
    }

    /// What a connected phone said its Companion is, `None` if it said nothing.
    pub fn app_version(&self, device_id: &str) -> Option<(u32, String)> {
        self.connected.lock().unwrap().get(device_id)?.app.clone()
    }

    pub fn remote_ip(&self, device_id: &str) -> Option<String> {
        let connected = self.connected.lock().unwrap();
        Some(
            connected
                .get(device_id)?
                .conn
                .remote_address()
                .ip()
                .to_string(),
        )
    }

    fn peer_ip(&self, device_id: &str) -> Option<IpAddr> {
        let connected = self.connected.lock().unwrap();
        Some(connected.get(device_id)?.conn.remote_address().ip())
    }

    /// Registers a single-use direct media token for this phone's connected IP (SPEC-52).
    fn direct_target(
        &self,
        device_id: &str,
    ) -> (
        Option<DirectTarget>,
        Option<oneshot::Receiver<AsyncTlsStream>>,
    ) {
        let Some(ip) = self.peer_ip(device_id) else {
            return (None, None);
        };
        match self.direct.register(ip) {
            Some((target, rx)) => (Some(target), Some(rx)),
            None => (None, None),
        }
    }

    /// Best effort: a phone that is gone gets nothing, and its handler notices that.
    pub async fn send(&self, device_id: &str, msg: &PhoneMsg) {
        let send = self
            .connected
            .lock()
            .unwrap()
            .get(device_id)
            .map(|p| p.send.clone());
        if let Some(send) = send {
            let _ = timeout(CLOSE_TIMEOUT, async {
                write_frame(&mut *send.lock().await, msg).await
            })
            .await;
        }
    }

    fn sample_rtt(
        self: Arc<Self>,
        conn: quinn::Connection,
        dgrams: SoundDatagramHub,
        device_id: String,
        name: String,
    ) {
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval(RTT_INTERVAL);
            loop {
                tokio::select! {
                    _ = conn.closed() => return,
                    _ = ticks.tick() => {}
                }
                // A fresh Ping/Pong measurement recovers as soon as the route is clean, where
                // QUIC's smoothed RTT decays only slowly from an old bufferbloated sample.
                let rtt_ms = match dgrams.measure_rtt(RTT_PING_TIMEOUT).await {
                    Some(ms) => ms,
                    None => conn.rtt().as_millis().min(u32::MAX.into()) as u32,
                };
                let _ = self.events.send(ServerEvent::Rtt(LinkStatus {
                    device_id: device_id.clone(),
                    name: name.clone(),
                    connected: true,
                    rtt_ms: Some(rtt_ms),
                }));
            }
        });
    }

    pub fn disconnect(&self, device_id: &str) {
        let mut connected = self.connected.lock().unwrap();
        if let Some(peer) = connected.remove(device_id) {
            peer.dgrams.shutdown();
            peer.conn.close(0u32.into(), b"disconnected");
            self.emit(device_id, peer.name, false);
        }
    }

    /// Tell a connected phone it has been removed, then close. `true` when it read that.
    pub async fn unpair(&self, device_id: &str) -> bool {
        let removed = self.connected.lock().unwrap().remove(device_id);
        let Some(peer) = removed else { return false };
        // Delivered before returning, because the caller may stop the server next. The phone
        // closes once it has read it: closing from here first would discard the frame.
        let told = timeout(CLOSE_TIMEOUT, async {
            let mut send = peer.send.lock().await;
            write_frame(&mut *send, &PhoneMsg::Unpair {}).await?;
            let _ = send.finish();
            std::io::Result::Ok(peer.conn.closed().await)
        })
        .await;
        let delivered = matches!(told, Ok(Ok(quinn::ConnectionError::ApplicationClosed(_))));
        peer.conn.close(0u32.into(), b"unpaired");
        peer.dgrams.shutdown();
        // Emitted last: the listener stops an idle server, which would cut the delivery.
        self.emit(device_id, peer.name, false);
        delivered
    }

    pub fn fingerprint(&self) -> String {
        self.identity.fingerprint()
    }

    pub fn stop(&self) {
        // The direct media listener goes with the server: no token outlives it.
        self.direct.stop();
        // Drop every connection handle held by a peer and stop its datagram reader before
        // closing, so the endpoint's UDP socket unbinds as soon as the last handle is gone.
        let peers: Vec<Peer> = self
            .connected
            .lock()
            .unwrap()
            .drain()
            .map(|(_, p)| p)
            .collect();
        for peer in &peers {
            peer.dgrams.shutdown();
        }
        self.endpoint.close(0u32.into(), b"shutdown");
        drop(peers);
    }

    /// Resolves once every connection has drained after `stop`.
    pub async fn closed(&self) {
        self.endpoint.wait_idle().await;
    }

    fn emit(&self, device_id: &str, name: String, connected: bool) {
        // No subscriber is fine.
        let _ = self.events.send(ServerEvent::Status(LinkStatus {
            device_id: device_id.to_string(),
            name,
            connected,
            rtt_ms: None,
        }));
    }

    /// Decide whether the `Hello` sender is let in; pairs it when its proof is valid.
    fn admit(
        &self,
        first: Option<PhoneMsg>,
        fp: &str,
        remote_ip: String,
    ) -> Result<Admitted, RefuseReason> {
        let Some(PhoneMsg::Hello {
            proto,
            device_id,
            name,
            proof,
            app,
        }) = first
        else {
            return Err(RefuseReason::NotPaired);
        };
        if proto < PHONE_PROTO_MIN {
            return Err(RefuseReason::ProtocolTooOld);
        }
        // Before any proof check, so a mismatched id cannot burn the token.
        if fp.get(..16) != Some(device_id.as_str()) {
            return Err(RefuseReason::NotPaired);
        }
        let name: String = name.chars().take(MAX_NAME_CHARS).collect();
        let known = self.store.by_fingerprint(fp);
        // Where the next beacons for this phone go. Written only when it changed.
        if let Some(phone) = known
            .as_ref()
            .filter(|p| p.last_address.as_ref() != Some(&remote_ip))
        {
            self.store.update(&phone.device_id, |p| {
                p.last_address = Some(remote_ip.clone())
            });
        }
        if known.is_none() {
            let proof = proof.ok_or(RefuseReason::NotPaired)?;
            self.window.check(&proof)?;
            let paired_at_ms = now_ms();
            self.store.upsert(PairedPhone {
                device_id: device_id.clone(),
                name: name.clone(),
                fingerprint: fp.to_string(),
                last_address: Some(remote_ip),
                paired_at_ms,
                hw_serial: None,
                not_same: Vec::new(),
            });
            eprintln!("[phone-link] paired {device_id}");
        }
        let app = app.map(|a| install::told_version(a.code, &a.name));
        Ok((device_id, name, proto, app))
    }

    async fn handle(self: Arc<Self>, incoming: quinn::Incoming) {
        let Ok(conn) = incoming.await else { return };
        let Some(fp) = peer_fingerprint(&conn) else {
            conn.close(1u32.into(), b"no certificate");
            return;
        };
        // Paired certificates skip the cap, so strangers cannot lock out a known phone.
        let slot = if self.store.by_fingerprint(&fp).is_some() {
            None
        } else {
            let Ok(slot) = self.pending.try_acquire() else {
                conn.close(1u32.into(), b"busy");
                return;
            };
            Some(slot)
        };
        let Ok(Ok((mut send, mut recv))) = timeout(HANDSHAKE_TIMEOUT, conn.accept_bi()).await
        else {
            conn.close(1u32.into(), b"no control stream");
            return;
        };
        let first = match timeout(
            HANDSHAKE_TIMEOUT,
            read_frame_capped::<_, PhoneMsg>(&mut recv, MAX_HELLO),
        )
        .await
        {
            Ok(first) => first.ok().flatten(),
            Err(_) => {
                conn.close(1u32.into(), b"no hello");
                return;
            }
        };

        let remote_ip = conn.remote_address().ip().to_string();
        // Pairing writes the trust store: not on a runtime thread, the phone is waiting.
        let admitted = {
            let (server, fp) = (self.clone(), fp.clone());
            tokio::task::spawn_blocking(move || server.admit(first, &fp, remote_ip)).await
        };
        // An admission that did not finish (panic, shutdown) is no answer: a phone told
        // `NotPaired` forgets this PC. The connection closes and the phone tries again.
        let Some(admitted) = finished(admitted) else {
            conn.close(1u32.into(), b"admission failed");
            return;
        };
        let (device_id, name, proto, app) = match admitted {
            Ok(admitted) => admitted,
            Err(reason) => {
                let _ = write_frame(&mut send, &PhoneMsg::Refused { reason }).await;
                let _ = send.finish();
                // The phone closes once it has read the reply; closing first would discard it.
                let read = timeout(CLOSE_TIMEOUT, conn.closed()).await;
                conn.close(2u32.into(), b"refused");
                if reason == RefuseReason::NotPaired
                    && matches!(read, Ok(quinn::ConnectionError::ApplicationClosed(_)))
                    && self.store.is_buried(&fp, now_ms())
                {
                    self.store.unbury(&fp);
                    let _ = self.events.send(ServerEvent::Forgotten);
                }
                return;
            }
        };

        drop(slot);

        let send = Arc::new(tokio::sync::Mutex::new(send));
        let slots = Slots::new();
        let dgrams = SoundDatagramHub::new(conn.clone());
        let mut writer = send.lock().await;
        // Registered before `Welcome`, so a welcomed phone is always listed.
        {
            let mut connected = self.connected.lock().unwrap();
            let peer = Peer {
                conn: conn.clone(),
                name: name.clone(),
                proto,
                app,
                send: send.clone(),
                slots: slots.clone(),
                control: None,
                dgrams: dgrams.clone(),
            };
            if let Some(older) = connected.insert(device_id.clone(), peer) {
                older.conn.close(0u32.into(), b"replaced");
            }
            self.emit(&device_id, name.clone(), true);
        }
        // An unpair that ran during this handshake may have missed the entry above.
        if self.store.by_fingerprint(&fp).is_none() {
            self.disconnect(&device_id);
            return;
        }

        let welcome = PhoneMsg::Welcome {
            proto: PHONE_PROTO_VERSION,
            pc_id: self.identity.pc_id(),
            pc_name: pc_name(),
        };
        let welcomed = write_frame(&mut *writer, &welcome).await.is_ok();
        drop(writer);
        if welcomed {
            dgrams.spawn_reader();
            Arc::clone(&self).sample_rtt(conn.clone(), dgrams.clone(), device_id.clone(), name);
            let hook = self.streams.lock().unwrap().clone();
            accept_streams(hook, device_id.clone(), proto, conn.clone(), slots);
            while let Ok(Some(msg)) = read_frame_skip_unknown::<_, PhoneMsg>(&mut recv).await {
                let event = match msg {
                    PhoneMsg::Unpair {} => {
                        eprintln!("[phone-link] {device_id} unpaired itself");
                        self.store.remove(&device_id);
                        self.disconnect(&device_id);
                        dgrams.shutdown();
                        return;
                    }
                    PhoneMsg::Overview { ov } => ServerEvent::Overview {
                        device_id: device_id.clone(),
                        ov: Box::new(ov),
                    },
                    PhoneMsg::DebugState(state) => ServerEvent::Debug {
                        device_id: device_id.clone(),
                        state,
                    },
                    // Capped again: the sender is not trusted to have done it.
                    PhoneMsg::Notifications { items } => ServerEvent::Notifications {
                        device_id: device_id.clone(),
                        items: cap_snapshot(items),
                    },
                    PhoneMsg::ForwardingApps { apps } => ServerEvent::ForwardingApps {
                        device_id: device_id.clone(),
                        apps: cap_apps(apps),
                    },
                    PhoneMsg::Dnd(state) => ServerEvent::Dnd {
                        device_id: device_id.clone(),
                        state,
                    },
                    PhoneMsg::Access { can_manage } => ServerEvent::Access {
                        device_id: device_id.clone(),
                        can_manage,
                    },
                    PhoneMsg::ActionResult { id, result } => ServerEvent::ActionResult {
                        device_id: device_id.clone(),
                        id,
                        result,
                    },
                    PhoneMsg::MoneyBatch {
                        epoch,
                        from,
                        items,
                        up_to,
                        more,
                        removed,
                    } => ServerEvent::MoneyBatch {
                        device_id: device_id.clone(),
                        batch: Box::new(cap_batch(MoneyBatch {
                            epoch,
                            from,
                            items,
                            up_to,
                            more,
                            removed,
                        })),
                    },
                    PhoneMsg::DataRules(mut rules) => {
                        // Only the choices the phone offers; anything else: this PC decides.
                        rules.history_days =
                            rules.history_days.filter(|d| matches!(d, 0 | 7 | 30 | 90));
                        ServerEvent::DataRules {
                            device_id: device_id.clone(),
                            rules,
                        }
                    }
                    PhoneMsg::MediaAccess { mode } => ServerEvent::MediaAccess {
                        device_id: device_id.clone(),
                        mode,
                    },
                    PhoneMsg::Control {
                        allowed,
                        helper,
                        flex,
                        sound,
                        mic,
                    } => {
                        let mut connected = self.connected.lock().unwrap();
                        if let Some(peer) = connected
                            .get_mut(&device_id)
                            .filter(|p| p.conn.stable_id() == conn.stable_id())
                        {
                            peer.control = Some(PhoneControl {
                                allowed,
                                helper,
                                flex,
                                sound,
                                mic,
                            });
                        }
                        ServerEvent::Control {
                            device_id: device_id.clone(),
                        }
                    }
                    PhoneMsg::MoneyConfig(cfg) => ServerEvent::MoneyConfig {
                        device_id: device_id.clone(),
                        cfg: Box::new(cap_money_config(cfg)),
                    },
                    _ => continue,
                };
                let _ = self.events.send(event);
            }
        }
        dgrams.shutdown();
        // Closing a closed connection would hide that the phone closed it, which is how
        // `unpair` knows it was read.
        if conn.close_reason().is_none() {
            conn.close(0u32.into(), b"bye");
        }

        let mut connected = self.connected.lock().unwrap();
        // A newer connection for this phone owns the entry now.
        if connected
            .get(&device_id)
            .is_some_and(|p| p.conn.stable_id() == conn.stable_id())
        {
            if let Some(peer) = connected.remove(&device_id) {
                self.emit(&device_id, peer.name, false);
            }
        }
    }
}

/// The result of a blocking task, `None` when the task itself failed.
fn finished<T>(joined: Result<T, tokio::task::JoinError>) -> Option<T> {
    joined.ok()
}

pub fn pc_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "AnyLeap-PC".to_string())
}

#[cfg(test)]
mod admission_tests {
    use super::finished;

    #[tokio::test]
    async fn an_admission_that_panics_is_no_answer() {
        let panicked = tokio::task::spawn_blocking(|| -> u8 { panic!("admit") }).await;
        assert_eq!(finished(panicked), None);
        let done = tokio::task::spawn_blocking(|| 7u8).await;
        assert_eq!(finished(done), Some(7));
    }
}
