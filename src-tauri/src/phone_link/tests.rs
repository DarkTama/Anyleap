//! Loopback tests: a Rust stand-in phone against the real link server.
use super::notifs::to_records;
use super::pairing::PairingWindow;
use super::server::{LinkServer, ServerEvent};
use super::store::{LinkIdentity, PairedPhone, PhoneTrustStore};
use super::{beacon_routes, qr_hosts, should_listen, unicast_routes, PhoneLink, PhoneStatus};
use crate::device_identity::{DeviceInfo, DeviceTransports};
use crate::phone_files::parse_dumpsys_notifications_rich;
use anyleap_proto::beacon::PcBeacon;
use anyleap_proto::client::{
    LinkError, LinkListener, LinkState, PairProof, PcSharing, PcTarget, PhoneLink as Companion,
};
use anyleap_proto::dnd::DndWire;
use anyleap_proto::framing::{read_frame, write_frame};
use anyleap_proto::notif::{ActionResult, ChatLineWire, NotifWire};
use anyleap_proto::phone::{
    AdbTransport, AppVersion, DebugStateWire, PairingProof, PhoneMsg, PhoneOverviewWire,
    RefuseReason, PHONE_PROTO_VERSION,
};
use anyleap_proto::settings::ForwardingAppWire;
use anyleap_proto::tls::{client_config, fingerprint, Identity};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);

struct Pc {
    server: Arc<LinkServer>,
    store: Arc<PhoneTrustStore>,
    window: Arc<PairingWindow>,
    dir: PathBuf,
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.server.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn pc() -> Pc {
    let dir = std::env::temp_dir().join(format!("anyleap-phone-link-{}", uuid::Uuid::new_v4()));
    let identity = Arc::new(LinkIdentity::load_or_create(&dir).unwrap());
    let store = Arc::new(PhoneTrustStore::load(&dir));
    let window = Arc::new(PairingWindow::default());
    let server = LinkServer::start(
        "127.0.0.1:0".parse().unwrap(),
        identity,
        store.clone(),
        window.clone(),
    )
    .await
    .unwrap();
    Pc {
        server,
        store,
        window,
        dir,
    }
}

fn phone_id(id: &Identity) -> String {
    fingerprint(&id.cert)[..16].to_string()
}

fn hello(id: &Identity, proof: Option<PairingProof>) -> PhoneMsg {
    PhoneMsg::Hello {
        proto: 1,
        device_id: phone_id(id),
        name: "Stand-in".into(),
        proof,
        app: None,
    }
}

fn hello_from(id: &Identity, proof: Option<PairingProof>, code: u32, name: &str) -> PhoneMsg {
    let mut msg = hello(id, proof);
    if let PhoneMsg::Hello { app, .. } = &mut msg {
        *app = Some(AppVersion {
            code,
            name: name.into(),
        });
    }
    msg
}

fn token(t: &str) -> Option<PairingProof> {
    Some(PairingProof::QrToken { token: t.into() })
}

fn pin(p: &str) -> Option<PairingProof> {
    Some(PairingProof::Pin { pin: p.into() })
}

struct Phone {
    _endpoint: quinn::Endpoint,
    conn: quinn::Connection,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
}

/// Dial the server, send `first` and return the first reply.
async fn dial(port: u16, id: &Identity, first: PhoneMsg) -> (Option<PhoneMsg>, Phone) {
    let endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    let conn = timeout(
        WAIT,
        endpoint
            .connect_with(
                client_config(id).unwrap(),
                ([127, 0, 0, 1], port).into(),
                "anyleap-phone",
            )
            .unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    write_frame(&mut send, &first).await.unwrap();
    let reply = timeout(WAIT, read_frame::<_, PhoneMsg>(&mut recv))
        .await
        .unwrap()
        .ok()
        .flatten();
    let phone = Phone {
        _endpoint: endpoint,
        conn,
        send,
        recv,
    };
    (reply, phone)
}

async fn reply(pc: &Pc, id: &Identity, proof: Option<PairingProof>) -> Option<PhoneMsg> {
    dial(pc.server.local_port(), id, hello(id, proof)).await.0
}

fn refused(reason: RefuseReason) -> Option<PhoneMsg> {
    Some(PhoneMsg::Refused { reason })
}

fn welcomed(r: Option<PhoneMsg>) -> bool {
    matches!(
        r,
        Some(PhoneMsg::Welcome {
            proto: PHONE_PROTO_VERSION,
            ..
        })
    )
}

fn new_phone() -> Identity {
    Identity::generate().unwrap()
}

/// Exactly one frame was read already: now the stream ends and the connection closes with code 2.
async fn assert_closed(mut phone: Phone) {
    let next = timeout(WAIT, read_frame::<_, PhoneMsg>(&mut phone.recv))
        .await
        .unwrap();
    assert!(!matches!(next, Ok(Some(_))), "second reply: {next:?}");
    let why = timeout(WAIT, phone.conn.closed()).await.unwrap();
    assert!(
        matches!(&why, quinn::ConnectionError::ApplicationClosed(c) if c.error_code == 2u32.into()),
        "{why:?}"
    );
}

#[tokio::test]
async fn qr_pairing_then_reconnect_without_proof() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    let id = new_phone();
    assert!(welcomed(reply(&pc, &id, token(&t)).await));
    let stored = pc.store.by_fingerprint(&fingerprint(&id.cert)).unwrap();
    assert_eq!(stored.device_id, phone_id(&id));
    assert_eq!(stored.last_address.as_deref(), Some("127.0.0.1"));
    assert!(welcomed(reply(&pc, &id, None).await));
}

#[tokio::test]
async fn pin_pairing_works() {
    let pc = pc().await;
    let (p, _, _) = pc.window.open();
    assert!(welcomed(reply(&pc, &new_phone(), pin(&p)).await));
}

#[tokio::test]
async fn unknown_phone_without_proof_is_refused() {
    let pc = pc().await;
    pc.window.open();
    let id = new_phone();
    let (r, mut phone) = dial(pc.server.local_port(), &id, hello(&id, None)).await;
    assert_eq!(r, refused(RefuseReason::NotPaired));
    // A message pushed after the refusal is never processed.
    let _ = write_frame(&mut phone.send, &hello(&id, None)).await;
    assert_closed(phone).await;
    assert!(pc.store.is_empty());
    assert!(pc.server.connected_device_ids().is_empty());
}

#[tokio::test]
async fn first_frame_that_is_not_hello_is_refused() {
    let pc = pc().await;
    let first = PhoneMsg::Welcome {
        proto: 1,
        pc_id: String::new(),
        pc_name: String::new(),
    };
    let (r, phone) = dial(pc.server.local_port(), &new_phone(), first).await;
    assert_eq!(r, refused(RefuseReason::NotPaired));
    assert_closed(phone).await;
}

#[tokio::test]
async fn wrong_pin_is_bad_proof() {
    let pc = pc().await;
    pc.window.open();
    let r = reply(&pc, &new_phone(), pin("000000")).await;
    assert_eq!(r, refused(RefuseReason::BadProof));
}

#[tokio::test]
async fn proof_without_an_open_window_is_bad_proof() {
    let pc = pc().await;
    let (p, t, _) = pc.window.open();
    pc.window.close();
    assert!(!pc.window.is_open());
    for proof in [pin(&p), token(&t), token("")] {
        let r = reply(&pc, &new_phone(), proof).await;
        assert_eq!(r, refused(RefuseReason::BadProof));
    }
}

#[tokio::test]
async fn pin_lockout_counts_across_connections() {
    let pc = pc().await;
    let (p, _, _) = pc.window.open();
    for _ in 0..5 {
        let r = reply(&pc, &new_phone(), pin("000000")).await;
        assert_eq!(r, refused(RefuseReason::BadProof));
    }
    let r = reply(&pc, &new_phone(), pin(&p)).await;
    assert_eq!(r, refused(RefuseReason::LockedOut));
    assert!(pc.store.is_empty());
}

#[tokio::test]
async fn qr_token_is_single_use() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    assert!(welcomed(reply(&pc, &new_phone(), token(&t)).await));
    let r = reply(&pc, &new_phone(), token(&t)).await;
    assert_eq!(r, refused(RefuseReason::BadProof));
    // The consumed token must not turn into an empty one that matches "".
    let r = reply(&pc, &new_phone(), token("")).await;
    assert_eq!(r, refused(RefuseReason::BadProof));
}

#[tokio::test]
async fn qr_token_expires() {
    let pc = pc().await;
    let (p, t, _) = pc.window.open();
    pc.window
        .set_expiry(Instant::now() - Duration::from_secs(1));
    assert!(!pc.window.is_open());
    for proof in [token(&t), pin(&p)] {
        let r = reply(&pc, &new_phone(), proof).await;
        assert_eq!(r, refused(RefuseReason::BadProof));
    }
}

#[test]
fn window_lasts_the_token_ttl() {
    let before = Instant::now();
    let (p, t, expires) = PairingWindow::default().open();
    assert_eq!((p.len(), t.len()), (6, 64));
    let ttl = Duration::from_secs(120);
    assert!(expires >= before + ttl && expires <= Instant::now() + ttl);
}

#[tokio::test]
async fn device_id_must_match_certificate() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    let (id, other) = (new_phone(), new_phone());
    let (r, _phone) = dial(pc.server.local_port(), &id, hello(&other, token(&t))).await;
    assert_eq!(r, refused(RefuseReason::NotPaired));
    assert!(pc.store.is_empty());
    // The rejected attempt did not burn the token.
    assert!(welcomed(reply(&pc, &id, token(&t)).await));
}

#[tokio::test]
async fn old_protocol_is_refused() {
    let pc = pc().await;
    let id = new_phone();
    let first = PhoneMsg::Hello {
        proto: 0,
        device_id: phone_id(&id),
        name: "Old".into(),
        proof: None,
        app: None,
    };
    let (r, _phone) = dial(pc.server.local_port(), &id, first).await;
    assert_eq!(r, refused(RefuseReason::ProtocolTooOld));
}

#[tokio::test]
async fn unknown_message_after_welcome_keeps_connection() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    let id = new_phone();
    let (r, mut phone) = dial(pc.server.local_port(), &id, hello(&id, token(&t))).await;
    assert!(welcomed(r));
    write_frame(
        &mut phone.send,
        &serde_json::json!({"kind": "future_thing"}),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(pc.server.connected_device_ids(), vec![phone_id(&id)]);
    assert!(phone.conn.close_reason().is_none());
}

#[tokio::test]
async fn newer_connection_replaces_older_and_disconnect_drops_it() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    let id = new_phone();
    let port = pc.server.local_port();
    let (_, first) = dial(port, &id, hello(&id, token(&t))).await;
    let (r, second) = dial(port, &id, hello(&id, None)).await;
    assert!(welcomed(r));
    timeout(WAIT, first.conn.closed()).await.unwrap();
    // The replaced handler must not evict its replacement.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(pc.server.connected_device_ids(), vec![phone_id(&id)]);
    pc.server.disconnect(&phone_id(&id));
    assert!(pc.server.connected_device_ids().is_empty());
    timeout(WAIT, second.conn.closed()).await.unwrap();
}

#[tokio::test]
async fn unpaired_phone_is_refused_after_remove() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    let id = new_phone();
    assert!(welcomed(reply(&pc, &id, token(&t)).await));
    assert!(pc.store.remove(&phone_id(&id)));
    let r = reply(&pc, &id, None).await;
    assert_eq!(r, refused(RefuseReason::NotPaired));
}

#[test]
fn should_listen_truth_table() {
    // (store empty, window open, tombstones)
    assert!(!should_listen(true, false, false));
    assert!(should_listen(true, true, false));
    assert!(should_listen(true, false, true));
    assert!(should_listen(false, false, false));
    assert!(should_listen(false, true, true));
}

struct Desk {
    link: Arc<PhoneLink>,
    addr: SocketAddr,
    events: Arc<Mutex<Vec<(String, bool)>>>,
    dir: PathBuf,
    /// Everything that is neither a status nor a latency sample.
    other: Arc<Mutex<Vec<ServerEvent>>>,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A free port below the OS ephemeral ranges, so no parallel test's `:0` socket can take it
/// while the lifecycle under test has it released.
fn free_port() -> SocketAddr {
    static NEXT: AtomicU16 = AtomicU16::new(21_000);
    loop {
        let addr = SocketAddr::from(([127, 0, 0, 1], NEXT.fetch_add(1, Ordering::Relaxed)));
        if UdpSocket::bind(addr).is_ok() {
            return addr;
        }
    }
}

/// A lifecycle on its own loopback port.
fn desk() -> Desk {
    let dir = std::env::temp_dir().join(format!("anyleap-phone-link-{}", uuid::Uuid::new_v4()));
    let addr = free_port();
    let events: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
    let seen = events.clone();
    let other: Arc<Mutex<Vec<ServerEvent>>> = Arc::default();
    let others = other.clone();
    let link = PhoneLink::new(&dir, addr, move |event| match event {
        ServerEvent::Status(s) => seen.lock().unwrap().push((s.device_id, s.connected)),
        ServerEvent::Rtt(_) => {}
        event => others.lock().unwrap().push(event),
    })
    .unwrap();
    Desk {
        link,
        addr,
        events,
        other,
        dir,
    }
}

async fn assert_not_listening(addr: SocketAddr) {
    let freed = async {
        while UdpSocket::bind(addr).is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(Duration::from_secs(2), freed)
        .await
        .expect("port is still bound");
}

#[tokio::test]
async fn server_listens_only_when_needed() {
    let desk = desk();
    desk.link.sync().await.unwrap();
    assert_not_listening(desk.addr).await;
    // Twice, so cancelling must really free the port for the next window.
    for _ in 0..2 {
        desk.link.start_pairing().await.unwrap();
        let id = new_phone();
        let (r, _phone) = dial(desk.addr.port(), &id, hello(&id, None)).await;
        assert_eq!(r, refused(RefuseReason::NotPaired));
        desk.link.cancel_pairing().await.unwrap();
        assert_not_listening(desk.addr).await;
    }
}

#[tokio::test]
async fn expired_window_stops_the_server() {
    let desk = desk();
    desk.link.start_pairing().await.unwrap();
    desk.link
        .window
        .set_expiry(Instant::now() - Duration::from_secs(1));
    desk.link.sync().await.unwrap();
    assert_not_listening(desk.addr).await;
}

#[tokio::test]
async fn paired_phone_keeps_server_until_unpaired() {
    let desk = desk();
    let (_, t, _) = desk.link.start_pairing().await.unwrap();
    let id = new_phone();
    let (r, phone) = dial(desk.addr.port(), &id, hello(&id, token(&t))).await;
    assert!(welcomed(r));
    desk.link.cancel_pairing().await.unwrap();
    let listed = desk.link.phones();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].connected);
    assert!(UdpSocket::bind(desk.addr).is_err(), "must keep listening");

    // Like the real client: read the `Unpair`, then close.
    let mut phone = phone;
    let device_id = phone_id(&id);
    let (unpaired, ()) = tokio::join!(desk.link.unpair(&device_id), async {
        while !matches!(
            timeout(WAIT, read_frame::<_, PhoneMsg>(&mut phone.recv))
                .await
                .unwrap(),
            Ok(Some(PhoneMsg::Unpair {}))
        ) {}
        phone.conn.close(0u32.into(), b"unpaired");
    });
    unpaired.unwrap();
    assert!(desk.link.phones().is_empty());
    drop(phone);
    assert_not_listening(desk.addr).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let id = phone_id(&id);
    assert_eq!(
        *desk.events.lock().unwrap(),
        vec![(id.clone(), true), (id, false)]
    );
}

#[tokio::test]
async fn the_companion_version_is_kept_per_connection() {
    let desk = desk();
    let (_, t, _) = desk.link.start_pairing().await.unwrap();
    let (id, port) = (new_phone(), desk.addr.port());
    let serial = super::linking::companion_serial(&phone_id(&id));
    let first = hello_from(&id, token(&t), 10301, "1.3.1");
    let (r, _a) = dial(port, &id, first).await;
    assert!(welcomed(r));
    assert_eq!(
        desk.link.companion_version(&serial),
        Some((10301, "1.3.1".into()))
    );
    // A reconnect after an update replaces it.
    let (r, _b) = dial(port, &id, hello_from(&id, None, 10302, "1.3.2")).await;
    assert!(welcomed(r));
    assert_eq!(
        desk.link.companion_version(&serial),
        Some((10302, "1.3.2".into()))
    );
    // A name that is no version, or too long, is replaced by the one of the code.
    for name in ["<b>new</b>".to_string(), "1".repeat(4000)] {
        let (r, _c) = dial(port, &id, hello_from(&id, None, 10405, &name)).await;
        assert!(welcomed(r));
        assert_eq!(
            desk.link.companion_version(&serial),
            Some((10405, "1.4.5".into()))
        );
    }
    // A phone that says nothing is unknown.
    let (r, d) = dial(port, &id, hello(&id, None)).await;
    assert!(welcomed(r));
    assert_eq!(desk.link.companion_version(&serial), None);
    d.conn.close(0u32.into(), b"gone");
}

/// SPEC-42, SPEC-43: only a connected Companion of protocol 11 is offered the camera, of
/// protocol 12 the screen.
#[tokio::test]
async fn the_camera_and_the_screen_are_offered_by_protocol() {
    for (proto, camera, screen) in [(10, false, false), (11, true, false), (12, true, true)] {
        let desk = desk();
        let (_, t, _) = desk.link.start_pairing().await.unwrap();
        let id = new_phone();
        let mut first = hello(&id, token(&t));
        let PhoneMsg::Hello { proto: said, .. } = &mut first else {
            panic!("hello")
        };
        *said = proto;
        let (r, _phone) = dial(desk.addr.port(), &id, first).await;
        assert!(welcomed(r));
        let info = &desk.link.companion_phones()[0].info;
        assert_eq!((info.camera, info.screen), (camera, screen), "{proto}");
    }
}

#[tokio::test]
async fn taken_port_is_a_readable_error() {
    let desk = desk();
    let _holder = UdpSocket::bind(desk.addr).unwrap();
    let err = desk.link.start_pairing().await.unwrap_err();
    assert_eq!(err, format!("Port {} is in use", desk.addr.port()));
    assert!(!desk.link.window.is_open());
}

#[tokio::test]
async fn pin_cannot_pair_a_second_phone() {
    let desk = desk();
    let (p, _, _) = desk.link.start_pairing().await.unwrap();
    let (a, b) = (new_phone(), new_phone());
    let port = desk.addr.port();
    let (r, _a) = dial(port, &a, hello(&a, pin(&p))).await;
    assert!(welcomed(r));
    assert!(!desk.link.window.is_open());
    let (r, _b) = dial(port, &b, hello(&b, pin(&p))).await;
    assert_eq!(r, refused(RefuseReason::BadProof));
    // The store is not empty any more, so the server stays up.
    desk.link.sync().await.unwrap();
    assert!(UdpSocket::bind(desk.addr).is_err(), "must keep listening");
}

/// A connection that finishes TLS and then says nothing.
async fn silent(port: u16) -> (quinn::Endpoint, quinn::Connection) {
    let endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    let connecting = endpoint
        .connect_with(
            client_config(&new_phone()).unwrap(),
            ([127, 0, 0, 1], port).into(),
            "anyleap-phone",
        )
        .unwrap();
    let conn = timeout(WAIT, connecting).await.unwrap().unwrap();
    (endpoint, conn)
}

fn closed_with_code_1(why: &quinn::ConnectionError) -> bool {
    matches!(why, quinn::ConnectionError::ApplicationClosed(c) if c.error_code == 1u32.into())
}

#[tokio::test]
async fn unauthenticated_handshakes_are_capped() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    let paired = new_phone();
    assert!(welcomed(reply(&pc, &paired, token(&t)).await));
    // Let the pairing connection's handler finish before filling the slots.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let port = pc.server.local_port();
    let mut waiting = Vec::new();
    for _ in 0..8 {
        waiting.push(silent(port).await);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(waiting.iter().all(|(_, c)| c.close_reason().is_none()));

    let (_endpoint, ninth) = silent(port).await;
    let why = timeout(Duration::from_secs(2), ninth.closed())
        .await
        .expect("the 9th connection stayed open");
    assert!(closed_with_code_1(&why), "{why:?}");
    assert!(welcomed(reply(&pc, &paired, None).await));

    // A freed slot is usable again.
    waiting.pop().unwrap().1.close(0u32.into(), b"done");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (_endpoint, next) = silent(port).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(next.close_reason().is_none());
}

// --- The real phone-side client against the real server ---

fn anyleap_now() -> i64 {
    super::store::now_ms() / 1000
}

type States = Arc<Mutex<Vec<(String, LinkState)>>>;

/// What the companion was told besides its link states.
#[derive(Default)]
struct Heard {
    rtt: Mutex<Vec<u32>>,
    presence: Mutex<Vec<Option<AdbTransport>>>,
    watch: Mutex<Option<bool>>,
    /// `(id, key, reply text)` of each action asked for.
    asked: Mutex<Vec<(u32, String, String)>>,
    /// With both set, every action is answered at once.
    answer: Mutex<Option<ActionResult>>,
    phone: Mutex<std::sync::Weak<Companion>>,
    /// `(id, package, forwarded)` of each forwarding change asked for.
    forwarding: Mutex<Vec<(u32, String, bool)>>,
    /// What each `SetDnd` is answered with, in order.
    dnd_script: Mutex<std::collections::VecDeque<DndStep>>,
    /// `(on, ask_user)` of each `SetDnd` asked for.
    dnd_asked: Mutex<Vec<(bool, bool)>>,
    /// A real Money book behind the stand-in phone, when a test gives it one.
    book: Mutex<Option<Arc<anyleap_proto::money::book::MoneyBook>>>,
    /// Every `(epoch, seq)` this PC asked with, in order.
    money_asks: Mutex<Vec<(Option<String>, u64)>>,
    /// The ask (by position) that goes unanswered, once.
    money_stall: Mutex<Option<usize>>,
    /// Every correction asked for, with the answer given.
    money_corrected: Mutex<Vec<(anyleap_proto::money::wire::MoneyOp, ActionResult)>>,
    /// The `up_to` of the last batch sent.
    money_up_to: Mutex<u64>,
    /// How many asks were answered with a batch (a stalled ask is not).
    money_answered: Mutex<usize>,
    /// Every `SetMoneySources` asked for, in order.
    money_sources_set: Mutex<Vec<(String, Vec<anyleap_proto::money::types::MoneySourceConfig>)>>,
    /// What the next `SetMoneySources` are answered with, in order; `None` is no answer at all.
    /// Empty: `Ok`.
    money_source_answers: Mutex<std::collections::VecDeque<Option<ActionResult>>>,
    /// What the next corrections are answered with, in order; `None` is no answer at all.
    money_answers: Mutex<std::collections::VecDeque<Option<ActionResult>>>,
    /// The size of every `AddMoney` asked for.
    money_added: Mutex<Vec<usize>>,
    /// What the next `AddMoney` are answered with, in order; `None`: the book decides.
    money_add_answers: Mutex<std::collections::VecDeque<Option<ActionResult>>>,
}

/// The stand-in phone's reaction to one `SetDnd`.
#[derive(Clone, Copy, Default)]
struct DndStep {
    /// `None`: no answer at all.
    answer: Option<ActionResult>,
    /// Reported before the answer.
    report: Option<DndWire>,
}

impl Heard {
    fn acted(&self, pc_id: String, id: u32, key: String, text: String) {
        self.asked.lock().unwrap().push((id, key, text));
        let answer = *self.answer.lock().unwrap();
        if let (Some(result), Some(phone)) = (answer, self.phone.lock().unwrap().upgrade()) {
            phone.send_action_result(pc_id, id, result);
        }
    }
}

struct Recorder(States, Arc<Heard>);

impl LinkListener for Recorder {
    fn on_address(&self, _pc_id: String, _host: String, _port: u16) {}
    fn on_note(&self, _note: String) {}
    fn on_state(&self, pc_id: String, state: LinkState) {
        self.0.lock().unwrap().push((pc_id, state));
    }
    fn on_rtt(&self, _pc_id: String, rtt_ms: u32) {
        self.1.rtt.lock().unwrap().push(rtt_ms);
    }
    fn on_adb_presence(&self, _pc_id: String, transport: Option<AdbTransport>) {
        self.1.presence.lock().unwrap().push(transport);
    }
    fn on_watch(&self, _pc_id: String, overview: bool) {
        *self.1.watch.lock().unwrap() = Some(overview);
    }
    fn on_dismiss(&self, pc_id: String, id: u32, key: String) {
        self.1.acted(pc_id, id, key, String::new());
    }
    fn on_reply(&self, pc_id: String, id: u32, key: String, text: String) {
        self.1.acted(pc_id, id, key, text);
    }
    fn on_set_dnd(&self, pc_id: String, id: u32, on: bool, ask_user: bool) {
        self.1.dnd_asked.lock().unwrap().push((on, ask_user));
        let step = self
            .1
            .dnd_script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_default();
        let Some(phone) = self.1.phone.lock().unwrap().upgrade() else {
            return;
        };
        if let Some(state) = step.report {
            phone.set_dnd_state(state);
        }
        if let Some(result) = step.answer {
            phone.send_action_result(pc_id, id, result);
        }
    }
    fn on_money_since(&self, pc_id: String, epoch: Option<String>, seq: u64) {
        let h = &self.1;
        let at = {
            let mut asks = h.money_asks.lock().unwrap();
            asks.push((epoch.clone(), seq));
            asks.len() - 1
        };
        let (book, phone) = (
            h.book.lock().unwrap().clone(),
            h.phone.lock().unwrap().upgrade(),
        );
        let stalled = {
            let mut stall = h.money_stall.lock().unwrap();
            let hit = *stall == Some(at);
            if hit {
                *stall = None;
            }
            hit
        };
        if let (Some(book), Some(phone), false) = (book, phone, stalled) {
            let batch = book.since(epoch, seq);
            *h.money_up_to.lock().unwrap() = batch.up_to;
            phone.send_money_batch(pc_id, batch);
            *h.money_answered.lock().unwrap() += 1;
        }
    }
    fn on_set_money_sources(
        &self,
        pc_id: String,
        id: u32,
        package: String,
        sources: Vec<anyleap_proto::money::types::MoneySourceConfig>,
    ) {
        let h = &self.1;
        h.money_sources_set.lock().unwrap().push((package, sources));
        let answer = h
            .money_source_answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Some(ActionResult::Ok));
        if let (Some(result), Some(phone)) = (answer, h.phone.lock().unwrap().upgrade()) {
            phone.send_action_result(pc_id, id, result);
        }
    }
    fn on_transfer(&self, _: u64, _: anyleap_proto::transfer::TransferState) {}
    fn on_pc_request(&self, _: String, _: u64, _: anyleap_proto::transfer::FromPc) {}
    fn on_file_copied(&self, _: u64, _: bool) {}
    fn on_request_gone(&self, _: u64) {}
    fn on_video_behind(&self, _: u64) {}
    fn on_video_lost(&self, _: u64) {}
    fn on_screen_input(&self, _: u64, _: anyleap_proto::video::ScreenInput) {}
    fn on_add_money(
        &self,
        pc_id: String,
        id: u32,
        records: Vec<anyleap_proto::money::wire::MoneyRecord>,
    ) {
        let h = &self.1;
        h.money_added.lock().unwrap().push(records.len());
        let (book, phone) = (
            h.book.lock().unwrap().clone(),
            h.phone.lock().unwrap().upgrade(),
        );
        let (Some(book), Some(phone)) = (book, phone) else {
            return;
        };
        let scripted = h.money_add_answers.lock().unwrap().pop_front();
        if let Some(Some(result)) = scripted {
            phone.send_action_result(pc_id, id, result);
            return;
        }
        // As the app does: add, answer once saved, and tell the PC at the cursor it holds.
        let changed = book.add_older(records, anyleap_now());
        let result = match changed {
            Ok(_) => ActionResult::Ok,
            Err(_) => ActionResult::Failed,
        };
        phone.send_action_result(pc_id.clone(), id, result);
        let last = h.money_asks.lock().unwrap().last().cloned();
        if let (Ok(true), Some((epoch, seq))) = (changed, last) {
            phone.send_money_batch(pc_id, book.since(epoch, seq));
        }
    }
    fn on_correct_money(&self, pc_id: String, id: u32, op: anyleap_proto::money::wire::MoneyOp) {
        let h = &self.1;
        let (book, phone) = (
            h.book.lock().unwrap().clone(),
            h.phone.lock().unwrap().upgrade(),
        );
        let forced = h.money_answers.lock().unwrap().pop_front();
        let result = match forced {
            Some(None) => {
                h.money_corrected
                    .lock()
                    .unwrap()
                    .push((op, ActionResult::Failed));
                return;
            }
            Some(Some(result)) => result,
            None => match book
                .map(|b| b.correct(op.clone(), crate::phone_hub::vault::now_unix_secs()))
            {
                Some(Ok(_)) => ActionResult::Ok,
                Some(Err(_)) => ActionResult::Gone,
                None => ActionResult::Failed,
            },
        };
        h.money_corrected.lock().unwrap().push((op, result));
        if let Some(phone) = phone {
            phone.send_action_result(pc_id, id, result);
        }
    }
    fn on_set_forwarding(&self, pc_id: String, id: u32, package: String, forwarded: bool) {
        self.1
            .forwarding
            .lock()
            .unwrap()
            .push((id, package, forwarded));
        let answer = *self.1.answer.lock().unwrap();
        if let (Some(result), Some(phone)) = (answer, self.1.phone.lock().unwrap().upgrade()) {
            phone.send_action_result(pc_id, id, result);
        }
    }
}

/// The app's part when it connects: share everything with those PCs. The core sends a PC
/// nothing until the app says.
fn set_pcs(phone: &Companion, pcs: Vec<PcTarget>) {
    phone.set_sharing(
        pcs.iter()
            .map(|pc| PcSharing {
                pc_id: pc.pc_id.clone(),
                notifications: true,
                money: true,
                photos: true,
            })
            .collect(),
    );
    phone.set_pcs(pcs);
}

fn companion() -> (Arc<Companion>, States) {
    companion_hearing(Arc::default())
}

fn companion_hearing(heard: Arc<Heard>) -> (Arc<Companion>, States) {
    let id = new_phone();
    let states = States::default();
    let link = Companion::new(
        id.cert.to_vec(),
        id.key,
        "Stand-in".into(),
        10300,
        "1.3.0".into(),
        Box::new(Recorder(states.clone(), heard)),
    );
    (link, states)
}

/// Run a blocking client call off the test's reactor, which also drives the server.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

fn target(fp: &str, port: u16, host: &str) -> PcTarget {
    PcTarget {
        pc_id: fp[..16].into(),
        name: "PC".into(),
        hosts: vec![host.into()],
        port,
        fingerprint: fp.into(),
    }
}

async fn wait_state(states: &States, pc_id: &str, want: fn(&LinkState) -> bool, secs: u64) {
    let found = async {
        loop {
            let last = states
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(id, _)| id == pc_id)
                .map(|(_, s)| s.clone());
            if last.is_some_and(|s| want(&s)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    if timeout(Duration::from_secs(secs), found).await.is_err() {
        panic!("state never reached: {:?}", states.lock().unwrap());
    }
}

fn online(s: &LinkState) -> bool {
    *s == LinkState::Online
}

fn offline(s: &LinkState) -> bool {
    matches!(s, LinkState::Offline { .. })
}

fn removed(s: &LinkState) -> bool {
    *s == LinkState::Removed
}

/// A desktop lifecycle with one paired and connected companion.
async fn paired_desk() -> (Desk, Arc<Companion>, States, PcTarget) {
    paired_desk_hearing(Arc::default()).await
}

async fn paired_desk_hearing(heard: Arc<Heard>) -> (Desk, Arc<Companion>, States, PcTarget) {
    let desk = desk();
    let (_, token, _) = desk.link.start_pairing().await.unwrap();
    let (phone, states) = companion_hearing(heard);
    let t = target(
        &desk.link.identity.fingerprint(),
        desk.addr.port(),
        "127.0.0.1",
    );
    let p = phone.clone();
    let paired = blocking(move || p.pair(t, PairProof::QrToken { token }))
        .await
        .unwrap();
    set_pcs(&phone, vec![paired.clone()]);
    wait_state(&states, &paired.pc_id, online, 5).await;
    (desk, phone, states, paired)
}

#[tokio::test]
async fn qr_pair_then_online() {
    let (desk, _phone, _states, paired) = paired_desk().await;
    assert_eq!(paired.pc_id, desk.link.identity.pc_id());
    assert_eq!(paired.name, super::server::pc_name());
    let listed = desk.link.phones();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].connected);
}

/// Send `beacon` to a loopback port until the client has had time to hear it.
fn beacon_to(port: u16, beacon: PcBeacon) {
    tokio::spawn(async move {
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        for _ in 0..20 {
            let _ = socket.send_to(&beacon.encode(), ("127.0.0.1", port)).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

fn beacon_for(fp: &str, port: u16) -> PcBeacon {
    PcBeacon {
        proto: 1,
        pc_id: fp[..16].into(),
        name: "Beacon PC".into(),
        port,
        fingerprint: fp.into(),
    }
}

async fn discover_one(phone: &Arc<Companion>, fp: &str, link_port: u16) -> PcTarget {
    let listen = free_port().port();
    beacon_to(listen, beacon_for(fp, link_port));
    phone.set_beacon_port(listen);
    let p = phone.clone();
    let mut found = blocking(move || p.discover(1)).await;
    assert_eq!(found.len(), 1, "deduplicated by pc id: {found:?}");
    let b = found.remove(0);
    PcTarget {
        pc_id: b.pc_id,
        name: b.name,
        hosts: vec![b.host],
        port: b.port,
        fingerprint: b.fingerprint,
    }
}

#[tokio::test]
async fn pin_pair_pins_beacon_fingerprint() {
    let pc = pc().await;
    let (pin, _, _) = pc.window.open();
    let fp = pc.server.fingerprint();
    let (phone, _) = companion();
    let found = discover_one(&phone, &fp, pc.server.local_port()).await;
    assert_eq!(found.fingerprint, fp);
    let p = phone.clone();
    let paired = blocking(move || p.pair(found, PairProof::Pin { pin }))
        .await
        .unwrap();
    assert_eq!(paired.fingerprint, fp);
    assert!(!pc.store.is_empty());
}

/// A server that only records whether the client sent anything after the TLS handshake.
fn silent_server() -> (u16, Identity, tokio::task::JoinHandle<bool>) {
    let id = new_phone();
    let endpoint = quinn::Endpoint::server(
        anyleap_proto::tls::server_config(&id).unwrap(),
        "127.0.0.1:0".parse().unwrap(),
    )
    .unwrap();
    let port = endpoint.local_addr().unwrap().port();
    let saw = tokio::spawn(async move {
        let conn = endpoint.accept().await.unwrap().await.unwrap();
        // Ends with an error when the client closes without having opened a stream.
        let sent = timeout(WAIT, conn.accept_bi()).await.unwrap().is_ok();
        sent || conn.stats().frame_rx.stream > 0 || conn.stats().frame_rx.datagram > 0
    });
    (port, id, saw)
}

#[tokio::test]
async fn fingerprint_mismatch_sends_nothing() {
    let (port, _id, saw) = silent_server();
    let (phone, _) = companion();
    let wrong = target(&"ab".repeat(32), port, "127.0.0.1");
    let result = blocking(move || {
        phone.pair(
            wrong,
            PairProof::Pin {
                pin: "123456".into(),
            },
        )
    })
    .await;
    assert_eq!(result, Err(LinkError::FingerprintMismatch));
    assert!(!saw.await.unwrap(), "the phone sent data to an unpinned PC");
}

#[tokio::test]
async fn fetch_fingerprint_sends_nothing() {
    let (port, id, saw) = silent_server();
    let (phone, _) = companion();
    let got = blocking(move || phone.fetch_fingerprint("127.0.0.1".into(), port)).await;
    assert_eq!(got, Ok(fingerprint(&id.cert)));
    assert!(!saw.await.unwrap());
}

#[tokio::test]
async fn reconnect_after_server_restart() {
    let (desk, phone, states, paired) = paired_desk().await;
    let server = desk.link.server().unwrap();
    server.stop();
    *desk.link.server.lock().unwrap() = None;
    drop(server);
    wait_state(&states, &paired.pc_id, offline, 5).await;
    desk.link.sync().await.unwrap();
    phone.nudge();
    wait_state(&states, &paired.pc_id, online, 5).await;
}

#[tokio::test]
async fn stale_address_recovers_via_beacon() {
    let (desk, phone, states, paired) = paired_desk().await;
    let mut stale = paired.clone();
    stale.hosts = vec!["127.0.0.2".into()];
    // Not while linked: a live link is kept whatever the stored address says.
    set_pcs(&phone, vec![]);
    set_pcs(&phone, vec![stale]);
    wait_state(&states, &paired.pc_id, offline, 10).await;
    let found = discover_one(&phone, &paired.fingerprint, desk.addr.port()).await;
    assert_eq!(found.pc_id, paired.pc_id);
    phone.update_hosts(found.pc_id, found.hosts);
    wait_state(&states, &paired.pc_id, online, 5).await;
}

#[tokio::test]
async fn phone_unpair_removes_phone_on_desktop() {
    let (desk, phone, _states, paired) = paired_desk().await;
    desk.link.cancel_pairing().await.unwrap();
    let pc_id = paired.pc_id.clone();
    blocking(move || phone.unpair(pc_id)).await;
    let gone = async {
        while !desk.link.phones().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(WAIT, gone).await.expect("phone still listed");
    // Nothing left to serve, so the port is freed.
    assert_not_listening(desk.addr).await;
    assert!(!desk.events.lock().unwrap().last().unwrap().1);
}

#[tokio::test]
async fn desktop_unpair_stops_retries() {
    let (desk, phone, states, paired) = paired_desk().await;
    let device_id = desk.link.phones()[0].phone.device_id.clone();
    desk.link.unpair(&device_id).await.unwrap();
    wait_state(&states, &paired.pc_id, removed, 5).await;
    let seen = states.lock().unwrap().len();
    phone.nudge();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(states.lock().unwrap().len(), seen, "still retrying");
}

#[tokio::test]
async fn reconnect_refused_as_not_paired_is_removed() {
    // The phone was offline while the desktop forgot it.
    let pc = pc().await;
    pc.window.open();
    let (phone, states) = companion();
    let t = target(
        &pc.server.fingerprint(),
        pc.server.local_port(),
        "127.0.0.1",
    );
    let pc_id = t.pc_id.clone();
    set_pcs(&phone, vec![t]);
    wait_state(&states, &pc_id, removed, 5).await;
}

#[tokio::test]
async fn one_offline_pc_does_not_block_another() {
    let (_desk, phone, states, paired) = paired_desk().await;
    let offline_pc = target(&"cd".repeat(32), free_port().port(), "127.0.0.1");
    set_pcs(&phone, vec![]);
    states.lock().unwrap().clear();
    set_pcs(&phone, vec![offline_pc.clone(), paired.clone()]);
    // Well inside the unreachable PC's connect timeout.
    wait_state(&states, &paired.pc_id, online, 3).await;
    wait_state(&states, &offline_pc.pc_id, offline, 10).await;
}

#[test]
fn beacon_skips_non_private_interfaces() {
    let iface = |name: &str, ip: [u8; 4], mask: [u8; 4]| {
        (name.to_string(), Ipv4Addr::from(ip), Ipv4Addr::from(mask))
    };
    let c = [255, 255, 255, 0];
    let routes = beacon_routes(&[
        iface("Wi-Fi", [192, 168, 1, 10], c),
        iface("Ethernet", [10, 0, 0, 5], [255, 0, 0, 0]),
        iface("Ethernet 2", [172, 20, 1, 5], [255, 255, 240, 0]),
        iface("Ethernet 3", [172, 40, 1, 5], c),
        iface("Public", [203, 0, 113, 9], c),
        iface("Link local", [169, 254, 1, 1], c),
        iface("Tailscale", [100, 64, 0, 28], c),
        iface("ZeroTier One [abc]", [10, 147, 19, 1], c),
        iface("office VPN", [192, 168, 50, 2], c),
        iface("vEthernet (WSL)", [172, 25, 0, 1], c),
        iface("VirtualBox Host-Only Network", [192, 168, 56, 1], c),
    ]);
    let got: Vec<String> = routes
        .iter()
        .map(|(local, dest)| format!("{local} {dest}"))
        .collect();
    assert_eq!(
        got,
        [
            "192.168.1.10 192.168.1.255:4182",
            "10.0.0.5 10.255.255.255:4182",
            "172.20.1.5 172.20.15.255:4182",
        ]
    );
}

#[tokio::test]
async fn beacon_only_while_listening() {
    let desk = desk();
    let ear = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dest = ear.local_addr().unwrap();
    desk.link
        .set_beacon_routes(move || vec![(Ipv4Addr::LOCALHOST, dest)]);
    let mut buf = [0u8; 1024];
    let quiet = Duration::from_millis(2_500);

    desk.link.sync().await.unwrap();
    assert!(timeout(quiet, ear.recv_from(&mut buf)).await.is_err());

    desk.link.start_pairing().await.unwrap();
    for _ in 0..2 {
        let (n, _) = timeout(Duration::from_secs(3), ear.recv_from(&mut buf))
            .await
            .expect("no beacon")
            .unwrap();
        let beacon = PcBeacon::decode(&buf[..n]).unwrap();
        assert_eq!(beacon.fingerprint, desk.link.identity.fingerprint());
        assert_eq!(beacon.port, desk.addr.port());
    }

    desk.link.cancel_pairing().await.unwrap();
    while timeout(Duration::from_millis(100), ear.recv_from(&mut buf))
        .await
        .is_ok()
    {}
    assert!(timeout(quiet, ear.recv_from(&mut buf)).await.is_err());
}

#[test]
fn current_pin_follows_the_window() {
    let window = PairingWindow::default();
    assert_eq!(window.pin(), None);
    let (pin, _, _) = window.open();
    assert_eq!(window.pin(), Some(pin));
    window.close();
    assert_eq!(window.pin(), None);
}

#[tokio::test]
async fn empty_fingerprint_is_rejected_before_dialing() {
    let id = new_phone();
    let endpoint = quinn::Endpoint::server(
        anyleap_proto::tls::server_config(&id).unwrap(),
        "127.0.0.1:0".parse().unwrap(),
    )
    .unwrap();
    let port = endpoint.local_addr().unwrap().port();
    let (phone, states) = companion();
    let bad = [
        String::new(),
        "ab".repeat(31),
        "AB".repeat(32),
        "zz".repeat(32),
    ];
    for fp in bad {
        let mut t = target(&"ab".repeat(32), port, "127.0.0.1");
        t.fingerprint = fp.clone();
        let p = phone.clone();
        let pin = PairProof::Pin {
            pin: "123456".into(),
        };
        let result = blocking(move || p.pair(t, pin)).await;
        assert_eq!(result, Err(LinkError::FingerprintMismatch), "{fp:?}");
    }
    // The reconnect loop applies the same rule.
    let mut unpinned = target(&"ab".repeat(32), port, "127.0.0.1");
    unpinned.fingerprint = String::new();
    let pc_id = unpinned.pc_id.clone();
    set_pcs(&phone, vec![unpinned]);
    wait_state(&states, &pc_id, offline, 5).await;
    let connected = timeout(Duration::from_secs(1), endpoint.accept()).await;
    assert!(connected.is_err(), "the phone dialed an unpinned target");
}

#[test]
fn qr_hosts_skip_non_private_interfaces() {
    let iface = |name: &str, ip: [u8; 4]| {
        (
            name.to_string(),
            Ipv4Addr::from(ip),
            Ipv4Addr::new(255, 255, 255, 0),
        )
    };
    let hosts = qr_hosts(&[
        iface("Wi-Fi", [192, 168, 1, 10]),
        iface("Ethernet", [10, 0, 0, 5]),
        iface("Public", [203, 0, 113, 9]),
        iface("Link local", [169, 254, 1, 1]),
        iface("Tailscale", [100, 64, 0, 28]),
        iface("ZeroTier One [abc]", [10, 147, 19, 1]),
        iface("office VPN", [192, 168, 50, 2]),
    ]);
    assert_eq!(hosts, ["192.168.1.10", "10.0.0.5"]);
}

async fn next_event(events: &mut broadcast::Receiver<ServerEvent>) -> ServerEvent {
    loop {
        let event = timeout(WAIT, events.recv()).await.unwrap().unwrap();
        // The rules lead every version 8 connection.
        if !matches!(
            event,
            ServerEvent::Status(_) | ServerEvent::Rtt(_) | ServerEvent::DataRules { .. }
        ) {
            return event;
        }
    }
}

#[tokio::test]
async fn overview_debug_state_and_rtt_cross_the_link() {
    let pc = pc().await;
    let mut events = pc.server.subscribe();
    let heard: Arc<Heard> = Arc::default();
    let (phone, states) = companion_hearing(heard.clone());
    // Handed over before there is any connection: it must still arrive.
    let ov = PhoneOverviewWire {
        model: Some("Stand-in".into()),
        flex: Some(anyleap_proto::phone::FlexWire::Works),
        ..Default::default()
    };
    phone.send_overview(ov.clone());
    let (_, t, _) = pc.window.open();
    let first = target(
        &pc.server.fingerprint(),
        pc.server.local_port(),
        "127.0.0.1",
    );
    let p = phone.clone();
    let paired = blocking(move || p.pair(first, PairProof::QrToken { token: t }))
        .await
        .unwrap();
    set_pcs(&phone, vec![paired.clone()]);
    wait_state(&states, &paired.pc_id, online, 5).await;
    let ServerEvent::Overview { ov: got, .. } = next_event(&mut events).await else {
        panic!("expected the overview");
    };
    assert_eq!(*got, ov);

    assert!(heard.rtt.lock().unwrap().is_empty());
    phone.set_rtt_reporting(true);
    let sampled = async {
        while heard.rtt.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(WAIT, sampled).await.unwrap();
    assert!(heard.rtt.lock().unwrap()[0] < 1000);

    let state = DebugStateWire {
        wifi_enabled: true,
        ..Default::default()
    };
    phone.send_debug_state(state);
    assert!(matches!(
        next_event(&mut events).await,
        ServerEvent::Debug { state: got, .. } if got == state
    ));
}

/// A version 1 phone stays connected to this server and may ignore what is new.
#[tokio::test]
async fn v1_phone_is_still_welcomed_and_kept() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    let id = new_phone();
    // `hello` sends proto 1.
    let (r, phone) = dial(pc.server.local_port(), &id, hello(&id, token(&t))).await;
    assert!(welcomed(r));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(phone.conn.close_reason().is_none());
}

/// The whole linking path with a stand-in for adb: dump, then the question, then memory.
#[tokio::test]
async fn linking_uses_the_dump_and_falls_back_to_asking_once() {
    let (desk, _phone, _states, _paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let adb = |hw: &str| {
        vec![DeviceInfo {
            serial: hw.into(),
            hw_serial: Some(hw.into()),
            state: "device".into(),
            model: Some("Model".into()),
            ..Default::default()
        }]
    };
    let question = || desk.link.companion_phones()[0].info.link_question.clone();

    // No id in the answer: the user is asked, and "no" is remembered.
    assert!(desk.link.run_linking(&adb("HW1"), |_| async { None }).await);
    assert_eq!(question().unwrap().hw_serial, "HW1");
    desk.link.answer_link(&id, "HW1", false).unwrap();
    assert!(question().is_none());
    assert!(!desk.link.run_linking(&adb("HW1"), |_| async { None }).await);
    assert!(desk.link.phones()[0].phone.hw_serial.is_none());

    // The dump names the phone: linked without asking.
    let dump = format!("anyleap-device-id={id}");
    let answer = move |_| {
        let dump = dump.clone();
        async move { Some(dump) }
    };
    assert!(desk.link.run_linking(&adb("HW2"), answer).await);
    assert_eq!(
        desk.link.phones()[0].phone.hw_serial.as_deref(),
        Some("HW2")
    );
    let merged = desk.link.merge_devices(adb("HW2"));
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].companion.as_ref().unwrap().device_id, id);
}

/// Wait until `check` holds.
async fn eventually(what: &str, check: impl Fn() -> bool) {
    let held = async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(WAIT, held)
        .await
        .unwrap_or_else(|_| panic!("{what}"));
}

#[tokio::test]
async fn money_messages_do_not_disturb_the_desktop_yet() {
    let (desk, phone, _states, paired) = paired_desk_hearing(Arc::default()).await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let serial = super::linking::companion_serial(&id);
    // The phone sends its Money settings and a batch; the desktop reads and drops them.
    phone.set_money_config(anyleap_proto::money::wire::MoneyConfigWire {
        revision: 1,
        ..Default::default()
    });
    phone.send_money_batch(
        paired.pc_id.clone(),
        anyleap_proto::money::wire::MoneyBatch {
            epoch: "e".into(),
            from: 0,
            items: vec![],
            up_to: 0,
            more: false,
            removed: Vec::new(),
        },
    );
    phone.send_overview(PhoneOverviewWire {
        model: Some("M".into()),
        ..Default::default()
    });
    eventually("overview after money messages", || {
        desk.link.companion_overview(&serial).is_some()
    })
    .await;
}

#[tokio::test]
async fn companion_overview_suppresses_adb_overview() {
    let heard: Arc<Heard> = Arc::default();
    let (desk, phone, _states, _paired) = paired_desk_hearing(heard.clone()).await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let serial = super::linking::companion_serial(&id);

    // Connected but silent (an older Companion): adb keeps providing the Overview.
    assert!(desk.link.companion_overview(&serial).is_none());
    phone.send_overview(PhoneOverviewWire {
        model: Some("M".into()),
        ..Default::default()
    });
    eventually("overview", || {
        desk.link.companion_overview(&serial).is_some()
    })
    .await;
    // Another phone's adb serial is not covered.
    assert!(desk.link.companion_overview("USB-OTHER").is_none());

    // Linked and on adb: the adb serial and the hardware serial are covered too.
    desk.link
        .store
        .update(&id, |p| p.hw_serial = Some("HW1".into()));
    desk.link.merge_devices(vec![DeviceInfo {
        serial: "USB1".into(),
        hw_serial: Some("HW1".into()),
        state: "device".into(),
        transports: crate::device_identity::DeviceTransports {
            usb: Some("USB1".into()),
            wifi: None,
        },
        ..Default::default()
    }]);
    for known in ["USB1", "HW1"] {
        assert!(desk.link.companion_overview(known).is_some(), "{known}");
    }

    // adb presence reaches the phone once per change.
    desk.link.publish_presence().await;
    desk.link.publish_presence().await;
    eventually("presence", || {
        heard.presence.lock().unwrap().last() == Some(&Some(AdbTransport::Usb))
    })
    .await;
    let said = heard.presence.lock().unwrap().len();
    desk.link.publish_presence().await;
    desk.link.merge_devices(vec![]);
    desk.link.publish_presence().await;
    eventually("presence gone", || {
        heard.presence.lock().unwrap().last() == Some(&None)
    })
    .await;
    assert_eq!(heard.presence.lock().unwrap().len(), said + 1);

    desk.link.set_watch(true).await;
    eventually("watch", || *heard.watch.lock().unwrap() == Some(true)).await;

    // The link drops: adb takes over again.
    phone.shutdown();
    eventually("dropped", || desk.link.companion_overview("HW1").is_none()).await;
}

#[tokio::test]
async fn server_samples_link_latency() {
    let (desk, _phone, _states, _paired) = paired_desk().await;
    eventually("rtt", || {
        desk.link.companion_phones()[0]
            .info
            .rtt_ms
            .is_some_and(|ms| ms < 1000)
    })
    .await;
}

#[tokio::test]
async fn offline_desktop_unpair_reaches_phone_later() {
    let (desk, phone, states, paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    // The phone goes away, then the desktop removes it.
    set_pcs(&phone, Vec::new());
    eventually("offline", || !desk.link.phones()[0].connected).await;
    desk.link.unpair(&id).await.unwrap();
    assert!(desk.link.phones().is_empty());
    assert!(UdpSocket::bind(desk.addr).is_err(), "must keep listening");
    // A removal still to be delivered is not announced.
    assert!(!desk.link.announces());

    states.lock().unwrap().clear();
    set_pcs(&phone, vec![paired.clone()]);
    wait_state(&states, &paired.pc_id, removed, 5).await;
    // Delivered: nothing is left to serve.
    assert_not_listening(desk.addr).await;
    assert!(!desk.link.store.has_tombstones());
}

#[tokio::test]
async fn pending_phone_unpair_delivered_on_reconnect() {
    let (desk, phone, states, paired) = paired_desk().await;
    set_pcs(&phone, Vec::new());
    eventually("offline", || !desk.link.phones()[0].connected).await;
    // Not connected: nothing could be told, so the caller must keep it pending.
    let p = phone.clone();
    let pc_id = paired.pc_id.clone();
    assert!(!blocking(move || p.unpair(pc_id)).await);

    states.lock().unwrap().clear();
    phone.set_pending_unpairs(vec![paired.clone()]);
    wait_state(&states, &paired.pc_id, removed, 5).await;
    eventually("forgotten", || desk.link.phones().is_empty()).await;
    // Only the outcome is reported, never a link state of a PC the user removed.
    assert_eq!(states.lock().unwrap().len(), 1);
    // The phone asked for it, so the desktop has nothing to deliver back.
    assert!(!desk.link.store.has_tombstones());
}

#[tokio::test]
async fn online_unpair_leaves_nothing_pending() {
    let (desk, phone, _states, paired) = paired_desk().await;
    let p = phone.clone();
    assert!(blocking(move || p.unpair(paired.pc_id)).await);
    eventually("forgotten", || desk.link.phones().is_empty()).await;
    assert!(!desk.link.store.has_tombstones());
}

#[tokio::test]
async fn pairing_again_cancels_the_pending_unpair() {
    let (desk, phone, states, paired) = paired_desk().await;
    set_pcs(&phone, vec![paired.clone()]);
    phone.set_pending_unpairs(vec![paired.clone()]);
    // A PC that is paired is never unpaired by a leftover entry.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(desk.link.phones().len(), 1);
    assert!(!states.lock().unwrap().iter().any(|(_, s)| removed(s)));
}

#[tokio::test]
async fn linking_is_retried_after_a_reconnect_and_claims_adb_at_once() {
    let heard: Arc<Heard> = Arc::default();
    let (desk, phone, states, paired) = paired_desk_hearing(heard.clone()).await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let adb = vec![DeviceInfo {
        serial: "USB1".into(),
        hw_serial: Some("HW1".into()),
        state: "device".into(),
        transports: crate::device_identity::DeviceTransports {
            usb: Some("USB1".into()),
            wifi: None,
        },
        ..Default::default()
    }];
    assert!(desk.link.run_linking(&adb, |_| async { None }).await);

    // The link drops before the user answers, which closes the question.
    set_pcs(&phone, Vec::new());
    eventually("offline", || !desk.link.phones()[0].connected).await;
    states.lock().unwrap().clear();
    set_pcs(&phone, vec![paired.clone()]);
    wait_state(&states, &paired.pc_id, online, 5).await;
    eventually("online", || desk.link.phones()[0].connected).await;

    desk.link.merge_devices(adb.clone());
    let dump = format!("anyleap-device-id={id}");
    let answer = move |_| {
        let dump = dump.clone();
        async move { Some(dump) }
    };
    assert!(desk.link.run_linking(&adb, answer).await, "asked again");
    // The phone learns of this PC's adb without waiting for another listing.
    eventually("presence", || {
        heard.presence.lock().unwrap().last() == Some(&Some(AdbTransport::Usb))
    })
    .await;
}

/// adb's entry for a wireless debugging connection to `host`.
fn wireless_adb(host: &str, hw: Option<&str>) -> Vec<DeviceInfo> {
    let serial = format!("{host}:37000");
    vec![DeviceInfo {
        serial: serial.clone(),
        hw_serial: hw.map(str::to_string),
        state: "device".into(),
        transports: crate::device_identity::DeviceTransports {
            usb: None,
            wifi: Some(serial),
        },
        ..Default::default()
    }]
}

#[tokio::test]
async fn wifi_adb_with_same_ip_links_and_claims() {
    let heard: Arc<Heard> = Arc::default();
    let (desk, _phone, _states, _paired) = paired_desk_hearing(heard.clone()).await;
    let claimed = || heard.presence.lock().unwrap().last() == Some(&Some(AdbTransport::Wifi));

    // The hardware serial is not known yet: claimed, nothing to remember.
    desk.link.merge_devices(wireless_adb("127.0.0.1", None));
    desk.link.publish_presence().await;
    eventually("claim without a hardware serial", claimed).await;
    assert!(desk.link.phones()[0].phone.hw_serial.is_none());

    // Known: linked at once, one entry, no dump and no question.
    let merged = desk
        .link
        .merge_devices(wireless_adb("127.0.0.1", Some("HW1")));
    assert_eq!(merged.len(), 1);
    assert!(merged[0].companion.is_some());
    assert_eq!(
        desk.link.phones()[0].phone.hw_serial.as_deref(),
        Some("HW1")
    );
    assert!(claimed());
}

#[tokio::test]
async fn different_ip_does_not_claim() {
    let heard: Arc<Heard> = Arc::default();
    let (desk, _phone, _states, _paired) = paired_desk_hearing(heard.clone()).await;
    let merged = desk
        .link
        .merge_devices(wireless_adb("192.168.7.9", Some("HW1")));
    desk.link.publish_presence().await;
    eventually("told", || !heard.presence.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(heard.presence.lock().unwrap().iter().all(Option::is_none));
    assert!(desk.link.phones()[0].phone.hw_serial.is_none());
    assert_eq!(merged.len(), 2);
}

/// adb may name a wireless debugging connection after its mDNS service, which carries no
/// address. Built with the real parsers, so it has the shape the app lists.
#[tokio::test]
async fn mdns_named_adb_with_same_ip_links_and_claims() {
    use crate::device_identity::{merge_devices, parse_adb_devices, parse_mdns_services};
    const NAMED: &str = "adb-HW1-abc123._adb-tls-connect._tcp";
    let listed = parse_adb_devices(&format!(
        "List of devices attached\n{NAMED} device model:M\n"
    ));
    // The second case: the advertised suffix has changed, the hardware serial has not.
    for (instance, hw) in [("adb-HW1-abc123", Some("HW1")), ("adb-HW1-zzz999", None)] {
        let heard: Arc<Heard> = Arc::default();
        let (desk, _phone, _states, _paired) = paired_desk_hearing(heard.clone()).await;
        let mdns = parse_mdns_services(&format!(
            "{instance}\t_adb-tls-connect._tcp\t127.0.0.1:37000\n"
        ));
        let hw_serials = hw
            .map(|hw| (NAMED.to_string(), hw.to_string()))
            .into_iter()
            .collect();
        let adb = merge_devices(listed.clone(), &hw_serials, &mdns).devices;

        desk.link.set_mdns(mdns);
        desk.link.merge_devices(adb);
        desk.link.publish_presence().await;
        eventually("claimed as wireless", || {
            heard.presence.lock().unwrap().last() == Some(&Some(AdbTransport::Wifi))
        })
        .await;
        // The hardware serial, never the service name.
        assert_eq!(
            desk.link.phones()[0].phone.hw_serial.as_deref(),
            Some("HW1"),
            "{instance}"
        );
    }
}

#[tokio::test]
async fn cable_plus_mdns_keeps_both_and_links_by_address() {
    use crate::device_identity::{merge_devices, parse_adb_devices, parse_mdns_services};
    const NAMED: &str = "adb-HW1-abc123._adb-tls-connect._tcp";
    let heard: Arc<Heard> = Arc::default();
    let (desk, _phone, _states, _paired) = paired_desk_hearing(heard.clone()).await;
    let mdns = parse_mdns_services("adb-HW1-abc123\t_adb-tls-connect._tcp\t127.0.0.1:37000\n");
    let hw = [("HW1", "HW1"), (NAMED, "HW1")]
        .map(|(serial, hw)| (serial.to_string(), hw.to_string()))
        .into();
    let listed = parse_adb_devices(&format!("HW1 device\n{NAMED} device\n"));
    let adb = merge_devices(listed, &hw, &mdns).devices;
    assert_eq!(adb.len(), 1);
    assert_eq!(adb[0].transports.usb.as_deref(), Some("HW1"));
    assert_eq!(adb[0].transports.wifi.as_deref(), Some(NAMED));

    desk.link.set_mdns(mdns);
    let merged = desk.link.merge_devices(adb);
    assert_eq!(merged.len(), 1);
    assert_eq!(
        desk.link.phones()[0].phone.hw_serial.as_deref(),
        Some("HW1")
    );
    desk.link.publish_presence().await;
    // The cable is the transport named; either way adb is claimed.
    eventually("claimed", || {
        heard.presence.lock().unwrap().last() == Some(&Some(AdbTransport::Usb))
    })
    .await;
}

// --- Notifications (Phase 2a) ---

fn note(key: &str, posted_ms: i64) -> NotifWire {
    NotifWire {
        key: key.into(),
        package: "com.example.chat".into(),
        app_label: None,
        title: "T".into(),
        text: "B".into(),
        posted_ms,
        when_ms: 0,
        shortcut: None,
        conversation_title: None,
        is_group: false,
        is_messaging: false,
        messages: Vec::new(),
        can_reply: false,
        clearable: true,
    }
}

async fn until(what: &str, check: impl Fn() -> bool) {
    let met = async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(WAIT, met).await.expect(what);
}

fn keys(desk: &Desk, id: &str) -> Option<Vec<String>> {
    let items = desk.link.notifications(id)?;
    Some(items.into_iter().map(|n| n.key).collect())
}

#[tokio::test]
async fn snapshot_is_stored_and_replaced() {
    let (desk, phone, _states, _paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    assert_eq!(keys(&desk, &id), None);
    phone.set_notifications(vec![note("a", 2), note("b", 1)]);
    until("first snapshot", || {
        keys(&desk, &id) == Some(vec!["a".into(), "b".into()])
    })
    .await;
    phone.set_notifications(vec![note("c", 3)]);
    until("replacement", || keys(&desk, &id) == Some(vec!["c".into()])).await;
}

#[tokio::test]
async fn same_snapshot_on_reconnect_keeps_keys() {
    let (desk, phone, states, _paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let key = "0|com.example.chat|7|null|10100";
    phone.set_notifications(vec![note(key, 1)]);
    until("snapshot", || keys(&desk, &id) == Some(vec![key.into()])).await;
    desk.link.server().unwrap().disconnect(&id);
    // The phone retries at once, so it may be online again already.
    until("link lost", || {
        states.lock().unwrap().iter().any(|(_, s)| offline(s))
    })
    .await;
    phone.nudge();
    until("snapshot again", || {
        keys(&desk, &id) == Some(vec![key.into()])
    })
    .await;
}

#[tokio::test]
async fn link_loss_clears_snapshot_and_provides_is_false() {
    let (desk, phone, _states, _paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let serial = format!("companion-{id}");
    // Connected, but nothing has been provided yet: adb is still asked.
    assert!(!desk.link.provides_notifications(&serial));
    assert_eq!(desk.link.message_key_for(&serial), Some(serial.clone()));
    phone.set_notifications(Vec::new());
    until("provided", || desk.link.provides_notifications(&serial)).await;
    assert_eq!(desk.link.message_key_for(&serial), Some(serial.clone()));

    phone.shutdown();
    let lost = ServerEvent::NotificationsLost {
        device_id: id.clone(),
    };
    until("lost", || desk.other.lock().unwrap().contains(&lost)).await;
    assert_eq!(keys(&desk, &id), None);
    assert!(!desk.link.provides_notifications(&serial));
    assert_eq!(desk.link.message_key_for(&serial), Some(serial.clone()));
}

#[tokio::test]
async fn a_linked_phone_keeps_one_message_store_across_link_loss() {
    use crate::phone_hub::messages::MessageStore;

    // The same chat as adb reads it: the second line has no sender, so the user wrote it.
    const DUMP: &str = r#"Current Notification Manager state:
  Notification List:
    NotificationRecord(0x0123abcd: pkg=com.example.chat user=UserHandle{0} id=7 tag=null importance=4 key=0|com.example.chat|7|null|10100: Notification(channel=dm shortcut=conv_sam flags=AUTO_CANCEL category=msg vis=PRIVATE))
      key=0|com.example.chat|7|null|10100
      notification=
            when=1700000300000/1700000300000
            extras={
                android.title=String (Sam)
                android.text=String (third)
                android.template=String (android.app.Notification$MessagingStyle)
                android.messages=Bundle[] (3)
                  [0] Bundle[{sender=Sam, text=first, time=1700000100000}]
                  [1] Bundle[{text=mine, time=1700000200000}]
                  [2] Bundle[{sender=Sam, text=third, time=1700000300000}]
            }
"#;
    let line = |sender: &str, text: &str, ts_ms, from_me| ChatLineWire {
        sender: sender.into(),
        text: text.into(),
        ts_ms,
        from_me,
    };
    let sam = |messages| NotifWire {
        title: "Sam".into(),
        shortcut: Some("conv_sam".into()),
        is_messaging: true,
        messages,
        ..note("0|com.example.chat|7|null|10100", 1_700_000_200_000)
    };
    let first = sam(vec![
        line("Sam", "first", 1_700_000_100_000, false),
        line("Robin", "mine", 1_700_000_200_000, true),
    ]);
    let other = NotifWire {
        title: "Kim".into(),
        shortcut: Some("conv_kim".into()),
        is_messaging: true,
        messages: vec![line("Kim", "hello", 1_700_000_050_000, false)],
        ..note("0|com.example.chat|8|null|10100", 1_700_000_050_000)
    };

    let (desk, phone, _states, paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    desk.link
        .store
        .update(&id, |p| p.hw_serial = Some("HW1".into()));
    desk.link.merge_devices(vec![DeviceInfo {
        serial: "USB1".into(),
        hw_serial: Some("HW1".into()),
        state: "device".into(),
        ..Default::default()
    }]);
    let mut store = MessageStore::default();
    // Where the app files what it reads for the adb serial.
    let key = || desk.link.message_key_for("USB1").unwrap_or("USB1".into());
    let none = Default::default();

    phone.set_notifications(vec![first.clone(), other]);
    until("provided", || desk.link.provides_notifications("USB1")).await;
    let from_phone = |desk: &Desk| to_records(&desk.link.notifications(&id).unwrap());
    store.ingest(&key(), &from_phone(&desk), &none);

    // Dropped by the phone, which would retry a PC's disconnect at once.
    set_pcs(&phone, vec![]);
    until("lost", || !desk.link.provides_notifications("USB1")).await;
    store.ingest(&key(), &parse_dumpsys_notifications_rich(DUMP), &none);

    set_pcs(&phone, vec![paired.clone()]);
    until("back", || desk.link.provides_notifications("USB1")).await;
    store.ingest(&key(), &from_phone(&desk), &none);

    assert_eq!(store.tracked_serials(), [format!("companion-{id}")]);
    let mut texts: Vec<(String, Vec<String>)> = store
        .conversations(&key())
        .into_iter()
        .map(|c| (c.title, c.messages.into_iter().map(|m| m.text).collect()))
        .collect();
    texts.sort();
    assert_eq!(
        texts,
        [
            ("Kim".to_string(), vec!["hello".to_string()]),
            (
                "Sam".to_string(),
                vec!["first".into(), "mine".into(), "third".into()]
            ),
        ]
    );
    // An adb phone with no Companion keeps its own store.
    assert_eq!(desk.link.message_key_for("OTHER"), None);
}

#[tokio::test]
async fn provides_notifications_resolves_adb_and_hw_serial_aliases() {
    let (desk, phone, _states, _paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    desk.link
        .store
        .update(&id, |p| p.hw_serial = Some("HW1".into()));
    desk.link.merge_devices(vec![DeviceInfo {
        serial: "USB1".into(),
        hw_serial: Some("HW1".into()),
        state: "device".into(),
        transports: DeviceTransports {
            usb: Some("USB1".into()),
            wifi: Some("10.0.0.9:5555".into()),
        },
        ..Default::default()
    }]);
    phone.set_notifications(Vec::new());
    until("provided", || desk.link.provides_notifications("USB1")).await;
    for alias in ["HW1", "10.0.0.9:5555"] {
        assert!(desk.link.provides_notifications(alias), "{alias}");
        assert_eq!(
            desk.link.message_key_for(alias),
            Some(format!("companion-{id}"))
        );
    }
    assert!(!desk.link.provides_notifications("OTHER"));
    assert_eq!(desk.link.identity_for(&id), "HW1");
}

#[tokio::test]
async fn oversized_snapshot_is_capped_on_receipt() {
    let pc = pc().await;
    let mut events = pc.server.subscribe();
    let (_, t, _) = pc.window.open();
    let id = new_phone();
    let (r, mut phone) = dial(pc.server.local_port(), &id, hello(&id, token(&t))).await;
    assert!(welcomed(r));
    // A peer that does not cap before sending.
    let items = (0..250).map(|n| note(&format!("k{n}"), n)).collect();
    write_frame(&mut phone.send, &PhoneMsg::Notifications { items })
        .await
        .unwrap();
    let ServerEvent::Notifications { items, .. } = next_event(&mut events).await else {
        panic!("expected the snapshot");
    };
    assert_eq!(items.len(), 200);
    assert_eq!(items[0].posted_ms, 249);
}

#[tokio::test]
async fn answering_a_link_signals_the_rekey() {
    let (desk, _phone, _states, _paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let adb = vec![DeviceInfo {
        serial: "HW1".into(),
        hw_serial: Some("HW1".into()),
        state: "device".into(),
        ..Default::default()
    }];
    desk.link.run_linking(&adb, |_| async { None }).await;
    desk.link.answer_link(&id, "HW1", true).unwrap();
    assert!(desk.other.lock().unwrap().contains(&ServerEvent::Linked {
        device_id: id,
        hw_serial: "HW1".into(),
    }));
}

/// A linked pair whose phone has pushed `items` and answers actions with `answer`.
async fn acting(
    items: Vec<NotifWire>,
    answer: Option<ActionResult>,
) -> (Desk, Arc<Companion>, Arc<Heard>, String) {
    let heard: Arc<Heard> = Arc::default();
    *heard.answer.lock().unwrap() = answer;
    let (desk, phone, _states, _paired) = paired_desk_hearing(heard.clone()).await;
    *heard.phone.lock().unwrap() = Arc::downgrade(&phone);
    let serial = format!("companion-{}", desk.link.phones()[0].phone.device_id);
    phone.set_notifications(items);
    until("snapshot", || desk.link.provides_notifications(&serial)).await;
    (desk, phone, heard, serial)
}

fn chat(key: &str, posted_ms: i64) -> NotifWire {
    NotifWire {
        title: "Sam".into(),
        is_messaging: true,
        can_reply: true,
        ..note(key, posted_ms)
    }
}

const SAM: &str = "com.example.chat::Sam";

/// A store that has seen nothing.
fn unread() -> Mutex<crate::phone_hub::messages::MessageStore> {
    Default::default()
}

#[tokio::test]
async fn a_reply_reaches_the_person_not_the_newest_chat_ending_in_the_users_line() {
    // Both chats were last answered by the user, so both are titled with the user's name.
    let answered = |key: &str, posted_ms, peer: &str| NotifWire {
        title: "You".into(),
        messages: [(peer, false), ("You", true)]
            .into_iter()
            .map(|(sender, from_me)| ChatLineWire {
                sender: sender.into(),
                text: "hi".into(),
                ts_ms: posted_ms,
                from_me,
            })
            .collect(),
        ..chat(key, posted_ms)
    };
    let items = vec![answered("sam", 1, "Sam"), answered("kim", 2, "Kim")];
    let (desk, _phone, heard, serial) = acting(items, Some(ActionResult::Ok)).await;
    assert_eq!(
        desk.link
            .reply(&unread(), &serial, SAM, "hello", WAIT)
            .await,
        Ok("hello".to_string())
    );
    assert_eq!(heard.asked.lock().unwrap()[0].1, "sam");
}

/// Sam's notification `key` with these `(sender, from_me)` lines, under `title`.
fn chat_with(key: &str, title: &str, posted_ms: i64, lines: &[(&str, bool)]) -> NotifWire {
    NotifWire {
        title: title.into(),
        messages: lines
            .iter()
            .map(|(sender, from_me)| ChatLineWire {
                sender: (*sender).into(),
                text: "hi".into(),
                ts_ms: posted_ms,
                from_me: *from_me,
            })
            .collect(),
        ..chat(key, posted_ms)
    }
}

#[tokio::test]
async fn a_second_reply_reaches_the_notification_that_holds_only_the_first() {
    use crate::phone_hub::messages::MessageStore;

    let first = chat_with("k1", "Sam", 1, &[("Sam", false)]);
    let (desk, phone, heard, serial) = acting(vec![first], Some(ActionResult::Ok)).await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let store = Mutex::new(MessageStore::default());
    let read = || {
        let records = to_records(&desk.link.notifications(&id).unwrap());
        store
            .lock()
            .unwrap()
            .ingest(&serial, &records, &Default::default());
    };
    read();
    desk.link
        .reply(&store, &serial, SAM, "one", WAIT)
        .await
        .unwrap();

    let after = chat_with("k1", "You", 2, &[("You", true)]);
    phone.set_notifications(vec![after]);
    until("updated", || {
        desk.link
            .notifications(&id)
            .is_some_and(|n| n[0].posted_ms == 2)
    })
    .await;
    read();
    assert_eq!(
        desk.link.replyable(&store, &serial),
        std::collections::HashSet::from([SAM.to_string()])
    );
    assert_eq!(store.lock().unwrap().conversations(&serial).len(), 1);
    desk.link
        .reply(&store, &serial, SAM, "two", WAIT)
        .await
        .unwrap();
    let asked = heard.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].1, "k1");
}

#[tokio::test]
async fn a_name_two_live_notifications_share_is_not_answered() {
    let two = vec![
        chat_with("k1", "Sam", 1, &[("Sam", false)]),
        chat_with("k2", "Sam", 2, &[("Sam", false)]),
    ];
    let (desk, phone, heard, serial) = acting(two, Some(ActionResult::Ok)).await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    assert_eq!(
        desk.link
            .reply(&unread(), &serial, SAM, "hello", WAIT)
            .await,
        Err("Two chats have this name. Answer this one on the phone.".to_string())
    );
    assert!(heard.asked.lock().unwrap().is_empty());

    phone.set_notifications(vec![chat_with("k1", "Sam", 3, &[("Sam", false)])]);
    until("one left", || keys(&desk, &id) == Some(vec!["k1".into()])).await;
    assert!(desk
        .link
        .reply(&unread(), &serial, SAM, "hello", WAIT)
        .await
        .is_ok());
}

#[tokio::test]
async fn dismiss_round_trip_ok() {
    let (desk, _phone, heard, serial) = acting(vec![note("a", 1)], Some(ActionResult::Ok)).await;
    assert_eq!(desk.link.dismiss(&serial, "a", WAIT).await, Ok(()));
    assert_eq!(heard.asked.lock().unwrap()[0].1, "a");
}

#[tokio::test]
async fn dismiss_unknown_key_is_gone() {
    let (desk, _phone, _heard, serial) = acting(Vec::new(), Some(ActionResult::Gone)).await;
    assert_eq!(
        desk.link.dismiss(&serial, "a", WAIT).await,
        Err("This notification is no longer on the phone".to_string())
    );
}

#[tokio::test]
async fn refused_action_and_absent_phone_are_readable_errors() {
    let (desk, _phone, _heard, serial) = acting(Vec::new(), Some(ActionResult::NotAllowed)).await;
    assert_eq!(
        desk.link.dismiss(&serial, "a", WAIT).await,
        Err("The phone did not allow this action".to_string())
    );
    assert_eq!(
        desk.link.dismiss("companion-nobody", "a", WAIT).await,
        Err("The phone is not connected".to_string())
    );
}

#[tokio::test]
async fn reply_times_out_as_failed() {
    let (desk, _phone, _heard, serial) = acting(vec![chat("a", 1)], None).await;
    let wait = Duration::from_millis(200);
    assert_eq!(
        desk.link
            .reply(&unread(), &serial, SAM, "hello", wait)
            .await,
        Err("The phone did not answer".to_string())
    );
}

#[tokio::test]
async fn pending_fails_at_once_on_link_loss() {
    let (desk, phone, heard, serial) = acting(vec![chat("a", 1)], None).await;
    let link = desk.link.clone();
    let wait = Duration::from_secs(60);
    let pending = tokio::spawn(async move { link.dismiss(&serial, "a", wait).await });
    until("request", || !heard.asked.lock().unwrap().is_empty()).await;
    phone.shutdown();
    let result = timeout(WAIT, pending)
        .await
        .expect("still waiting")
        .unwrap();
    assert_eq!(result, Err("The phone did not answer".to_string()));
}

#[tokio::test]
async fn reply_goes_to_the_newest_replyable_notification() {
    // One chat by its shortcut: a bare name shared by two notifications is not answered.
    let in_chat = |key: &str, posted_ms| NotifWire {
        shortcut: Some("conv_sam".into()),
        ..chat(key, posted_ms)
    };
    let newest_cannot = NotifWire {
        can_reply: false,
        ..in_chat("c", 3)
    };
    let items = vec![in_chat("a", 1), in_chat("b", 2), newest_cannot];
    let chat_key = "com.example.chat::conv_sam";
    let (desk, _phone, heard, serial) = acting(items, Some(ActionResult::Ok)).await;
    assert_eq!(
        desk.link.replyable(&unread(), &serial),
        std::collections::HashSet::from([chat_key.to_string()])
    );
    let sent = desk
        .link
        .reply(&unread(), &serial, chat_key, "  hello ", WAIT)
        .await;
    assert_eq!(sent, Ok("hello".to_string()));
    let asked = heard.asked.lock().unwrap();
    assert_eq!((asked[0].1.as_str(), asked[0].2.as_str()), ("b", "hello"));
}

#[tokio::test]
async fn reply_without_replyable_notification_errors() {
    let cannot = NotifWire {
        can_reply: false,
        ..chat("a", 1)
    };
    let (desk, _phone, heard, serial) = acting(vec![cannot], Some(ActionResult::Ok)).await;
    assert_eq!(
        desk.link
            .reply(&unread(), &serial, SAM, "hello", WAIT)
            .await,
        Err("This conversation cannot be answered from the PC right now".to_string())
    );
    assert!(heard.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reply_rejects_empty_and_caps_text() {
    let (desk, _phone, heard, serial) = acting(vec![chat("a", 1)], Some(ActionResult::Ok)).await;
    assert!(desk
        .link
        .reply(&unread(), &serial, SAM, " \n ", WAIT)
        .await
        .is_err());
    assert!(heard.asked.lock().unwrap().is_empty());
    let sent = desk
        .link
        .reply(&unread(), &serial, SAM, &"é".repeat(5000), WAIT)
        .await;
    assert_eq!(sent.map(|t| t.chars().count()), Ok(4096));
}

// --- SPEC-35 Phase 2b: the phone's forwarding list on the desktop ---

fn apps(list: &[(&str, bool)]) -> Vec<ForwardingAppWire> {
    list.iter()
        .map(|(package, forwarded)| ForwardingAppWire {
            package: package.to_string(),
            label: format!("Label of {package}"),
            forwarded: *forwarded,
            launcher: false,
        })
        .collect()
}

/// `(apps as (package, forwarded), can_manage, connected)`.
type SettingsView = (Vec<(String, bool)>, bool, bool);

fn settings_of(desk: &Desk, serial: &str) -> Option<SettingsView> {
    let s = desk.link.settings(serial)?;
    let list = s
        .apps
        .into_iter()
        .map(|a| (a.package, a.forwarded))
        .collect();
    Some((list, s.can_manage, s.connected))
}

fn pair_list(list: &[(&str, bool)]) -> Vec<(String, bool)> {
    list.iter().map(|(p, f)| (p.to_string(), *f)).collect()
}

/// A paired phone that has sent a list and may (or may not) manage.
async fn with_settings(manage: bool) -> (Desk, Arc<Companion>, States, PcTarget, String, String) {
    let (desk, phone, states, paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let serial = format!("companion-{id}");
    phone.set_managers(if manage {
        vec![paired.pc_id.clone()]
    } else {
        vec![]
    });
    phone.set_forwarding_apps(apps(&[("p.on", true), ("p.off", false)]));
    let want = pair_list(&[("p.on", true), ("p.off", false)]);
    until("settings", || {
        settings_of(&desk, &serial) == Some((want.clone(), manage, true))
    })
    .await;
    (desk, phone, states, paired, id, serial)
}

#[tokio::test]
async fn settings_arrive_and_survive_link_loss() {
    let (desk, phone, _states, _paired, _id, serial) = with_settings(true).await;
    phone.shutdown();
    let want = pair_list(&[("p.on", true), ("p.off", false)]);
    until("link lost", || {
        settings_of(&desk, &serial) == Some((want.clone(), false, false))
    })
    .await;
}

/// The apps the phone behind `serial` has turned off.
fn turned_off(link: &PhoneLink, serial: &str) -> Vec<String> {
    let settings = link.settings(serial).expect("a stored list");
    let off = settings.apps.into_iter().filter(|a| !a.forwarded);
    off.map(|a| a.package).collect()
}

#[tokio::test]
async fn no_list_yet_means_no_settings() {
    let (desk, _phone, _states, _paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    assert_eq!(desk.link.settings(&format!("companion-{id}")), None);
    assert_eq!(desk.link.settings("NOT-A-PHONE"), None);
}

#[tokio::test]
async fn settings_survive_restart() {
    let (desk, _phone, _states, _paired, id, serial) = with_settings(true).await;
    let again = PhoneLink::new(&desk.dir, free_port(), |_| {}).unwrap();
    let s = again.settings(&serial).expect("stored list");
    assert_eq!(s.apps.len(), 2);
    assert!(!s.can_manage && !s.connected);
    assert_eq!(turned_off(&again, &serial), ["p.off"]);
    assert!(desk.dir.join("forwarding.json").exists());
    // After a restart adb is listed again, and its alias leads to the same list.
    again
        .store
        .update(&id, |p| p.hw_serial = Some("HW1".into()));
    again.merge_devices(vec![DeviceInfo {
        serial: "USB1".into(),
        hw_serial: Some("HW1".into()),
        state: "device".into(),
        ..Default::default()
    }]);
    assert_eq!(turned_off(&again, "USB1"), ["p.off"]);
}

#[tokio::test]
async fn unpair_deletes_the_stored_list() {
    let (desk, _phone, _states, _paired, id, serial) = with_settings(false).await;
    desk.link.unpair(&id).await.unwrap();
    assert_eq!(desk.link.settings(&serial), None);
    let again = PhoneLink::new(&desk.dir, free_port(), |_| {}).unwrap();
    assert_eq!(again.settings(&serial), None);
    assert!(!std::fs::read_to_string(desk.dir.join("forwarding.json"))
        .unwrap_or_default()
        .contains("p.off"));
}

#[tokio::test]
async fn phone_unpair_deletes_the_stored_list() {
    let (desk, phone, _states, paired, id, _serial) = with_settings(false).await;
    assert!(blocking(move || phone.unpair(paired.pc_id)).await);
    until("forgotten", || desk.link.store.list().is_empty()).await;
    until("list deleted", || {
        !std::fs::read_to_string(desk.dir.join("forwarding.json"))
            .unwrap_or_default()
            .contains(&id)
    })
    .await;
}

/// A paired phone that answers forwarding changes with `answer`.
async fn changing(answer: Option<ActionResult>) -> (Desk, Arc<Companion>, Arc<Heard>, String) {
    let heard: Arc<Heard> = Arc::default();
    *heard.answer.lock().unwrap() = answer;
    let (desk, phone, _states, paired) = paired_desk_hearing(heard.clone()).await;
    *heard.phone.lock().unwrap() = Arc::downgrade(&phone);
    let serial = format!("companion-{}", desk.link.phones()[0].phone.device_id);
    phone.set_managers(vec![paired.pc_id]);
    phone.set_forwarding_apps(apps(&[("p.on", true)]));
    until("settings", || desk.link.settings(&serial).is_some()).await;
    (desk, phone, heard, serial)
}

#[tokio::test]
async fn set_forwarding_ok_and_not_allowed() {
    let (desk, _phone, heard, serial) = changing(Some(ActionResult::Ok)).await;
    assert_eq!(
        desk.link.set_forwarding(&serial, "p.on", false, WAIT).await,
        Ok(())
    );
    let asked = heard.forwarding.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!((asked[0].1.as_str(), asked[0].2), ("p.on", false));

    *heard.answer.lock().unwrap() = Some(ActionResult::NotAllowed);
    assert_eq!(
        desk.link.set_forwarding(&serial, "p.on", true, WAIT).await,
        Err("Turn on May manage settings for this PC on the phone first".to_string())
    );
    *heard.answer.lock().unwrap() = Some(ActionResult::Gone);
    assert_eq!(
        desk.link.set_forwarding(&serial, "p.on", true, WAIT).await,
        Err("This app is no longer on the phone".to_string())
    );
    *heard.answer.lock().unwrap() = Some(ActionResult::Failed);
    assert_eq!(
        desk.link.set_forwarding(&serial, "p.on", true, WAIT).await,
        Err("The phone did not answer".to_string())
    );
    assert_eq!(
        desk.link
            .set_forwarding("companion-nobody", "p.on", true, WAIT)
            .await,
        Err("The phone is not connected".to_string())
    );
}

#[tokio::test]
async fn nothing_is_stored_optimistically() {
    let (desk, _phone, _heard, serial) = changing(Some(ActionResult::Ok)).await;
    desk.link
        .set_forwarding(&serial, "p.on", false, WAIT)
        .await
        .unwrap();
    // The phone has not sent a new list, so the stored one is unchanged.
    assert_eq!(
        settings_of(&desk, &serial).map(|s| s.0),
        Some(pair_list(&[("p.on", true)]))
    );
}

#[tokio::test]
async fn settings_resolve_every_adb_alias_while_offline() {
    let (desk, phone, _states, _paired, id, _serial) = with_settings(false).await;
    desk.link
        .store
        .update(&id, |p| p.hw_serial = Some("HW1".into()));
    desk.link.merge_devices(vec![DeviceInfo {
        serial: "USB1".into(),
        hw_serial: Some("HW1".into()),
        state: "device".into(),
        transports: DeviceTransports {
            usb: Some("USB1".into()),
            wifi: Some("10.0.0.9:5555".into()),
        },
        ..Default::default()
    }]);
    phone.shutdown();
    until("offline", || !desk.link.phones()[0].connected).await;
    for alias in ["USB1", "HW1", "10.0.0.9:5555", &format!("companion-{id}")] {
        assert_eq!(turned_off(&desk.link, alias), ["p.off"], "{alias}");
    }
    // A phone that is not paired is unaffected.
    assert_eq!(desk.link.settings("OTHER"), None);
}

#[tokio::test]
async fn empty_snapshot_clears_notifications() {
    let (desk, phone, _states, _paired) = paired_desk().await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    phone.set_notifications(vec![note("a", 2)]);
    until("first", || keys(&desk, &id) == Some(vec!["a".into()])).await;
    phone.set_notifications(Vec::new());
    until("emptied", || keys(&desk, &id) == Some(Vec::new())).await;
    let emptied = ServerEvent::Notifications {
        device_id: id.clone(),
        items: Vec::new(),
    };
    until("event", || desk.other.lock().unwrap().contains(&emptied)).await;
    // Still provided by the phone: adb is not asked.
    assert!(desk.link.provides_notifications(&format!("companion-{id}")));
}

#[tokio::test]
async fn conversations_of_a_blocked_app_stay_but_cannot_be_answered() {
    use crate::phone_hub::messages::MessageStore;

    let mut chat_item = chat("a", 1);
    chat_item.shortcut = Some("conv_sam".into());
    let (desk, phone, _heard, serial) = acting(vec![chat_item], Some(ActionResult::Ok)).await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let mut store = MessageStore::default();
    let none = Default::default();
    store.ingest(
        &serial,
        &to_records(&desk.link.notifications(&id).unwrap()),
        &none,
    );
    assert_eq!(desk.link.replyable(&unread(), &serial).len(), 1);

    // The app is turned off: the phone sends the list and then an empty set.
    phone.set_forwarding_apps(apps(&[("com.example.chat", false)]));
    phone.set_notifications(Vec::new());
    until("cleared", || keys(&desk, &id) == Some(Vec::new())).await;
    store.ingest(
        &serial,
        &to_records(&desk.link.notifications(&id).unwrap()),
        &none,
    );

    assert_eq!(store.conversations(&serial).len(), 1);
    assert!(desk.link.replyable(&unread(), &serial).is_empty());
    assert!(desk
        .link
        .reply(&unread(), &serial, SAM, "hello", WAIT)
        .await
        .is_err());
}

#[test]
fn the_guard_lets_the_settings_commands_serve_a_companion_serial() {
    use super::linking::companion_guard;
    let args = serde_json::json!({ "serial": "companion-abc", "package": "p", "forwarded": true });
    for command in ["phone_link_settings", "phone_link_set_forwarding"] {
        assert_eq!(companion_guard(command, &args), Ok(()), "{command}");
    }
    // An adb command is still refused for the same serial.
    assert!(companion_guard("start_mirror", &args).is_err());
}

// --- SPEC-35 Phase 2b: Do Not Disturb on the desktop ---

use super::dnd::DndOutcome;

const ALLOW_ACCESS: &str = "Allow notification access in AnyLeap on the phone first.";
const NOT_ON: &str = "The phone did not turn Do Not Disturb on. Check its Do Not Disturb settings.";
const SILENT: Duration = Duration::from_millis(300);

fn dnd_on() -> DndWire {
    DndWire {
        on: true,
        can_set: true,
    }
}

fn dnd_off() -> DndWire {
    DndWire {
        on: false,
        can_set: true,
    }
}

fn step(answer: Option<ActionResult>) -> DndStep {
    DndStep {
        answer,
        report: None,
    }
}

/// A linked phone whose Do Not Disturb is on, answering `SetDnd` as `script` says. The
/// serial is the one adb knows it by once `link_adb` ran, else the Companion's own.
async fn dnding(script: Vec<DndStep>) -> (Desk, Arc<Companion>, Arc<Heard>, String) {
    let heard: Arc<Heard> = Arc::default();
    heard.dnd_script.lock().unwrap().extend(script);
    let (desk, phone, _states, _paired) = paired_desk_hearing(heard.clone()).await;
    *heard.phone.lock().unwrap() = Arc::downgrade(&phone);
    let serial = format!("companion-{}", desk.link.phones()[0].phone.device_id);
    phone.set_dnd_state(dnd_on());
    until("state", || desk.link.dnd(&serial).is_some()).await;
    (desk, phone, heard, serial)
}

/// Two phones on adb; the first is this Companion's phone.
fn link_adb(desk: &Desk) -> String {
    let id = desk.link.phones()[0].phone.device_id.clone();
    desk.link
        .store
        .update(&id, |p| p.hw_serial = Some("HW1".into()));
    let entry = |serial: &str, hw: &str, state: &str| DeviceInfo {
        serial: serial.into(),
        hw_serial: Some(hw.into()),
        state: state.into(),
        ..Default::default()
    };
    desk.link.merge_devices(vec![
        entry("OTHER", "HW2", "device"),
        entry("USB1", "HW1", "device"),
    ]);
    id
}

type AdbCalls = Arc<Mutex<Vec<String>>>;

/// An injected adb command: records the serial it was given, optionally ends DND on the
/// stand-in phone, and returns `result`.
fn adb_off(
    calls: &AdbCalls,
    ends: Option<Arc<Companion>>,
    result: Result<(), String>,
) -> impl Fn(String) -> std::future::Ready<Result<(), String>> {
    let calls = calls.clone();
    move |serial| {
        calls.lock().unwrap().push(serial);
        if let Some(phone) = &ends {
            phone.set_dnd_state(dnd_off());
        }
        std::future::ready(result.clone())
    }
}

#[tokio::test]
async fn own_dnd_off_is_done() {
    let (desk, _phone, heard, serial) = dnding(vec![step(Some(ActionResult::Ok))]).await;
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd(&serial, false, adb_off(&calls, None, Ok(())), WAIT, SILENT)
        .await;
    assert_eq!(outcome, Ok(DndOutcome::Done));
    // No adb for this phone, so the first request already carries the ask.
    assert_eq!(*heard.dnd_asked.lock().unwrap(), [(false, true)]);
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn user_dnd_without_adb_asks_on_phone() {
    let (desk, _phone, heard, serial) = dnding(vec![step(Some(ActionResult::NeedsUser))]).await;
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd(&serial, false, adb_off(&calls, None, Ok(())), WAIT, SILENT)
        .await;
    assert_eq!(outcome, Ok(DndOutcome::AskedOnPhone));
    assert_eq!(*heard.dnd_asked.lock().unwrap(), [(false, true)]);
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn user_dnd_with_adb_uses_the_linked_serial() {
    let (desk, phone, heard, _serial) = dnding(vec![step(Some(ActionResult::NeedsUser))]).await;
    let id = link_adb(&desk);
    assert_eq!(desk.link.adb_serial_of(&id), Some("USB1".to_string()));
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd(
            "USB1",
            false,
            adb_off(&calls, Some(phone), Ok(())),
            WAIT,
            WAIT,
        )
        .await;
    assert_eq!(outcome, Ok(DndOutcome::Done));
    // Only the entry linked by hardware serial, and the phone was asked once, not to ask.
    assert_eq!(*calls.lock().unwrap(), ["USB1".to_string()]);
    assert_eq!(*heard.dnd_asked.lock().unwrap(), [(false, false)]);
}

#[tokio::test]
async fn adb_serial_is_only_a_live_entry_linked_by_hardware_serial() {
    let (desk, _phone, _heard, _serial) = dnding(vec![]).await;
    let id = link_adb(&desk);
    desk.link.merge_devices(vec![DeviceInfo {
        serial: "USB1".into(),
        hw_serial: Some("HW1".into()),
        state: "offline".into(),
        ..Default::default()
    }]);
    assert_eq!(desk.link.adb_serial_of(&id), None);
    desk.link.merge_devices(vec![DeviceInfo {
        serial: "ONLY".into(),
        hw_serial: Some("HW2".into()),
        state: "device".into(),
        ..Default::default()
    }]);
    // The one adb phone there is is not this one.
    assert_eq!(desk.link.adb_serial_of(&id), None);
}

#[tokio::test]
async fn state_arriving_before_the_wait_is_seen() {
    let (desk, phone, _heard, _serial) = dnding(vec![step(Some(ActionResult::NeedsUser))]).await;
    link_adb(&desk);
    let adb = move |_serial: String| {
        let phone = phone.clone();
        async move {
            phone.set_dnd_state(dnd_off());
            // The report is long here before the caller starts to wait for it.
            tokio::time::sleep(Duration::from_millis(500)).await;
            Ok(())
        }
    };
    let started = Instant::now();
    let outcome = desk.link.set_dnd("USB1", false, adb, WAIT, WAIT).await;
    assert_eq!(outcome, Ok(DndOutcome::Done));
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn adb_without_effect_falls_back_to_asking() {
    let script = vec![
        step(Some(ActionResult::NeedsUser)),
        step(Some(ActionResult::NeedsUser)),
    ];
    let (desk, _phone, heard, _serial) = dnding(script).await;
    link_adb(&desk);
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd("USB1", false, adb_off(&calls, None, Ok(())), WAIT, SILENT)
        .await;
    assert_eq!(outcome, Ok(DndOutcome::AskedOnPhone));
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(
        *heard.dnd_asked.lock().unwrap(),
        [(false, false), (false, true)]
    );
}

#[tokio::test]
async fn failing_adb_falls_back_to_asking_too() {
    let script = vec![
        step(Some(ActionResult::NeedsUser)),
        step(Some(ActionResult::NeedsUser)),
    ];
    let (desk, _phone, heard, _serial) = dnding(script).await;
    link_adb(&desk);
    let calls = AdbCalls::default();
    let adb = adb_off(&calls, None, Err("no permission".into()));
    let outcome = desk.link.set_dnd("USB1", false, adb, WAIT, WAIT).await;
    assert_eq!(outcome, Ok(DndOutcome::AskedOnPhone));
    assert_eq!(
        *heard.dnd_asked.lock().unwrap(),
        [(false, false), (false, true)]
    );
}

#[tokio::test]
async fn adb_is_never_used_when_the_phone_ended_it() {
    let (desk, _phone, _heard, _serial) = dnding(vec![step(Some(ActionResult::Ok))]).await;
    link_adb(&desk);
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd("USB1", false, adb_off(&calls, None, Ok(())), WAIT, SILENT)
        .await;
    assert_eq!(outcome, Ok(DndOutcome::Done));
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn fallback_answered_not_needing_the_user_is_done() {
    let script = vec![
        step(Some(ActionResult::NeedsUser)),
        step(Some(ActionResult::Ok)),
    ];
    let (desk, _phone, _heard, _serial) = dnding(script).await;
    link_adb(&desk);
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd("USB1", false, adb_off(&calls, None, Ok(())), WAIT, SILENT)
        .await;
    assert_eq!(outcome, Ok(DndOutcome::Done));
}

#[tokio::test]
async fn link_loss_fails_at_once() {
    let (desk, phone, heard, serial) = dnding(vec![step(None)]).await;
    let link = desk.link.clone();
    let calls = AdbCalls::default();
    let adb = adb_off(&calls, None, Ok(()));
    let pending = tokio::spawn(async move {
        link.set_dnd(&serial, false, adb, Duration::from_secs(60), SILENT)
            .await
    });
    until("request", || !heard.dnd_asked.lock().unwrap().is_empty()).await;
    phone.shutdown();
    let result = timeout(WAIT, pending)
        .await
        .expect("still waiting")
        .unwrap();
    assert_eq!(result, Err("The phone did not answer".to_string()));
    // Nothing is asked again on its own.
    assert_eq!(heard.dnd_asked.lock().unwrap().len(), 1);
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn turning_on_without_effect_says_so() {
    let script = vec![step(Some(ActionResult::Failed)), step(None)];
    let (desk, _phone, _heard, serial) = dnding(script).await;
    let calls = AdbCalls::default();
    // An answered `Failed` is not a missing answer.
    let failed = desk
        .link
        .set_dnd(&serial, true, adb_off(&calls, None, Ok(())), WAIT, SILENT)
        .await;
    assert_eq!(failed, Err(NOT_ON.to_string()));
    let silent = desk
        .link
        .set_dnd(&serial, true, adb_off(&calls, None, Ok(())), SILENT, SILENT)
        .await;
    assert_eq!(silent, Err("The phone did not answer".to_string()));
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn off_that_failed_is_not_the_turn_on_text() {
    let (desk, _phone, _heard, serial) = dnding(vec![step(Some(ActionResult::Failed))]).await;
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd(&serial, false, adb_off(&calls, None, Ok(())), WAIT, SILENT)
        .await;
    assert_eq!(
        outcome,
        Err(
            "The phone did not turn Do Not Disturb off. Check its Do Not Disturb settings."
                .to_string()
        )
    );
}

#[tokio::test]
async fn silence_when_turning_off_is_still_no_answer() {
    let (desk, _phone, _heard, serial) = dnding(vec![step(None)]).await;
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd(
            &serial,
            false,
            adb_off(&calls, None, Ok(())),
            SILENT,
            SILENT,
        )
        .await;
    assert_eq!(outcome, Err("The phone did not answer".to_string()));
}

#[tokio::test]
async fn off_that_failed_on_the_second_request_says_so() {
    let script = vec![
        step(Some(ActionResult::NeedsUser)),
        step(Some(ActionResult::Failed)),
    ];
    let (desk, _phone, _heard, _serial) = dnding(script).await;
    link_adb(&desk);
    let calls = AdbCalls::default();
    let adb = adb_off(&calls, None, Err("no permission".into()));
    let outcome = desk.link.set_dnd("USB1", false, adb, WAIT, WAIT).await;
    assert_eq!(
        outcome,
        Err(
            "The phone did not turn Do Not Disturb off. Check its Do Not Disturb settings."
                .to_string()
        )
    );
}

#[tokio::test]
async fn a_hanging_adb_command_still_ends_in_asking_the_user() {
    let script = vec![
        step(Some(ActionResult::NeedsUser)),
        step(Some(ActionResult::NeedsUser)),
    ];
    let (desk, _phone, heard, _serial) = dnding(script).await;
    link_adb(&desk);
    let outcome = desk
        .link
        .set_dnd(
            "USB1",
            false,
            |_serial| std::future::pending::<Result<(), String>>(),
            Duration::from_millis(600),
            WAIT,
        )
        .await;
    assert_eq!(outcome, Ok(DndOutcome::AskedOnPhone));
    assert_eq!(
        *heard.dnd_asked.lock().unwrap(),
        [(false, false), (false, true)]
    );
}

#[tokio::test]
async fn missing_access_is_readable() {
    let (desk, _phone, _heard, serial) = dnding(vec![step(Some(ActionResult::NotAllowed))]).await;
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd(&serial, true, adb_off(&calls, None, Ok(())), WAIT, SILENT)
        .await;
    assert_eq!(outcome, Err(ALLOW_ACCESS.to_string()));
}

#[tokio::test]
async fn an_absent_phone_is_not_asked() {
    let (desk, _phone, _heard, _serial) = dnding(vec![]).await;
    let calls = AdbCalls::default();
    let outcome = desk
        .link
        .set_dnd(
            "companion-nobody",
            true,
            adb_off(&calls, None, Ok(())),
            WAIT,
            SILENT,
        )
        .await;
    assert_eq!(outcome, Err("The phone is not connected".to_string()));
}

#[tokio::test]
async fn state_is_kept_offline_and_dropped_on_unpair() {
    let (desk, phone, _heard, serial) = dnding(vec![]).await;
    let id = desk.link.phones()[0].phone.device_id.clone();
    let shown = |desk: &Desk| {
        desk.link
            .dnd(&serial)
            .map(|d| (d.on, d.can_set, d.connected))
    };
    assert_eq!(shown(&desk), Some((true, true, true)));
    let event = ServerEvent::Dnd {
        device_id: id.clone(),
        state: dnd_on(),
    };
    until("event", || desk.other.lock().unwrap().contains(&event)).await;

    phone.shutdown();
    until("offline", || shown(&desk) == Some((true, true, false))).await;

    // A restart forgets it, and so does an unpair.
    let again = PhoneLink::new(&desk.dir, free_port(), |_| {}).unwrap();
    assert!(again.dnd(&serial).is_none());
    desk.link.unpair(&id).await.unwrap();
    assert!(desk.link.dnd(&serial).is_none());
}

#[test]
fn the_guard_lets_the_dnd_commands_serve_a_companion_serial() {
    use super::linking::companion_guard;
    let args = serde_json::json!({ "serial": "companion-abc", "on": true });
    for command in ["phone_link_dnd", "phone_link_set_dnd"] {
        assert_eq!(companion_guard(command, &args), Ok(()), "{command}");
    }
}

// --- Money, end to end ---

mod money_link {
    use super::*;
    use crate::phone_hub::vault::{NotificationStorageConfig, VaultStore};
    use crate::phone_link::linking::companion_serial;
    use crate::phone_link::money::{store_batch, Names, PhoneMoneySync};
    use crate::phone_link::money_sources::CopyReport;
    use anyleap_proto::client::PcSharing;
    use anyleap_proto::money::book::MoneyBook;
    use anyleap_proto::money::manual::{is_by_hand, put_row, ManualTx};
    use anyleap_proto::money::types::{
        LiabilityEvent, LiabilityEventStatus, StoredTransaction, TransactionsVault, TxDirection,
    };
    use anyleap_proto::money::types::{MoneySourceConfig, MoneySourceType, TxClassification};
    use anyleap_proto::money::wire::{
        MoneyAppSources, MoneyConfigWire, MoneyNoticeWire, MoneyOp, MoneyRecord,
    };
    use anyleap_proto::money::wire::{MoneyBatch, MoneyItem};
    use anyleap_proto::phone::DataRulesWire;

    const BANK: &str = "com.example.bank";
    const T0: i64 = 1_700_000_000;
    const LONG: Duration = Duration::from_secs(20);

    fn config() -> MoneyConfigWire {
        MoneyConfigWire {
            revision: 1,
            apps: vec![MoneyAppSources {
                package: BANK.into(),
                sources: vec![MoneySourceConfig {
                    id: "bank_1".into(),
                    source_type: MoneySourceType::Bank,
                    rule_template: "generic_bank".into(),
                    enabled: true,
                    label: None,
                }],
            }],
            // The made-up rows are years old.
            retention: anyleap_proto::money::types::TransactionRetention::Forever,
            ..Default::default()
        }
    }

    fn spent(n: i64) -> MoneyNoticeWire {
        MoneyNoticeWire {
            key: format!("0|{BANK}|{n}|null|10100"),
            package: BANK.into(),
            app_label: "Example Bank".into(),
            title: "Financial Diary".into(),
            text: format!("You spent IDR {}.00 at Groceries.", 1000 + n),
            posted_ms: (T0 + n) * 1000,
            when_ms: (T0 + n) * 1000,
        }
    }

    async fn until(what: &str, check: impl Fn() -> bool) {
        let held = async {
            while !check() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        };
        timeout(LONG, held)
            .await
            .unwrap_or_else(|_| panic!("{what}"));
    }

    type Vault = Arc<Mutex<VaultStore>>;

    /// A vault in a temporary folder, wired to `desk`.
    fn vault_for(desk: &Desk) -> Vault {
        vault_with(desk, Default::default())
    }

    /// The same, with this PC's own Money sources.
    fn vault_with(
        desk: &Desk,
        per_app: std::collections::HashMap<
            String,
            anyleap_proto::money::types::AppNotificationPolicy,
        >,
    ) -> Vault {
        let mut store = VaultStore::new_with_dir(desk.dir.join("vault"));
        store
            .apply_config(
                NotificationStorageConfig {
                    history_enabled: true,
                    per_app,
                    // The made-up rows are years old.
                    transaction_retention:
                        anyleap_proto::money::types::TransactionRetention::Forever,
                    ..Default::default()
                },
                T0,
            )
            .unwrap();
        let vault: Vault = Arc::new(Mutex::new(store));
        let access = vault.clone();
        desk.link.set_money_vault(Arc::new(move |f| {
            f(&mut access.lock().unwrap());
        }));
        vault
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_phones_money_syncs_with_history_off_on_the_pc() {
        let desk = desk();
        // The app has started but its settings are not in yet.
        let vault: Vault = Arc::new(Mutex::new(VaultStore::new_with_dir(desk.dir.join("vault"))));
        let access = vault.clone();
        desk.link.set_money_vault(Arc::new(move |f| {
            f(&mut access.lock().unwrap());
        }));
        let heard: Arc<Heard> = Arc::default();
        let id = new_phone();
        let device = phone_id(&id);
        let book = MoneyBook::open(None, companion_serial(&device)).unwrap();
        book.set_config(config());
        assert!(book.ingest((1..=3).map(spent).collect(), T0 + 5000));
        *heard.book.lock().unwrap() = Some(book.clone());
        let (_, token, _) = desk.link.start_pairing().await.unwrap();
        let states = States::default();
        let phone = Companion::new(
            id.cert.to_vec(),
            id.key,
            "Stand-in".into(),
            10300,
            "1.3.0".into(),
            Box::new(Recorder(states.clone(), heard.clone())),
        );
        *heard.phone.lock().unwrap() = Arc::downgrade(&phone);
        let t = target(
            &desk.link.identity.fingerprint(),
            desk.addr.port(),
            "127.0.0.1",
        );
        let p = phone.clone();
        let paired = blocking(move || p.pair(t, PairProof::QrToken { token }))
            .await
            .unwrap();
        set_pcs(&phone, vec![paired]);
        phone.set_money_config(config());
        until("the phone's settings", || {
            vault.lock().unwrap().money_config_of(&device).is_some()
        })
        .await;
        assert!(heard.money_asks.lock().unwrap().is_empty());

        // The settings arrive, history off.
        vault
            .lock()
            .unwrap()
            .apply_config(
                NotificationStorageConfig {
                    history_enabled: false,
                    transaction_retention:
                        anyleap_proto::money::types::TransactionRetention::Forever,
                    ..Default::default()
                },
                T0,
            )
            .unwrap();
        desk.link.money_resync();
        until("the phone's rows", || rows(&vault) == 3).await;
        let status = desk.link.money_status(&companion_serial(&device));
        assert!(status.phone_has_sources);
        assert_eq!(serde_json::to_value(&status).unwrap()["sourceApps"], 1);
    }

    /// A version 8 phone made by hand, so the frames this PC sends can be counted.
    async fn raw_v8(desk: &Desk) -> (Phone, String) {
        raw_phone(desk, 8).await
    }

    async fn raw_phone(desk: &Desk, proto: u32) -> (Phone, String) {
        let (_, t, _) = desk.link.start_pairing().await.unwrap();
        let id = new_phone();
        let first = PhoneMsg::Hello {
            proto,
            device_id: phone_id(&id),
            name: "Stand-in".into(),
            proof: token(&t),
            app: None,
        };
        let (r, phone) = dial(desk.addr.port(), &id, first).await;
        assert!(welcomed(r));
        (phone, phone_id(&id))
    }

    /// The Money frames this PC sends before it goes quiet.
    async fn money_frames(phone: &mut Phone) -> Vec<PhoneMsg> {
        let mut heard = Vec::new();
        while let Ok(Ok(Some(msg))) = timeout(
            Duration::from_millis(600),
            read_frame::<_, PhoneMsg>(&mut phone.recv),
        )
        .await
        {
            if matches!(
                msg,
                PhoneMsg::MoneySince { .. }
                    | PhoneMsg::CorrectMoney { .. }
                    | PhoneMsg::AddMoney { .. }
            ) {
                heard.push(msg);
            }
        }
        heard
    }

    async fn say(phone: &mut Phone, msg: PhoneMsg) {
        write_frame(&mut phone.send, &msg).await.unwrap();
    }

    fn rules(money: bool, history_days: Option<u16>) -> PhoneMsg {
        PhoneMsg::DataRules(DataRulesWire {
            notifications: true,
            money,
            photos: false,
            history_days,
        })
    }

    fn shown_rules(desk: &Desk) -> serde_json::Value {
        serde_json::to_value(&desk.link.companion_phones()[0].info).unwrap()["rules"].clone()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_phone_that_holds_money_back_is_not_asked_until_it_sends_it_again() {
        let desk = desk();
        let vault = vault_for(&desk);
        let (mut phone, device) = raw_v8(&desk).await;
        let serial = companion_serial(&device);
        // A version 8 phone is asked only once it says it sends Money.
        assert_eq!(money_frames(&mut phone).await, []);
        assert!(shown_rules(&desk).is_null(), "unknown until the phone says");
        say(&mut phone, rules(false, None)).await;
        desk.link.money_resync();
        assert_eq!(money_frames(&mut phone).await, []);
        assert_eq!(desk.link.money_status(&serial).state, "notSent");
        assert_eq!(
            shown_rules(&desk),
            serde_json::json!({
                "notifications": true, "money": false, "photos": false, "history_days": null,
            })
        );
        // A correction waits without being sent.
        {
            let mut vault = vault.lock().unwrap();
            let batch = MoneyBatch {
                epoch: "e".into(),
                from: 0,
                items: vec![MoneyItem {
                    seq: 1,
                    record: MoneyRecord::Tx(made_up_row(&serial)),
                }],
                up_to: 1,
                more: false,
                removed: Vec::new(),
            };
            let names = crate::phone_link::money::Names {
                from: &serial,
                to: &serial,
            };
            vault
                .store_money_batch(&device, &names, batch, T0 * 1000)
                .unwrap();
            vault
                .correct_phone_row("row1", |tx| MoneyOp::Classify {
                    tx: tx.into(),
                    class: Some(TxClassification::Ignored),
                })
                .unwrap();
        }
        desk.link.set_money_retry(Duration::from_millis(50));
        desk.link.send_corrections(&device).await;
        // Nothing keeps trying while the phone holds Money back.
        until("no retry timer", || !desk.link.money_retrying(&device)).await;
        assert_eq!(money_frames(&mut phone).await, []);
        assert_eq!(vault.lock().unwrap().money_pending(&device).len(), 1);

        // On: one question, from the cursor, and the correction.
        say(&mut phone, rules(true, None)).await;
        let heard = money_frames(&mut phone).await;
        let asks = heard
            .iter()
            .filter(|m| matches!(m, PhoneMsg::MoneySince { seq: 1, .. }))
            .count();
        assert_eq!((asks, heard.len()), (1, 2), "{heard:?}");
        assert_ne!(desk.link.money_status(&serial).state, "notSent");
        // Said again, as after a change of another rule: nothing more is asked.
        say(&mut phone, rules(true, Some(7))).await;
        assert_eq!(money_frames(&mut phone).await, []);
    }

    /// The phone's notifications follow its rules on the same link, so what they decide must
    /// be in the vault by the time the rules are known.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_block_is_in_place_as_soon_as_the_rules_are() {
        let desk = desk();
        let vault = vault_for(&desk);
        let (mut phone, device) = raw_v8(&desk).await;
        let serial = companion_serial(&device);
        // The vault is busy for a while: the rules may not show before it has taken them.
        let (locked, is_locked) = std::sync::mpsc::channel();
        let busy = vault.clone();
        let holder = std::thread::spawn(move || {
            let _held = busy.lock().unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(600));
        });
        is_locked.recv().unwrap();
        say(&mut phone, rules(false, None)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            shown_rules(&desk).is_null(),
            "rules shown while the vault has not taken them"
        );
        holder.join().unwrap();
        until("the rules", || !shown_rules(&desk).is_null()).await;
        assert!(vault.lock().unwrap().money_blocked(&serial));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_phone_without_rules_is_asked_on_connect_as_before() {
        let desk = desk();
        let _vault = vault_for(&desk);
        let (_, t, _) = desk.link.start_pairing().await.unwrap();
        let id = new_phone();
        let first = PhoneMsg::Hello {
            proto: 7,
            device_id: phone_id(&id),
            name: "Stand-in".into(),
            proof: token(&t),
            app: None,
        };
        let (r, mut phone) = dial(desk.addr.port(), &id, first).await;
        assert!(welcomed(r));
        let heard = money_frames(&mut phone).await;
        assert!(
            matches!(heard[..], [PhoneMsg::MoneySince { .. }]),
            "{heard:?}"
        );
        assert!(shown_rules(&desk).is_null());
        let serial = companion_serial(&phone_id(&id));
        assert_eq!(desk.link.money_status(&serial).state, "waiting");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_phones_history_days_are_kept_under_its_serial() {
        let desk = desk();
        let vault = vault_for(&desk);
        let (mut phone, device) = raw_v8(&desk).await;
        let kept = || {
            let vault = vault.lock().unwrap();
            let phones = &vault.history_vault().phones;
            phones
                .get(&companion_serial(&device))
                .map(|p| (p.rule, p.keep_days))
        };
        say(&mut phone, rules(true, Some(30))).await;
        until("thirty days", || kept() == Some((Some(30), 30))).await;
        assert_eq!(shown_rules(&desk)["history_days"], 30);
        // Not one of the choices the phone offers: this PC decides.
        say(&mut phone, rules(true, Some(45))).await;
        until("unknown days", || kept() == Some((None, 30))).await;
        assert!(shown_rules(&desk)["history_days"].is_null());
    }

    fn made_up_row(serial: &str) -> StoredTransaction {
        serde_json::from_value(serde_json::json!({
            "id": "row1", "dedupeId": format!("{serial}::k::1"), "hwSerial": serial,
            "package": BANK, "sourceId": "bank_1", "appLabel": "Example Bank",
            "sourceType": "bank", "direction": TxDirection::Out, "amountMinor": 500,
            "scale": 2, "currency": "IDR", "category": "", "classification": "normal",
            "timestampMs": T0 * 1000, "ruleId": "r1",
        }))
        .unwrap()
    }

    /// What the phone does after each saved change: tell every PC, at the cursor it asked with.
    fn live_update(heard: &Heard, phone: &Companion, book: &MoneyBook, pc_id: &str) {
        let (epoch, seq) = heard.money_asks.lock().unwrap().last().cloned().unwrap();
        let batch = book.since(epoch, seq);
        *heard.money_up_to.lock().unwrap() = batch.up_to;
        phone.send_money_batch(pc_id.to_string(), batch);
    }

    fn rows(vault: &Vault) -> usize {
        vault
            .lock()
            .unwrap()
            .transactions_vault()
            .transactions
            .len()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn money_syncs_both_ways_over_the_real_link() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        // The second question goes unanswered: the link is cut while it waits.
        *heard.money_stall.lock().unwrap() = Some(1);
        // Booked before the phone connects: 1,100 rows is three batches.
        let id = new_phone();
        let device = phone_id(&id);
        let book = MoneyBook::open(None, companion_serial(&device)).unwrap();
        book.set_config(config());
        assert!(book.ingest((1..=1100).map(spent).collect(), T0 + 5000));
        *heard.book.lock().unwrap() = Some(book.clone());
        let (_, token, _) = desk.link.start_pairing().await.unwrap();
        let states = States::default();
        let phone = Companion::new(
            id.cert.to_vec(),
            id.key,
            "Stand-in".into(),
            10300,
            "1.3.0".into(),
            Box::new(Recorder(states.clone(), heard.clone())),
        );
        *heard.phone.lock().unwrap() = Arc::downgrade(&phone);
        let t = target(
            &desk.link.identity.fingerprint(),
            desk.addr.port(),
            "127.0.0.1",
        );
        let p = phone.clone();
        let paired = blocking(move || p.pair(t, PairProof::QrToken { token }))
            .await
            .unwrap();
        set_pcs(&phone, vec![paired.clone()]);
        let pc_id = paired.pc_id.clone();
        phone.set_money_config(config());

        // The first batch is stored; the next question is not answered.
        until("the stalled question", || {
            heard.money_asks.lock().unwrap().len() >= 2 && rows(&vault) == 500
        })
        .await;
        let epoch = book.since(None, 0).epoch;
        assert_eq!(
            heard.money_asks.lock().unwrap()[..2],
            [(None, 0), (Some(epoch.clone()), 500)]
        );
        desk.link.server().unwrap().disconnect(&device);

        // It reconnects, and asks from where it was, not from the start.
        until("all rows", || rows(&vault) == 1100).await;
        let asks = heard.money_asks.lock().unwrap().clone();
        assert_eq!(asks[2], (Some(epoch.clone()), 500), "{asks:?}");
        assert_eq!(asks.iter().filter(|a| **a == (None, 0)).count(), 1);
        let sync = vault.lock().unwrap().money_sync_of(&device).unwrap();
        assert_eq!(sync.seq, *heard.money_up_to.lock().unwrap());
        assert_eq!(sync.epoch.as_deref(), Some(epoch.as_str()));

        // The phone's settings arrived; its apps are read by the phone while the link is up.
        until("the phone's settings", || {
            vault
                .lock()
                .unwrap()
                .money_sync_of(&device)
                .and_then(|s| s.config)
                .is_some()
        })
        .await;

        // The last question is answered before the live row exists: the stand-in records an
        // ask first and answers it after, and an answer made later would carry the row too.
        until("the last question is answered", || {
            let asks = heard.money_asks.lock().unwrap().len();
            asks == 5 && *heard.money_answered.lock().unwrap() == asks - 1
        })
        .await;
        // A live update, sent without being asked.
        assert!(book.ingest(vec![spent(2000)], T0 + 6000));
        live_update(&heard, &phone, &book, &pc_id);
        until("the live row", || rows(&vault) == 1101).await;
        until("the exchange ends", || {
            let asks = heard.money_asks.lock().unwrap();
            let sync = vault.lock().unwrap().money_sync_of(&device).unwrap();
            asks.last().is_some_and(|a| a.1 == sync.seq)
                && sync.seq == *heard.money_up_to.lock().unwrap()
        })
        .await;
        let settled = heard.money_asks.lock().unwrap().len();
        tokio::time::sleep(Duration::from_millis(400)).await;
        let asks = heard.money_asks.lock().unwrap().clone();
        assert_eq!(asks.len(), settled, "no looping: {asks:?}");

        // A correction made here goes to the phone, comes back confirmed, and ends.
        let row = vault.lock().unwrap().transactions_vault().transactions[0]
            .id
            .clone();
        let made = vault
            .lock()
            .unwrap()
            .correct_phone_row(&row, |id| MoneyOp::Classify {
                tx: id.into(),
                class: Some(TxClassification::Ignored),
            })
            .unwrap();
        assert!(made.is_some());
        desk.link.send_corrections(&device).await;
        let corrected = heard.money_corrected.lock().unwrap().clone();
        assert_eq!(corrected.len(), 1);
        assert_eq!(corrected[0].1, ActionResult::Ok);
        assert!(vault.lock().unwrap().money_pending(&device).is_empty());
        // Sent once: another call has nothing left to send.
        desk.link.send_corrections(&device).await;
        assert_eq!(heard.money_corrected.lock().unwrap().len(), 1);

        // The phone's own version comes back, and the other way round works too.
        live_update(&heard, &phone, &book, &pc_id);
        let class_of = |vault: &Vault| {
            vault
                .lock()
                .unwrap()
                .transactions_vault()
                .transactions
                .iter()
                .find(|t| t.id == row)
                .map(|t| t.classification)
        };
        until("the phone's version", || {
            let asks = heard.money_asks.lock().unwrap().len();
            class_of(&vault) == Some(TxClassification::Ignored) && asks >= settled
        })
        .await;
        book.correct(
            MoneyOp::Classify {
                tx: row.clone(),
                class: Some(TxClassification::Transfer),
            },
            0,
        )
        .unwrap();
        live_update(&heard, &phone, &book, &pc_id);
        until("the change made on the phone", || {
            class_of(&vault) == Some(TxClassification::Transfer)
        })
        .await;
        assert!(vault.lock().unwrap().money_pending(&device).is_empty());
        phone.shutdown();
    }

    /// A paired, connected stand-in phone with `rows` booked rows behind it.
    async fn connected(
        desk: &Desk,
        heard: &Arc<Heard>,
        rows: i64,
        prepare: impl FnOnce(&MoneyBook),
    ) -> (Arc<Companion>, String, String, Arc<MoneyBook>) {
        connected_with(desk, heard, rows, config(), prepare).await
    }

    async fn connected_with(
        desk: &Desk,
        heard: &Arc<Heard>,
        rows: i64,
        cfg: MoneyConfigWire,
        prepare: impl FnOnce(&MoneyBook),
    ) -> (Arc<Companion>, String, String, Arc<MoneyBook>) {
        let id = new_phone();
        let device = phone_id(&id);
        let book = MoneyBook::open(None, companion_serial(&device)).unwrap();
        book.set_config(cfg.clone());
        if rows > 0 {
            assert!(book.ingest((1..=rows).map(spent).collect(), T0 + 5000));
        }
        prepare(&book);
        *heard.book.lock().unwrap() = Some(book.clone());
        let (_, token, _) = desk.link.start_pairing().await.unwrap();
        let phone = Companion::new(
            id.cert.to_vec(),
            id.key,
            "Stand-in".into(),
            10300,
            "1.3.0".into(),
            Box::new(Recorder(States::default(), heard.clone())),
        );
        *heard.phone.lock().unwrap() = Arc::downgrade(&phone);
        let t = target(
            &desk.link.identity.fingerprint(),
            desk.addr.port(),
            "127.0.0.1",
        );
        let p = phone.clone();
        let paired = blocking(move || p.pair(t, PairProof::QrToken { token }))
            .await
            .unwrap();
        set_pcs(&phone, vec![paired.clone()]);
        phone.set_money_config(cfg);
        (phone, paired.pc_id, device, book)
    }

    /// A row this PC read over adb before the phone's book had begun.
    fn own_row(key: &str, amount_minor: i64, at_s: i64) -> StoredTransaction {
        serde_json::from_value(serde_json::json!({
            "id": format!("tx_pc_{key}"), "dedupeId": format!("HW1::{key}::{at_s}"),
            "hwSerial": "HW1", "package": BANK, "sourceId": "bank_1",
            "appLabel": "Example Bank", "sourceType": "bank", "direction": "out",
            "amountMinor": amount_minor, "scale": 2, "currency": "IDR", "category": "",
            "classification": "normal", "timestampMs": at_s * 1000, "ruleId": "r1",
        }))
        .unwrap()
    }

    fn own_bill(key: &str, at_s: i64) -> LiabilityEvent {
        serde_json::from_value(serde_json::json!({
            "id": format!("le_pc_{key}"), "dedupeId": format!("HW1::{key}::{at_s}"),
            "hwSerial": "HW1", "package": "com.example.later", "sourceId": "later_1",
            "appLabel": "Example Later", "sourceType": "paylater", "eventType": "bill_paid",
            "status": "unmatched_needs_review", "timestampMs": at_s * 1000, "ruleId": "r2",
        }))
        .unwrap()
    }

    /// A phone with two rows of its own, linked to the adb phone `HW1`.
    async fn linked(
        desk: &Desk,
        heard: &Arc<Heard>,
        vault: &Vault,
    ) -> (Arc<Companion>, String, String, Arc<MoneyBook>) {
        let (phone, pc_id, device, book) = connected(desk, heard, 2, |_| {}).await;
        until("the phone's rows", || rows(vault) == 2).await;
        assert!(desk.link.link_to(&device, "HW1"));
        vault
            .lock()
            .unwrap()
            .rekey_device(&companion_serial(&device), "HW1")
            .unwrap();
        (phone, pc_id, device, book)
    }

    fn keep_own(vault: &Vault, rows: Vec<StoredTransaction>, events: Vec<LiabilityEvent>) {
        let mut vault = vault.lock().unwrap();
        let tx = vault.transactions_vault_mut();
        tx.transactions.extend(rows);
        tx.liability_events.extend(events);
        vault.save_transactions_vault().unwrap();
    }

    fn only_from_phone(vault: &Vault, device: &str) -> bool {
        let mut vault = vault.lock().unwrap();
        let sent = vault.money_sync_of(device).unwrap().from_phone;
        let v = vault.transactions_vault();
        v.transactions.iter().all(|t| sent.contains(&t.id))
            && v.liability_events.iter().all(|e| sent.contains(&e.id))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn older_rows_go_to_the_phone_and_come_back_as_its_own() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, _pc_id, device, book) = linked(&desk, &heard, &vault).await;

        // A hand-made bill link, another payment within the matching window of the bill, a
        // hand-made class and a card with a name.
        let mut paid = own_row("pay", 900, T0 - 9000);
        paid.manual_classification = Some(TxClassification::DebtPayment);
        paid.classification = TxClassification::DebtPayment;
        paid.linked_liability_event_id = Some("le_pc_bill".into());
        let near = own_row("near", 700, T0 - 5010);
        let mut left_out = own_row("left", 800, T0 - 8000);
        left_out.manual_classification = Some(TxClassification::Ignored);
        left_out.classification = TxClassification::Ignored;
        left_out.sub_account = Some("sa_pc".into());
        let mut bill = own_bill("bill", T0 - 5000);
        bill.manual_locked = true;
        bill.status = LiabilityEventStatus::Linked;
        bill.linked_tx_id = Some(paid.id.clone());
        bill.resolved_amount_minor = Some(900);
        bill.resolved_currency = Some("IDR".into());
        bill.scale = Some(2);
        keep_own(&vault, vec![paid, near, left_out], vec![bill]);
        vault
            .lock()
            .unwrap()
            .transactions_vault_mut()
            .sub_account_nicknames
            .insert("sa_pc".into(), "My card".into());
        let status = desk.link.money_status("HW1");
        assert_eq!((status.older, status.older_refused), (4, 0));

        // Two clicks at once run it once.
        let (a, b) = tokio::join!(
            desk.link.add_older_money("HW1"),
            desk.link.add_older_money("HW1")
        );
        assert_eq!((a, b), (Ok(()), Ok(())));
        assert_eq!(*heard.money_added.lock().unwrap(), [4]);
        let linked_bill = |events: &[LiabilityEvent]| {
            events.len() == 1
                && events[0].status == LiabilityEventStatus::Linked
                && events[0].resolved_amount_minor == Some(900)
        };
        until("the phone has the hand link and the name", || {
            book.config().nicknames.len() == 1
                && book.since(None, 0).items.iter().any(|i| {
                    matches!(&i.record, MoneyRecord::Event(e)
                        if linked_bill(std::slice::from_ref(e)))
                })
        })
        .await;
        live_update(&heard, &phone, &book, &_pc_id);
        until("the rows come back", || only_from_phone(&vault, &device)).await;
        {
            let mut vault = vault.lock().unwrap();
            assert!(vault.money_pending(&device).is_empty());
            let v = vault.transactions_vault();
            assert_eq!((v.transactions.len(), v.liability_events.len()), (5, 1));
            assert!(linked_bill(&v.liability_events));
            let by_amount = |a| v.transactions.iter().find(|t| t.amount_minor == a).unwrap();
            assert_eq!(
                v.liability_events[0].linked_tx_id,
                Some(by_amount(900).id.clone())
            );
            assert_eq!(
                by_amount(800).manual_classification,
                Some(TxClassification::Ignored)
            );
            assert_eq!(by_amount(700).linked_liability_event_id, None);
        }
        let status = desk.link.money_status("HW1");
        assert_eq!((status.older, status.older_refused), (0, 0));

        // A second PC with an empty vault shows the same rows and sums.
        let mut second = TransactionsVault::default();
        let mut sync = PhoneMoneySync::default();
        let from = companion_serial(&device);
        let names = Names {
            from: &from,
            to: "HW1",
        };
        store_batch(&mut second, &mut sync, book.since(None, 0), &names, 0);
        let shown = |v: &TransactionsVault| {
            let mut rows: Vec<_> = v
                .transactions
                .iter()
                .map(|t| (t.id.clone(), t.amount_minor, t.classification))
                .collect();
            rows.sort_by(|a, b| a.0.cmp(&b.0));
            rows
        };
        assert_eq!(
            shown(&second),
            shown(vault.lock().unwrap().transactions_vault())
        );
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_interrupted_add_is_finished_by_the_next_click() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, _pc_id, device, book) = linked(&desk, &heard, &vault).await;
        // One row more than a message holds.
        let old = (0..501).map(|i| own_row(&format!("old{i}"), 10 + i, T0 - 10_000 + i));
        keep_own(&vault, old.collect(), Vec::new());
        heard
            .money_add_answers
            .lock()
            .unwrap()
            .extend([None, Some(ActionResult::Failed)]);

        assert!(desk.link.add_older_money("HW1").await.is_err());
        assert_eq!(*heard.money_added.lock().unwrap(), [500, 1]);
        until("the first message's rows", || {
            desk.link.money_status("HW1").older == 1
        })
        .await;
        desk.link.add_older_money("HW1").await.unwrap();
        until("all rows", || {
            rows(&vault) == 503 && only_from_phone(&vault, &device)
        })
        .await;
        let mut seqs = 0;
        let mut after = (None, 0);
        loop {
            let batch = book.since(after.0.clone(), after.1);
            seqs += batch.items.len();
            after = (Some(batch.epoch), batch.up_to);
            if !batch.more {
                break;
            }
        }
        assert_eq!(seqs, 503);
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn money_turned_off_offers_nothing_and_a_refusal_keeps_the_rows() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, pc_id, device, _book) = linked(&desk, &heard, &vault).await;
        keep_own(&vault, vec![own_row("old", 900, T0 - 100)], Vec::new());

        // The switch went off as the message was on its way.
        heard
            .money_add_answers
            .lock()
            .unwrap()
            .push_back(Some(ActionResult::NotAllowed));
        let said = desk.link.add_older_money("HW1").await.unwrap_err();
        assert!(said.contains("turned off"), "{said}");
        let sync = vault.lock().unwrap().money_sync_of(&device).unwrap();
        assert!(sync.sent.is_empty());
        assert_eq!(rows(&vault), 3);
        assert_eq!(desk.link.money_status("HW1").older, 1);

        let heard_pc = pc_id.clone();
        phone.set_sharing(vec![PcSharing {
            pc_id,
            notifications: true,
            money: false,
            photos: true,
        }]);
        until("the rule", || {
            desk.link.data_rules(&device).is_some_and(|r| !r.money)
        })
        .await;
        assert_eq!(desk.link.money_status("HW1").older, 0);
        assert!(desk.link.add_older_money("HW1").await.is_err());
        assert_eq!(heard.money_added.lock().unwrap().len(), 1);

        // Nor while this PC's own rows are hidden.
        phone.set_sharing(vec![PcSharing {
            pc_id: heard_pc,
            notifications: true,
            money: true,
            photos: true,
        }]);
        until("the offer", || desk.link.money_status("HW1").older == 1).await;
        let hidden = NotificationStorageConfig {
            history_enabled: false,
            transaction_retention: anyleap_proto::money::types::TransactionRetention::Forever,
            ..Default::default()
        };
        vault.lock().unwrap().apply_config(hidden, T0).unwrap();
        assert_eq!(desk.link.money_status("HW1").older, 0);
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn only_a_version_9_phone_with_a_full_book_is_offered_rows() {
        for proto in [8, 9] {
            let desk = desk();
            let vault = vault_for(&desk);
            let (mut phone, device) = raw_phone(&desk, proto).await;
            say(&mut phone, rules(true, None)).await;
            say(&mut phone, PhoneMsg::MoneyConfig(config())).await;
            let batch = |more| PhoneMsg::MoneyBatch {
                epoch: "e1".into(),
                from: 0,
                items: Vec::new(),
                up_to: 0,
                more,
                removed: Vec::new(),
            };
            say(&mut phone, batch(true)).await;
            until("the first part", || {
                vault
                    .lock()
                    .unwrap()
                    .money_sync_of(&device)
                    .is_some_and(|s| s.epoch.is_some() && s.config.is_some())
            })
            .await;
            assert!(desk.link.link_to(&device, "HW1"));
            keep_own(&vault, vec![own_row("old", 900, T0)], Vec::new());
            // The first sync is not over yet.
            assert_eq!(desk.link.money_status("HW1").older, 0, "proto {proto}");
            say(&mut phone, batch(false)).await;
            until("the rest", || {
                vault
                    .lock()
                    .unwrap()
                    .money_sync_of(&device)
                    .is_some_and(|s| s.complete)
            })
            .await;
            let offered = usize::from(proto == 9);
            assert_eq!(
                desk.link.money_status("HW1").older,
                offered,
                "proto {proto}"
            );
            if proto == 8 {
                assert!(desk.link.add_older_money("HW1").await.is_err());
                let frames = money_frames(&mut phone).await;
                assert!(
                    !frames
                        .iter()
                        .any(|m| matches!(m, PhoneMsg::AddMoney { .. })),
                    "{frames:?}"
                );
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_status_is_of_the_newest_pairing_of_a_phone_paired_twice() {
        let desk = desk();
        let vault = vault_for(&desk);
        let (old, old_device) = raw_v8(&desk).await;
        assert!(desk.link.link_to(&old_device, "HW1"));
        drop(old);
        desk.link.server().unwrap().disconnect(&old_device);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (mut new, device) = raw_v8(&desk).await;
        say(&mut new, rules(true, None)).await;
        say(
            &mut new,
            PhoneMsg::MoneyBatch {
                epoch: "e1".into(),
                from: 0,
                items: Vec::new(),
                up_to: 0,
                more: false,
                removed: Vec::new(),
            },
        )
        .await;
        until("the new pairing's batch", || {
            vault.lock().unwrap().money_sync_of(&device).is_some()
        })
        .await;
        assert!(desk.link.link_to(&device, "HW1"));
        assert_eq!(desk.link.money_status("HW1").state, "synced");
    }

    // --- Rows added by hand (SPEC-41) ---

    fn typed(id: &str, amount_minor: i64, note: Option<&str>) -> ManualTx {
        ManualTx {
            id: id.into(),
            direction: TxDirection::Out,
            amount_minor,
            currency: "IDR".into(),
            category: "Food".into(),
            note: note.map(str::to_string),
            timestamp_ms: (T0 + 50) * 1000,
        }
    }

    /// The phone's rows added by hand: id, amount, note and class.
    fn by_hand(book: &MoneyBook) -> Vec<(String, i64, Option<String>, TxClassification)> {
        let (mut rows, mut epoch, mut seq) = (Vec::new(), None, 0);
        loop {
            let batch = book.since(epoch, seq);
            for item in batch.items {
                if let MoneyRecord::Tx(t) = item.record {
                    if is_by_hand(&t) {
                        rows.push((t.id, t.amount_minor, t.note, t.classification));
                    }
                }
            }
            (epoch, seq) = (Some(batch.epoch), batch.up_to);
            if !batch.more {
                return rows;
            }
        }
    }

    fn hand_id(vault: &Vault) -> String {
        let mut vault = vault.lock().unwrap();
        vault.ensure_loaded().unwrap();
        let rows = &vault.transactions_vault().transactions;
        rows.iter().find(|t| is_by_hand(t)).unwrap().id.clone()
    }

    fn rows_waiting(vault: &Vault, device: &str) -> usize {
        vault.lock().unwrap().money_rows_waiting(device).len()
    }

    /// Bring a phone that was taken off the PC back.
    fn come_back(desk: &Desk, phone: &Companion) {
        let t = target(
            &desk.link.identity.fingerprint(),
            desk.addr.port(),
            "127.0.0.1",
        );
        set_pcs(phone, vec![t]);
    }

    async fn go_away(desk: &Desk, phone: &Companion, serial: &str) {
        phone.set_pcs(Vec::new());
        until("the phone is away", || {
            desk.link.money_status(serial).state == "offline"
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_row_added_while_the_phone_is_away_reaches_it_and_both_have_it() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, pc_id, device, book) = linked(&desk, &heard, &vault).await;
        go_away(&desk, &phone, "HW1").await;

        desk.link
            .money_put("HW1", typed("", 500, Some("lunch")))
            .await
            .unwrap();
        let id = hand_id(&vault);
        // It counts at once, and its class waits behind it.
        vault
            .lock()
            .unwrap()
            .correct_phone_row(&id, |id| MoneyOp::Classify {
                tx: id.into(),
                class: Some(TxClassification::Ignored),
            })
            .unwrap();
        let status = desk.link.money_status("HW1");
        assert_eq!((status.pending, status.can_add), (2, true));
        assert_eq!(rows(&vault), 3);

        come_back(&desk, &phone);
        until("nothing waits", || {
            desk.link.money_status("HW1").pending == 0
        })
        .await;
        // The row first, then its class: in the other order the phone refuses the class.
        let corrected = heard.money_corrected.lock().unwrap().clone();
        let results: Vec<_> = corrected.iter().map(|c| c.1).collect();
        assert_eq!(results, [ActionResult::Ok, ActionResult::Ok]);
        assert!(matches!(corrected[0].0, MoneyOp::Put { .. }));
        assert_eq!(
            by_hand(&book),
            [(
                id.clone(),
                500,
                Some("lunch".into()),
                TxClassification::Ignored
            )]
        );
        live_update(&heard, &phone, &book, &pc_id);
        until("the phone's version", || only_from_phone(&vault, &device)).await;
        assert_eq!(rows(&vault), 3);

        desk.link.money_remove("HW1", &id).await.unwrap();
        until("the delete", || {
            by_hand(&book).is_empty() && rows_waiting(&vault, &device) == 0
        })
        .await;
        assert_eq!(rows(&vault), 2);
        assert_eq!(desk.link.money_status("HW1").not_accepted, 0);
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_row_deleted_on_the_phone_stays_deleted_and_the_pc_says_so_once() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, pc_id, device, book) = linked(&desk, &heard, &vault).await;
        desk.link
            .money_put("HW1", typed("", 500, None))
            .await
            .unwrap();
        let id = hand_id(&vault);
        until("the phone has it", || by_hand(&book).len() == 1).await;
        live_update(&heard, &phone, &book, &pc_id);
        go_away(&desk, &phone, "HW1").await;

        let removed = book.correct(
            MoneyOp::Remove { tx: id.clone() },
            crate::phone_hub::vault::now_unix_secs(),
        );
        assert!(removed.is_ok());
        desk.link
            .money_put("HW1", typed(&id, 900, None))
            .await
            .unwrap();
        come_back(&desk, &phone);
        until("it is refused", || {
            desk.link.money_status("HW1").not_accepted == 1
                && rows(&vault) == 2
                && rows_waiting(&vault, &device) == 0
        })
        .await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(desk.link.money_status("HW1").not_accepted, 1);
        assert_eq!(rows(&vault), 2);
        assert!(by_hand(&book).is_empty());
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn money_off_for_this_pc_sends_no_row_until_it_is_on_again() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, pc_id, device, book) = linked(&desk, &heard, &vault).await;
        let sharing = |money| {
            vec![PcSharing {
                pc_id: pc_id.clone(),
                notifications: true,
                money,
                photos: true,
            }]
        };
        phone.set_sharing(sharing(false));
        until("the rule", || {
            desk.link.data_rules(&device).is_some_and(|r| !r.money)
        })
        .await;
        assert!(!desk.link.money_status("HW1").can_add);
        let said = desk
            .link
            .money_put("HW1", typed("", 500, None))
            .await
            .unwrap_err();
        assert!(said.contains("turned off"), "{said}");
        // One added just before the switch went off.
        let now = crate::phone_hub::vault::now_unix_secs();
        vault
            .lock()
            .unwrap()
            .put_manual(&device, "HW1", typed("", 500, None), now)
            .unwrap();
        desk.link.send_corrections(&device).await;
        assert!(heard.money_corrected.lock().unwrap().is_empty());
        until("no timer", || !desk.link.money_retrying(&device)).await;

        phone.set_sharing(sharing(true));
        until("it is sent", || {
            by_hand(&book).len() == 1 && rows_waiting(&vault, &device) == 0
        })
        .await;
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_version_9_phone_is_sent_no_row_and_offers_no_add() {
        let desk = desk();
        desk.link.set_money_retry(Duration::from_millis(100));
        let vault = vault_for(&desk);
        let (mut phone, device) = raw_phone(&desk, 9).await;
        say(&mut phone, rules(true, None)).await;
        say(&mut phone, PhoneMsg::MoneyConfig(config())).await;
        say(
            &mut phone,
            PhoneMsg::MoneyBatch {
                epoch: "e1".into(),
                from: 0,
                items: Vec::new(),
                up_to: 0,
                more: false,
                removed: Vec::new(),
            },
        )
        .await;
        until("the batch", || {
            vault
                .lock()
                .unwrap()
                .money_sync_of(&device)
                .is_some_and(|s| s.complete)
        })
        .await;
        assert!(desk.link.link_to(&device, "HW1"));
        assert!(!desk.link.money_status("HW1").can_add);
        let said = desk
            .link
            .money_put("HW1", typed("", 500, None))
            .await
            .unwrap_err();
        assert!(said.contains("Update the Companion"), "{said}");
        // A row kept from before the Companion was taken back to an older one.
        let now = crate::phone_hub::vault::now_unix_secs();
        vault
            .lock()
            .unwrap()
            .put_manual(&device, "HW1", typed("", 500, None), now)
            .unwrap();
        let id = hand_id(&vault);
        vault
            .lock()
            .unwrap()
            .correct_phone_row(&id, |id| MoneyOp::Classify {
                tx: id.into(),
                class: Some(TxClassification::Ignored),
            })
            .unwrap();
        desk.link.send_corrections(&device).await;
        let frames = money_frames(&mut phone).await;
        assert!(
            !frames
                .iter()
                .any(|m| matches!(m, PhoneMsg::CorrectMoney { .. })),
            "{frames:?}"
        );
        // Nothing to try again for, and both still wait.
        until("no timer", || !desk.link.money_retrying(&device)).await;
        assert_eq!(desk.link.money_status("HW1").pending, 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn rows_by_hand_of_an_earlier_pairing_are_added_to_the_phone_as_they_are() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, _pc_id, device, book) = linked(&desk, &heard, &vault).await;
        let id = format!("manual-{:032x}", 7);
        {
            let mut vault = vault.lock().unwrap();
            put_row(
                vault.transactions_vault_mut(),
                "HW1",
                &typed(&id, 500, Some("kept")),
            );
            vault.save_transactions_vault().unwrap();
        }
        until("the offer", || desk.link.money_status("HW1").older == 1).await;
        desk.link.add_older_money("HW1").await.unwrap();
        until("they are the phone's", || {
            only_from_phone(&vault, &device) && rows(&vault) == 3
        })
        .await;
        assert_eq!(
            by_hand(&book),
            [(id, 500, Some("kept".into()), TxClassification::Normal)]
        );
        assert_eq!(desk.link.money_status("HW1").older, 0);
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_correction_is_replayed_once_on_the_next_connection() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, _pc_id, device, _book) = connected(&desk, &heard, 3, |_| {}).await;
        until("the rows", || rows(&vault) == 3).await;

        // The first answer is Failed: the correction stays pending.
        heard
            .money_answers
            .lock()
            .unwrap()
            .push_back(Some(ActionResult::Failed));
        let row = vault.lock().unwrap().transactions_vault().transactions[0]
            .id
            .clone();
        vault
            .lock()
            .unwrap()
            .correct_phone_row(&row, |id| MoneyOp::Classify {
                tx: id.into(),
                class: Some(TxClassification::Ignored),
            })
            .unwrap();
        desk.link.send_corrections(&device).await;
        assert_eq!(heard.money_corrected.lock().unwrap().len(), 1);
        assert_eq!(vault.lock().unwrap().money_pending(&device).len(), 1);
        // The same connection does not send it again.
        desk.link.send_corrections(&device).await;
        assert_eq!(heard.money_corrected.lock().unwrap().len(), 1);

        // A new connection replays it, once, and the phone's Ok ends it.
        desk.link.server().unwrap().disconnect(&device);
        until("the replay", || {
            heard.money_corrected.lock().unwrap().len() == 2
                && vault.lock().unwrap().money_pending(&device).is_empty()
        })
        .await;
        assert_eq!(heard.money_corrected.lock().unwrap()[1].1, ActionResult::Ok);

        // Nothing is left for a later connection.
        desk.link.server().unwrap().disconnect(&device);
        let settled = heard.money_asks.lock().unwrap().len();
        until("the next connection", || {
            heard.money_asks.lock().unwrap().len() > settled
        })
        .await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(heard.money_corrected.lock().unwrap().len(), 2);
        phone.shutdown();
    }

    fn make(vault: &Vault, row: &str, class: TxClassification) {
        vault
            .lock()
            .unwrap()
            .correct_phone_row(row, |id| MoneyOp::Classify {
                tx: id.into(),
                class: Some(class),
            })
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_same_choice_made_again_is_sent_again() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, _pc_id, device, _book) = connected(&desk, &heard, 3, |_| {}).await;
        until("the rows", || rows(&vault) == 3).await;
        let row = vault.lock().unwrap().transactions_vault().transactions[0]
            .id
            .clone();
        // Transfer, Normal, Transfer on one row in one connection: all three reach the phone.
        for class in [
            TxClassification::Transfer,
            TxClassification::Normal,
            TxClassification::Transfer,
        ] {
            make(&vault, &row, class);
            desk.link.send_corrections(&device).await;
        }
        let sent = heard.money_corrected.lock().unwrap().clone();
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(vault.lock().unwrap().money_pending(&device).is_empty());
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_failed_correction_is_retried_without_a_reconnect() {
        let desk = desk();
        desk.link.set_money_retry(Duration::from_millis(150));
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, _pc_id, device, _book) = connected(&desk, &heard, 3, |_| {}).await;
        until("the rows", || rows(&vault) == 3).await;
        let row = vault.lock().unwrap().transactions_vault().transactions[0]
            .id
            .clone();
        heard
            .money_answers
            .lock()
            .unwrap()
            .push_back(Some(ActionResult::Failed));
        make(&vault, &row, TxClassification::Transfer);
        desk.link.send_corrections(&device).await;
        assert_eq!(heard.money_corrected.lock().unwrap().len(), 1);
        // No reconnect: the timer tries again and the phone's Ok ends it.
        until("the retry", || {
            heard.money_corrected.lock().unwrap().len() == 2
                && vault.lock().unwrap().money_pending(&device).is_empty()
        })
        .await;
        // Nothing is pending any more: no more attempts, and no timer left running.
        until("the timer stops", || !desk.link.money_retrying(&device)).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(heard.money_corrected.lock().unwrap().len(), 2);
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_status_counts_the_changes_that_wait_for_the_phone() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, _pc_id, device, _book) = connected(&desk, &heard, 2, |_| {}).await;
        until("the rows", || rows(&vault) == 2).await;
        let serial = companion_serial(&device);
        assert_eq!(desk.link.money_status(&serial).pending, 0);
        heard
            .money_answers
            .lock()
            .unwrap()
            .push_back(Some(ActionResult::Failed));
        let row = vault.lock().unwrap().transactions_vault().transactions[0]
            .id
            .clone();
        make(&vault, &row, TxClassification::Transfer);
        desk.link.send_corrections(&device).await;
        assert_eq!(desk.link.money_status(&serial).pending, 1);
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_correction_carried_from_a_twin_is_sent_in_the_same_connection() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        // This PC read the same notification over adb and the user marked it by hand.
        let own = vault.clone();
        let (phone, _pc_id, _device, _book) = connected(&desk, &heard, 2, move |book| {
            let item = book.since(None, 0).items.remove(0);
            let MoneyRecord::Tx(mut twin) = item.record else {
                panic!("a transaction")
            };
            twin.id = "pc_old".into();
            twin.manual_classification = Some(TxClassification::Ignored);
            twin.classification = TxClassification::Ignored;
            own.lock()
                .unwrap()
                .transactions_vault_mut()
                .transactions
                .push(twin);
        })
        .await;
        until("the rows", || rows(&vault) == 2).await;
        // The phone's version replaced the PC's, and the PC's choice reached the phone without
        // a reconnect.
        until("the carried correction", || {
            heard.money_corrected.lock().unwrap().len() == 1
        })
        .await;
        let (op, result) = heard.money_corrected.lock().unwrap()[0].clone();
        assert!(matches!(
            op,
            MoneyOp::Classify {
                class: Some(TxClassification::Ignored),
                ..
            }
        ));
        assert_eq!(result, ActionResult::Ok);
        assert!(vault
            .lock()
            .unwrap()
            .transactions_vault()
            .transactions
            .iter()
            .all(|t| t.id != "pc_old"));
        phone.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn linking_an_adb_phone_moves_the_covered_apps_to_its_name() {
        let desk = desk();
        let vault = vault_for(&desk);
        let heard: Arc<Heard> = Arc::default();
        let (phone, _pc_id, device, _book) = connected(&desk, &heard, 1, |_| {}).await;
        let own = companion_serial(&device);
        until("the cover", || {
            vault.lock().unwrap().money_covers(&own, BANK)
        })
        .await;
        assert!(!vault.lock().unwrap().money_covers("HW1", BANK));

        desk.link.link_to(&device, "HW1");
        until("the cover under the adb name", || {
            let v = vault.lock().unwrap();
            v.money_covers("HW1", BANK) && !v.money_covers(&own, BANK)
        })
        .await;
        phone.shutdown();
    }

    use anyleap_proto::money::types::AppNotificationPolicy;

    fn bank_source(id: &str) -> MoneySourceConfig {
        MoneySourceConfig {
            id: id.into(),
            source_type: MoneySourceType::Bank,
            rule_template: "generic_bank".into(),
            enabled: true,
            label: None,
        }
    }

    const WALLET: &str = "com.example.wallet";
    const GONE: &str = "com.example.removed";
    const SHORT: Duration = Duration::from_millis(400);

    fn policy(ids: &[&str]) -> AppNotificationPolicy {
        AppNotificationPolicy {
            money_sources: ids.iter().map(|id| bank_source(id)).collect(),
            ..Default::default()
        }
    }

    fn phone_config(apps: &[(&str, &[&str])]) -> MoneyConfigWire {
        MoneyConfigWire {
            revision: 1,
            apps: apps
                .iter()
                .map(|(package, ids)| MoneyAppSources {
                    package: package.to_string(),
                    sources: ids.iter().map(|id| bank_source(id)).collect(),
                })
                .collect(),
            ..Default::default()
        }
    }

    /// A phone with `with` as its Money sources, this PC's own `own`, the phone's apps and
    /// (when `manage`) the right to change them.
    async fn sources_phone(
        manage: bool,
        with: &[(&str, &[&str])],
        own: &[(&str, &[&str])],
    ) -> (Desk, Arc<Heard>, Arc<Companion>, String, String) {
        let desk = desk();
        let per_app = own
            .iter()
            .map(|(p, ids)| (p.to_string(), policy(ids)))
            .collect();
        let _vault = vault_with(&desk, per_app);
        let heard: Arc<Heard> = Arc::default();
        let (phone, pc_id, device, _book) =
            connected_with(&desk, &heard, 0, phone_config(with), |_| {}).await;
        phone.set_forwarding_apps(apps(&[(BANK, true), (WALLET, true)]));
        phone.set_managers(if manage { vec![pc_id] } else { vec![] });
        let serial = companion_serial(&device);
        let shown = with.iter().filter(|(_, ids)| !ids.is_empty()).count();
        until("the phone's list and settings", || {
            desk.link.money_sources(&serial).is_some_and(|s| {
                s.apps.len() == shown && s.phone_apps.len() == 2 && s.can_manage == manage
            })
        })
        .await;
        (desk, heard, phone, device, serial)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_phones_sources_show_also_while_it_is_offline_and_are_never_stored_here() {
        let (desk, heard, phone, device, serial) =
            sources_phone(false, &[(BANK, &["bank_1"])], &[]).await;
        let view = desk.link.money_sources(&serial).unwrap();
        assert_eq!(view.apps[0].package, BANK);
        assert_eq!(view.apps[0].label, format!("Label of {BANK}"));
        assert_eq!(view.apps[0].sources, vec![bank_source("bank_1")]);
        assert!(view.connected && !view.can_manage && view.capture_on);
        assert_eq!(view.phone_apps.len(), 2);
        // A request without the right is refused by the phone and changes nothing here.
        heard
            .money_source_answers
            .lock()
            .unwrap()
            .push_back(Some(ActionResult::NotAllowed));
        let err = desk
            .link
            .set_money_sources(&serial, BANK, vec![], SHORT)
            .await
            .unwrap_err();
        assert!(err.contains("May manage settings"), "{err}");
        assert_eq!(
            desk.link.money_sources(&serial).unwrap().apps[0]
                .sources
                .len(),
            1
        );
        // The phone goes away: the last known sources stay, read-only.
        phone.shutdown();
        until("offline", || {
            desk.link
                .money_sources(&serial)
                .is_some_and(|s| !s.connected)
        })
        .await;
        let offline = desk.link.money_sources(&serial).unwrap();
        assert_eq!(offline.apps[0].sources.len(), 1);
        assert!(!offline.can_manage);
        let _ = device;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_request_replaces_the_sources_of_one_app_and_answers_have_their_words() {
        let (desk, heard, _phone, _device, serial) =
            sources_phone(true, &[(BANK, &["bank_1"])], &[]).await;
        let two = vec![bank_source("bank_1"), bank_source("bank_2")];
        desk.link
            .set_money_sources(&serial, BANK, two.clone(), SHORT)
            .await
            .unwrap();
        assert_eq!(
            *heard.money_sources_set.lock().unwrap(),
            vec![(BANK.to_string(), two)]
        );
        // Nothing is kept here first: the card shows what the phone sent last.
        assert_eq!(
            desk.link.money_sources(&serial).unwrap().apps[0]
                .sources
                .len(),
            1
        );
        let ask = |answer: Option<ActionResult>| {
            heard.money_source_answers.lock().unwrap().push_back(answer);
        };
        ask(Some(ActionResult::NotAllowed));
        let denied = desk
            .link
            .set_money_sources(&serial, BANK, vec![], SHORT)
            .await;
        assert!(denied.unwrap_err().contains("May manage settings"));
        ask(Some(ActionResult::Gone));
        let gone = desk
            .link
            .set_money_sources(&serial, BANK, vec![], SHORT)
            .await;
        assert_eq!(gone.unwrap_err(), "This app is no longer on the phone");
        ask(Some(ActionResult::Failed));
        let failed = desk
            .link
            .set_money_sources(&serial, BANK, vec![], SHORT)
            .await;
        assert_eq!(failed.unwrap_err(), "The phone could not save it");
        ask(None);
        let silent = desk
            .link
            .set_money_sources(&serial, BANK, vec![], SHORT)
            .await;
        assert_eq!(silent.unwrap_err(), "The phone did not answer");
        // Two sources with one id are refused here, before anything is sent.
        let before = heard.money_sources_set.lock().unwrap().len();
        let twice = vec![bank_source("same"), bank_source("same")];
        let dup = desk
            .link
            .set_money_sources(&serial, BANK, twice, SHORT)
            .await;
        assert!(dup.is_err());
        assert_eq!(heard.money_sources_set.lock().unwrap().len(), before);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn copy_takes_all_apps_in_one_go_and_names_the_ones_the_phone_lacks() {
        let own: &[(&str, &[&str])] = &[
            (BANK, &["src_bank_1"]),
            (WALLET, &["src_ewallet_1"]),
            (GONE, &["src_bank_1"]),
        ];
        let (desk, heard, _phone, _device, serial) = sources_phone(true, &[], own).await;
        let report = desk.link.copy_money_sources(&serial, SHORT).await.unwrap();
        assert_eq!(
            report,
            CopyReport {
                copied: 2,
                missing: vec![GONE.to_string()],
                stopped: None
            }
        );
        let sent: Vec<String> = heard
            .money_sources_set
            .lock()
            .unwrap()
            .iter()
            .map(|(p, _)| p.clone())
            .collect();
        assert_eq!(sent, vec![BANK.to_string(), WALLET.to_string()]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_copy_that_stops_halfway_says_so_and_a_second_one_adds_only_the_rest() {
        let own: &[(&str, &[&str])] = &[(BANK, &["src_bank_1"]), (WALLET, &["src_ewallet_1"])];
        let (desk, heard, phone, _device, serial) = sources_phone(true, &[], own).await;
        heard
            .money_source_answers
            .lock()
            .unwrap()
            .extend([Some(ActionResult::Ok), None]);
        let report = desk.link.copy_money_sources(&serial, SHORT).await.unwrap();
        assert_eq!(report.copied, 1);
        assert_eq!(report.stopped.as_deref(), Some("The phone did not answer"));
        assert_eq!(heard.money_sources_set.lock().unwrap().len(), 2);
        // The phone took the first app: its next settings say so.
        phone.set_money_config(phone_config(&[(BANK, &["src_bank_1"])]));
        until("the phone's new settings", || {
            desk.link
                .money_sources(&serial)
                .is_some_and(|s| s.apps.len() == 1)
        })
        .await;
        let again = desk.link.copy_money_sources(&serial, SHORT).await.unwrap();
        assert_eq!(again.copied, 1);
        assert_eq!(again.stopped, None);
        let last = heard
            .money_sources_set
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap();
        assert_eq!(last.0, WALLET);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn copy_needs_the_right_and_sends_nothing_without_it() {
        let own: &[(&str, &[&str])] = &[(BANK, &["src_bank_1"])];
        let (desk, heard, _phone, _device, serial) = sources_phone(false, &[], own).await;
        let err = desk
            .link
            .copy_money_sources(&serial, SHORT)
            .await
            .unwrap_err();
        assert!(err.contains("May manage settings"), "{err}");
        assert!(heard.money_sources_set.lock().unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_apps_a_connected_phone_reads_are_listed_for_the_settings_page() {
        let (desk, _heard, phone, _device, _serial) =
            sources_phone(false, &[(BANK, &["bank_1"]), (WALLET, &[])], &[]).await;
        assert_eq!(desk.link.money_covered(), vec![BANK.to_string()]);
        phone.shutdown();
        until("the phone is gone", || desk.link.money_covered().is_empty()).await;
    }

    #[tokio::test]
    async fn v5_phone_is_never_asked_for_money() {
        let desk = desk();
        let _vault = vault_for(&desk);
        let (_, t, _) = desk.link.start_pairing().await.unwrap();
        let id = new_phone();
        let old = |id: &Identity, proof, proto| PhoneMsg::Hello {
            proto,
            device_id: phone_id(id),
            name: "Stand-in".into(),
            proof,
            app: None,
        };
        // Paired and connected as a version 5 phone.
        let (r, mut five) = dial(desk.addr.port(), &id, old(&id, token(&t), 5)).await;
        assert!(welcomed(r));
        let mut heard = Vec::new();
        while let Ok(Ok(Some(msg))) = timeout(
            Duration::from_millis(800),
            read_frame::<_, PhoneMsg>(&mut five.recv),
        )
        .await
        {
            heard.push(msg);
        }
        assert!(
            !heard
                .iter()
                .any(|m| matches!(m, PhoneMsg::MoneySince { .. })),
            "{heard:?}"
        );
        // The same phone as a version 6 one is asked at once, so the wait above is not blind.
        let (r, mut six) = dial(desk.addr.port(), &id, old(&id, None, 6)).await;
        assert!(welcomed(r));
        let mut asked = false;
        while let Ok(Ok(Some(msg))) = timeout(
            Duration::from_secs(3),
            read_frame::<_, PhoneMsg>(&mut six.recv),
        )
        .await
        {
            if matches!(
                msg,
                PhoneMsg::MoneySince {
                    epoch: None,
                    seq: 0
                }
            ) {
                asked = true;
                break;
            }
        }
        assert!(asked);
    }
}

#[test]
fn beacons_go_directly_to_phones_that_are_not_connected() {
    let phone = |id: &str, address: Option<&str>, connected| PhoneStatus {
        phone: PairedPhone {
            device_id: id.into(),
            name: id.into(),
            fingerprint: id.into(),
            last_address: address.map(Into::into),
            paired_at_ms: 0,
            hw_serial: None,
            not_same: Vec::new(),
        },
        connected,
    };
    let routes = unicast_routes(&[
        phone("away", Some("192.168.1.30"), false),
        phone("here", Some("192.168.1.31"), true),
        phone("public", Some("203.0.113.9"), false),
        phone("never", None, false),
        phone("junk", Some("phone.local"), false),
    ]);
    let got: Vec<String> = routes
        .iter()
        .map(|(local, dest)| format!("{local} {dest}"))
        .collect();
    assert_eq!(got, ["0.0.0.0 192.168.1.30:4182"]);
}

#[tokio::test]
async fn every_admitted_connection_refreshes_the_last_address() {
    let pc = pc().await;
    let (_, t, _) = pc.window.open();
    let id = new_phone();
    assert!(welcomed(reply(&pc, &id, token(&t)).await));
    let device_id = phone_id(&id);
    let stored = || pc.store.by_fingerprint(&fingerprint(&id.cert)).unwrap();
    assert!(pc
        .store
        .update(&device_id, |p| p.last_address = Some("10.9.9.9".into())));
    assert!(welcomed(reply(&pc, &id, None).await));
    assert_eq!(stored().last_address.as_deref(), Some("127.0.0.1"));
    // Unchanged: no write.
    std::fs::remove_file(pc.dir.join("phones.json")).unwrap();
    assert!(welcomed(reply(&pc, &id, None).await));
    assert!(!pc.dir.join("phones.json").exists());
}

#[tokio::test]
async fn closing_the_app_tells_the_phone_at_once() {
    let (desk, _phone, states, paired) = paired_desk().await;
    let link = desk.link.clone();
    let started = Instant::now();
    link.close().await;
    assert!(started.elapsed() < Duration::from_secs(1));
    wait_state(&states, &paired.pc_id, offline, 1).await;
}

/// Takes the port of a PC that has stopped, as a previous run that has not ended yet would.
async fn occupy(addr: SocketAddr) -> UdpSocket {
    let taken = async {
        loop {
            if let Ok(s) = UdpSocket::bind(addr) {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(WAIT, taken).await.expect("port never freed")
}

/// The next run of the same PC app: same data, same port.
fn restarted(desk: &Desk) -> Arc<PhoneLink> {
    PhoneLink::new(&desk.dir, desk.addr, |_| {}).unwrap()
}

#[tokio::test]
async fn a_busy_port_at_start_is_taken_when_it_frees_up() {
    let (desk, _phone, states, paired) = paired_desk().await;
    desk.link.close().await;
    let other = occupy(desk.addr).await;
    wait_state(&states, &paired.pc_id, offline, 5).await;
    let next = restarted(&desk);
    assert!(next.sync().await.is_err());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(next.server().is_none());
    states.lock().unwrap().clear();
    drop(other);
    wait_state(&states, &paired.pc_id, online, 15).await;
    assert!(next.server().is_some());
    next.close().await;
}

#[tokio::test]
async fn exit_ends_the_retry_and_the_port_stays_free() {
    let (desk, _phone, _states, _paired) = paired_desk().await;
    desk.link.close().await;
    let other = occupy(desk.addr).await;
    let next = restarted(&desk);
    assert!(next.sync().await.is_err());
    next.close().await;
    drop(other);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert!(next.server().is_none());
    assert!(next.sync().await.is_ok());
    assert!(
        next.server().is_none(),
        "an exiting app took the port again"
    );
}

#[tokio::test]
async fn a_second_sync_starts_no_second_retry() {
    let (desk, _phone, _states, _paired) = paired_desk().await;
    desk.link.close().await;
    let _other = occupy(desk.addr).await;
    let next = restarted(&desk);
    let retry = || next.retry.lock().unwrap().as_ref().map(|t| t.id());
    assert!(next.sync().await.is_err());
    let first = retry();
    assert!(first.is_some());
    assert!(next.sync().await.is_err());
    assert_eq!(retry(), first);
    next.close().await;
    assert_eq!(retry(), None);
}

#[tokio::test]
async fn a_phone_adb_may_not_control_is_asked_over_the_link() {
    let desk = desk();
    let (_, t, _) = desk.link.start_pairing().await.unwrap();
    let (id, port) = (new_phone(), desk.addr.port());
    let first = hello_from(&id, token(&t), 10301, "1.3.1");
    let (r, _a) = dial(port, &id, first).await;
    assert!(welcomed(r));
    let pid = phone_id(&id);
    // The stand-in serial: known by itself, and by the adb phone's key once linked.
    let stand_in = super::linking::companion_serial(&pid);
    assert_eq!(
        desk.link.identity_without_adb(&stand_in),
        Some(stand_in.clone())
    );
    desk.link
        .store
        .update(&pid, |p| p.hw_serial = Some("USB1".into()));
    assert_eq!(
        desk.link.identity_without_adb(&stand_in).as_deref(),
        Some("USB1")
    );
    let listed = |state: &str| {
        desk.link.merge_devices(vec![DeviceInfo {
            serial: "USB1".into(),
            hw_serial: Some("USB1".into()),
            state: state.into(),
            transports: DeviceTransports {
                usb: Some("USB1".into()),
                wifi: None,
            },
            ..Default::default()
        }]);
    };
    listed("unauthorized");
    assert_eq!(
        desk.link.version_without_adb("USB1"),
        Some(Some((10301, "1.3.1".into())))
    );
    assert_eq!(
        desk.link.identity_without_adb("USB1").as_deref(),
        Some("USB1")
    );
    // Adb reaches it: adb is asked, as before.
    listed("device");
    assert_eq!(desk.link.version_without_adb("USB1"), None);
    assert_eq!(desk.link.identity_without_adb("USB1"), None);
    // A phone no Companion is paired for is left to adb, whatever its state.
    assert_eq!(desk.link.version_without_adb("OTHER"), None);
    assert_eq!(desk.link.identity_without_adb("OTHER"), None);
}
