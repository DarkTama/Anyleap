//! Silence watch: while the pointer is on the other PC, a peer that stops answering is noticed
//! long before the QUIC idle timeout.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Each tick sends one probe and looks for anything received since the last one. Counting
/// ticks, not elapsed time, keeps a stalled or sleeping PC from releasing on wake-up: however
/// long the gap, it is one tick.
pub const TICK: Duration = Duration::from_millis(250);
/// 1.5 s without a single datagram.
pub const SILENT_TICKS: u32 = 6;
/// The controlled PC waits longer (3 s), so it never lets go while the controlling PC still
/// believes its cursor is over here.
pub const LINKED_SILENT_TICKS: u32 = 2 * SILENT_TICKS;
/// Ack-eliciting and ignored by every peer version: not a mouse delta (12 bytes) and not
/// audio. Long enough that a restarted peer can answer it with a stateless reset.
const PROBE: &[u8] = &[0; 40];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    WentSilent,
    Answered,
}

pub struct SilenceWatch {
    limit: u32,
    /// Datagrams received at the last look, while the pointer is remote or the peer silent.
    baseline: Option<u64>,
    quiet: u32,
    silent: bool,
}

impl Default for SilenceWatch {
    fn default() -> Self {
        Self::new(SILENT_TICKS)
    }
}

impl SilenceWatch {
    pub fn new(limit: u32) -> Self {
        Self {
            limit,
            baseline: None,
            quiet: 0,
            silent: false,
        }
    }

    pub fn tick(&mut self, remote: bool, received: u64) -> Option<Change> {
        if !remote && !self.silent {
            self.baseline = None;
            return None;
        }
        if self.baseline != Some(received) {
            let heard = self.baseline.replace(received).is_some();
            self.quiet = 0;
            if heard && std::mem::take(&mut self.silent) {
                return Some(Change::Answered);
            }
            return None;
        }
        self.quiet += 1;
        if !self.silent && self.quiet >= self.limit {
            self.silent = true;
            return Some(Change::WentSilent);
        }
        None
    }

    pub fn must_probe(&self, remote: bool) -> bool {
        remote || self.silent
    }
}

/// Watches `conn` until it closes or `running` turns false.
pub async fn watch(
    conn: quinn::Connection,
    running: Arc<AtomicBool>,
    limit: u32,
    remote: impl Fn() -> bool,
    on_change: impl Fn(Change),
) {
    let mut state = SilenceWatch::new(limit);
    let mut ticks = tokio::time::interval(TICK);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while running.load(Ordering::Relaxed) && conn.close_reason().is_none() {
        ticks.tick().await;
        let remote = remote();
        if let Some(change) = state.tick(remote, conn.stats().udp_rx.datagrams) {
            on_change(change);
        }
        if state.must_probe(remote) {
            let _ = conn.send_datagram(bytes::Bytes::from_static(PROBE));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(w: &mut SilenceWatch, remote: bool, rx: u64, ticks: u32) -> Vec<Change> {
        (0..ticks).filter_map(|_| w.tick(remote, rx)).collect()
    }

    #[test]
    fn silent_only_after_the_full_window_while_remote() {
        let mut w = SilenceWatch::default();
        // The first tick only takes the baseline.
        assert_eq!(run(&mut w, true, 7, SILENT_TICKS), []);
        assert_eq!(run(&mut w, true, 7, 1), [Change::WentSilent]);
        assert_eq!(run(&mut w, true, 7, 20), [], "reported once");
    }

    #[test]
    fn a_probe_is_neither_movement_nor_audio_to_any_peer() {
        assert!(crate::kvm::protocol::decode_delta(PROBE).is_none());
        assert!(crate::kvm::protocol::decode_audio_datagram(PROBE).is_none());
    }

    #[test]
    fn nothing_happens_while_the_pointer_is_here() {
        let mut w = SilenceWatch::default();
        assert_eq!(run(&mut w, false, 7, 100), []);
        assert!(!w.must_probe(false));
        // Entering starts a fresh window, however long the peer was quiet before.
        assert_eq!(run(&mut w, true, 7, SILENT_TICKS), []);
    }

    #[test]
    fn acknowledgements_that_keep_coming_never_release() {
        let mut w = SilenceWatch::default();
        for rx in 0..50 {
            assert_eq!(run(&mut w, true, rx, SILENT_TICKS - 1), []);
        }
    }

    #[test]
    fn the_answer_is_reported_even_after_the_release() {
        let mut w = SilenceWatch::default();
        run(&mut w, true, 7, SILENT_TICKS + 1);
        assert!(w.must_probe(false), "keep asking until it answers");
        assert_eq!(run(&mut w, false, 7, 10), []);
        assert_eq!(run(&mut w, false, 8, 1), [Change::Answered]);
        assert!(!w.must_probe(false));
    }

    use crate::kvm::client::KvmClientHandle;
    use crate::kvm::identity::{server_endpoint, Identity, TrustStore};
    use crate::kvm::monitors::MonitorDisplay;
    use crate::kvm::protocol::KvmPacket;
    use crate::kvm::server::{start_kvm_server, KvmServerHandle};
    use crate::test_dir::TempDir;
    use std::sync::atomic::AtomicU32;
    use tokio::net::UdpSocket;

    fn mons() -> Vec<MonitorDisplay> {
        Vec::new()
    }

    /// A UDP path to the server that can lose everything, like a pulled cable.
    async fn relay(server: u16, cut: Arc<AtomicBool>) -> u16 {
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let back = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        back.connect(("127.0.0.1", server)).await.unwrap();
        let port = front.local_addr().unwrap().port();
        let client = Arc::new(std::sync::Mutex::new(None));
        let (f, b, c, seen) = (front.clone(), back.clone(), cut.clone(), client.clone());
        tokio::spawn(async move {
            let mut buf = vec![0; 65536];
            while let Ok((n, from)) = f.recv_from(&mut buf).await {
                *seen.lock().unwrap() = Some(from);
                if !c.load(Ordering::Relaxed) {
                    let _ = b.send(&buf[..n]).await;
                }
            }
        });
        tokio::spawn(async move {
            let mut buf = vec![0; 65536];
            while let Ok(n) = back.recv(&mut buf).await {
                let to = *client.lock().unwrap();
                if let Some(to) = to.filter(|_| !cut.load(Ordering::Relaxed)) {
                    let _ = front.send_to(&buf[..n], to).await;
                }
            }
        });
        port
    }

    struct Link {
        server: KvmServerHandle,
        client: KvmClientHandle,
        cut: Arc<AtomicBool>,
        silent: Arc<AtomicU32>,
        answered: Arc<AtomicU32>,
        _dir: TempDir,
    }

    async fn watched_link(tag: &str) -> Link {
        let dir = TempDir::new(&format!("anyleap-watch-{tag}"));
        let srv_id = Identity::load_or_create(&dir.path().join("srv")).unwrap();
        let cli_id = Identity::load_or_create(&dir.path().join("cli")).unwrap();
        let server = start_kvm_server(
            0,
            &srv_id,
            Arc::new(TrustStore::load(None)),
            "srv".into(),
            "Server".into(),
            Arc::new(mons),
            Some(dir.path().join("dl")),
        )
        .await
        .unwrap();
        let cut = Arc::new(AtomicBool::new(false));
        let port = relay(server.port, cut.clone()).await;
        let client = KvmClientHandle::connect(
            "127.0.0.1",
            port,
            "cli".into(),
            "Client".into(),
            mons(),
            Some(server.pin()),
            &cli_id,
            &TrustStore::load(None),
            Some(dir.path().join("cli-dl")),
        )
        .await
        .unwrap();
        let (silent, answered) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (s, a) = (silent.clone(), answered.clone());
        tokio::spawn(watch(
            client.conn.clone(),
            client.is_connected.clone(),
            SILENT_TICKS,
            || true,
            move |change| {
                match change {
                    Change::WentSilent => &s,
                    Change::Answered => &a,
                }
                .fetch_add(1, Ordering::Relaxed);
            },
        ));
        Link {
            server,
            client,
            cut,
            silent,
            answered,
            _dir: dir,
        }
    }

    async fn wait_for(counter: &AtomicU32, limit: Duration) -> bool {
        tokio::time::timeout(limit, async {
            while counter.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .is_ok()
    }

    #[tokio::test]
    async fn a_peer_that_goes_quiet_is_reported_within_two_seconds_and_again_when_back() {
        let link = watched_link("quiet").await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        link.cut.store(true, Ordering::Relaxed);
        assert!(wait_for(&link.silent, Duration::from_secs(2)).await);
        assert!(link.client.conn.close_reason().is_none(), "the link stays");
        link.cut.store(false, Ordering::Relaxed);
        assert!(wait_for(&link.answered, Duration::from_secs(5)).await);
        assert_eq!(link.silent.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn an_idle_peer_that_is_alive_is_left_alone() {
        let link = watched_link("idle").await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(link.silent.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_restarted_server_ends_the_old_link_at_once() {
        let dir = TempDir::new("anyleap-watch-reset");
        let srv_id = Identity::load_or_create(&dir.path().join("srv")).unwrap();
        let cli_id = Identity::load_or_create(&dir.path().join("cli")).unwrap();
        // A raw endpoint on its own runtime, so that it can be killed without a goodbye.
        let (port_tx, port_rx) = std::sync::mpsc::channel();
        let (kill_tx, kill_rx) = tokio::sync::oneshot::channel::<()>();
        let id = Identity::load_or_create(&dir.path().join("srv")).unwrap();
        let killed = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let ep = server_endpoint(&id, "127.0.0.1:0".parse().unwrap()).unwrap();
                port_tx.send(ep.local_addr().unwrap().port()).unwrap();
                let conn = ep.accept().await.unwrap().await.unwrap();
                let _ = kill_rx.await;
                drop(conn);
            });
        });
        let port = port_rx.recv().unwrap();
        let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        ep.set_default_client_config(crate::kvm::identity::client_config(&cli_id).unwrap());
        let conn = ep
            .connect(([127, 0, 0, 1], port).into(), "anyleap-kvm")
            .unwrap()
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        // Dropping the runtime takes the socket with it: nothing is said to the client.
        kill_tx.send(()).unwrap();
        killed.join().unwrap();
        let _again = server_endpoint(&srv_id, ([127, 0, 0, 1], port).into()).unwrap();
        conn.send_datagram(bytes::Bytes::from_static(PROBE))
            .unwrap();
        let end = tokio::time::timeout(Duration::from_secs(1), conn.closed()).await;
        assert!(matches!(end, Ok(quinn::ConnectionError::Reset)), "{end:?}");
    }

    async fn released(
        mut rx: tokio::sync::broadcast::Receiver<KvmPacket>,
        limit: Duration,
    ) -> bool {
        tokio::time::timeout(limit, async {
            while !matches!(rx.recv().await, Ok(KvmPacket::ReleaseAll)) {}
        })
        .await
        .is_ok()
    }

    #[tokio::test]
    async fn the_linked_pc_releases_when_the_controlling_pc_goes_quiet() {
        let link = watched_link("linked").await;
        let incoming = link.server.incoming_tx.subscribe();
        let enter = KvmPacket::CursorEnter {
            edge: "left".into(),
            relative_y: 0.5,
            dwell_ms: 0,
            deadzone_px: 0,
            target_monitor: None,
            along_px: None,
        };
        link.client.send_packet(enter).await.unwrap();
        let idle = released(incoming.resubscribe(), Duration::from_secs(5));
        assert!(!idle.await, "alive and idle");
        let quiet = released(incoming.resubscribe(), Duration::from_secs(5));
        link.cut.store(true, Ordering::Relaxed);
        assert!(quiet.await);
    }
}
