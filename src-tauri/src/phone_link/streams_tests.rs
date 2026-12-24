//! The hook for the streams a phone opens, over the real server on loopback.
use super::pairing::PairingWindow;
use super::server::LinkServer;
use super::store::{LinkIdentity, PhoneTrustStore};
use super::streams::{PhoneStream, StreamHook};
use anyleap_proto::framing::{read_frame, write_frame};
use anyleap_proto::phone::{PairingProof, PhoneMsg};
use anyleap_proto::tls::{client_config, fingerprint, Identity};
use anyleap_proto::transfer::{self, FromPhone, TransferAnswer};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(700);

pub(super) struct Rig {
    pub(super) server: Arc<LinkServer>,
    pub(super) window: Arc<PairingWindow>,
    pub(super) dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) async fn rig() -> Rig {
    let dir = std::env::temp_dir().join(format!("anyleap-streams-{}", uuid::Uuid::new_v4()));
    let window = Arc::new(PairingWindow::default());
    let server = LinkServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::new(LinkIdentity::load_or_create(&dir).unwrap()),
        Arc::new(PhoneTrustStore::load(&dir)),
        window.clone(),
    )
    .await
    .unwrap();
    Rig {
        server,
        window,
        dir,
    }
}

pub(super) struct Phone {
    _endpoint: quinn::Endpoint,
    pub(super) conn: quinn::Connection,
    pub(super) control: (quinn::SendStream, quinn::RecvStream),
    pub(super) device_id: String,
}

/// A phone that speaks `proto`, welcomed through a QR token.
pub(super) async fn phone(rig: &Rig, proto: u32) -> Phone {
    let id = Identity::generate().unwrap();
    let device_id = fingerprint(&id.cert)[..16].to_string();
    let (_, token, _) = rig.window.open();
    let endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    let conn = timeout(
        WAIT,
        endpoint
            .connect_with(
                client_config(&id).unwrap(),
                ([127, 0, 0, 1], rig.server.local_port()).into(),
                "anyleap-phone",
            )
            .unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let hello = PhoneMsg::Hello {
        proto,
        device_id: device_id.clone(),
        name: "Stand-in".into(),
        proof: Some(PairingProof::QrToken { token }),
        app: None,
    };
    write_frame(&mut send, &hello).await.unwrap();
    let reply = timeout(WAIT, read_frame::<_, PhoneMsg>(&mut recv))
        .await
        .unwrap()
        .ok()
        .flatten();
    assert!(matches!(reply, Some(PhoneMsg::Welcome { .. })));
    Phone {
        _endpoint: endpoint,
        conn,
        control: (send, recv),
        device_id,
    }
}

fn text() -> FromPhone {
    FromPhone::Text {
        text: "made-up".into(),
        sensitive: false,
    }
}

/// Opens a stream and writes `head` on it.
pub(super) async fn open(
    phone: &Phone,
    head: &FromPhone,
) -> (quinn::SendStream, quinn::RecvStream) {
    let (mut send, recv) = phone.conn.open_bi().await.unwrap();
    write_frame(&mut send, head).await.unwrap();
    (send, recv)
}

fn collector(hook: &StreamHook) -> mpsc::UnboundedReceiver<PhoneStream> {
    let (tx, rx) = mpsc::unbounded_channel();
    hook.set(Arc::new(move |stream| {
        let _ = tx.send(stream);
    }));
    rx
}

#[tokio::test]
async fn a_stream_is_refused_while_no_handler_is_set() {
    let rig = rig().await;
    let phone = phone(&rig, 7).await;
    let (_send, mut recv) = open(&phone, &text()).await;
    let answer = timeout(WAIT, transfer::read_answer(&mut recv))
        .await
        .unwrap();
    assert_eq!(answer, Some(TransferAnswer::NotAllowed));
}

#[tokio::test]
async fn a_stream_reaches_the_handler_with_its_head_and_the_device() {
    let rig = rig().await;
    let hook = StreamHook::default();
    rig.server.use_stream_hook(hook.clone());
    let mut seen = collector(&hook);
    let phone = phone(&rig, 7).await;
    let _stream = open(&phone, &text()).await;
    let mut got = timeout(WAIT, seen.recv()).await.unwrap().unwrap();
    assert_eq!(got.device_id, phone.device_id);
    assert_eq!(got.head, text());
    // The handler can answer on the same stream.
    transfer::conclude(
        &mut got.send,
        &anyleap_proto::transfer::TransferState::Saved,
    )
    .await;
    let (_s, mut recv) = _stream;
    let answer = timeout(WAIT, transfer::read_answer(&mut recv))
        .await
        .unwrap();
    assert_eq!(answer, Some(TransferAnswer::Saved));
}

#[tokio::test]
async fn a_handler_set_after_the_server_started_is_used_by_phones_already_connected() {
    let rig = rig().await;
    let hook = StreamHook::default();
    rig.server.use_stream_hook(hook.clone());
    let phone = phone(&rig, 7).await;
    let mut seen = collector(&hook);
    let _stream = open(&phone, &text()).await;
    assert!(timeout(WAIT, seen.recv()).await.unwrap().is_some());
}

#[tokio::test]
async fn a_phone_below_the_transfer_version_gets_no_acceptor() {
    let rig = rig().await;
    let hook = StreamHook::default();
    rig.server.use_stream_hook(hook.clone());
    let mut seen = collector(&hook);
    let phone = phone(&rig, 6).await;
    let (_send, mut recv) = open(&phone, &text()).await;
    assert!(timeout(QUIET, seen.recv()).await.is_err());
    assert!(timeout(QUIET, transfer::read_answer(&mut recv))
        .await
        .is_err());
}

#[tokio::test]
async fn the_ninth_stream_waits_for_a_free_slot() {
    let rig = rig().await;
    let hook = StreamHook::default();
    rig.server.use_stream_hook(hook.clone());
    let mut seen = collector(&hook);
    let phone = phone(&rig, 7).await;
    let mut open_streams = Vec::new();
    for _ in 0..9 {
        open_streams.push(open(&phone, &text()).await);
    }
    let mut held = Vec::new();
    for _ in 0..8 {
        held.push(timeout(WAIT, seen.recv()).await.unwrap().unwrap());
    }
    assert!(timeout(QUIET, seen.recv()).await.is_err());
    // The PC's own streams share the eight: none is left for it either.
    let slots = rig.server.slots(&phone.device_id).unwrap();
    assert!(timeout(Duration::from_millis(200), slots.take())
        .await
        .is_err());
    drop(held.remove(0));
    assert!(timeout(WAIT, seen.recv()).await.unwrap().is_some());
}

#[tokio::test]
async fn a_bad_head_ends_that_stream_only() {
    let rig = rig().await;
    let hook = StreamHook::default();
    rig.server.use_stream_hook(hook.clone());
    let mut seen = collector(&hook);
    let phone = phone(&rig, 7).await;
    let (mut bad, mut bad_recv) = phone.conn.open_bi().await.unwrap();
    // A frame that is not a head.
    write_frame(&mut bad, &serde_json::json!({ "nonsense": 1 }))
        .await
        .unwrap();
    assert!(timeout(WAIT, bad_recv.read_to_end(usize::MAX))
        .await
        .unwrap()
        .is_err());
    assert!(timeout(QUIET, seen.recv()).await.is_err());
    let _good = open(&phone, &text()).await;
    assert!(timeout(WAIT, seen.recv()).await.unwrap().is_some());
}
