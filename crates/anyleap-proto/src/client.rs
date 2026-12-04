//! The phone side of the link (runs inside the Companion through UniFFI).

use crate::beacon::{PcBeacon, BEACON_PORT};
use crate::framing::{read_frame_capped, read_frame_skip_unknown, write_frame};
use crate::phone::{
    AdbTransport, DebugStateWire, PairingProof, PhoneMsg, PhoneOverviewWire, QrPayload,
    RefuseReason, PHONE_PROTO_MIN, PHONE_PROTO_VERSION,
};
use crate::tls::{client_config, fingerprint, peer_fingerprint, Identity};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::watch;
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
const SERVER_NAME: &str = "anyleap-phone";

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

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct QrPairing {
    pub target: PcTarget,
    pub token: String,
}

#[cfg_attr(feature = "ffi", uniffi::export(callback_interface))]
pub trait LinkListener: Send + Sync {
    /// Anything but `Online` voids what `on_adb_presence` and `on_watch` said about this PC.
    fn on_state(&self, pc_id: String, state: LinkState);
    /// Only while `set_rtt_reporting(true)`: at once, then every 5 s.
    fn on_rtt(&self, pc_id: String, rtt_ms: u32);
    /// How this PC currently reaches the phone over adb.
    fn on_adb_presence(&self, pc_id: String, transport: Option<AdbTransport>);
    /// This PC started or stopped showing the Overview: repeat it periodically only while
    /// at least one online PC is watching.
    fn on_watch(&self, pc_id: String, overview: bool);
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

/// What the user compares on both screens: the first 12 hex characters, `XXXX-XXXX-XXXX`.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn short_code(fingerprint: String) -> String {
    let hex: Vec<char> = fingerprint
        .chars()
        .take(12)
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
}

/// What the app last handed over. Kept so that a new connection gets it at once.
#[derive(Clone, Default)]
struct Outbox {
    overview: watch::Sender<Option<PhoneOverviewWire>>,
    debug: watch::Sender<Option<DebugStateWire>>,
    rtt_reporting: watch::Sender<bool>,
}

/// Aborts the task when dropped, so it cannot keep a connection open.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct PcLoop {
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
    listener: Box<dyn LinkListener>,
    outbox: Outbox,
    endpoint: Mutex<Option<quinn::Endpoint>>,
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
        let mut endpoint = quinn::Endpoint::client(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))
            .map_err(unreachable_err)?;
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
            Some(PhoneMsg::Welcome {
                proto,
                pc_id,
                pc_name,
            }) if proto >= PHONE_PROTO_MIN => {
                let target = PcTarget {
                    pc_id,
                    name: pc_name,
                    fingerprint: peer_fingerprint(&conn).unwrap_or_default(),
                    ..target.clone()
                };
                let session = Session {
                    conn,
                    send: Arc::new(tokio::sync::Mutex::new(send)),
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
    async fn feed(self: Arc<Self>, pc_id: String, session: Session) {
        let mut overview = self.outbox.overview.subscribe();
        let mut debug = self.outbox.debug.subscribe();
        let mut reporting = self.outbox.rtt_reporting.subscribe();
        overview.mark_changed();
        debug.mark_changed();
        reporting.mark_changed();
        let mut ticks = tokio::time::interval(RTT_INTERVAL);
        loop {
            let msg = tokio::select! {
                Ok(()) = overview.changed() => overview
                    .borrow_and_update()
                    .clone()
                    .map(|ov| PhoneMsg::Overview { ov }),
                Ok(()) = debug.changed() => (*debug.borrow_and_update()).map(PhoneMsg::DebugState),
                Ok(()) = reporting.changed() => {
                    reporting.borrow_and_update();
                    ticks.reset_immediately();
                    None
                }
                _ = ticks.tick(), if *reporting.borrow() => {
                    let ms = session.conn.rtt().as_millis().min(u32::MAX.into()) as u32;
                    self.listener.on_rtt(pc_id.clone(), ms);
                    None
                }
                else => return,
            };
            if let Some(msg) = msg {
                if write_frame(&mut *session.send.lock().await, &msg)
                    .await
                    .is_err()
                {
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
        mut nudge: watch::Receiver<u64>,
    ) {
        let pc_id = shared.lock().unwrap().pc_id.clone();
        let report = |state| self.listener.on_state(pc_id.clone(), state);
        let mut backoff = FIRST_BACKOFF;
        loop {
            // A nudge from here on cuts the next wait short.
            nudge.borrow_and_update();
            let target = shared.lock().unwrap().clone();
            report(LinkState::Connecting);
            let reason = match self.hello(&target, None).await {
                Ok(Welcomed {
                    session, mut recv, ..
                }) => {
                    *slot.lock().unwrap() = Some(session.clone());
                    backoff = FIRST_BACKOFF;
                    report(LinkState::Online);
                    let feeder = AbortOnDrop(tokio::spawn(
                        Arc::clone(&self).feed(pc_id.clone(), session.clone()),
                    ));
                    loop {
                        match read_frame_skip_unknown::<_, PhoneMsg>(&mut recv).await {
                            Ok(Some(PhoneMsg::Unpair {})) => {
                                slot.lock().unwrap().take();
                                session.conn.close(0u32.into(), b"unpaired");
                                return report(LinkState::Removed);
                            }
                            Ok(Some(PhoneMsg::AdbPresence { transport })) => {
                                self.listener.on_adb_presence(pc_id.clone(), transport)
                            }
                            Ok(Some(PhoneMsg::Watch { overview })) => {
                                self.listener.on_watch(pc_id.clone(), overview)
                            }
                            Ok(Some(_)) => {}
                            _ => break,
                        }
                    }
                    drop(feeder);
                    slot.lock().unwrap().take();
                    "connection lost".to_string()
                }
                Err(LinkError::Refused { reason }) if reason == "not_paired" => {
                    return report(LinkState::Removed)
                }
                Err(e) => e.to_string(),
            };
            report(LinkState::Offline { reason });
            let until = Instant::now() + backoff;
            tokio::select! {
                _ = tokio::time::sleep_until(until) => backoff = (backoff * 2).min(MAX_BACKOFF),
                changed = nudge.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    backoff = FIRST_BACKOFF;
                }
            }
        }
    }
}

/// The phone's links to all its paired PCs. Blocking methods must not be called from an
/// async runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct PhoneLink {
    /// `None` after `shutdown`.
    runtime: Mutex<Option<Runtime>>,
    dialer: Arc<Dialer>,
    pcs: Mutex<HashMap<String, PcLoop>>,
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

    fn spawn_loop(&self, handle: &tokio::runtime::Handle, target: PcTarget) -> PcLoop {
        let session = Arc::new(Mutex::new(None));
        let target = Arc::new(Mutex::new(target));
        let task = handle.spawn(Arc::clone(&self.dialer).keep_linked(
            target.clone(),
            session.clone(),
            self.nudge.subscribe(),
        ));
        PcLoop {
            target,
            task,
            session,
        }
    }

    /// `discover` on another port (tests).
    pub fn discover_on(&self, port: u16, seconds: u32) -> Vec<PcBeaconInfo> {
        let Some(handle) = self.handle() else {
            return Vec::new();
        };
        handle.block_on(async {
            let mut found: HashMap<String, PcBeaconInfo> = HashMap::new();
            let Ok(socket) = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await
            else {
                return Vec::new();
            };
            let deadline = Instant::now() + Duration::from_secs(seconds.into());
            let mut buf = [0u8; 1024];
            while let Ok(Ok((n, from))) =
                tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await
            {
                if let Some(b) = PcBeacon::decode(&buf[..n]) {
                    found.insert(
                        b.pc_id.clone(),
                        PcBeaconInfo {
                            pc_id: b.pc_id,
                            name: b.name,
                            host: from.ip().to_string(),
                            port: b.port,
                            fingerprint: b.fingerprint,
                        },
                    );
                }
            }
            found.into_values().collect()
        })
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl PhoneLink {
    #[cfg_attr(feature = "ffi", uniffi::constructor)]
    pub fn new(
        cert_der: Vec<u8>,
        key_der: Vec<u8>,
        device_name: String,
        listener: Box<dyn LinkListener>,
    ) -> Arc<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("link runtime");
        Arc::new(Self {
            runtime: Mutex::new(Some(runtime)),
            dialer: Arc::new(Dialer {
                cert: cert_der,
                key: key_der,
                device_name,
                listener,
                outbox: Outbox::default(),
                endpoint: Mutex::new(None),
            }),
            pcs: Mutex::default(),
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

    /// Replace the set of PCs; each gets its own reconnect loop.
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
            let kept = current
                .remove(&target.pc_id)
                .filter(|l| *l.target.lock().unwrap() == target && !l.task.is_finished());
            let pc_loop = kept.unwrap_or_else(|| self.spawn_loop(&handle, target.clone()));
            next.insert(target.pc_id, pc_loop);
        }
        // Whatever was left over is dropped, which stops it.
        *current = next;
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

    /// Like `send_overview`.
    pub fn send_debug_state(&self, state: DebugStateWire) {
        self.dialer.outbox.debug.send_replace(Some(state));
    }

    /// Turn `on_rtt` on while the UI is visible. Sends no traffic of its own.
    pub fn set_rtt_reporting(&self, on: bool) {
        self.dialer.outbox.rtt_reporting.send_replace(on);
    }

    /// Blocking. Listens for PC beacons, one entry per PC.
    pub fn discover(&self, seconds: u32) -> Vec<PcBeaconInfo> {
        self.discover_on(BEACON_PORT, seconds)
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
mod tests {
    use super::*;
    use crate::phone::{QrPayload, PHONE_LINK_PORT};

    #[test]
    fn short_code_format() {
        let fp = format!("0123456789abcdef{}", "0".repeat(48));
        assert_eq!(short_code(fp), "0123-4567-89AB");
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
}
