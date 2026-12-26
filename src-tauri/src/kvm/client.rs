use super::identity::{
    client_config, computer_id_of, peer_fingerprint, Identity, TrustStore, TrustedPeer,
};
use super::monitors::MonitorDisplay;
use super::protocol::{
    encode_delta, read_frame, read_frame_skip_unknown, write_frame, KvmPacket, TransferEvent,
    UdpMouseDelta,
};
// --- SPEC-25b ---
use super::protocol::{decode_audio_datagram, AudioDatagram};
// --- /SPEC-25b ---
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use tokio::time::timeout;

#[derive(Debug, Clone)]
pub struct PeerInfo {
    pub computer_id: String,
    pub name: String,
    pub monitors: Vec<MonitorDisplay>,
}

pub struct KvmClientHandle {
    pub target_addr: String,
    pub peer_id: String,
    pub peer_name: String,
    pub peer_monitors: Vec<MonitorDisplay>,
    pub is_connected: Arc<AtomicBool>,
    /// Set when the other PC ended the session on purpose, not when the link broke.
    pub unlinked_by_peer: Arc<AtomicBool>,
    pub send_packet_tx: mpsc::Sender<KvmPacket>,
    pub incoming_tx: broadcast::Sender<KvmPacket>,
    pub transfer_tx: broadcast::Sender<TransferEvent>,
    // --- SPEC-25b ---
    pub audio_tx: broadcast::Sender<AudioDatagram>,
    // --- /SPEC-25b ---
    pub conn: quinn::Connection,
    pub delta_seq: Arc<AtomicU32>,
    endpoint: quinn::Endpoint,
}

pub fn send_delta(conn: &quinn::Connection, d: &UdpMouseDelta) {
    let _ = conn.send_datagram(bytes::Bytes::copy_from_slice(&encode_delta(d)));
}

/// What the dialler is told when the other PC turns it away. It must not read as "not paired",
/// which would stop the automatic link from trying again.
pub(crate) const PEER_BUSY: &str = "That PC is linked with another PC. Unlink it there first.";

fn turned_away(conn: &quinn::Connection) -> bool {
    matches!(
        conn.close_reason(),
        Some(quinn::ConnectionError::ApplicationClosed(close))
            if close.error_code == super::server::BUSY_CODE.into()
                && close.reason[..] == *super::server::BUSY_REASON
    )
}

/// Connect, present our certificate, and complete the `Pair`/`PairAck` exchange.
/// `pin = Some(..)` pairs (and pins the server fingerprint); `None` requires a
/// previously paired peer whose fingerprint must still match.
#[allow(clippy::too_many_arguments)] // Protocol handshake takes explicit connection and identity parameters.
pub async fn handshake(
    ip: &str,
    port: u16,
    local_id: String,
    local_name: String,
    local_monitors: Vec<MonitorDisplay>,
    pin: Option<String>,
    identity: &Identity,
    trust: &TrustStore,
) -> Result<
    (
        quinn::Endpoint,
        quinn::Connection,
        quinn::SendStream,
        quinn::RecvStream,
        PeerInfo,
    ),
    String,
> {
    let addr: SocketAddr = format!("{ip}:{port}")
        .parse()
        .map_err(|e| format!("Invalid peer address: {e}"))?;
    let mut endpoint =
        quinn::Endpoint::client((super::server::BIND_IP, 0).into()).map_err(|e| e.to_string())?;
    endpoint.set_default_client_config(client_config(identity)?);

    let connecting = endpoint
        .connect(addr, "anyleap-kvm")
        .map_err(|e| e.to_string())?;
    let conn = timeout(Duration::from_secs(5), connecting)
        .await
        .map_err(|_| format!("Connection to {addr} timed out"))?
        .map_err(|e| format!("Failed to connect to peer at {addr}: {e}"))?;

    let fp = peer_fingerprint(&conn).ok_or("Peer presented no certificate")?;
    let known = trust.by_fingerprint(&fp);
    if pin.is_none() && known.is_none() {
        if trust.by_address(ip).is_some() {
            conn.close(4u32.into(), b"identity changed");
            return Err("Peer identity changed — re-pair".into());
        }
        conn.close(4u32.into(), b"not paired");
        return Err("Peer not paired — enter its PIN first".into());
    }

    let lost = |e: String| {
        if turned_away(&conn) {
            PEER_BUSY.to_string()
        } else {
            e
        }
    };
    let (mut send, mut recv) = conn.open_bi().await.map_err(|e| lost(e.to_string()))?;
    let hello = KvmPacket::Pair {
        computer_id: local_id,
        name: local_name,
        pin: pin.clone().unwrap_or_default(),
        monitors: local_monitors,
    };
    write_frame(&mut send, &hello)
        .await
        .map_err(|e| lost(e.to_string()))?;
    let ack = timeout(
        Duration::from_secs(10),
        read_frame::<_, KvmPacket>(&mut recv),
    )
    .await;
    match ack {
        Ok(Ok(Some(KvmPacket::PairAck {
            accepted: true,
            name,
            monitors,
            ..
        }))) => {
            let computer_id = computer_id_of(&fp);
            if pin.is_some() || known.is_some() {
                trust.add(TrustedPeer {
                    computer_id: computer_id.clone(),
                    name: name.clone(),
                    fingerprint: fp,
                    address: ip.to_string(),
                });
            }
            Ok((
                endpoint,
                conn,
                send,
                recv,
                PeerInfo {
                    computer_id,
                    name,
                    monitors,
                },
            ))
        }
        Ok(Ok(Some(KvmPacket::PairAck { .. }))) => {
            if pin.is_none() {
                Err("Peer not paired — enter its PIN first".into())
            } else {
                Err("Incorrect PIN".into())
            }
        }
        _ => Err(lost("Peer closed the connection during pairing".into())),
    }
}

impl KvmClientHandle {
    #[allow(clippy::too_many_arguments)] // Public entry point forwards explicit session and trust parameters.
    pub async fn connect(
        ip: &str,
        port: u16,
        local_id: String,
        local_name: String,
        local_monitors: Vec<MonitorDisplay>,
        pin: Option<String>,
        identity: &Identity,
        trust: &TrustStore,
        download_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let (endpoint, conn, mut send, mut recv, peer_info) = handshake(
            ip,
            port,
            local_id,
            local_name,
            local_monitors,
            pin,
            identity,
            trust,
        )
        .await?;

        let (send_packet_tx, mut send_packet_rx) = mpsc::channel::<KvmPacket>(512);
        let (incoming_tx, _) = broadcast::channel::<KvmPacket>(512);
        let (transfer_tx, _) = broadcast::channel::<TransferEvent>(64);
        // --- SPEC-25b ---
        let (audio_tx, _) = broadcast::channel::<AudioDatagram>(256);
        // --- /SPEC-25b ---
        let is_connected = Arc::new(AtomicBool::new(true));

        let out_connected = Arc::clone(&is_connected);
        tokio::spawn(async move {
            while let Some(packet) = send_packet_rx.recv().await {
                if write_frame(&mut send, &packet).await.is_err() {
                    out_connected.store(false, Ordering::Relaxed);
                    break;
                }
            }
        });

        let unlinked_by_peer = Arc::new(AtomicBool::new(false));
        let (in_tx, in_connected, in_xfer_tx, in_conn_id) = (
            incoming_tx.clone(),
            Arc::clone(&is_connected),
            transfer_tx.clone(),
            conn.stable_id(),
        );
        let (in_unlinked, in_conn) = (Arc::clone(&unlinked_by_peer), conn.clone());
        tokio::spawn(async move {
            while let Ok(Some(packet)) = read_frame_skip_unknown::<_, KvmPacket>(&mut recv).await {
                if let KvmPacket::TransferCancel { ref id } = packet {
                    super::debug_log::note(|| format!("TRANSFER_CANCEL_RECV id={id}"));
                    if let Some(meta) =
                        super::files::global_cancel_registry().cancel_for_conn(in_conn_id, id)
                    {
                        let _ = in_xfer_tx.send(TransferEvent::Cancelled {
                            id: meta.id,
                            kind: meta.kind,
                            name: meta.name,
                            size_bytes: meta.size_bytes,
                        });
                    }
                    super::open_on_linked::cancel_pending_open(id);
                }
                if matches!(packet, KvmPacket::SessionDisconnect) {
                    in_unlinked.store(true, Ordering::Relaxed);
                }
                let _ = in_tx.send(packet);
            }
            if super::server::closed_as_unlink(in_conn.close_reason()) {
                in_unlinked.store(true, Ordering::Relaxed);
            }
            in_connected.store(false, Ordering::Relaxed);
            let _ = in_tx.send(KvmPacket::SessionDisconnect);
        });

        let (uni_conn, tx) = (conn.clone(), transfer_tx.clone());
        tokio::spawn(async move {
            let conn_id = uni_conn.stable_id();
            while let Ok(mut s) = uni_conn.accept_uni().await {
                let (tx, dir) = (tx.clone(), download_dir.clone());
                tokio::spawn(async move {
                    match super::files::receive_with_events_for_conn(
                        &mut s,
                        dir.as_deref(),
                        Some(&tx),
                        conn_id,
                    )
                    .await
                    {
                        Ok(ev) => {
                            let _ = tx.send(ev);
                        }
                        Err(e) if e == super::files::TRANSFER_CANCELLED_ERR => {
                            let _ = s.stop(super::files::quic_cancel_varint());
                        }
                        Err(e) => {
                            super::debug_log::note(|| {
                                format!(
                                    "STAGING_FAIL side=client err={}",
                                    super::debug_log::redact_paths_in_text(&e)
                                )
                            });
                            eprintln!("[KVM-Client] transfer rejected: {e}");
                        }
                    }
                });
            }
        });

        // --- SPEC-25b ---
        let (dg_conn, a_tx) = (conn.clone(), audio_tx.clone());
        tokio::spawn(async move {
            while let Ok(dg) = dg_conn.read_datagram().await {
                if let Some(audio_dg) = decode_audio_datagram(&dg) {
                    let _ = a_tx.send(audio_dg);
                }
            }
        });
        // --- /SPEC-25b ---

        Ok(Self {
            target_addr: ip.to_string(),
            peer_id: peer_info.computer_id,
            peer_name: peer_info.name,
            peer_monitors: peer_info.monitors,
            is_connected,
            unlinked_by_peer,
            send_packet_tx,
            incoming_tx,
            transfer_tx,
            // --- SPEC-25b ---
            audio_tx,
            // --- /SPEC-25b ---
            conn,
            delta_seq: Arc::new(AtomicU32::new(0)),
            endpoint,
        })
    }

    pub fn endpoint(&self) -> quinn::Endpoint {
        self.endpoint.clone()
    }

    pub async fn send_packet(&self, packet: KvmPacket) -> Result<(), String> {
        self.send_packet_tx
            .send(packet)
            .await
            .map_err(|e| format!("Send failed: {e}"))
    }

    pub fn send_mouse_delta(&self, dx: i32, dy: i32) {
        let seq = self.delta_seq.fetch_add(1, Ordering::Relaxed);
        send_delta(&self.conn, &UdpMouseDelta { dx, dy, seq });
    }
}
