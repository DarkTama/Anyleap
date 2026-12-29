//! The camera over the real server on loopback (SPEC-42): a raw stand-in phone answers the
//! PC's requests.
use super::server::{VideoRefusal, VideoStream, CAMERA_TAP_WAIT};
use super::streams_tests::{phone, rig, Phone, Rig};
use anyleap_proto::framing::write_frame;
use anyleap_proto::transfer::{self, FromPc, TransferAnswer};
use anyleap_proto::video::{CameraWant, CAMERA_PROTO};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

pub(super) const WAIT: Duration = Duration::from_secs(5);

pub(super) fn want() -> CameraWant {
    CameraWant {
        camera_id: None,
        facing: "back".into(),
        width: 1280,
        height: 720,
        fps: 30,
        bit_rate: None,
        torch: false,
    }
}

/// The next stream the PC opens on this phone, its head read.
pub(super) async fn asked(phone: &Phone) -> (FromPc, quinn::SendStream, quinn::RecvStream) {
    let (send, mut recv) = timeout(WAIT, phone.conn.accept_bi())
        .await
        .expect("the PC opens a stream")
        .unwrap();
    let head = timeout(WAIT, transfer::read_head::<FromPc>(&mut recv))
        .await
        .unwrap()
        .unwrap();
    (head, send, recv)
}

pub(super) fn video() -> TransferAnswer {
    TransferAnswer::Bytes {
        size: None,
        mime: "video/h264".into(),
    }
}

fn open(rig: &Rig, device_id: &str) -> tokio::task::JoinHandle<Result<VideoStream, VideoRefusal>> {
    let (server, id) = (Arc::clone(&rig.server), device_id.to_string());
    tokio::spawn(async move { server.open_camera(&id, want(), false).await })
}

/// What the PC makes of this answer of the phone.
async fn refused_with(answer: TransferAnswer) -> VideoRefusal {
    let rig = rig().await;
    let phone = phone(&rig, CAMERA_PROTO).await;
    let opening = open(&rig, &phone.device_id);
    let (_, mut send, _recv) = asked(&phone).await;
    write_frame(&mut send, &answer).await.unwrap();
    let _ = send.finish();
    timeout(WAIT, opening)
        .await
        .unwrap()
        .unwrap()
        .err()
        .expect("refused")
}

#[tokio::test]
async fn a_tap_opens_the_stream_and_the_pcs_half_stays_open() {
    let rig = rig().await;
    let phone = phone(&rig, CAMERA_PROTO).await;
    let opening = open(&rig, &phone.device_id);
    let (head, mut send, mut recv) = asked(&phone).await;
    assert_eq!(
        head,
        FromPc::Camera {
            want: want(),
            retry: false
        }
    );
    write_frame(&mut send, &video()).await.unwrap();
    let mut camera = timeout(WAIT, opening).await.unwrap().unwrap().ok().unwrap();
    camera.send.write_all(&7u64.to_be_bytes()).await.unwrap();
    let mut receipt = [0u8; 8];
    timeout(WAIT, recv.read_exact(&mut receipt))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(u64::from_be_bytes(receipt), 7);
}

#[tokio::test]
async fn a_lowered_frame_rate_is_read_from_the_answer() {
    for (mime, rate) in [
        ("video/h264", None),
        ("video/h264;fps=30", Some(30)),
        ("video/h264;fps=60", None),
        ("video/h264;fps=x", None),
    ] {
        let rig = rig().await;
        let phone = phone(&rig, CAMERA_PROTO).await;
        let opening = open(&rig, &phone.device_id);
        let (_, mut send, _recv) = asked(&phone).await;
        let answer = TransferAnswer::Bytes {
            size: None,
            mime: mime.into(),
        };
        write_frame(&mut send, &answer).await.unwrap();
        let camera = timeout(WAIT, opening).await.unwrap().unwrap().ok().unwrap();
        assert_eq!(camera.lowered_fps, rate, "{mime}");
    }
}

#[tokio::test]
async fn a_declined_camera_is_declined() {
    assert_eq!(
        refused_with(TransferAnswer::NotAllowed).await,
        VideoRefusal::Declined
    );
}

#[tokio::test]
async fn a_camera_in_use_is_busy() {
    assert_eq!(refused_with(TransferAnswer::Busy).await, VideoRefusal::Busy);
}

#[tokio::test]
async fn any_other_answer_is_failed() {
    assert_eq!(
        refused_with(TransferAnswer::Failed).await,
        VideoRefusal::Failed
    );
}

#[tokio::test]
async fn an_older_companion_is_sent_nothing() {
    let rig = rig().await;
    let phone = phone(&rig, CAMERA_PROTO - 1).await;
    let got = rig
        .server
        .open_camera(&phone.device_id, want(), false)
        .await;
    assert_eq!(got.err(), Some(VideoRefusal::TooOld));
    assert!(timeout(Duration::from_millis(500), phone.conn.accept_bi())
        .await
        .is_err());
}

#[tokio::test]
async fn a_phone_that_is_not_there_is_offline() {
    let rig = rig().await;
    let got = rig.server.open_camera("nobody", want(), false).await;
    assert_eq!(got.err(), Some(VideoRefusal::Offline));
}

#[tokio::test]
async fn a_link_lost_while_waiting_is_offline() {
    let rig = rig().await;
    let phone = phone(&rig, CAMERA_PROTO).await;
    let opening = open(&rig, &phone.device_id);
    let (_, _send, _recv) = asked(&phone).await;
    phone.conn.close(0u32.into(), b"gone");
    let got = timeout(WAIT, opening).await.unwrap().unwrap();
    assert_eq!(got.err(), Some(VideoRefusal::Offline));
}

#[tokio::test]
async fn nobody_tapping_ends_the_wait_and_the_phone_learns_it() {
    assert_eq!(CAMERA_TAP_WAIT, Duration::from_secs(60));
    let rig = rig().await;
    let phone = phone(&rig, CAMERA_PROTO).await;
    let (server, id) = (Arc::clone(&rig.server), phone.device_id.clone());
    let opening = tokio::spawn(async move {
        let wait = Duration::from_millis(400);
        server.open_camera_within(&id, want(), false, wait).await
    });
    let (_, send, _recv) = asked(&phone).await;
    let got = timeout(WAIT, opening).await.unwrap().unwrap();
    assert_eq!(got.err(), Some(VideoRefusal::NobodyTapped));
    // This takes the notification away.
    timeout(WAIT, send.stopped()).await.unwrap().unwrap();
}

#[tokio::test]
async fn giving_up_while_waiting_stops_the_stream_at_the_phone() {
    let rig = rig().await;
    let phone = phone(&rig, CAMERA_PROTO).await;
    let opening = open(&rig, &phone.device_id);
    let (_, send, _recv) = asked(&phone).await;
    opening.abort();
    let stopped = timeout(WAIT, send.stopped()).await.unwrap().unwrap();
    assert!(stopped.is_some(), "the phone is told");
}

#[tokio::test]
async fn the_cameras_of_a_phone_are_listed() {
    let rig = rig().await;
    let phone = phone(&rig, CAMERA_PROTO).await;
    let (server, id) = (Arc::clone(&rig.server), phone.device_id.clone());
    let listing = tokio::spawn(async move { server.camera_list(&id).await });
    let (head, mut send, _recv) = asked(&phone).await;
    assert_eq!(head, FromPc::Cameras {});
    let json = br#"[{"id":"0","facing":"back","sizes":["1280x720"],"fps":[30],"torch":true}]"#;
    write_frame(
        &mut send,
        &TransferAnswer::Bytes {
            size: Some(json.len() as u64),
            mime: "application/json".into(),
        },
    )
    .await
    .unwrap();
    send.write_all(json).await.unwrap();
    send.finish().unwrap();
    let got = timeout(WAIT, listing).await.unwrap().unwrap().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].sizes, ["1280x720"]);
}

#[tokio::test]
async fn stop_tells_the_phone_and_a_silent_phone_costs_one_second() {
    let rig = rig().await;
    let phone = phone(&rig, CAMERA_PROTO).await;
    let (server, id) = (Arc::clone(&rig.server), phone.device_id.clone());
    let ending = tokio::spawn(async move { server.end_camera(&id).await });
    let (head, _send, _recv) = asked(&phone).await;
    assert_eq!(head, FromPc::CameraEnd {});
    timeout(Duration::from_secs(2), ending)
        .await
        .unwrap()
        .unwrap();
}

#[cfg(windows)]
mod stream {
    use super::*;
    use crate::vcam::link_stream::{LinkCameraSession, LinkRead};
    use crate::vcam::LinkEnd;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    use tokio::runtime::Handle;

    /// One packet as the phone sends it.
    fn packet(config: bool, pts_us: u64, payload: &[u8]) -> Vec<u8> {
        let flags = if config { 1u64 << 62 } else { 0 };
        let mut out = (pts_us | flags).to_be_bytes().to_vec();
        out.extend((payload.len() as u32).to_be_bytes());
        out.extend(payload);
        out
    }

    fn connect(
        rig: &Rig,
        device_id: &str,
        cancel: Arc<AtomicBool>,
    ) -> tokio::task::JoinHandle<Result<Option<LinkCameraSession>, LinkEnd>> {
        let (server, id) = (Arc::clone(&rig.server), device_id.to_string());
        let handle = Handle::current();
        tokio::task::spawn_blocking(move || {
            let cancelled = || cancel.load(Ordering::Acquire);
            LinkCameraSession::connect(&handle, server, &id, want(), false, &cancelled)
        })
    }

    struct Streaming {
        session: LinkCameraSession,
        send: quinn::SendStream,
        recv: quinn::RecvStream,
        _phone: Phone,
        _rig: Rig,
    }

    async fn streaming() -> Streaming {
        let rig = rig().await;
        let phone = phone(&rig, CAMERA_PROTO).await;
        let connecting = connect(&rig, &phone.device_id, Arc::default());
        let (_, mut send, recv) = asked(&phone).await;
        write_frame(&mut send, &video()).await.unwrap();
        let session = timeout(WAIT, connecting)
            .await
            .unwrap()
            .unwrap()
            .ok()
            .flatten()
            .expect("streaming");
        Streaming {
            session,
            send,
            recv,
            _phone: phone,
            _rig: rig,
        }
    }

    fn read(mut session: LinkCameraSession) -> (LinkRead, LinkCameraSession) {
        let got = tokio::task::block_in_place(|| session.read_packet(&|| false));
        (got, session)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn packets_arrive_and_pictures_are_receipted() {
        let mut s = streaming().await;
        s.send.write_all(&packet(true, 0, b"sps")).await.unwrap();
        s.send
            .write_all(&packet(false, 5_000, b"key"))
            .await
            .unwrap();
        let (got, session) = read(s.session);
        let LinkRead::Packet(p) = got else {
            panic!("{got:?}")
        };
        assert!(p.config);
        let (got, _session) = read(session);
        let LinkRead::Packet(p) = got else {
            panic!("{got:?}")
        };
        assert_eq!(
            (p.config, p.pts_us, &p.payload[..]),
            (false, 5_000, &b"key"[..])
        );
        let mut receipt = [0u8; 8];
        timeout(WAIT, s.recv.read_exact(&mut receipt))
            .await
            .unwrap()
            .unwrap();
        // The config packet's zero was never reported.
        assert_eq!(u64::from_be_bytes(receipt), 5_000);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_finished_stream_is_a_clean_end_and_a_reset_one_is_lost() {
        let mut s = streaming().await;
        s.send.finish().unwrap();
        let (got, _) = read(s.session);
        assert_eq!(got, LinkRead::Ended(LinkEnd::Clean));

        let mut s = streaming().await;
        s.send.reset(quinn::VarInt::from_u32(1)).unwrap();
        let (got, _) = read(s.session);
        assert_eq!(got, LinkRead::Ended(LinkEnd::Lost));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn silence_is_a_broken_stream() {
        let mut s = streaming().await;
        assert_eq!(s.session.quiet, Duration::from_secs(8));
        s.session.quiet = Duration::from_millis(400);
        let started = Instant::now();
        let (got, _) = read(s.session);
        assert_eq!(got, LinkRead::Ended(LinkEnd::Lost));
        assert!(started.elapsed() >= Duration::from_millis(400));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_ends_reading_within_200_ms_and_the_phone_learns_it() {
        let s = streaming().await;
        let mut session = s.session;
        let started = Instant::now();
        let got = tokio::task::block_in_place(|| {
            session.read_packet(&|| started.elapsed() > Duration::from_millis(100))
        });
        assert_eq!(got, LinkRead::Cancelled);
        assert!(started.elapsed() < Duration::from_millis(300));
        drop(session);
        timeout(WAIT, s.send.stopped()).await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_ends_the_wait_for_the_tap_within_200_ms() {
        let rig = rig().await;
        let phone = phone(&rig, CAMERA_PROTO).await;
        let cancel = Arc::new(AtomicBool::new(false));
        let connecting = connect(&rig, &phone.device_id, Arc::clone(&cancel));
        let (_, send, _recv) = asked(&phone).await;
        let started = Instant::now();
        cancel.store(true, Ordering::Release);
        let got = timeout(WAIT, connecting).await.unwrap().unwrap();
        assert!(matches!(got, Ok(None)));
        assert!(started.elapsed() < Duration::from_millis(200));
        timeout(WAIT, send.stopped()).await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_reaches_the_pipeline() {
        let rig = rig().await;
        let phone = phone(&rig, CAMERA_PROTO).await;
        let connecting = connect(&rig, &phone.device_id, Arc::default());
        let (_, mut send, _recv) = asked(&phone).await;
        write_frame(&mut send, &TransferAnswer::Busy).await.unwrap();
        let got = timeout(WAIT, connecting).await.unwrap().unwrap();
        assert_eq!(got.err(), Some(LinkEnd::Refused(VideoRefusal::Busy)));
    }
}
