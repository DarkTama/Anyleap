//! Desktop side of the phone link (SPEC-35 Phase 1a). Separate from KVM: own identity,
//! trust store, port and ALPN. The endpoint listens only while at least one phone is
//! paired or a pairing window is open.
#[cfg(test)]
pub(crate) mod camera_tests;
#[cfg(test)]
mod dev_server;
pub mod direct;
pub mod dnd;
pub mod end_dnd;
pub mod flex;
pub(crate) mod flex_apps;
pub mod install;
pub mod linking;
pub mod media;
#[cfg(test)]
mod media_tests;
pub mod money;
pub mod money_sources;
pub mod notifs;
pub mod pairing;
pub mod phone_mic;
pub mod phone_sound;
pub mod screen;
#[cfg(test)]
mod screen_tests;
pub mod server;
pub mod settings;
pub mod sound;
#[cfg(test)]
mod sound_tests;
pub mod store;
pub mod streams;
#[cfg(test)]
mod streams_tests;
#[cfg(test)]
mod tests;
pub(crate) mod toasts;
mod transfer_names;
pub mod transfers;
#[cfg(test)]
mod transfers_tests;

use crate::device_identity::{DeviceInfo, MdnsService, ReconnectTarget};
use crate::kvm::discovery::broadcast_addr;
use crate::phone_hub::feed::PhoneOverviewEvent;
use crate::phone_hub::overview::PhoneOverview;
use anyleap_proto::audio::PC_SOUND_PROTO;
use anyleap_proto::beacon::{PcBeacon, BEACON_PORT};
use anyleap_proto::client::short_code;
use anyleap_proto::dnd::DndWire;
use anyleap_proto::notif::{ActionResult, NotifWire};
use anyleap_proto::phone::{
    AdbTransport, DataRulesWire, DebugStateWire, PhoneMsg, PhoneOverviewWire, QrPayload,
    PHONE_LINK_PORT, PHONE_PROTO_VERSION,
};
use anyleap_proto::video::{CAMERA_PROTO, SCREEN_PROTO};
use linking::{companion_serial, CompanionInfo, CompanionPhone, LinkQuestion};
use pairing::PairingWindow;
use serde::Serialize;
use server::{pc_name, LinkServer, ServerEvent};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use store::{now_ms, ForwardingStore, LinkIdentity, PairedPhone, PhoneTrustStore};
use tauri::{AppHandle, Emitter, Manager};

const STATUS_EVENT: &str = "phone-link-status";
/// Something about a paired phone's device entry changed; the UI lists devices again.
const CHANGED_EVENT: &str = "phone-link-changed";
/// A paired phone's forwarding list or this PC's right to change it arrived.
const SETTINGS_EVENT: &str = "phone-link-settings";
/// A paired phone reported whether Do Not Disturb is on.
const DND_EVENT: &str = "phone-link-dnd";
/// A phone's Money in this PC's vault changed.
const MONEY_EVENT: &str = "phone-link-money";
/// A frozen Companion may not answer its dump at all.
/// While a phone is linked, adb is listed this often so a new adb connection from this PC
/// (a USB plug, say) is claimed soon, also with the window hidden.
const PRESENCE_INTERVAL: Duration = Duration::from_secs(10);
/// A frozen Companion may not answer its dump at all.
const DUMP_TIMEOUT: Duration = Duration::from_secs(3);
const COMPANION_SERVICE: &str = "dev.anyleap.companion/.platform.LinkService";
const BEACON_INTERVAL: Duration = Duration::from_secs(2);
/// The longest an exit waits for the close frames.
const EXIT_CLOSE: Duration = Duration::from_millis(300);
/// While the port is busy: the pause between tries, and the longer one after `RETRY_SOON`.
const RETRY_EVERY: Duration = Duration::from_secs(1);
const RETRY_LATER: Duration = Duration::from_secs(10);
const RETRY_SOON: Duration = Duration::from_secs(30);

/// Adapter names that never carry the phone's LAN (VPN and virtual switches).
const VIRTUAL_ADAPTERS: [&str; 13] = [
    "vpn",
    "tailscale",
    "zerotier",
    "wireguard",
    "openvpn",
    "tap",
    "tun",
    "virtual",
    "vethernet",
    "vmware",
    "hyper-v",
    "docker",
    "wsl",
];

/// A private IPv4 address on an adapter that can be the phone's LAN.
fn is_phone_lan(name: &str, ip: Ipv4Addr) -> bool {
    let name = name.to_lowercase();
    ip.is_private() && !VIRTUAL_ADAPTERS.iter().any(|v| name.contains(v))
}

/// The addresses the pairing QR offers, from `(name, ip, netmask)`.
pub(crate) fn qr_hosts(interfaces: &[(String, Ipv4Addr, Ipv4Addr)]) -> Vec<String> {
    interfaces
        .iter()
        .filter(|(name, ip, _)| is_phone_lan(name, *ip))
        .map(|(_, ip, _)| ip.to_string())
        .collect()
}

/// `(local address, broadcast destination)` per private-LAN interface in `(name, ip, netmask)`.
pub(crate) fn beacon_routes(
    interfaces: &[(String, Ipv4Addr, Ipv4Addr)],
) -> Vec<(Ipv4Addr, SocketAddr)> {
    interfaces
        .iter()
        .filter(|(name, ip, _)| is_phone_lan(name, *ip))
        .map(|(_, ip, mask)| (*ip, (broadcast_addr(*ip, *mask), BEACON_PORT).into()))
        .collect()
}

/// This PC's IPv4 interfaces as `(name, ip, netmask)`.
fn ipv4_interfaces() -> Vec<(String, Ipv4Addr, Ipv4Addr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => Some((i.name, v4.ip, v4.netmask)),
            _ => None,
        })
        .collect()
}

/// `(local address, destination)` for every paired phone that is away: its last address,
/// private LAN only. Unicast reaches a phone whose screen is off, where broadcast does not.
pub(crate) fn unicast_routes(phones: &[PhoneStatus]) -> Vec<(Ipv4Addr, SocketAddr)> {
    phones
        .iter()
        .filter(|p| !p.connected)
        .filter_map(|p| p.phone.last_address.as_deref()?.parse::<Ipv4Addr>().ok())
        .filter(Ipv4Addr::is_private)
        .map(|ip| (Ipv4Addr::UNSPECIFIED, (ip, BEACON_PORT).into()))
        .collect()
}

fn lan_beacon_routes() -> Vec<(Ipv4Addr, SocketAddr)> {
    beacon_routes(&ipv4_interfaces())
}

async fn send_beacon(routes: &[(Ipv4Addr, SocketAddr)], datagram: &[u8]) {
    for (local, dest) in routes {
        // A socket per interface, so the broadcast leaves on that interface.
        let sent = async {
            let socket = tokio::net::UdpSocket::bind((*local, 0)).await?;
            socket.set_broadcast(true)?;
            socket.send_to(datagram, dest).await
        };
        // Best effort: an interface may disappear at any time.
        let _ = sent.await;
    }
}

type BeaconRoutes = Arc<dyn Fn() -> Vec<(Ipv4Addr, SocketAddr)> + Send + Sync>;

/// A removal still to be delivered keeps the server up, so the phone can learn of it.
pub(crate) fn should_listen(store_empty: bool, window_open: bool, tombstones: bool) -> bool {
    !store_empty || window_open || tombstones
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneStatus {
    #[serde(flatten)]
    pub phone: PairedPhone,
    pub connected: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingInfo {
    pub pin: String,
    pub short_code: String,
    pub qr_uri: String,
    pub expires_at_ms: i64,
}

type Notify = Arc<dyn Fn(ServerEvent) + Send + Sync>;

/// What a connected phone last told us.
#[derive(Default)]
struct PhoneLive {
    /// With the time it arrived.
    overview: Option<(PhoneOverviewWire, i64)>,
    debug: Option<DebugStateWire>,
    /// `None` until the first snapshot.
    notifs: Option<Vec<NotifWire>>,
    /// Dismisses and replies awaiting this connection's answer, by request id.
    pending: HashMap<u32, tokio::sync::oneshot::Sender<ActionResult>>,
    rtt_ms: Option<u32>,
    /// What this connection was last told about adb.
    presence_sent: Option<Option<AdbTransport>>,
    /// Whether the phone lets this PC change its settings. `false` until told, and gone
    /// with the connection.
    can_manage: bool,
    /// What the phone lets this PC have. `None` until told.
    rules: Option<DataRulesWire>,
}

#[derive(Default)]
struct Live {
    phones: HashMap<String, PhoneLive>,
    questions: HashMap<String, LinkQuestion>,
    /// `(device_id, hw_serial)` pairs whose adb dump has been asked in this run.
    tried: HashSet<(String, String)>,
    /// adb's last device list, without the phone link entries.
    adb: Vec<DeviceInfo>,
    /// The mDNS services adb saw with that list.
    mdns: Vec<MdnsService>,
    /// The Overview or Devices view is open.
    watching: bool,
}

/// Owns the server's lifecycle; independent of Tauri so it can be tested on loopback.
pub struct PhoneLink {
    bind: SocketAddr,
    identity: Arc<LinkIdentity>,
    store: Arc<PhoneTrustStore>,
    /// The phones' last known forwarding lists.
    forwarding: ForwardingStore,
    /// The last Do Not Disturb state each phone reported. Kept in memory only, and watched so
    /// a state that arrived before a caller started to wait is still seen.
    dnd: tokio::sync::watch::Sender<HashMap<String, DndWire>>,
    window: Arc<PairingWindow>,
    server: Mutex<Option<Arc<LinkServer>>>,
    /// The one task that keeps trying to start a server that did not. Set and cleared under
    /// `lifecycle`.
    retry: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The app is exiting: no server is started any more.
    exiting: AtomicBool,
    /// Serialises start/stop decisions.
    lifecycle: tokio::sync::Mutex<()>,
    notify: Notify,
    live: Mutex<Live>,
    next_action: AtomicU32,
    /// Which notifications were already there, per phone, for the app's run.
    notif_seen: Mutex<toasts::Seen>,
    /// Unset (no beacon) unless the app, or a test, provides it.
    beacon_routes: Mutex<Option<BeaconRoutes>>,
    /// Where phones' Money is kept; unset until the app, or a test, provides it.
    money: money::MoneyLink,
    /// Who takes the streams phones open; survives a restart of the server.
    streams: streams::StreamHook,
    /// Files and text sent in either direction.
    transfers: Arc<transfers::TransferHub>,
    /// The phones' galleries and app icons.
    media: Arc<media::MediaHub>,
}

impl PhoneLink {
    pub fn new(
        dir: &Path,
        bind: SocketAddr,
        notify: impl Fn(ServerEvent) + Send + Sync + 'static,
    ) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            bind,
            identity: Arc::new(LinkIdentity::load_or_create(dir)?),
            store: Arc::new(PhoneTrustStore::load(dir)),
            forwarding: ForwardingStore::load(dir),
            dnd: tokio::sync::watch::channel(HashMap::new()).0,
            window: Arc::default(),
            server: Mutex::default(),
            retry: Mutex::default(),
            exiting: AtomicBool::new(false),
            lifecycle: Default::default(),
            notify: Arc::new(notify),
            live: Mutex::default(),
            next_action: AtomicU32::new(1),
            notif_seen: Mutex::default(),
            beacon_routes: Mutex::default(),
            money: money::MoneyLink::default(),
            streams: streams::StreamHook::default(),
            transfers: Arc::default(),
            media: Arc::default(),
        }))
    }

    /// Where to announce this PC while the server listens.
    pub(crate) fn set_beacon_routes(
        &self,
        routes: impl Fn() -> Vec<(Ipv4Addr, SocketAddr)> + Send + Sync + 'static,
    ) {
        *self.beacon_routes.lock().unwrap() = Some(Arc::new(routes));
    }

    /// Announce every 2 s for as long as `server` is the running one.
    fn spawn_beacon(self: &Arc<Self>, server: &Arc<LinkServer>) {
        let Some(routes) = self.beacon_routes.lock().unwrap().clone() else {
            return;
        };
        let datagram = PcBeacon {
            proto: PHONE_PROTO_VERSION,
            pc_id: self.identity.pc_id(),
            name: pc_name(),
            port: server.local_port(),
            fingerprint: self.identity.fingerprint(),
        }
        .encode();
        let (link, server) = (Arc::downgrade(self), Arc::downgrade(server));
        tokio::spawn(async move {
            let current = || {
                let running = link.upgrade()?.server()?;
                std::ptr::eq(Arc::as_ptr(&running), server.as_ptr()).then_some(())
            };
            while current().is_some() {
                if let Some(l) = link.upgrade().filter(|l| l.announces()) {
                    let mut to = routes();
                    to.extend(unicast_routes(&l.phones()));
                    send_beacon(&to, &datagram).await;
                }
                tokio::time::sleep(BEACON_INTERVAL).await;
            }
        });
    }

    /// Beacons are for phones that may connect or pair, not for removals still to deliver.
    pub(crate) fn announces(&self) -> bool {
        !self.store.is_empty() || self.window.is_open()
    }

    fn wants_server(&self) -> bool {
        should_listen(
            self.store.is_empty(),
            self.window.is_open(),
            self.store.has_tombstones(),
        )
    }

    pub(crate) fn server(&self) -> Option<Arc<LinkServer>> {
        self.server.lock().unwrap().clone()
    }

    /// Start or stop the server so that it matches `should_listen`.
    pub async fn sync(self: &Arc<Self>) -> Result<(), String> {
        let _guard = self.lifecycle.lock().await;
        let wanted = self.wants_server();
        match self.server() {
            None if wanted => {
                if let Err(e) = self.open_server().await {
                    self.retry_later();
                    return Err(e);
                }
            }
            Some(server) if !wanted => self.stop_server(server),
            _ => {}
        }
        Ok(())
    }

    /// Start the server. The caller holds `lifecycle` and has seen that there is none.
    async fn open_server(self: &Arc<Self>) -> Result<(), String> {
        if self.exiting.load(Ordering::SeqCst) {
            return Ok(());
        }
        let server = self.start_server().await?;
        {
            let mut slot = self.server.lock().unwrap();
            // Checked under the lock `close` reads through: it may have started meanwhile.
            if self.exiting.load(Ordering::SeqCst) {
                server.stop();
                return Ok(());
            }
            *slot = Some(server.clone());
        }
        self.spawn_beacon(&server);
        Ok(())
    }

    /// The port is busy, perhaps a previous run that has not ended yet: keep trying while
    /// the server is wanted. The caller holds `lifecycle`.
    fn retry_later(self: &Arc<Self>) {
        let mut retry = self.retry.lock().unwrap();
        if retry.is_some() {
            return;
        }
        let link = Arc::downgrade(self);
        *retry = Some(tokio::spawn(async move {
            let started = tokio::time::Instant::now();
            loop {
                let soon = started.elapsed() < RETRY_SOON;
                tokio::time::sleep(if soon { RETRY_EVERY } else { RETRY_LATER }).await;
                let Some(link) = link.upgrade() else { return };
                let _guard = link.lifecycle.lock().await;
                let over = link.server().is_some()
                    || !link.wants_server()
                    || link.open_server().await.is_ok();
                if over {
                    link.retry.lock().unwrap().take();
                    return;
                }
            }
        }));
    }

    /// Where the phones' transfer streams go. Until set, they are refused.
    pub fn set_stream_handler(&self, handler: streams::StreamHandler) {
        self.streams.set(handler);
    }

    fn stop_server(&self, server: Arc<LinkServer>) {
        server.stop();
        *self.server.lock().unwrap() = None;
    }

    /// The app is exiting: say goodbye so the phones reconnect to the next run at once,
    /// waiting at most `EXIT_CLOSE` for the frames to leave.
    pub(crate) async fn close(&self) {
        // Before anything else: an exiting process must never take the port again.
        self.exiting.store(true, Ordering::SeqCst);
        if let Some(retry) = self.retry.lock().unwrap().take() {
            retry.abort();
        }
        if let Some(server) = self.server() {
            self.stop_server(server.clone());
            let _ = tokio::time::timeout(EXIT_CLOSE, server.closed()).await;
        }
    }

    /// `sync` that never starts: a phone that unpaired itself may leave nothing to serve.
    async fn stop_if_idle(&self) {
        let _guard = self.lifecycle.lock().await;
        if let Some(server) = self.server() {
            if !self.wants_server() {
                self.stop_server(server);
            }
        }
    }

    async fn start_server(self: &Arc<Self>) -> Result<Arc<LinkServer>, String> {
        // A just-stopped endpoint releases its socket asynchronously, so retry briefly.
        let mut attempts = 0;
        let server = loop {
            match LinkServer::start(
                self.bind,
                self.identity.clone(),
                self.store.clone(),
                self.window.clone(),
            )
            .await
            {
                Ok(server) => break server,
                Err(e) if attempts == 10 => return Err(e),
                Err(_) => attempts += 1,
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        server.use_stream_hook(self.streams.clone());
        self.start_money_worker();
        let (mut events, notify) = (server.subscribe(), self.notify.clone());
        let link = Arc::downgrade(self);
        let media_server = Arc::downgrade(&server);
        tokio::spawn(async move {
            use tokio::sync::broadcast::error::RecvError;
            loop {
                match events.recv().await {
                    Ok(event) => {
                        let link = link.upgrade();
                        if let Some(link) = &link {
                            link.forward_money(&event);
                        }
                        if let Some((link, server)) = link.as_ref().zip(media_server.upgrade()) {
                            link.media_follows(&server, &event);
                        }
                        if let Some(device_id) = link.as_ref().and_then(|l| l.record(&event)) {
                            notify(ServerEvent::NotificationsLost { device_id });
                        }
                        let gone = matches!(&event, ServerEvent::Status(s) if !s.connected)
                            || event == ServerEvent::Forgotten;
                        let arrived = match &event {
                            ServerEvent::Status(s) if s.connected => Some(s.device_id.clone()),
                            _ => None,
                        };
                        notify(event);
                        if let Some((link, device_id)) = link.as_ref().zip(arrived) {
                            link.greet(&device_id).await;
                            link.forward_money_connected(&device_id);
                        }
                        if let Some(link) = link.filter(|_| gone) {
                            link.stop_if_idle().await;
                        }
                    }
                    // Money is asked for one answer at a time: ask again at the stored cursor.
                    Err(RecvError::Lagged(_)) => {
                        if let Some(link) = link.upgrade() {
                            link.forward_money_lagged();
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });
        Ok(server)
    }

    /// Open a pairing window and make sure the server is listening.
    /// Returns `(pin, token, expires)`.
    pub async fn start_pairing(self: &Arc<Self>) -> Result<(String, String, Instant), String> {
        let (pin, token, expires) = self.window.open();
        if let Err(e) = self.sync().await {
            self.window.close();
            return Err(e);
        }
        let link = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep_until(expires.into()).await;
            // Harmless if a newer window is open by now: `sync` only looks at current state.
            if let Err(e) = link.sync().await {
                eprintln!("[phone-link] {e}");
            }
        });
        Ok((pin, token, expires))
    }

    pub async fn cancel_pairing(self: &Arc<Self>) -> Result<(), String> {
        self.window.close();
        self.sync().await
    }

    pub fn phones(&self) -> Vec<PhoneStatus> {
        let connected = self
            .server()
            .map(|s| s.connected_device_ids())
            .unwrap_or_default();
        self.store
            .list()
            .into_iter()
            .map(|phone| PhoneStatus {
                connected: connected.contains(&phone.device_id),
                phone,
            })
            .collect()
    }

    /// Keep the latest state of each phone before anyone is told about it. Returns the
    /// phone whose notifications went with it.
    fn record(&self, event: &ServerEvent) -> Option<String> {
        // Files first, so `live` is not held for the write.
        match event {
            ServerEvent::ForwardingApps { device_id, apps } => {
                self.forwarding.set(device_id, apps.clone());
            }
            // Before the rules are known to anyone: the phone's notifications come next.
            ServerEvent::DataRules { device_id, rules } => self.apply_rules(device_id, *rules),
            ServerEvent::Dnd { device_id, state } => {
                self.dnd.send_modify(|m| {
                    m.insert(device_id.clone(), *state);
                });
            }
            // A phone that unpaired itself leaves no list behind.
            ServerEvent::Status(s)
                if !s.connected && self.store.list().iter().all(|p| p.device_id != s.device_id) =>
            {
                self.forwarding.remove(&s.device_id);
                self.dnd.send_modify(|m| {
                    m.remove(&s.device_id);
                });
            }
            _ => {}
        }
        if let ServerEvent::Status(s) = event {
            if !s.connected {
                self.money_lost(&s.device_id);
            }
        }
        let mut live = self.live.lock().unwrap();
        match event {
            ServerEvent::Status(s) if !s.connected => {
                live.tried
                    .retain(|(device_id, _)| *device_id != s.device_id);
                live.questions.remove(&s.device_id);
                let gone = live.phones.remove(&s.device_id);
                return gone.and_then(|p| p.notifs).map(|_| s.device_id.clone());
            }
            // A new connection knows nothing yet.
            ServerEvent::Status(s) => {
                // Worth asking adb again: this phone's question went with the old link.
                live.tried
                    .retain(|(device_id, _)| *device_id != s.device_id);
                live.phones
                    .insert(s.device_id.clone(), PhoneLive::default());
            }
            ServerEvent::Rtt(s) => {
                live.phones.entry(s.device_id.clone()).or_default().rtt_ms = s.rtt_ms;
            }
            ServerEvent::Overview { device_id, ov } => {
                live.phones.entry(device_id.clone()).or_default().overview =
                    Some((ov.as_ref().clone(), now_ms()));
            }
            ServerEvent::Debug { device_id, state } => {
                live.phones.entry(device_id.clone()).or_default().debug = Some(*state);
            }
            ServerEvent::Notifications { device_id, items } => {
                live.phones.entry(device_id.clone()).or_default().notifs = Some(items.clone());
            }
            ServerEvent::Access {
                device_id,
                can_manage,
            } => {
                live.phones.entry(device_id.clone()).or_default().can_manage = *can_manage;
            }
            ServerEvent::DataRules { device_id, rules } => {
                let old = live
                    .phones
                    .entry(device_id.clone())
                    .or_default()
                    .rules
                    .replace(*rules);
                // Money now open to this PC (or first told so on this link) is asked for.
                if rules.money && !old.is_some_and(|o| o.money) {
                    self.forward_money_opened(device_id);
                }
            }
            ServerEvent::ActionResult {
                device_id,
                id,
                result,
            } => {
                let waiting = live
                    .phones
                    .get_mut(device_id)
                    .and_then(|p| p.pending.remove(id));
                if let Some(waiting) = waiting {
                    let _ = waiting.send(*result);
                }
            }
            ServerEvent::ForwardingApps { .. }
            | ServerEvent::Dnd { .. }
            | ServerEvent::NotificationsLost { .. }
            | ServerEvent::Linked { .. }
            | ServerEvent::MoneyBatch { .. }
            | ServerEvent::MoneyConfig { .. }
            | ServerEvent::MoneyStored { .. }
            | ServerEvent::MediaAccess { .. }
            | ServerEvent::Control { .. }
            | ServerEvent::Forgotten => {}
        }
        None
    }

    /// What the gallery has to do with an event: a new mode is told to it, a phone that went
    /// takes its mode and list with it.
    fn media_follows(&self, server: &Arc<LinkServer>, event: &ServerEvent) {
        match event {
            ServerEvent::MediaAccess { device_id, mode } => {
                self.media.announce(server, device_id, *mode)
            }
            ServerEvent::Status(s) if !s.connected => self.media.forget(&s.device_id),
            _ => {}
        }
    }

    pub(crate) fn media(&self) -> &Arc<media::MediaHub> {
        &self.media
    }

    /// A connected Companion's protocol version and last announced photo mode.
    pub(crate) fn companion_media(
        &self,
        serial: &str,
    ) -> Option<(String, u32, Option<anyleap_proto::transfer::MediaMode>)> {
        let device_id = self.connected_device_for(serial)?;
        let proto = self.server()?.peer_proto(&device_id)?;
        let mode = self.media.mode(&device_id);
        Some((device_id, proto, mode))
    }

    pub(crate) fn companion_phones(&self) -> Vec<CompanionPhone> {
        let listed = self.phones();
        let server = self.server();
        let speaks = |id: &str, since: u32| {
            server
                .as_ref()
                .and_then(|s| s.peer_proto(id))
                .is_some_and(|proto| proto >= since)
        };
        let live = self.live.lock().unwrap();
        listed
            .into_iter()
            .map(|PhoneStatus { phone, connected }| {
                let state = live.phones.get(&phone.device_id);
                let debug = state.and_then(|s| s.debug);
                CompanionPhone {
                    model: state
                        .and_then(|s| s.overview.as_ref())
                        .and_then(|(o, _)| linking::overview_from_wire(o, 0).model),
                    info: CompanionInfo {
                        device_id: phone.device_id.clone(),
                        name: phone.name.clone(),
                        connected,
                        rtt_ms: state.and_then(|s| s.rtt_ms),
                        debug,
                        foreign_adb: debug.is_some_and(|d| d.foreign),
                        link_question: live.questions.get(&phone.device_id).cloned(),
                        camera: connected && speaks(&phone.device_id, CAMERA_PROTO),
                        screen: connected && speaks(&phone.device_id, SCREEN_PROTO),
                        pc_sound: connected && speaks(&phone.device_id, PC_SOUND_PROTO),
                        rules: state.and_then(|s| s.rules),
                        control: server.as_ref().and_then(|s| s.control(&phone.device_id)),
                    },
                    record: phone,
                }
            })
            .collect()
    }

    /// Set before `merge_devices`: it gives an address to an entry named by its service.
    pub fn set_mdns(&self, mdns: Vec<MdnsService>) {
        self.live.lock().unwrap().mdns = mdns;
    }

    /// adb's device list with the paired phones merged in.
    pub fn merge_devices(&self, adb: Vec<DeviceInfo>) -> Vec<DeviceInfo> {
        self.live.lock().unwrap().adb = adb.clone();
        self.link_by_address();
        linking::merge_companions(adb, &self.companion_phones())
    }

    /// Link each connected, unlinked phone whose wireless adb connection is already listed.
    fn link_by_address(&self) {
        let Some(server) = self.server() else { return };
        for p in self.companion_phones() {
            if !p.info.connected || p.record.hw_serial.is_some() {
                continue;
            }
            let id = p.info.device_id;
            let Some(ip) = server.remote_ip(&id) else {
                continue;
            };
            let mut live = self.live.lock().unwrap();
            let found =
                linking::wireless_at(&ip, &live.adb, &live.mdns).and_then(|d| d.hw_serial.clone());
            let Some(hw) = found else { continue };
            live.questions.remove(&id);
            drop(live);
            if self.link_to(&id, &hw) {
                eprintln!("[phone-link] linked {id} to its wireless adb connection");
            }
        }
    }

    /// Record which adb phone this is. Must not be called with `live` held.
    fn link_to(&self, device_id: &str, hw_serial: &str) -> bool {
        let known = self
            .store
            .update(device_id, |p| p.hw_serial = Some(hw_serial.to_string()));
        if known {
            // Held back under the new name before its notifications are read again.
            if self.data_rules(device_id).is_some_and(|r| !r.money) {
                self.with_vault(|v| v.set_money_blocked(hw_serial, true));
            }
            (self.notify)(ServerEvent::Linked {
                device_id: device_id.to_string(),
                hw_serial: hw_serial.to_string(),
            });
            self.forward_money_linked(device_id);
        }
        known
    }

    /// Ask adb which paired phone each device is. `dump` returns the Companion's service
    /// dump, `None` when it gave no answer. `true` when the device list changed.
    pub(crate) async fn run_linking<F, Fut>(&self, adb: &[DeviceInfo], dump: F) -> bool
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Option<String>>,
    {
        let targets = {
            let phones = self.companion_phones();
            let mut live = self.live.lock().unwrap();
            let targets = linking::dump_targets(&phones, adb, &live.tried);
            // Marked before asking, so a second refresh does not ask in parallel.
            for (_, hw, _) in &targets {
                for p in phones
                    .iter()
                    .filter(|p| p.info.connected && p.record.hw_serial.is_none())
                {
                    live.tried.insert((p.info.device_id.clone(), hw.clone()));
                }
            }
            targets
        };
        let mut changed = false;
        for (serial, hw, model) in targets {
            let id = dump(serial)
                .await
                .and_then(|out| linking::parse_companion_dump(&out));
            match id {
                Some(id) => {
                    if self.link_to(&id, &hw) {
                        self.live.lock().unwrap().questions.remove(&id);
                        eprintln!("[phone-link] linked {id} to its adb entry");
                        changed = true;
                    }
                }
                None => {
                    for p in self.companion_phones() {
                        if p.info.connected
                            && p.record.hw_serial.is_none()
                            && !p.record.not_same.contains(&hw)
                        {
                            let question = LinkQuestion {
                                hw_serial: hw.clone(),
                                model: model.clone(),
                            };
                            let mut live = self.live.lock().unwrap();
                            live.questions.entry(p.info.device_id).or_insert(question);
                            changed = true;
                        }
                    }
                }
            }
        }
        if changed {
            // A new link means this PC's adb connection can be claimed now.
            self.publish_presence().await;
        }
        changed
    }

    /// The user's answer to a `LinkQuestion`; remembered either way.
    pub fn answer_link(&self, device_id: &str, hw_serial: &str, same: bool) -> Result<(), String> {
        let mut live = self.live.lock().unwrap();
        if live.questions.get(device_id).map(|q| q.hw_serial.as_str()) != Some(hw_serial) {
            return Err("This question is no longer open".to_string());
        }
        live.questions.remove(device_id);
        drop(live);
        if same {
            self.link_to(device_id, hw_serial);
        } else {
            self.store
                .update(device_id, |p| p.not_same.push(hw_serial.to_string()));
        }
        Ok(())
    }

    /// Where adb should connect after a phone reported its wireless debugging port.
    pub(crate) fn assist_target(&self, device_id: &str) -> Option<ReconnectTarget> {
        let record = self
            .store
            .list()
            .into_iter()
            .find(|p| p.device_id == device_id)?;
        let ip = self.server()?.remote_ip(device_id);
        let live = self.live.lock().unwrap();
        let debug = live.phones.get(device_id)?.debug?;
        linking::wireless_assist_target(
            record.hw_serial.as_deref(),
            &debug,
            ip.as_deref(),
            &live.adb,
        )
    }

    /// The device list entry a paired phone currently belongs to.
    pub(crate) fn entry_serial(&self, device_id: &str) -> Option<String> {
        self.entry(device_id).map(|d| d.serial)
    }

    /// The device list's entry for this Companion.
    pub(crate) fn entry(&self, device_id: &str) -> Option<DeviceInfo> {
        let adb = self.live.lock().unwrap().adb.clone();
        linking::merge_companions(adb, &self.companion_phones())
            .into_iter()
            .find(|d| {
                d.companion
                    .as_ref()
                    .is_some_and(|c| c.device_id == device_id)
            })
    }

    /// The Companion's Overview for the phone known by `serial` (an entry, adb or hardware
    /// serial). `Some` means the Companion is providing it and adb need not be asked.
    pub fn companion_overview(&self, serial: &str) -> Option<PhoneOverview> {
        let device_id = self.connected_device_for(serial)?;
        let live = self.live.lock().unwrap();
        let (ov, at) = live.phones.get(&device_id)?.overview.as_ref()?;
        Some(linking::overview_from_wire(ov, *at))
    }

    /// The connected Companion behind an entry, adb or hardware serial.
    pub(crate) fn connected_device_for(&self, serial: &str) -> Option<String> {
        self.companion_for(serial)
            .filter(|c| c.connected)
            .map(|c| c.device_id)
    }

    /// The version the connected Companion behind such a serial said it is.
    pub(crate) fn companion_version(&self, serial: &str) -> Option<(u32, String)> {
        let device_id = self.connected_device_for(serial)?;
        self.server()?.app_version(&device_id)
    }

    /// The device id of the paired Companion behind such a serial.
    pub(crate) fn device_of(&self, serial: &str) -> Option<String> {
        match serial.strip_prefix(linking::SERIAL_PREFIX) {
            Some(id) => Some(id.to_string()),
            None => self.companion_for(serial).map(|c| c.device_id),
        }
    }

    /// What a Companion says its version is, for a serial adb cannot reach. `None`: adb is
    /// to be asked. `Some(None)`: the phone has not said.
    pub(crate) fn version_without_adb(&self, serial: &str) -> Option<Option<(u32, String)>> {
        self.no_adb(serial).then(|| self.companion_version(serial))
    }

    /// The key of a phone adb cannot be asked about. `None`: ask adb for its hardware serial.
    pub(crate) fn identity_without_adb(&self, serial: &str) -> Option<String> {
        if !self.no_adb(serial) {
            return None;
        }
        Some(match self.device_of(serial) {
            Some(device_id) => self.identity_for(&device_id),
            None => serial.to_string(),
        })
    }

    /// The one answer to "can adb not reach the phone behind `serial`?", the rule of the
    /// window's `isLinkOnly`: a stand-in serial, or an entry adb does not have as `device`
    /// (`unauthorized`, say) whose Companion is connected.
    pub(crate) fn no_adb(&self, serial: &str) -> bool {
        serial.starts_with(linking::SERIAL_PREFIX)
            || self
                .listed(serial)
                .is_some_and(|d| d.state != "device" && d.companion.is_some_and(|c| c.connected))
    }

    /// The paired Companion behind such a serial, connected or not.
    fn companion_for(&self, serial: &str) -> Option<CompanionInfo> {
        self.listed(serial)?.companion
    }

    /// The device list's entry with a Companion that goes by this serial.
    fn listed(&self, serial: &str) -> Option<DeviceInfo> {
        let phones = self.companion_phones();
        let merged = linking::merge_companions(self.live.lock().unwrap().adb.clone(), &phones);
        merged.into_iter().find(|d| {
            d.companion.is_some()
                && [Some(&d.serial), d.hw_serial.as_ref()]
                    .into_iter()
                    .chain([d.transports.usb.as_ref(), d.transports.wifi.as_ref()])
                    .any(|s| s.is_some_and(|s| s == serial))
        })
    }

    pub(crate) fn notifications(&self, device_id: &str) -> Option<Vec<NotifWire>> {
        self.live
            .lock()
            .unwrap()
            .phones
            .get(device_id)?
            .notifs
            .clone()
    }

    /// What a connected phone said it lets this PC have.
    pub(crate) fn data_rules(&self, device_id: &str) -> Option<DataRulesWire> {
        self.live.lock().unwrap().phones.get(device_id)?.rules
    }

    /// The name history is kept under: the adb phone's once linked.
    pub(crate) fn identity_for(&self, device_id: &str) -> String {
        self.store
            .list()
            .into_iter()
            .find(|p| p.device_id == device_id)
            .and_then(|p| p.hw_serial)
            .unwrap_or_else(|| companion_serial(device_id))
    }

    fn notifying_device(&self, serial: &str) -> Option<String> {
        self.connected_device_for(serial)
            .filter(|id| self.notifications(id).is_some())
    }

    /// While `true`, adb need not be asked for this phone's notifications.
    pub fn provides_notifications(&self, serial: &str) -> bool {
        self.notifying_device(serial).is_some()
    }

    /// Where a paired phone's conversations are kept, whichever source is reading them, so a
    /// dropped link does not move them. `None`: an adb phone without a Companion.
    pub(crate) fn message_key_for(&self, serial: &str) -> Option<String> {
        self.companion_for(serial)
            .map(|c| companion_serial(&c.device_id))
    }

    /// Tell each connected phone how adb on this PC reaches it, where that changed.
    pub async fn publish_presence(&self) {
        let Some(server) = self.server() else { return };
        self.link_by_address();
        let due: Vec<(String, Option<AdbTransport>)> = {
            let phones = self.companion_phones();
            let mut live = self.live.lock().unwrap();
            let adb = live.adb.clone();
            phones
                .iter()
                .filter(|p| p.info.connected)
                .filter_map(|p| {
                    // By address too: adb may not have told its hardware serial yet.
                    let now =
                        linking::adb_transport(p.record.hw_serial.as_deref(), &adb).or_else(|| {
                            let ip = server.remote_ip(&p.info.device_id)?;
                            linking::wireless_at(&ip, &adb, &live.mdns).map(|_| AdbTransport::Wifi)
                        });
                    let state = live.phones.entry(p.info.device_id.clone()).or_default();
                    (state.presence_sent != Some(now)).then(|| {
                        state.presence_sent = Some(now);
                        (p.info.device_id.clone(), now)
                    })
                })
                .collect()
        };
        for (device_id, transport) in due {
            server
                .send(&device_id, &PhoneMsg::AdbPresence { transport })
                .await;
        }
    }

    /// The desktop's Overview or Devices view opened or closed.
    pub async fn set_watch(&self, overview: bool) {
        self.live.lock().unwrap().watching = overview;
        let Some(server) = self.server() else { return };
        for device_id in server.connected_device_ids() {
            server.send(&device_id, &PhoneMsg::Watch { overview }).await;
        }
    }

    /// What a phone that just connected needs to know.
    async fn greet(&self, device_id: &str) {
        let overview = self.live.lock().unwrap().watching;
        if let Some(server) = self.server() {
            server.send(device_id, &PhoneMsg::Watch { overview }).await;
        }
        self.publish_presence().await;
    }

    pub async fn unpair(self: &Arc<Self>, device_id: &str) -> Result<(), String> {
        // Store first: a handshake in flight re-checks it after registering.
        let fingerprint = self
            .store
            .list()
            .into_iter()
            .find(|p| p.device_id == device_id)
            .map(|p| p.fingerprint);
        self.store.bury(device_id, now_ms());
        self.forwarding.remove(device_id);
        self.dnd.send_modify(|m| {
            m.remove(device_id);
        });
        if let Some(server) = self.server() {
            if server.unpair(device_id).await {
                if let Some(fingerprint) = fingerprint {
                    self.store.unbury(&fingerprint);
                }
            }
        }
        self.sync().await
    }
}

fn on_event(app: &AppHandle, event: ServerEvent) {
    match event {
        ServerEvent::Status(status) | ServerEvent::Rtt(status) => {
            // A phone that removed this PC shows up only as gone and no longer paired.
            let unpaired = !status.connected
                && state(app).is_ok_and(|l| {
                    l.phones()
                        .iter()
                        .all(|p| p.phone.device_id != status.device_id)
                });
            if unpaired {
                notifs::forget(app, &status.device_id);
            }
            let _ = app.emit(STATUS_EVENT, status);
        }
        ServerEvent::Notifications { device_id, .. } => {
            if let Some(serial) = state(app).ok().and_then(|l| l.entry_serial(&device_id)) {
                notifs::publish(app, &device_id, &serial);
            }
        }
        ServerEvent::ActionResult { .. } => {}
        ServerEvent::ForwardingApps { device_id, .. } | ServerEvent::Access { device_id, .. } => {
            let _ = app.emit(SETTINGS_EVENT, settings::SettingsChanged { device_id });
        }
        ServerEvent::Dnd { device_id, .. } => {
            let _ = app.emit(DND_EVENT, settings::SettingsChanged { device_id });
        }
        ServerEvent::NotificationsLost { device_id } => notifs::lost(app, &device_id),
        ServerEvent::Linked {
            device_id,
            hw_serial,
        } => notifs::linked(app, &device_id, &hw_serial),
        ServerEvent::Overview { device_id, ov } => {
            if let Some(entry) = state(app).ok().and_then(|l| l.entry(&device_id)) {
                let overview = linking::overview_from_wire(&ov, now_ms());
                if let Some(battery) = &overview.battery {
                    if let Some(level) = battery.level {
                        let info = crate::commands::BatteryInfo {
                            level: Some(level),
                            charging: battery.charging == Some(true),
                        };
                        crate::battery_alert::reading(app, &entry, info);
                    }
                }
                let serial = entry.serial;
                let _ = app.emit("phone-overview", PhoneOverviewEvent { serial, overview });
            }
        }
        ServerEvent::Forgotten => {}
        // The gallery tells the view itself, once it has asked the phone again.
        ServerEvent::MediaAccess { .. } => {}
        ServerEvent::MoneyBatch { .. } | ServerEvent::MoneyConfig { .. } => {}
        ServerEvent::MoneyStored { device_id } => {
            let _ = app.emit(MONEY_EVENT, settings::SettingsChanged { device_id });
        }
        ServerEvent::DataRules { device_id, .. } => {
            let _ = app.emit(CHANGED_EVENT, ());
            let _ = app.emit(MONEY_EVENT, settings::SettingsChanged { device_id });
        }
        // The device list offers Mirror by what the phone says of it.
        ServerEvent::Control { .. } => {
            let _ = app.emit(CHANGED_EVENT, ());
        }
        ServerEvent::Debug { device_id, .. } => {
            let _ = app.emit(CHANGED_EVENT, ());
            assist_adb(app, &device_id);
        }
    }
}

/// Reconnect adb over Wi-Fi without waiting for it to find the phone by itself.
fn assist_adb(app: &AppHandle, device_id: &str) {
    let Some(target) = state(app).ok().and_then(|l| l.assist_target(device_id)) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let started = Instant::now();
        match crate::commands::reconnect_wireless(app.clone(), target).await {
            Ok(res) => {
                eprintln!(
                    "[phone-link] adb assist: {} after {} ms",
                    res.status,
                    started.elapsed().as_millis()
                );
                let _ = app.emit(CHANGED_EVENT, ());
            }
            Err(e) => eprintln!("[phone-link] adb assist failed: {e}"),
        }
    });
}

async fn companion_dump(app: AppHandle, serial: String) -> Option<String> {
    let cmd = crate::commands::adb_cmd(&app).await.ok()?;
    let args = ["-s", &serial, "shell", "dumpsys", "activity", "service"];
    let output = tokio::time::timeout(
        DUMP_TIMEOUT,
        cmd.args(args).args([COMPANION_SERVICE]).output(),
    )
    .await
    .ok()?
    .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Merge the paired phones into adb's list, and link what can be linked in the background.
/// The Overview the Companion provides for this phone, if it does.
pub(crate) fn companion_overview(app: &AppHandle, serial: &str) -> Option<PhoneOverview> {
    state(app).ok()?.companion_overview(serial)
}

pub(crate) fn message_key_for(app: &AppHandle, serial: &str) -> Option<String> {
    state(app).ok()?.message_key_for(serial)
}

/// False for a phone only its Companion reaches.
pub(crate) fn has_adb(app: &AppHandle, serial: &str) -> bool {
    match state(app) {
        Ok(link) => !link.no_adb(serial),
        Err(_) => !serial.starts_with(linking::SERIAL_PREFIX),
    }
}

/// Keep adb presence current while any phone is linked.
async fn watch_adb(app: AppHandle) {
    let mut ticks = tokio::time::interval(PRESENCE_INTERVAL);
    loop {
        ticks.tick().await;
        if state(&app).is_ok_and(|l| l.phones().iter().any(|p| p.connected)) {
            let _ = crate::commands::list_devices(app.clone()).await;
        }
    }
}

pub(crate) fn with_companions(
    app: &AppHandle,
    adb: Vec<DeviceInfo>,
    mdns: Vec<MdnsService>,
) -> Vec<DeviceInfo> {
    let Ok(link) = state(app) else { return adb };
    link.set_mdns(mdns);
    let changed = link.live.lock().unwrap().adb != adb;
    let merged = link.merge_devices(adb.clone());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if changed {
            // Another view may have listed it first; tell every view.
            let _ = app.emit(CHANGED_EVENT, ());
        }
        link.publish_presence().await;
        let dump = |serial| companion_dump(app.clone(), serial);
        if link.run_linking(&adb, dump).await {
            let _ = app.emit(CHANGED_EVENT, ());
        }
    });
    merged
}

/// The device list as adb last gave it, with the Companions as they are now.
pub(crate) fn known_devices(app: &AppHandle) -> Option<Vec<DeviceInfo>> {
    let link = state(app).ok()?;
    let adb = link.live.lock().unwrap().adb.clone();
    Some(linking::merge_companions(adb, &link.companion_phones()))
}

/// Called once when the app exits.
pub fn on_app_exit(app: &AppHandle) {
    if let Ok(link) = state(app) {
        tauri::async_runtime::block_on(link.close());
    }
}

/// Called from app setup. A failure only disables the phone link.
pub fn init(app: &AppHandle) {
    let dir = match app.path().app_data_dir() {
        Ok(dir) => dir.join("phone_link"),
        Err(e) => return eprintln!("[phone-link] no app data dir: {e}"),
    };
    let emitter = app.clone();
    let bind = SocketAddr::from(([0, 0, 0, 0], PHONE_LINK_PORT));
    let link = match PhoneLink::new(&dir, bind, move |event| on_event(&emitter, event)) {
        Ok(link) => link,
        Err(e) => return eprintln!("[phone-link] {e}"),
    };
    link.set_beacon_routes(lan_beacon_routes);
    link.start_transfers(transfers::app_env(app));
    transfers::clean_configured_folder();
    link.media().set_env(media::app_env(app));
    let vault_app = app.clone();
    link.set_money_vault(Arc::new(move |f| {
        let Some(state) = vault_app.try_state::<crate::phone_hub::PhoneHubState>() else {
            return;
        };
        let locked = state.notification_vault.lock();
        if let Ok(mut vault) = locked {
            if crate::phone_hub::vault::ensure_vault_dir(&vault_app, &mut vault).is_ok() {
                f(&mut vault);
            }
        }
    }));
    tauri::async_runtime::spawn(watch_adb(app.clone()));
    app.manage(link.clone());
    tauri::async_runtime::spawn(async move {
        if let Err(e) = link.sync().await {
            eprintln!("[phone-link] {e}");
        }
    });
}

pub(crate) fn state(app: &AppHandle) -> Result<Arc<PhoneLink>, String> {
    app.try_state::<Arc<PhoneLink>>()
        .map(|s| s.inner().clone())
        .ok_or_else(|| "Phone link is unavailable".to_string())
}

#[tauri::command]
pub async fn phone_link_start_pairing(app: AppHandle) -> Result<PairingInfo, String> {
    let link = state(&app)?;
    let hosts = qr_hosts(&ipv4_interfaces());
    if hosts.is_empty() {
        return Err("No network connection".to_string());
    }
    let (pin, token, expires) = link.start_pairing().await?;
    let qr_uri = QrPayload {
        hosts,
        port: PHONE_LINK_PORT,
        pc_fingerprint: link.identity.fingerprint(),
        token,
        pc_name: pc_name(),
    }
    .to_uri();
    let expires_at = SystemTime::now() + expires.saturating_duration_since(Instant::now());
    let expires_at_ms = expires_at
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    Ok(PairingInfo {
        short_code: short_code(link.identity.fingerprint()),
        pin,
        qr_uri,
        expires_at_ms,
    })
}

#[tauri::command]
pub async fn phone_link_cancel_pairing(app: AppHandle) -> Result<(), String> {
    state(&app)?.cancel_pairing().await
}

/// The PIN to show now, `None` once the window is closed or expired.
#[tauri::command]
pub fn phone_link_current_pin(app: AppHandle) -> Option<String> {
    state(&app).ok()?.window.pin()
}

#[tauri::command]
pub fn phone_link_list_phones(app: AppHandle) -> Vec<PhoneStatus> {
    state(&app).map(|link| link.phones()).unwrap_or_default()
}

#[tauri::command]
pub async fn phone_link_answer(
    app: AppHandle,
    device_id: String,
    hw_serial: String,
    same: bool,
) -> Result<(), String> {
    let link = state(&app)?;
    link.answer_link(&device_id, &hw_serial, same)?;
    link.publish_presence().await;
    let _ = app.emit(CHANGED_EVENT, ());
    Ok(())
}

#[tauri::command]
pub async fn phone_link_watch(app: AppHandle, overview: bool) -> Result<(), String> {
    state(&app)?.set_watch(overview).await;
    Ok(())
}

#[tauri::command]
pub async fn phone_link_unpair(app: AppHandle, device_id: String) -> Result<(), String> {
    state(&app)?.unpair(&device_id).await?;
    // An offline phone gives no status event.
    notifs::forget(&app, &device_id);
    Ok(())
}
