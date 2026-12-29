//! Reconnecting after the PC starts, restarts or moves: beacons, resets and the lost link.
use crate::beacon::PcBeacon;
use crate::client::*;
use crate::framing::{read_frame_capped, write_frame};
use crate::money::types::MoneySourceConfig;
use crate::money::wire::MoneyOp;
use crate::phone::{AdbTransport, PhoneMsg, PHONE_PROTO_VERSION};
use crate::tls::{fingerprint, server_endpoint, Identity};
use crate::transfer::{FromPc, TransferState};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

#[derive(Debug, PartialEq)]
enum Seen {
    State(String, LinkState),
    Address(String, String, u16),
    Note(String),
}

struct Watch(Sender<Seen>);

impl LinkListener for Watch {
    fn on_state(&self, pc_id: String, state: LinkState) {
        let _ = self.0.send(Seen::State(pc_id, state));
    }
    fn on_address(&self, pc_id: String, host: String, port: u16) {
        let _ = self.0.send(Seen::Address(pc_id, host, port));
    }
    fn on_note(&self, note: String) {
        let _ = self.0.send(Seen::Note(note));
    }
    fn on_rtt(&self, _: String, _: u32) {}
    fn on_adb_presence(&self, _: String, _: Option<AdbTransport>) {}
    fn on_watch(&self, _: String, _: bool) {}
    fn on_dismiss(&self, _: String, _: u32, _: String) {}
    fn on_reply(&self, _: String, _: u32, _: String, _: String) {}
    fn on_set_forwarding(&self, _: String, _: u32, _: String, _: bool) {}
    fn on_set_dnd(&self, _: String, _: u32, _: bool, _: bool) {}
    fn on_money_since(&self, _: String, _: Option<String>, _: u64) {}
    fn on_set_money_sources(&self, _: String, _: u32, _: String, _: Vec<MoneySourceConfig>) {}
    fn on_correct_money(&self, _: String, _: u32, _: MoneyOp) {}
    fn on_add_money(&self, _: String, _: u32, _: Vec<crate::money::wire::MoneyRecord>) {}
    fn on_transfer(&self, _: u64, _: TransferState) {}
    fn on_pc_request(&self, _: String, _: u64, _: FromPc) {}
    fn on_file_copied(&self, _: u64, _: bool) {}
    fn on_request_gone(&self, _: u64) {}
    fn on_video_behind(&self, _: u64) {}
    fn on_video_lost(&self, _: u64) {}
    fn on_screen_input(&self, _: u64, _: crate::video::ScreenInput) {}
}

fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn phone(beacon_port: u16) -> (Arc<PhoneLink>, Receiver<Seen>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let id = Identity::generate().unwrap();
    let link = PhoneLink::new(
        id.cert.to_vec(),
        id.key,
        "Phone".into(),
        1,
        "1".into(),
        Box::new(Watch(tx)),
    );
    link.set_beacon_port(beacon_port);
    (link, rx)
}

fn target(pc: &Identity, host: &str, port: u16) -> PcTarget {
    let fp = fingerprint(&pc.cert);
    PcTarget {
        pc_id: fp[..16].into(),
        name: "PC".into(),
        hosts: vec![host.into()],
        port,
        fingerprint: fp,
    }
}

/// A PC that welcomes every phone and keeps the connection, on a runtime of its own so that
/// it can be killed without a goodbye.
struct Server {
    runtime: Option<Runtime>,
    endpoint: quinn::Endpoint,
    conns: Receiver<quinn::Connection>,
}

impl Server {
    fn start(id: &Identity, port: u16) -> Server {
        let runtime = Runtime::new().unwrap();
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let deadline = Instant::now() + Duration::from_secs(5);
        let endpoint = loop {
            let _guard = runtime.enter();
            match server_endpoint(id, addr) {
                Ok(e) => break e,
                Err(e) if Instant::now() > deadline => panic!("port not freed: {e}"),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        let (tx, conns) = std::sync::mpsc::channel();
        let accept = endpoint.clone();
        runtime.spawn(async move {
            while let Some(incoming) = accept.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let conn = incoming.await.ok()?;
                    let (mut send, mut recv) = conn.accept_bi().await.ok()?;
                    read_frame_capped::<_, PhoneMsg>(&mut recv, 4096)
                        .await
                        .ok()?;
                    let welcome = PhoneMsg::Welcome {
                        proto: PHONE_PROTO_VERSION,
                        pc_id: "ignored".into(),
                        pc_name: "PC".into(),
                    };
                    write_frame(&mut send, &welcome).await.ok()?;
                    tx.send(conn.clone()).ok()?;
                    let _streams = (send, recv);
                    conn.closed().await;
                    Some(())
                });
            }
        });
        Server {
            runtime: Some(runtime),
            endpoint,
            conns,
        }
    }

    /// As a killed process: nothing more is sent.
    fn kill(mut self) {
        self.runtime.take().unwrap().shutdown_background();
    }
}

/// Sends `beacon` to the phone every 100 ms until dropped.
struct Beacons(Arc<std::sync::atomic::AtomicBool>);

impl Beacons {
    fn send(to: u16, pc: &Identity, fp: String, port: u16) -> Beacons {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let datagram = PcBeacon {
            proto: PHONE_PROTO_VERSION,
            pc_id: fingerprint(&pc.cert)[..16].into(),
            name: "PC".into(),
            port,
            fingerprint: fp,
        }
        .encode();
        std::thread::spawn(move || {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = socket.send_to(&datagram, ("127.0.0.1", to));
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Beacons(stop)
    }

    fn of(to: u16, pc: &Identity, port: u16) -> Beacons {
        Self::send(to, pc, fingerprint(&pc.cert), port)
    }
}

impl Drop for Beacons {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Everything seen up to and including the first that matches.
fn until(rx: &Receiver<Seen>, secs: u64, want: impl Fn(&Seen) -> bool) -> Vec<Seen> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut all = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(seen) => {
                let done = want(&seen);
                all.push(seen);
                if done {
                    return all;
                }
            }
            Err(_) => panic!("not seen within {secs} s: {all:?}"),
        }
    }
}

fn during(rx: &Receiver<Seen>, time: Duration) -> Vec<Seen> {
    let deadline = Instant::now() + time;
    let mut all = Vec::new();
    while let Ok(seen) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        all.push(seen);
    }
    all
}

fn online(s: &Seen) -> bool {
    matches!(s, Seen::State(_, LinkState::Online))
}

fn offline(s: &Seen) -> bool {
    matches!(s, Seen::State(_, LinkState::Offline { .. }))
}

fn tries(all: &[Seen]) -> usize {
    all.iter()
        .filter(|s| matches!(s, Seen::Note(n) if n.contains("try started")))
        .count()
}

/// Binding fails while the phone listens on the port.
fn port_taken(port: u16) -> bool {
    UdpSocket::bind(("127.0.0.1", port)).is_err()
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !check() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_pc_that_starts_later_is_reached_by_its_beacon() {
    let (ear, port) = (free_port(), free_port());
    let pc = Identity::generate().unwrap();
    let (link, seen) = phone(ear);
    link.set_pcs(vec![target(&pc, "127.0.0.1", port)]);
    until(&seen, 10, offline);
    let _server = Server::start(&pc, port);
    let _beacons = Beacons::of(ear, &pc, port);
    let all = until(&seen, 3, online);
    assert_eq!(tries(&all), 1, "{all:?}");
    assert!(
        all.iter()
            .any(|s| matches!(s, Seen::Note(n) if n.contains("beacon"))),
        "{all:?}"
    );
    // The address did not change: nothing to store.
    let rest = during(&seen, Duration::from_millis(300));
    assert!(!all
        .iter()
        .chain(&rest)
        .any(|s| matches!(s, Seen::Address(..))));
}

#[test]
fn a_new_address_is_tried_and_stored_only_after_it_connected() {
    let (ear, port) = (free_port(), free_port());
    let pc = Identity::generate().unwrap();
    let (link, seen) = phone(ear);
    let stale = target(&pc, "127.0.0.2", port);
    link.set_pcs(vec![stale.clone()]);
    until(&seen, 10, offline);
    // Announced, but nothing answers yet: the stored address stays.
    let beacons = Beacons::of(ear, &pc, port);
    let all = until(&seen, 8, offline);
    assert!(
        !all.iter().any(|s| matches!(s, Seen::Address(..))),
        "{all:?}"
    );
    let _server = Server::start(&pc, port);
    let all = until(&seen, 14, online);
    drop(beacons);
    let moved = Seen::Address(stale.pc_id.clone(), "127.0.0.1".into(), port);
    let rest = during(&seen, Duration::from_millis(300));
    assert!(
        all.iter().chain(&rest).any(|s| *s == moved),
        "{all:?} {rest:?}"
    );
    // The app stores it and hands it back: the live link stays.
    link.set_pcs(vec![PcTarget {
        hosts: vec!["127.0.0.1".into()],
        ..stale
    }]);
    assert_eq!(during(&seen, Duration::from_secs(1)), vec![]);
}

#[test]
fn a_beacon_with_another_fingerprint_starts_nothing() {
    let (ear, port) = (free_port(), free_port());
    let pc = Identity::generate().unwrap();
    let (link, seen) = phone(ear);
    link.set_pcs(vec![target(&pc, "127.0.0.1", port)]);
    until(&seen, 10, offline);
    let fp = fingerprint(&pc.cert);
    let other = format!("{}{}", &fp[..16], "0".repeat(48));
    let _beacons = Beacons::send(ear, &pc, other, port);
    assert_eq!(during(&seen, Duration::from_secs(1)), vec![]);
}

#[test]
fn beacon_tries_that_fail_get_further_apart_until_a_nudge_or_a_new_address() {
    let (ear, port) = (free_port(), free_port());
    let pc = Identity::generate().unwrap();
    // Something else answers there, so every try fails at once.
    let _other = Server::start(&Identity::generate().unwrap(), port);
    let (link, seen) = phone(ear);
    let t = target(&pc, "127.0.0.1", port);
    link.set_pcs(vec![t.clone()]);
    until(&seen, 10, offline);
    let beacons = Beacons::of(ear, &pc, port);
    // One try, and the next only 10 s after it.
    assert_eq!(tries(&during(&seen, Duration::from_secs(8))), 1);
    assert_eq!(link.beacon_wait(&t.pc_id), Duration::from_secs(10));
    link.nudge();
    let all = during(&seen, Duration::from_secs(1));
    assert_eq!(tries(&all), 1, "{all:?}");
    // Announced from another port: back to 5 s, though not sooner than that.
    drop(beacons);
    let _moved = Beacons::of(ear, &pc, free_port());
    let all = during(&seen, Duration::from_secs(6));
    assert_eq!(tries(&all), 1, "{all:?}");
}

#[test]
fn a_session_puts_the_beacon_interval_back() {
    let (ear, port) = (free_port(), free_port());
    let pc = Identity::generate().unwrap();
    let other = Server::start(&Identity::generate().unwrap(), port);
    let (link, seen) = phone(ear);
    let t = target(&pc, "127.0.0.1", port);
    link.set_pcs(vec![t.clone()]);
    until(&seen, 10, offline);
    let beacons = Beacons::of(ear, &pc, port);
    until(
        &seen,
        3,
        |s| matches!(s, Seen::Note(n) if n.contains("try started")),
    );
    until(&seen, 3, offline);
    drop(beacons);
    assert_eq!(link.beacon_wait(&t.pc_id), Duration::from_secs(10));
    other.kill();
    let _server = Server::start(&pc, port);
    // By the clock, no beacon and no nudge.
    until(&seen, 15, online);
    assert_eq!(link.beacon_wait(&t.pc_id), Duration::from_secs(5));
}

#[test]
fn the_beacon_socket_is_open_only_while_a_pc_is_offline() {
    let (ear, port) = (free_port(), free_port());
    let pc = Identity::generate().unwrap();
    let (link, seen) = phone(ear);
    assert!(!port_taken(ear));
    link.set_pcs(vec![target(&pc, "127.0.0.1", port)]);
    // Not polled: a probe that binds the port could take it from the phone.
    std::thread::sleep(Duration::from_millis(500));
    assert!(port_taken(ear), "not listening for an offline PC");
    let _server = Server::start(&pc, port);
    link.nudge();
    until(&seen, 10, online);
    eventually("still listening with every PC online", || !port_taken(ear));
    link.set_pcs(vec![]);
    assert!(!port_taken(ear));
}

#[test]
fn discover_works_while_the_standing_socket_is_open() {
    let (ear, port) = (free_port(), free_port());
    let pc = Identity::generate().unwrap();
    let (link, _seen) = phone(ear);
    link.set_pcs(vec![target(&pc, "127.0.0.2", port)]);
    // Not polled: a probe that binds the port could take it from the phone.
    std::thread::sleep(Duration::from_millis(500));
    assert!(port_taken(ear), "not listening");
    let _beacons = Beacons::of(ear, &Identity::generate().unwrap(), port);
    let _own = Beacons::of(ear, &pc, port);
    assert_eq!(link.discover(1).len(), 2);
}

#[test]
fn a_beacon_leaves_a_live_link_alone() {
    let (ear, port) = (free_port(), free_port());
    let (pc, gone) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let server = Server::start(&pc, port);
    let (link, seen) = phone(ear);
    let live = target(&pc, "127.0.0.1", port);
    // The other PC stays offline, so the phone keeps listening.
    link.set_pcs(vec![live.clone(), target(&gone, "127.0.0.2", free_port())]);
    until(&seen, 5, online);
    let _beacons = Beacons::of(ear, &pc, free_port());
    let all = during(&seen, Duration::from_secs(2));
    assert!(
        !all.iter()
            .any(|s| matches!(s, Seen::State(id, _) if *id == live.pc_id)),
        "{all:?}"
    );
    assert_eq!(tries(&all), 0);
    assert_eq!(server.conns.try_iter().count(), 1);
}

#[test]
fn a_lost_link_is_retried_at_once() {
    let port = free_port();
    let pc = Identity::generate().unwrap();
    let server = Server::start(&pc, port);
    let (link, seen) = phone(free_port());
    link.set_pcs(vec![target(&pc, "127.0.0.1", port)]);
    until(&seen, 5, online);
    server.conns.recv().unwrap().close(0u32.into(), b"bye");
    until(&seen, 1, offline);
    until(&seen, 2, online);
}

#[test]
fn a_normal_shutdown_is_noticed_at_once() {
    let port = free_port();
    let pc = Identity::generate().unwrap();
    let server = Server::start(&pc, port);
    let (link, seen) = phone(free_port());
    link.set_pcs(vec![target(&pc, "127.0.0.1", port)]);
    until(&seen, 5, online);
    server.endpoint.close(0u32.into(), b"shutdown");
    until(&seen, 1, offline);
}

#[test]
fn a_killed_and_restarted_pc_is_online_again_within_seconds() {
    let port = free_port();
    let pc = Identity::generate().unwrap();
    let server = Server::start(&pc, port);
    let (link, seen) = phone(free_port());
    link.set_pcs(vec![target(&pc, "127.0.0.1", port)]);
    until(&seen, 5, online);
    server.kill();
    let _again = Server::start(&pc, port);
    until(&seen, 5, offline);
    until(&seen, 3, online);
}

#[test]
fn another_identity_cannot_reset_the_link() {
    let port = free_port();
    let pc = Identity::generate().unwrap();
    let server = Server::start(&pc, port);
    let (link, seen) = phone(free_port());
    link.set_pcs(vec![target(&pc, "127.0.0.1", port)]);
    until(&seen, 5, online);
    server.kill();
    let _other = Server::start(&Identity::generate().unwrap(), port);
    let all = during(&seen, Duration::from_secs(6));
    assert!(!all.iter().any(offline), "{all:?}");
}
