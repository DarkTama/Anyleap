//! The screen's session (SPEC-43): its states and retry times without a phone, on a paused
//! clock, then over the real server on loopback with a stand-in phone.
use super::camera_tests::{asked, video, WAIT};
use super::screen::{
    flex_label, mirror_request, play, session, ActiveWindows, FlexShown, FlexState, Lookup,
    MirrorRequest, MirrorWire, Played, Screens, Sink, WANT,
};
use super::server::{VideoRefusal, SCREEN_TAP_WAIT};
use super::streams_tests::{phone, rig, Phone, Rig};
use anyleap_proto::framing::write_frame;
use anyleap_proto::phone::PhoneMsg;
use anyleap_proto::transfer::{FromPc, TransferAnswer};
use anyleap_proto::video::{
    serve_video, FlexAct, FlexHomeWant, FlexWant, InputAction, InputPoint, MirrorCodec,
    ScreenInput, MIRROR_PROTO, SCREEN_PROTO,
};
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::ipc::InvokeResponseBody;
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;
use tokio::time::{timeout, Instant};

const STOPPED: &str =
    "The screen is no longer shared. It was stopped on the phone, or the phone was locked.";
const LOST: &str = "The connection to the phone was lost. Check that it is on the same Wi-Fi as this PC, then ask again.";

#[derive(Debug, PartialEq)]
enum Out {
    State(String, Option<String>),
    Packet(Vec<u8>),
}

fn sink() -> (Sink, mpsc::UnboundedReceiver<Out>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let sink: Sink = Arc::new(move |body| {
        let out = match body {
            InvokeResponseBody::Raw(bytes) => Out::Packet(bytes),
            InvokeResponseBody::Json(json) => {
                let v: serde_json::Value = serde_json::from_str(&json).unwrap();
                Out::State(
                    v["state"].as_str().unwrap().into(),
                    v["why"].as_str().map(Into::into),
                )
            }
        };
        let _ = tx.send(out);
    });
    (sink, rx)
}

fn state(name: &str) -> Out {
    Out::State(name.into(), None)
}

fn ended(why: &str) -> Out {
    Out::State("ended".into(), Some(why.into()))
}

fn drain(rx: &mut mpsc::UnboundedReceiver<Out>) -> Vec<Out> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

/// What one request to a pretend phone gives.
#[derive(Clone, Copy)]
enum Try {
    Yes(Played),
    No(VideoRefusal),
    Silent,
}

/// Runs a session against these answers, one per request. Returns what the window was told
/// and when each request came, from the first.
async fn run(tries: &[Try]) -> (Vec<Out>, Vec<u64>, u64) {
    let (sink, mut rx) = sink();
    let left = Mutex::new(tries.iter().copied().collect::<VecDeque<_>>());
    let at = Mutex::new(Vec::new());
    let start = Instant::now();
    let open = |_| {
        at.lock().unwrap().push(start.elapsed().as_secs());
        let next = left.lock().unwrap().pop_front().expect("no more requests");
        async move {
            match next {
                Try::Yes(played) => Ok(played),
                Try::No(why) => Err(why),
                Try::Silent => std::future::pending().await,
            }
        }
    };
    let helper = AtomicBool::new(false);
    session(&sink, false, &helper, open, |played| async move { played }).await;
    let at = at.into_inner().unwrap();
    (drain(&mut rx), at, start.elapsed().as_secs())
}

const LOSS: Try = Try::Yes(Played::Lost { pictures: true });
const OFFLINE: Try = Try::No(VideoRefusal::Offline);

#[tokio::test(start_paused = true)]
async fn a_clean_end_is_final() {
    let (told, at, _) = run(&[Try::Yes(Played::Clean)]).await;
    assert_eq!(told, [state("asking"), state("live"), ended(STOPPED)]);
    assert_eq!(at, [0]);
}

#[tokio::test(start_paused = true)]
async fn every_refusal_says_what_happened() {
    for (why, text) in [
        (VideoRefusal::TooOld, "Update the Companion on the phone to see its screen."),
        (VideoRefusal::Offline, "The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC."),
        (VideoRefusal::Declined, "It was declined on the phone. To see the screen, ask again, tap Show screen on the phone and agree to Android's question."),
        (VideoRefusal::NobodyTapped, "Nobody answered on the phone in time. Ask again, then tap the notification on the phone and agree to Android's question."),
        (VideoRefusal::Busy, "Another computer is seeing this phone's screen. Stop it there, then ask again."),
        (VideoRefusal::Failed, "The phone could not show its screen. Open AnyLeap Companion on the phone, then ask again."),
    ] {
        let (told, at, _) = run(&[Try::No(why)]).await;
        assert_eq!(told, [state("asking"), ended(text)], "{why:?}");
        assert_eq!(at, [0], "{why:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_lost_stream_is_asked_for_again_four_times() {
    let (told, at, _) = run(&[LOSS, OFFLINE, OFFLINE, OFFLINE, OFFLINE]).await;
    assert_eq!(at, [0, 2, 7, 17, 37]);
    // Never "asking" again: a retry puts no question on the phone.
    assert_eq!(
        told,
        [state("asking"), state("live"), state("lost"), ended(LOST)]
    );
}

#[tokio::test(start_paused = true)]
async fn retrying_ends_55_seconds_after_the_loss() {
    // The first retry hangs: it is given up, which takes any question off the phone.
    let (told, at, seconds) = run(&[LOSS, Try::Silent]).await;
    assert_eq!(at, [0, 2]);
    assert_eq!(seconds, 55);
    assert_eq!(told.last(), Some(&ended(LOST)));
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_came_back_starts_the_waits_over() {
    let (told, at, _) = run(&[LOSS, OFFLINE, LOSS, Try::Yes(Played::Clean)]).await;
    assert_eq!(at, [0, 2, 7, 9]);
    assert_eq!(
        told,
        [
            state("asking"),
            state("live"),
            state("lost"),
            state("live"),
            state("lost"),
            state("live"),
            ended(STOPPED)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_came_back_without_a_picture_does_not() {
    let empty = Try::Yes(Played::Lost { pictures: false });
    let (_, at, _) = run(&[LOSS, empty, empty, empty, empty]).await;
    assert_eq!(at, [0, 2, 7, 17, 37]);
}

#[tokio::test(start_paused = true)]
async fn a_retry_that_is_refused_is_final() {
    let (told, at, _) = run(&[LOSS, Try::No(VideoRefusal::Declined)]).await;
    assert_eq!(at, [0, 2]);
    assert!(
        matches!(told.last(), Some(Out::State(s, Some(why))) if s == "ended" && why.starts_with("It was declined"))
    );
}

/// One packet as the phone sends it.
fn packet(key: bool, pts_us: u64, payload: &[u8]) -> Vec<u8> {
    let flags = if key { 1u64 << 61 } else { 0 };
    let mut out = (pts_us | flags).to_be_bytes().to_vec();
    out.extend((payload.len() as u32).to_be_bytes());
    out.extend(payload);
    out
}

/// What the window gets of it: the same without the length.
fn on_channel(key: bool, pts_us: u64, payload: &[u8]) -> Out {
    let mut p = packet(key, pts_us, payload);
    p.drain(8..12);
    Out::Packet(p)
}

/// A phone with its screen off sends nothing, and that is no loss.
#[tokio::test(start_paused = true)]
async fn a_minute_of_silence_is_not_a_loss() {
    let (sink, mut rx) = sink();
    let (mut phone, recv) = tokio::io::duplex(1024);
    let playing = play(recv, &sink, |_| ());
    let app = async {
        phone.write_all(&packet(true, 1, b"a")).await.unwrap();
        tokio::time::sleep(Duration::from_secs(61)).await;
        phone.write_all(&packet(false, 2, b"b")).await.unwrap();
        drop(phone);
    };
    let (played, ()) = tokio::join!(playing, app);
    assert_eq!(played, Played::Clean);
    assert_eq!(
        drain(&mut rx),
        [on_channel(true, 1, b"a"), on_channel(false, 2, b"b")]
    );
}

#[tokio::test]
async fn a_stream_that_breaks_off_is_a_loss() {
    let (sink, _rx) = sink();
    let half = &packet(true, 1, b"abc")[..14];
    assert_eq!(
        play(half, &sink, |_| ()).await,
        Played::Lost { pictures: false }
    );
    let mut one = packet(true, 1, b"a");
    one.extend(&packet(false, 2, b"abc")[..14]);
    assert_eq!(
        play(&one[..], &sink, |_| ()).await,
        Played::Lost { pictures: true }
    );
}

// Over the real server.

fn lookup(rig: &Rig) -> Lookup {
    let server = Arc::clone(&rig.server);
    Arc::new(move || Some(Arc::clone(&server)))
}

async fn next(rx: &mut mpsc::UnboundedReceiver<Out>) -> Out {
    timeout(WAIT, rx.recv()).await.expect("in time").unwrap()
}

/// A session up to the phone's yes: the phone's halves of the stream.
async fn started(
    screens: &Screens,
    rig: &Rig,
    phone: &Phone,
) -> (
    mpsc::UnboundedReceiver<Out>,
    quinn::SendStream,
    quinn::RecvStream,
) {
    let (sink, mut rx) = sink();
    screens.start(&phone.device_id, lookup(rig), sink);
    assert_eq!(next(&mut rx).await, state("asking"));
    let (head, send, recv) = asked(phone).await;
    assert_eq!(
        head,
        FromPc::Screen {
            want: WANT,
            retry: false
        }
    );
    (rx, send, recv)
}

async fn nothing_more(phone: &Phone) {
    assert!(timeout(Duration::from_millis(500), phone.conn.accept_bi())
        .await
        .is_err());
}

#[test]
fn the_pc_asks_for_a_1280_picture_at_60() {
    assert_eq!(
        (WANT.max_side, WANT.fps, WANT.bit_rate),
        (1280, 60, 8_000_000)
    );
    assert_eq!(SCREEN_TAP_WAIT, Duration::from_secs(90));
}

#[tokio::test]
async fn an_older_companion_is_not_asked() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO - 1).await;
    let got = rig.server.open_screen(&phone.device_id, WANT, false).await;
    assert_eq!(got.err(), Some(VideoRefusal::TooOld));
    rig.server.end_screen(&phone.device_id).await;
    nothing_more(&phone).await;
}

#[tokio::test]
async fn packets_reach_the_window_and_what_it_took_reaches_the_phone() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO).await;
    let screens = Screens::default();
    let (mut rx, mut send, mut recv) = started(&screens, &rig, &phone).await;
    write_frame(&mut send, &video()).await.unwrap();
    assert_eq!(next(&mut rx).await, state("live"));
    send.write_all(&packet(true, 7, b"key")).await.unwrap();
    assert_eq!(next(&mut rx).await, on_channel(true, 7, b"key"));
    screens.taken(&phone.device_id, 7);
    let mut receipt = [0u8; 8];
    timeout(WAIT, recv.read_exact(&mut receipt))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(u64::from_be_bytes(receipt), 7);
}

#[tokio::test]
async fn closing_while_asking_only_gives_the_request_up() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO).await;
    let screens = Screens::default();
    let (_rx, send, _recv) = started(&screens, &rig, &phone).await;
    screens.stop(&phone.device_id);
    // This takes the question off the phone.
    let stopped = timeout(WAIT, send.stopped()).await.unwrap().unwrap();
    assert!(stopped.is_some());
    nothing_more(&phone).await;
}

#[tokio::test]
async fn closing_while_live_tells_the_phone() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO).await;
    let screens = Screens::default();
    let (mut rx, mut send, _recv) = started(&screens, &rig, &phone).await;
    write_frame(&mut send, &video()).await.unwrap();
    assert_eq!(next(&mut rx).await, state("live"));
    screens.stop(&phone.device_id);
    let (head, _send, _r) = asked(&phone).await;
    assert_eq!(head, FromPc::ScreenEnd {});
    assert!(timeout(WAIT, send.stopped()).await.unwrap().is_ok());
    // A phone that does not answer costs a second.
    timeout(Duration::from_secs(2), screens.stop_all())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_apps_exit_tells_the_phone_before_it_returns() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO).await;
    let screens = Screens::default();
    let (mut rx, mut send, _recv) = started(&screens, &rig, &phone).await;
    write_frame(&mut send, &video()).await.unwrap();
    assert_eq!(next(&mut rx).await, state("live"));
    let answer = async {
        let (head, mut send, _r) = asked(&phone).await;
        assert_eq!(head, FromPc::ScreenEnd {});
        write_frame(&mut send, &TransferAnswer::Saved)
            .await
            .unwrap();
        let _ = send.finish();
    };
    timeout(WAIT, async { tokio::join!(screens.stop_all(), answer) })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_second_start_replaces_the_first_without_ending_the_phones_session() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO).await;
    let screens = Screens::default();
    let (mut rx, mut send, _recv) = started(&screens, &rig, &phone).await;
    write_frame(&mut send, &video()).await.unwrap();
    assert_eq!(next(&mut rx).await, state("live"));
    // The next request is the new stream, not "the window was closed".
    let (_rx, _send2, _recv2) = started(&screens, &rig, &phone).await;
    assert!(timeout(WAIT, send.stopped()).await.unwrap().is_ok());
}

/// A session with 500 ms of patience that has been given one picture.
async fn with_a_picture(
    rig: &Rig,
    phone: &Phone,
) -> (Screens, mpsc::UnboundedReceiver<Out>, quinn::SendStream) {
    let screens = Screens::with_patience(Duration::from_millis(500));
    let (mut rx, mut send, _recv) = started(&screens, rig, phone).await;
    write_frame(&mut send, &video()).await.unwrap();
    assert_eq!(next(&mut rx).await, state("live"));
    send.write_all(&packet(true, 7, b"key")).await.unwrap();
    assert_eq!(next(&mut rx).await, on_channel(true, 7, b"key"));
    (screens, rx, send)
}

/// The phone keeps its screen on for a window: one that hangs must not hold it for ever.
#[tokio::test]
async fn a_window_that_hangs_ends_the_session_on_the_phone() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO).await;
    let (_screens, mut rx, _send) = with_a_picture(&rig, &phone).await;
    let Out::State(name, Some(_)) = next(&mut rx).await else {
        panic!("no reason")
    };
    assert_eq!(name, "ended");
    assert_eq!(asked(&phone).await.0, FromPc::ScreenEnd {});
}

/// Silence is no reason: a phone with its screen off sends nothing to take.
#[tokio::test]
async fn a_window_that_took_everything_may_be_silent() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO).await;
    let (screens, mut rx, _send) = with_a_picture(&rig, &phone).await;
    screens.taken(&phone.device_id, 7);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(drain(&mut rx), []);
    nothing_more(&phone).await;
}

/// Ten pictures a second of real time into the phone's pipe, a key frame every second one.
async fn record(pipe: &mut DuplexStream, from: Instant, pictures: std::ops::Range<u64>) {
    for i in pictures {
        tokio::time::sleep_until(from + Duration::from_millis(i * 100)).await;
        let pts = 1_000_000 + i * 100_000;
        pipe.write_all(&packet(i % 2 == 0, pts, &[5; 2000]))
            .await
            .unwrap();
    }
}

fn pts_of(out: &Out) -> (bool, u64) {
    let Out::Packet(p) = out else {
        panic!("{out:?}")
    };
    let flags = u64::from_be_bytes(p[..8].try_into().unwrap());
    (flags & (1 << 61) != 0, flags & !(3 << 61))
}

#[tokio::test]
async fn a_window_that_takes_nothing_stops_the_phone_after_800_ms() {
    let rig = rig().await;
    let phone = phone(&rig, SCREEN_PROTO).await;
    let screens = Screens::default();
    let (mut rx, send, recv) = started(&screens, &rig, &phone).await;
    let (mut pipe, body) = tokio::io::duplex(64 * 1024);
    let serving = tokio::spawn(serve_video(
        send,
        recv,
        body,
        "video/h264",
        || (),
        false,
        |_| {},
    ));
    assert_eq!(next(&mut rx).await, state("live"));
    let start = Instant::now();
    record(&mut pipe, start, 0..25).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let waiting = drain(&mut rx);
    let (_, first) = pts_of(&waiting[0]);
    let (_, last) = pts_of(waiting.last().unwrap());
    assert!(last - first <= 800_000, "{}", last - first);
    // It takes what it has: the next one is a key frame of now.
    screens.taken(&phone.device_id, last);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = async { record(&mut pipe, start, 32..40).await };
    let (got, ()) = tokio::join!(next(&mut rx), after);
    let (key, pts) = pts_of(&got);
    assert!(key && pts >= 4_200_000, "{key} {pts}");
    serving.abort();
}

#[tokio::test(start_paused = true)]
async fn only_the_requests_the_pc_makes_again_by_itself_are_marked_as_retries() {
    let (sink, _rx) = sink();
    let marked = Mutex::new(Vec::new());
    let mut tries = VecDeque::from([LOSS, OFFLINE, LOSS, Try::Yes(Played::Clean)]);
    let open = |retry| {
        marked.lock().unwrap().push(retry);
        let next = tries.pop_front().expect("no more requests");
        async move {
            match next {
                Try::Yes(played) => Ok(played),
                Try::No(why) => Err(why),
                Try::Silent => std::future::pending().await,
            }
        }
    };
    let helper = AtomicBool::new(false);
    session(&sink, false, &helper, open, |played| async move { played }).await;
    assert_eq!(marked.into_inner().unwrap(), [false, true, true, true]);
}

// Through the phone helper (SPEC-45).

fn mirror(retry: bool) -> FromPc {
    FromPc::Mirror {
        want: WANT,
        codec: MirrorCodec::H264,
        retry,
        sound: false,
        stay_awake: false,
        show_touches: false,
        screen_off: false,
        direct: None,
    }
}

/// A head without its per-request direct target (SPEC-52), which changes on every request.
fn without_direct(head: FromPc) -> FromPc {
    match head {
        FromPc::Mirror {
            want,
            codec,
            retry,
            sound,
            stay_awake,
            show_touches,
            screen_off,
            ..
        } => FromPc::Mirror {
            want,
            codec,
            retry,
            sound,
            stay_awake,
            show_touches,
            screen_off,
            direct: None,
        },
        FromPc::Flex {
            session,
            want,
            retry,
            ..
        } => FromPc::Flex {
            session,
            want,
            retry,
            direct: None,
        },
        FromPc::PhoneSound { mirror, retry, .. } => FromPc::PhoneSound {
            mirror,
            retry,
            direct: None,
        },
        other => other,
    }
}

#[test]
fn a_mirror_settings_wire_is_clamped_to_the_phones_limits() {
    // Missing or 0 numbers take the safe default: native at the largest side sent, 60 fps.
    let d = mirror_request(MirrorWire::default());
    assert_eq!(
        (d.want.max_side, d.want.fps, d.want.bit_rate),
        (1920, 60, 8_000_000)
    );
    assert!(!d.settings.stay_awake && !d.settings.show_touches && !d.settings.screen_off);
    for (wire, expected) in [
        (
            MirrorWire {
                max_side: 100,
                fps: 0,
                bit_rate: 1,
                ..MirrorWire::default()
            },
            (640, 60, 500_000),
        ),
        (
            MirrorWire {
                max_side: 9000,
                fps: 999,
                bit_rate: u32::MAX,
                ..MirrorWire::default()
            },
            (1920, 60, 20_000_000),
        ),
        (
            MirrorWire {
                max_side: 1600,
                fps: 30,
                bit_rate: 4_000_000,
                stay_awake: true,
                show_touches: true,
                screen_off: true,
            },
            (1600, 30, 4_000_000),
        ),
    ] {
        let got = mirror_request(wire);
        assert_eq!(
            (got.want.max_side, got.want.fps, got.want.bit_rate),
            expected
        );
    }
    let flags = mirror_request(MirrorWire {
        stay_awake: true,
        show_touches: true,
        screen_off: true,
        ..MirrorWire::default()
    });
    assert!(flags.settings.stay_awake && flags.settings.show_touches && flags.settings.screen_off);
}

#[tokio::test]
async fn a_mirror_window_asks_the_helper_with_its_own_settings() {
    let rig = rig().await;
    let phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::default();
    let (sink, mut rx) = sink();
    let request = MirrorRequest {
        want: anyleap_proto::video::ScreenWant {
            max_side: 1600,
            fps: 30,
            bit_rate: 4_000_000,
        },
        settings: anyleap_proto::video::MirrorSettings {
            stay_awake: true,
            show_touches: true,
            screen_off: true,
        },
        ..MirrorRequest::default()
    };
    screens.start_mirror(&phone.device_id, lookup(&rig), sink, false, request);
    assert_eq!(next(&mut rx).await, state("asking"));
    assert_eq!(next(&mut rx).await, waiting_for_the_helper());
    let (head, _send, _recv) = asked(&phone).await;
    assert_eq!(
        without_direct(head),
        FromPc::Mirror {
            want: request.want,
            codec: MirrorCodec::H264,
            retry: false,
            sound: false,
            stay_awake: true,
            show_touches: true,
            screen_off: true,
            direct: None,
        }
    );
    nothing_more(&phone).await;
}

fn waiting_for_the_helper() -> Out {
    Out::State("asking".into(), Some("helper".into()))
}

/// Answers the request the phone holds.
async fn answer(send: &mut quinn::SendStream, why: TransferAnswer) {
    write_frame(send, &why).await.unwrap();
    let _ = send.finish();
}

/// A session with a phone that has a helper, up to the request it was asked with.
async fn asked_with_a_helper(
    screens: &Screens,
    rig: &Rig,
    phone: &Phone,
) -> (
    mpsc::UnboundedReceiver<Out>,
    quinn::SendStream,
    quinn::RecvStream,
) {
    let (sink, mut rx) = sink();
    screens.start(&phone.device_id, lookup(rig), sink);
    assert_eq!(next(&mut rx).await, state("asking"));
    assert_eq!(next(&mut rx).await, waiting_for_the_helper());
    let (head, send, recv) = asked(phone).await;
    assert_eq!(without_direct(head), mirror(false));
    (rx, send, recv)
}

#[tokio::test]
async fn a_phone_without_a_helper_is_asked_androids_way_at_once() {
    let rig = rig().await;
    let phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::default();
    let (mut rx, mut send, _recv) = asked_with_a_helper(&screens, &rig, &phone).await;
    answer(&mut send, TransferAnswer::Gone).await;
    // The window names Android's question again.
    assert_eq!(next(&mut rx).await, state("asking"));
    let (head, mut send, _r) = asked(&phone).await;
    assert_eq!(
        head,
        FromPc::Screen {
            want: WANT,
            retry: false
        }
    );
    answer(&mut send, TransferAnswer::NotAllowed).await;
    assert_eq!(
        next(&mut rx).await,
        ended("It was declined on the phone. To see the screen, ask again, tap Show screen on the phone and agree to Android's question.")
    );
}

#[tokio::test]
async fn a_no_through_the_helper_names_no_question_of_androids() {
    let rig = rig().await;
    let phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::default();
    let (mut rx, mut send, _recv) = asked_with_a_helper(&screens, &rig, &phone).await;
    answer(&mut send, TransferAnswer::NotAllowed).await;
    assert_eq!(
        next(&mut rx).await,
        ended("It was declined on the phone. To see the screen, ask again and tap Show screen on the phone.")
    );
    nothing_more(&phone).await;
}

#[tokio::test]
async fn a_phone_from_before_the_helper_is_asked_androids_way_only() {
    let rig = rig().await;
    let phone = phone(&rig, MIRROR_PROTO - 1).await;
    let screens = Screens::default();
    let (mut rx, _send, _recv) = started(&screens, &rig, &phone).await;
    assert!(drain(&mut rx).is_empty());
    let got = rig.server.open_mirror(&phone.device_id, WANT, false).await;
    assert_eq!(got.err(), Some(VideoRefusal::TooOld));
    nothing_more(&phone).await;
}

/// A lost stream of the helper's way is asked for the same way.
#[tokio::test]
async fn a_retry_stays_with_the_helper() {
    let rig = rig().await;
    let phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::default();
    let (mut rx, mut send, _recv) = asked_with_a_helper(&screens, &rig, &phone).await;
    write_frame(&mut send, &video()).await.unwrap();
    assert_eq!(next(&mut rx).await, state("live"));
    send.reset(quinn::VarInt::from_u32(1)).unwrap();
    assert_eq!(next(&mut rx).await, state("lost"));
    assert_eq!(without_direct(asked(&phone).await.0), mirror(true));
}

#[tokio::test(start_paused = true)]
async fn a_helper_that_is_away_on_a_retry_is_waited_for() {
    let away = Try::No(VideoRefusal::NoHelper);
    let (told, at, _) = run(&[LOSS, away, Try::Yes(Played::Clean)]).await;
    assert_eq!(at, [0, 2, 7]);
    assert_eq!(told.last(), Some(&ended(STOPPED)));
}

#[tokio::test]
async fn a_window_that_hangs_ends_the_helpers_session_too() {
    let rig = rig().await;
    let phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::with_patience(Duration::from_millis(500));
    let (mut rx, mut send, _recv) = asked_with_a_helper(&screens, &rig, &phone).await;
    write_frame(&mut send, &video()).await.unwrap();
    assert_eq!(next(&mut rx).await, state("live"));
    send.write_all(&packet(true, 7, b"key")).await.unwrap();
    assert_eq!(next(&mut rx).await, on_channel(true, 7, b"key"));
    let Out::State(name, Some(_)) = next(&mut rx).await else {
        panic!("no reason")
    };
    assert_eq!(name, "ended");
    assert_eq!(asked(&phone).await.0, FromPc::ScreenEnd {});
}

#[tokio::test(start_paused = true)]
async fn a_clean_end_through_the_helper_says_so() {
    let (sink, mut rx) = sink();
    let helper = AtomicBool::new(true);
    let open = |_| async { Ok::<_, VideoRefusal>(()) };
    session(&sink, false, &helper, open, |()| async { Played::Clean }).await;
    assert_eq!(
        drain(&mut rx),
        [
            state("asking"),
            state("live"),
            ended("The screen is no longer shared. It was stopped on the phone, or the phone helper stopped.")
        ]
    );
}

// Control (SPEC-45 §8).

fn click() -> ScreenInput {
    ScreenInput::Mouse {
        action: InputAction::Down,
        button: 1,
        buttons: 1,
        at: InputPoint {
            x: 10,
            y: 20,
            w: 720,
            h: 1600,
        },
    }
}

/// The phone says it lets this PC control it, and the PC has heard it.
async fn allow(rig: &Rig, phone: &mut Phone) {
    let said = PhoneMsg::Control {
        allowed: true,
        helper: true,
        flex: true,
        sound: true,
        mic: true,
    };
    write_frame(&mut phone.control.0, &said).await.unwrap();
    timeout(WAIT, async {
        while rig.server.control(&phone.device_id).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("told");
}

/// Answers the request with a stream of this kind and gives what input arrives on it.
fn serve(
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    control: bool,
) -> (
    DuplexStream,
    mpsc::UnboundedReceiver<ScreenInput>,
    tokio::task::JoinHandle<()>,
) {
    let (pipe, body) = tokio::io::duplex(64 * 1024);
    let (tx, rx) = mpsc::unbounded_channel();
    let serving = tokio::spawn(async move {
        let input = move |i| {
            let _ = tx.send(i);
        };
        serve_video(send, recv, body, "video/h264", || (), control, input).await;
    });
    (pipe, rx, serving)
}

/// A session with a phone that lets this PC control it, up to the request.
async fn asked_to_control(
    screens: &Screens,
    rig: &Rig,
    phone: &mut Phone,
) -> (
    mpsc::UnboundedReceiver<Out>,
    quinn::SendStream,
    quinn::RecvStream,
) {
    allow(rig, phone).await;
    let (sink, mut rx) = sink();
    screens.start(&phone.device_id, lookup(rig), sink);
    assert_eq!(next(&mut rx).await, state("asking"));
    assert_eq!(
        next(&mut rx).await,
        Out::State("asking".into(), Some("control".into()))
    );
    let (head, send, recv) = asked(phone).await;
    assert_eq!(without_direct(head), mirror(false));
    (rx, send, recv)
}

#[tokio::test]
async fn an_allowed_phone_is_asked_without_a_question_and_takes_input() {
    let rig = rig().await;
    let mut phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::default();
    let (mut rx, send, recv) = asked_to_control(&screens, &rig, &mut phone).await;
    let (_pipe, mut inputs, serving) = serve(send, recv, true);
    assert_eq!(next(&mut rx).await, state("live"));
    assert_eq!(
        next(&mut rx).await,
        Out::State("live".into(), Some("control".into()))
    );
    screens.input(&phone.device_id, click());
    assert_eq!(timeout(WAIT, inputs.recv()).await.unwrap(), Some(click()));
    serving.abort();
}

#[tokio::test]
async fn a_mirror_asked_with_sound_asks_the_phone_for_it_and_marks_it() {
    let rig = rig().await;
    let mut phone = phone(&rig, MIRROR_PROTO).await;
    allow(&rig, &mut phone).await;
    let screens = Screens::default();
    let (sink, mut rx) = sink();
    screens.start_with_sound(&phone.device_id, lookup(&rig), sink, true);
    assert_eq!(next(&mut rx).await, state("asking"));
    assert_eq!(
        next(&mut rx).await,
        Out::State("asking".into(), Some("control".into()))
    );
    let (head, _send, _recv) = asked(&phone).await;
    assert_eq!(
        without_direct(head),
        FromPc::Mirror {
            want: WANT,
            codec: MirrorCodec::H264,
            retry: false,
            sound: true,
            stay_awake: false,
            show_touches: false,
            screen_off: false,
            direct: None,
        }
    );
}

#[tokio::test]
async fn a_stream_that_takes_no_input_is_sent_none() {
    let rig = rig().await;
    let phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::default();
    let (mut rx, send, recv) = asked_with_a_helper(&screens, &rig, &phone).await;
    // The phone answers `video/h264`: the screen only.
    let (_pipe, mut inputs, serving) = serve(send, recv, false);
    assert_eq!(next(&mut rx).await, state("live"));
    screens.input(&phone.device_id, click());
    assert!(timeout(Duration::from_millis(500), inputs.recv())
        .await
        .is_err());
    assert!(drain(&mut rx).is_empty());
    serving.abort();
}

#[tokio::test]
async fn a_no_from_a_phone_that_lets_this_pc_control_it_speaks_of_stop() {
    let rig = rig().await;
    let mut phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::default();
    let (mut rx, mut send, _recv) = asked_to_control(&screens, &rig, &mut phone).await;
    answer(&mut send, TransferAnswer::NotAllowed).await;
    assert_eq!(
        next(&mut rx).await,
        ended("The phone did not allow it. It may have been stopped there, or its notifications are off. Check on the phone, then ask again.")
    );
    nothing_more(&phone).await;
}

// Flex (SPEC-45 §8), a session of its own beside the screen's.

fn flex_want() -> FlexWant {
    FlexWant {
        width: 1200,
        height: 800,
        density: 0,
        fps: 60,
        bit_rate: 8_000_000,
        codec: MirrorCodec::H264,
        home: FlexHomeWant::Anyflex,
        taskbar: true,
        keep_on: true,
        restore_launcher: true,
        screen_off: false,
    }
}

#[tokio::test]
async fn a_companion_that_says_nothing_of_flex_is_sent_nothing_of_it() {
    let rig = rig().await;
    let mut phone = phone(&rig, MIRROR_PROTO).await;
    let said = PhoneMsg::Control {
        allowed: true,
        helper: true,
        flex: false,
        sound: false,
        mic: false,
    };
    write_frame(&mut phone.control.0, &said).await.unwrap();
    timeout(WAIT, async {
        while rig.server.control(&phone.device_id).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("told");
    let got = rig
        .server
        .open_flex(&phone.device_id, 7, flex_want(), false)
        .await;
    assert_eq!(got.err(), Some(VideoRefusal::TooOld));
    let act = FlexAct::Home {};
    assert!(rig.server.flex_do(&phone.device_id, 7, act).await.is_err());
    let act = FlexAct::Tasks {};
    assert!(rig
        .server
        .flex_read(&phone.device_id, 7, act)
        .await
        .is_err());
    rig.server.end_flex(&phone.device_id, 7).await;
    nothing_more(&phone).await;
}

#[tokio::test]
async fn active_windows_track_open_helper_mirror_and_flex_until_stopped() {
    let rig = rig().await;
    let phone = phone(&rig, MIRROR_PROTO).await;
    let screens = Screens::default();
    assert_eq!(screens.active_windows(), ActiveWindows::default());

    let (mirror_sink, _rx) = sink();
    screens.start_mirror(
        &phone.device_id,
        lookup(&rig),
        mirror_sink,
        false,
        MirrorRequest::default(),
    );
    assert_eq!(
        screens.active_windows(),
        ActiveWindows {
            mirror: vec![phone.device_id.clone()],
            flex: Vec::new(),
        }
    );

    let (flex_sink, _rx2) = sink();
    screens.start_flex(
        &phone.device_id,
        lookup(&rig),
        flex_sink,
        FlexState::new(9, flex_want()),
    );
    assert_eq!(
        screens.active_windows(),
        ActiveWindows {
            mirror: vec![phone.device_id.clone()],
            flex: vec![phone.device_id.clone()],
        }
    );

    screens.stop(&phone.device_id);
    assert_eq!(
        screens.active_windows(),
        ActiveWindows {
            mirror: Vec::new(),
            flex: vec![phone.device_id.clone()],
        }
    );
    screens.stop(&flex_label(&phone.device_id));
    assert_eq!(screens.active_windows(), ActiveWindows::default());
}

#[tokio::test]
async fn active_windows_clears_when_a_session_ends_by_itself() {
    let screens = Screens::default();
    let (sink, mut rx) = sink();
    let none: Lookup = Arc::new(|| None);
    screens.start_mirror("dev1", none, sink, false, MirrorRequest::default());
    assert_eq!(screens.active_windows().mirror, vec!["dev1".to_string()]);
    assert_eq!(next(&mut rx).await, state("asking"));
    assert_eq!(
        next(&mut rx).await,
        ended("The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC.")
    );
    let cleared = timeout(WAIT, async {
        loop {
            if screens.active_windows().mirror.is_empty() {
                break true;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(cleared);
}

#[tokio::test]
async fn a_flex_is_resized_and_its_closed_window_ends_it_on_the_phone() {
    let rig = rig().await;
    let mut phone = phone(&rig, MIRROR_PROTO).await;
    allow(&rig, &mut phone).await;
    let screens = Screens::default();
    let (sink, mut rx) = sink();
    let flex = FlexState::new(7, flex_want());
    screens.start_flex(&phone.device_id, lookup(&rig), sink, flex.clone());
    assert_eq!(next(&mut rx).await, state("asking"));
    assert_eq!(
        next(&mut rx).await,
        Out::State("asking".into(), Some("control".into()))
    );
    let (head, send, recv) = asked(&phone).await;
    assert_eq!(
        without_direct(head),
        FromPc::Flex {
            session: 7,
            want: flex_want(),
            retry: false,
            direct: None,
        }
    );
    let (_pipe, mut inputs, serving) = serve(send, recv, true);
    assert_eq!(next(&mut rx).await, state("live"));
    assert_eq!(
        next(&mut rx).await,
        Out::State("live".into(), Some("control".into()))
    );
    assert_eq!(*flex.shown.borrow(), FlexShown::Live);
    let label = flex_label(&phone.device_id);
    let resize = ScreenInput::Resize {
        width: 900,
        height: 600,
    };
    screens.input(&label, resize.clone());
    assert_eq!(timeout(WAIT, inputs.recv()).await.unwrap(), Some(resize));
    // A later try starts with the size of now.
    assert_eq!(flex.want.lock().unwrap().width, 900);
    screens.stop(&label);
    // What waits for this Flex must not take it for one that runs.
    assert!(matches!(*flex.shown.borrow(), FlexShown::Ended(_)));
    let (head, mut send, _recv) = asked(&phone).await;
    assert_eq!(head, FromPc::FlexEnd { session: 7 });
    answer(&mut send, TransferAnswer::Saved).await;
    // A new window starts with no Flex to take for its own.
    screens.forget(&label);
    assert!(screens.flex(&label).is_none());
    serving.abort();
}
