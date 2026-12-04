//! Loopback tests: a Rust stand-in phone against the real link server.
use super::pairing::PairingWindow;
use super::server::{LinkServer, LinkStatus};
use super::store::{LinkIdentity, PhoneTrustStore};
use super::{should_listen, PhoneLink};
use anyleap_proto::framing::{read_frame, write_frame};
use anyleap_proto::phone::{PairingProof, PhoneMsg, RefuseReason};
use anyleap_proto::tls::{client_config, fingerprint, Identity};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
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
    }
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
    matches!(r, Some(PhoneMsg::Welcome { proto: 1, .. }))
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
    assert!(!should_listen(true, false));
    assert!(should_listen(true, true));
    assert!(should_listen(false, false));
    assert!(should_listen(false, true));
}

struct Desk {
    link: Arc<PhoneLink>,
    addr: SocketAddr,
    events: Arc<Mutex<Vec<(String, bool)>>>,
    dir: PathBuf,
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
    let link = PhoneLink::new(&dir, addr, move |s: LinkStatus| {
        seen.lock().unwrap().push((s.device_id, s.connected));
    })
    .unwrap();
    Desk {
        link,
        addr,
        events,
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

    desk.link.unpair(&phone_id(&id)).await.unwrap();
    timeout(WAIT, phone.conn.closed()).await.unwrap();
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
