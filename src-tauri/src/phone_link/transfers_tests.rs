//! Sharing in both directions over the real link on loopback, with temporary folders. A raw
//! stand-in phone opens streams and calls the shared `transfer` core; the real clipboard, the
//! real receive folder and the app's data are never touched.
use super::streams::StreamHook;
use super::streams_tests::{phone, rig, Phone, Rig};
use super::transfers::*;
use crate::transfer_paths::ResolvedReceiveDir;
use anyleap_proto::framing::write_frame;
use anyleap_proto::transfer::{
    self, Cancel, FromPc, FromPhone, TransferAnswer, TransferState, MAX_TEXT_BYTES,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(8);

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("anyleap-recv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// What is in the folder, partial files included, sorted.
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type OnSpace = Box<dyn Fn() + Send>;

#[derive(Default, Clone)]
struct Seen {
    events: Arc<Mutex<Vec<TransferEvent>>>,
    received: Arc<Mutex<Vec<Received>>>,
    texts: Arc<Mutex<Vec<(String, bool)>>>,
    free: Arc<Mutex<Option<u64>>>,
    on_space: Arc<Mutex<Option<OnSpace>>>,
    fallback: Arc<Mutex<Option<PathBuf>>>,
    text_fails: Arc<Mutex<bool>>,
}

impl Seen {
    fn states(&self, outgoing: bool) -> Vec<&'static str> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.outgoing == outgoing)
            .map(|e| e.state)
            .collect()
    }

    fn last(&self, outgoing: bool, id: Option<u64>) -> Option<TransferEvent> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|e| e.outgoing == outgoing && id.is_none_or(|i| i == e.id))
            .cloned()
    }

    fn ended(&self, outgoing: bool) -> Vec<TransferEvent> {
        let mut last: Vec<TransferEvent> = Vec::new();
        for e in self
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.outgoing == outgoing)
        {
            match last.iter_mut().find(|l| l.id == e.id) {
                Some(l) => *l = e.clone(),
                None => last.push(e.clone()),
            }
        }
        last.retain(|e| matches!(e.state, "saved" | "failed" | "cancelled"));
        last
    }
}

fn env(dir: &Path, seen: &Seen) -> Env {
    let dir = dir.to_path_buf();
    let (events, received, texts) = (
        seen.events.clone(),
        seen.received.clone(),
        seen.texts.clone(),
    );
    let (free, on_space, fallback, fails) = (
        seen.free.clone(),
        seen.on_space.clone(),
        seen.fallback.clone(),
        seen.text_fails.clone(),
    );
    Env {
        receive_dir: Arc::new(move || {
            Ok(ResolvedReceiveDir {
                path: dir.clone(),
                fallback_from: fallback.lock().unwrap().clone(),
            })
        }),
        free_space: Arc::new(move |_| {
            if let Some(hook) = on_space.lock().unwrap().as_ref() {
                hook();
            }
            *free.lock().unwrap()
        }),
        set_text: Arc::new(move |text, sensitive| {
            if *fails.lock().unwrap() {
                return Err("no clipboard".into());
            }
            texts.lock().unwrap().push((text.to_string(), sensitive));
            Ok(())
        }),
        phone_name: Arc::new(|_| "Stand-in".into()),
        event: Arc::new(move |e| events.lock().unwrap().push(e)),
        received: Arc::new(move |r| received.lock().unwrap().push(r)),
    }
}

struct Bench {
    rig: Rig,
    hub: Arc<TransferHub>,
    seen: Seen,
    folder: Folder,
}

async fn bench(proto: u32) -> (Bench, Phone) {
    let rig = rig().await;
    let hub = Arc::new(TransferHub::default());
    let (seen, folder) = (Seen::default(), Folder::new());
    hub.set_env(env(&folder.0, &seen));
    hub.set_timing(Duration::from_millis(500), Duration::from_secs(60));
    let hook = StreamHook::default();
    hook.set(hub.handler());
    rig.server.use_stream_hook(hook);
    let phone = phone(&rig, proto).await;
    (
        Bench {
            rig,
            hub,
            seen,
            folder,
        },
        phone,
    )
}

fn file(batch: u64, index: u32, count: u32, name: &str, size: Option<u64>) -> FromPhone {
    FromPhone::File {
        batch,
        index,
        count,
        name: name.into(),
        mime: "application/octet-stream".into(),
        size,
    }
}

async fn push(phone: &Phone, head: &FromPhone, data: Vec<u8>) -> TransferState {
    let (send, recv) = phone.conn.open_bi().await.unwrap();
    transfer::push(
        send,
        recv,
        head,
        std::io::Cursor::new(data),
        |_| {},
        &Cancel::new(),
    )
    .await
}

/// A stream that sends its head and some bytes and then is reset.
async fn cut_after(phone: &Phone, head: &FromPhone, bytes: usize) {
    let (mut send, _recv) = phone.conn.open_bi().await.unwrap();
    write_frame(&mut send, head).await.unwrap();
    send.write_all(&vec![7u8; bytes]).await.unwrap();
    // A reset drops what was not sent yet: let the head and bytes go out first.
    tokio::time::sleep(Duration::from_millis(150)).await;
    send.reset(0u32.into()).unwrap();
    // Let the reset arrive before the stream handle goes away.
    tokio::time::sleep(Duration::from_millis(50)).await;
}

async fn until(what: &str, check: impl Fn() -> bool) {
    timeout(WAIT, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

fn read(dir: &Folder, name: &str) -> Vec<u8> {
    std::fs::read(dir.0.join(name)).unwrap()
}

#[tokio::test]
async fn a_file_lands_under_a_safe_name_and_is_answered_after_it_is_in_place() {
    let (b, phone) = bench(7).await;
    let state = push(
        &phone,
        &file(1, 0, 1, "..\\..\\evil:name?.txt", Some(5)),
        b"hello".to_vec(),
    )
    .await;
    assert_eq!(state, TransferState::Saved);
    // Saved was answered after the move: the file is there the moment the phone knows.
    assert_eq!(b.folder.names(), ["evil_name_.txt"]);
    assert_eq!(read(&b.folder, "evil_name_.txt"), b"hello");
    until("the notice", || !b.seen.received.lock().unwrap().is_empty()).await;
    let notice = b.seen.received.lock().unwrap()[0].clone();
    assert_eq!((notice.kind, notice.saved, notice.total), ("files", 1, 1));
    assert_eq!(notice.phone_name, "Stand-in");
    assert_eq!(b.seen.states(false).last(), Some(&"saved"));
}

#[tokio::test]
async fn reserved_trailing_dot_and_long_names_are_made_safe_not_refused() {
    let (b, phone) = bench(7).await;
    let long = format!("{}.jpeg", "n".repeat(300));
    for (i, name) in ["CON", "report. .", long.as_str()].into_iter().enumerate() {
        let state = push(&phone, &file(2, i as u32, 3, name, Some(1)), b"x".to_vec()).await;
        assert_eq!(state, TransferState::Saved, "{name}");
    }
    let names = b.folder.names();
    assert_eq!(names.len(), 3);
    assert!(names.contains(&"_CON".to_string()));
    assert!(names.contains(&"report".to_string()));
    assert!(names.iter().any(|n| n.ends_with(".jpeg") && n.len() < 200));
}

#[tokio::test]
async fn two_files_with_one_name_finishing_together_both_survive() {
    let (b, phone) = bench(7).await;
    let (p1, p2) = (&phone, &phone);
    let (h1, h2) = (
        file(3, 0, 2, "same.txt", Some(3)),
        file(3, 1, 2, "same.txt", Some(3)),
    );
    let (one, two) = tokio::join!(
        push(p1, &h1, b"one".to_vec()),
        push(p2, &h2, b"two".to_vec()),
    );
    assert_eq!((one, two), (TransferState::Saved, TransferState::Saved));
    assert_eq!(b.folder.names(), ["same (1).txt", "same.txt"]);
    let mut got = [read(&b.folder, "same.txt"), read(&b.folder, "same (1).txt")];
    got.sort();
    assert_eq!(got, [b"one".to_vec(), b"two".to_vec()]);
}

#[test]
fn the_final_move_never_replaces_an_existing_file() {
    let dir = Folder::new();
    std::fs::write(dir.0.join("a.txt"), b"mine").unwrap();
    std::fs::write(dir.0.join("a (1).txt"), b"mine too").unwrap();
    let part = dir.0.join(".anyleap-part-x.part");
    std::fs::write(&part, b"new").unwrap();
    let to = place(&part, &dir.0, "a.txt").unwrap();
    assert_eq!(to.file_name().unwrap(), "a (2).txt");
    assert_eq!(read(&dir, "a.txt"), b"mine");
    assert_eq!(read(&dir, "a (1).txt"), b"mine too");
    assert_eq!(read(&dir, "a (2).txt"), b"new");
    assert!(!part.exists());
}

#[tokio::test]
async fn a_failed_final_move_is_failed_and_leaves_nothing() {
    let (b, phone) = bench(7).await;
    // The partial file disappears before the move, as if something took it away.
    let dir = b.folder.0.clone();
    *b.seen.on_space.lock().unwrap() = Some(Box::new(move || {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }));
    let state = push(
        &phone,
        &file(4, 0, 1, "gone.txt", Some(4)),
        b"data".to_vec(),
    )
    .await;
    assert_eq!(
        state,
        TransferState::Failed {
            why: TransferAnswer::Failed
        }
    );
    assert!(b.folder.names().is_empty());
    until("the notice", || !b.seen.received.lock().unwrap().is_empty()).await;
    assert_eq!(b.seen.received.lock().unwrap()[0].saved, 0);
}

#[tokio::test]
async fn a_sender_that_resets_halfway_leaves_no_file_and_is_failed() {
    let (b, phone) = bench(7).await;
    cut_after(&phone, &file(5, 0, 1, "cut.bin", Some(1000)), 200).await;
    until("the failure", || b.seen.states(false).contains(&"failed")).await;
    assert!(b.folder.names().is_empty(), "{:?}", b.folder.names());
    // Unknown size, reset halfway: also failed, never saved.
    cut_after(&phone, &file(5, 1, 2, "cut2.bin", None), 200).await;
    until("the second failure", || {
        b.seen
            .states(false)
            .iter()
            .filter(|s| **s == "failed")
            .count()
            == 2
    })
    .await;
    assert!(b.folder.names().is_empty());
}

#[tokio::test]
async fn the_link_dropping_in_the_middle_of_a_file_leaves_nothing_and_is_failed() {
    let (b, phone) = bench(7).await;
    let (mut send, _recv) = phone.conn.open_bi().await.unwrap();
    write_frame(&mut send, &file(6, 0, 1, "drop.bin", Some(10_000_000)))
        .await
        .unwrap();
    send.write_all(&[1u8; 50_000]).await.unwrap();
    until("bytes arrive", || b.seen.states(false).contains(&"running")).await;
    phone.conn.close(9u32.into(), b"gone");
    until("failed", || b.seen.states(false).contains(&"failed")).await;
    assert!(b.folder.names().is_empty());
}

#[tokio::test]
async fn a_known_size_that_does_not_match_is_failed_and_unknown_size_ends_clean() {
    let (b, phone) = bench(7).await;
    let short = push(
        &phone,
        &file(7, 0, 2, "short.bin", Some(10)),
        b"12345".to_vec(),
    )
    .await;
    assert_eq!(
        short,
        TransferState::Failed {
            why: TransferAnswer::Failed
        }
    );
    assert!(b.folder.names().is_empty());
    // Unknown size: the end of the stream is the end of the file, as the core defines it.
    let open_ended = push(&phone, &file(7, 1, 2, "pipe.bin", None), b"12345".to_vec()).await;
    assert_eq!(open_ended, TransferState::Saved);
    assert_eq!(b.folder.names(), ["pipe.bin"]);
}

#[tokio::test]
async fn no_space_is_told_before_a_byte_and_nothing_is_left() {
    let (b, phone) = bench(7).await;
    *b.seen.free.lock().unwrap() = Some(100);
    let state = push(&phone, &file(8, 0, 2, "big.bin", Some(1000)), vec![0; 1000]).await;
    assert_eq!(
        state,
        TransferState::Failed {
            why: TransferAnswer::NoSpace
        }
    );
    // An unknown size needs 500 MB left.
    let state = push(&phone, &file(8, 1, 2, "pipe.bin", None), vec![0; 10]).await;
    assert_eq!(
        state,
        TransferState::Failed {
            why: TransferAnswer::NoSpace
        }
    );
    assert!(b.folder.names().is_empty());
    let last = b.seen.last(false, None).unwrap();
    assert_eq!((last.state, last.why), ("failed", Some("noSpace")));
}

#[tokio::test]
async fn the_notice_counts_what_was_really_saved() {
    let (b, phone) = bench(7).await;
    assert_eq!(
        push(&phone, &file(9, 0, 3, "a.txt", Some(1)), b"a".to_vec()).await,
        TransferState::Saved
    );
    cut_after(&phone, &file(9, 1, 3, "b.txt", Some(100)), 10).await;
    assert_eq!(
        push(&phone, &file(9, 2, 3, "c.txt", Some(1)), b"c".to_vec()).await,
        TransferState::Saved
    );
    until("one notice", || !b.seen.received.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let notices = b.seen.received.lock().unwrap().clone();
    assert_eq!(notices.len(), 1, "one notice per batch");
    assert_eq!((notices[0].saved, notices[0].total), (2, 3));
    assert_eq!(
        notices[0].folder.as_deref(),
        Some(b.folder.0.to_str().unwrap())
    );
}

#[tokio::test]
async fn a_fallback_folder_is_said_in_the_notice() {
    let (b, phone) = bench(7).await;
    *b.seen.fallback.lock().unwrap() = Some(PathBuf::from("Z:\\gone"));
    push(&phone, &file(10, 0, 1, "a.txt", Some(1)), b"a".to_vec()).await;
    until("notice", || !b.seen.received.lock().unwrap().is_empty()).await;
    let said = b.seen.received.lock().unwrap()[0].fallback.clone().unwrap();
    assert!(said.contains("Could not save"), "{said}");
}

#[tokio::test]
async fn the_pc_cancels_an_incoming_file_and_the_phone_hears_cancelled() {
    let (b, phone) = bench(7).await;
    let (mut send, _recv) = phone.conn.open_bi().await.unwrap();
    write_frame(&mut send, &file(11, 0, 1, "slow.bin", Some(10_000_000)))
        .await
        .unwrap();
    send.write_all(&[1u8; 10_000]).await.unwrap();
    until("running", || b.seen.states(false).contains(&"running")).await;
    let id = b.seen.last(false, None).unwrap().id;
    assert!(b.hub.cancel(id));
    let code = timeout(WAIT, send.stopped()).await.unwrap().unwrap();
    assert_eq!(code.map(|c| c.into_inner()), Some(1));
    until("cancelled", || b.seen.states(false).contains(&"cancelled")).await;
    assert!(b.folder.names().is_empty());
    assert!(!b.hub.cancel(id), "finished transfers are gone");
}

#[tokio::test]
async fn the_phone_cancels_an_incoming_file() {
    let (b, phone) = bench(7).await;
    let (mut send, _recv) = phone.conn.open_bi().await.unwrap();
    write_frame(&mut send, &file(12, 0, 1, "x.bin", Some(10_000_000)))
        .await
        .unwrap();
    send.write_all(&[1u8; 1000]).await.unwrap();
    until("running", || b.seen.states(false).contains(&"running")).await;
    send.reset(1u32.into()).unwrap();
    until("cancelled", || b.seen.states(false).contains(&"cancelled")).await;
    assert!(b.folder.names().is_empty());
}

#[tokio::test]
async fn crash_leftovers_go_at_the_first_receive_and_only_ours() {
    let (b, phone) = bench(7).await;
    let ours = b.folder.0.join(".anyleap-part-leftover.part");
    let theirs = [
        ".part",
        "x.part",
        ".anyleap-part-keep.txt",
        ".anyleap-partial.part",
    ];
    std::fs::write(&ours, b"old").unwrap();
    for t in theirs {
        std::fs::write(b.folder.0.join(t), b"keep").unwrap();
    }
    std::fs::create_dir(b.folder.0.join(".anyleap-part-dir.part")).unwrap();
    push(&phone, &file(13, 0, 1, "new.txt", Some(1)), b"n".to_vec()).await;
    assert!(!ours.exists());
    let mut left = b.folder.names();
    left.retain(|n| n != "new.txt");
    assert_eq!(left.len(), 5, "{left:?}");
    assert!(b.folder.0.join(".anyleap-part-dir.part").is_dir());
}

async fn text_to_pc(phone: &Phone, text: &str, sensitive: bool) -> Option<TransferAnswer> {
    let (mut send, mut recv) = phone.conn.open_bi().await.unwrap();
    let head = FromPhone::Text {
        text: text.into(),
        sensitive,
    };
    write_frame(&mut send, &head).await.unwrap();
    let _ = send.finish();
    timeout(WAIT, transfer::read_answer(&mut recv))
        .await
        .unwrap()
}

#[tokio::test]
async fn text_is_set_on_the_clipboard_before_saved_and_never_shown() {
    let (b, phone) = bench(7).await;
    assert_eq!(
        text_to_pc(&phone, "plain words", false).await,
        Some(TransferAnswer::Saved)
    );
    assert_eq!(
        text_to_pc(&phone, "a secret", true).await,
        Some(TransferAnswer::Saved)
    );
    assert_eq!(
        *b.seen.texts.lock().unwrap(),
        [
            ("plain words".to_string(), false),
            ("a secret".to_string(), true)
        ]
    );
    let notices = b.seen.received.lock().unwrap().clone();
    assert_eq!(notices.len(), 2);
    assert!(notices
        .iter()
        .all(|n| n.kind == "text" && n.folder.is_none()));
    // Nothing the PC tells the app carries the text.
    let told = format!("{notices:?}{:?}", b.seen.events.lock().unwrap());
    assert!(!told.contains("secret") && !told.contains("plain words"));
}

#[tokio::test]
async fn text_that_could_not_be_set_is_failed_and_too_long_text_is_refused() {
    let (b, phone) = bench(7).await;
    *b.seen.text_fails.lock().unwrap() = true;
    assert_eq!(
        text_to_pc(&phone, "x", false).await,
        Some(TransferAnswer::Failed)
    );
    *b.seen.text_fails.lock().unwrap() = false;
    let long = "a".repeat(MAX_TEXT_BYTES + 1);
    assert_eq!(
        text_to_pc(&phone, &long, false).await,
        Some(TransferAnswer::Failed)
    );
    assert!(b.seen.texts.lock().unwrap().is_empty());
    assert!(b.seen.received.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_an_environment_a_stream_is_answered_not_allowed() {
    let rig = rig().await;
    let hub = Arc::new(TransferHub::default());
    let hook = StreamHook::default();
    hook.set(hub.handler());
    rig.server.use_stream_hook(hook);
    let phone = phone(&rig, 7).await;
    assert_eq!(
        text_to_pc(&phone, "x", false).await,
        Some(TransferAnswer::NotAllowed)
    );
}

// ---- PC to phone ----

/// What a stand-in phone saw of one stream the PC opened.
struct Got {
    head: FromPc,
    bytes: Vec<u8>,
}

async fn accept(phone: &Phone) -> (FromPc, quinn::SendStream, quinn::RecvStream) {
    let (send, mut recv) = timeout(WAIT, phone.conn.accept_bi())
        .await
        .unwrap()
        .unwrap();
    let head = timeout(WAIT, transfer::read_head::<FromPc>(&mut recv))
        .await
        .unwrap()
        .unwrap();
    (head, send, recv)
}

/// The stand-in phone takes one file: reads the bytes and answers `answer`.
async fn take_file(phone: &Phone, answer: Option<TransferAnswer>) -> Got {
    let (head, mut send, mut recv) = accept(phone).await;
    let size = match &head {
        FromPc::File { size, .. } => *size,
        _ => None,
    };
    let mut bytes = Vec::new();
    let space: transfer::Space = Arc::new(|| None);
    let state = transfer::pull(&mut recv, &mut bytes, size, &space, |_| {}, &Cancel::new()).await;
    match answer {
        Some(why) => transfer::refuse(&mut send, &mut recv, why).await,
        None => transfer::conclude(&mut send, &state).await,
    }
    Got { head, bytes }
}

fn temp_file(dir: &Folder, name: &str, data: &[u8]) -> PathBuf {
    let p = dir.0.join(name);
    std::fs::write(&p, data).unwrap();
    p
}

async fn send(b: &Bench, phone: &Phone, paths: Vec<PathBuf>) -> Result<Vec<OutgoingFile>, String> {
    b.hub
        .send_batch(&b.rig.server, &phone.device_id, paths)
        .await
}

#[tokio::test]
async fn files_go_to_the_phone_with_their_head_and_each_reports_its_own_result() {
    let (b, phone) = bench(7).await;
    let src = Folder::new();
    let a = temp_file(&src, "a.txt", b"alpha");
    let c = temp_file(&src, "c.png", b"gamma!");
    let folder = src.0.join("sub");
    std::fs::create_dir(&folder).unwrap();
    let sent = send(&b, &phone, vec![a, folder, c]).await.unwrap();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0].refused, Some("folder"));
    assert!(sent[1].refused.is_none() && sent[2].refused.is_none());
    let (one, two) = (take_file(&phone, None).await, take_file(&phone, None).await);
    let mut got = [one, two];
    got.sort_by_key(|g| g.bytes.len());
    assert_eq!(got[0].bytes, b"alpha");
    assert_eq!(got[1].bytes, b"gamma!");
    match &got[1].head {
        FromPc::File {
            name,
            mime,
            size,
            count,
            ..
        } => {
            assert_eq!(
                (name.as_str(), mime.as_str(), *size, *count),
                ("c.png", "image/png", Some(6), 2)
            );
        }
        other => panic!("{other:?}"),
    }
    until("both saved", || b.seen.ended(true).len() == 2).await;
    assert!(b.seen.ended(true).iter().all(|e| e.state == "saved"));
}

#[tokio::test]
async fn only_two_files_go_at_a_time() {
    let (b, phone) = bench(7).await;
    let src = Folder::new();
    let paths: Vec<_> = (0..4)
        .map(|i| temp_file(&src, &format!("f{i}.bin"), &[i; 100]))
        .collect();
    send(&b, &phone, paths).await.unwrap();
    let first = accept(&phone).await;
    let second = accept(&phone).await;
    // The third waits for one of the two to end.
    assert!(timeout(Duration::from_millis(500), phone.conn.accept_bi())
        .await
        .is_err());
    drop((first, second));
    // Ending the first two (a reset) lets the others through.
    assert!(timeout(WAIT, phone.conn.accept_bi()).await.is_ok());
}

#[tokio::test]
async fn a_phone_that_does_not_take_the_files_is_told_as_such() {
    let (b, phone) = bench(7).await;
    let src = Folder::new();
    let p = temp_file(&src, "a.txt", b"alpha");
    send(&b, &phone, vec![p]).await.unwrap();
    take_file(&phone, Some(TransferAnswer::NotAllowed)).await;
    until("failed", || b.seen.ended(true).len() == 1).await;
    let e = b.seen.ended(true).remove(0);
    assert_eq!((e.state, e.why), ("failed", Some("notAllowed")));
}

#[tokio::test]
async fn a_phone_below_version_seven_is_sent_nothing() {
    let (b, phone) = bench(6).await;
    let src = Folder::new();
    let p = temp_file(&src, "a.txt", b"alpha");
    let err = send(&b, &phone, vec![p]).await.unwrap_err();
    assert!(err.contains("Update"), "{err}");
    assert!(timeout(Duration::from_millis(300), phone.conn.accept_bi())
        .await
        .is_err());
    assert!(b.seen.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_lost_link_ends_a_send_as_failed() {
    let (b, phone) = bench(7).await;
    let src = Folder::new();
    let p = temp_file(&src, "big.bin", &vec![3u8; 30_000_000]);
    send(&b, &phone, vec![p]).await.unwrap();
    let held = accept(&phone).await;
    until("sending", || b.seen.states(true).contains(&"running")).await;
    phone.conn.close(5u32.into(), b"gone");
    drop(held);
    until("failed", || b.seen.ended(true).len() == 1).await;
    assert_eq!(b.seen.ended(true)[0].state, "failed");
}

#[tokio::test]
async fn a_phone_that_stops_reading_ends_a_send_as_failed_not_never() {
    let (b, phone) = bench(7).await;
    b.hub
        .set_timing(Duration::from_millis(100), Duration::from_millis(600));
    let src = Folder::new();
    let p = temp_file(&src, "big.bin", &vec![3u8; 40_000_000]);
    send(&b, &phone, vec![p]).await.unwrap();
    // The phone takes the stream and never reads it.
    let _held = accept(&phone).await;
    until("failed", || b.seen.ended(true).len() == 1).await;
    assert_eq!(b.seen.ended(true)[0].state, "failed");
}

#[tokio::test]
async fn the_pc_cancels_a_send_and_the_phone_hears_it() {
    let (b, phone) = bench(7).await;
    let src = Folder::new();
    let p = temp_file(&src, "big.bin", &vec![3u8; 40_000_000]);
    let sent = send(&b, &phone, vec![p]).await.unwrap();
    let (_head, _send, mut recv) = accept(&phone).await;
    until("sending", || b.seen.states(true).contains(&"running")).await;
    assert!(b.hub.cancel(sent[0].id));
    let mut buf = vec![0u8; 1 << 16];
    let end = timeout(WAIT, async {
        loop {
            match recv.read(&mut buf).await {
                Ok(_) => continue,
                Err(e) => break e,
            }
        }
    })
    .await
    .unwrap();
    assert!(
        matches!(end, quinn::ReadError::Reset(c) if c.into_inner() == 1),
        "{end:?}"
    );
    until("cancelled", || b.seen.ended(true).len() == 1).await;
    assert_eq!(b.seen.ended(true)[0].state, "cancelled");
}

#[tokio::test]
async fn the_phone_cancels_a_send() {
    let (b, phone) = bench(7).await;
    let src = Folder::new();
    let p = temp_file(&src, "big.bin", &vec![3u8; 40_000_000]);
    send(&b, &phone, vec![p]).await.unwrap();
    let (_head, _send, mut recv) = accept(&phone).await;
    let mut buf = [0u8; 1024];
    let _ = recv.read(&mut buf).await;
    let _ = recv.stop(1u32.into());
    until("cancelled", || b.seen.ended(true).len() == 1).await;
    assert_eq!(b.seen.ended(true)[0].state, "cancelled");
}

#[tokio::test]
async fn eight_slots_are_shared_by_both_directions() {
    let (b, phone) = bench(7).await;
    // Six streams from the phone stay open, with no byte after their head.
    let mut open = Vec::new();
    for i in 0..6 {
        let (mut send, recv) = phone.conn.open_bi().await.unwrap();
        write_frame(&mut send, &file(20, i, 6, "held.bin", Some(100)))
            .await
            .unwrap();
        open.push((send, recv));
    }
    until("six in", || {
        b.seen
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.state == "waiting" && !e.outgoing)
            .count()
            == 6
    })
    .await;
    let src = Folder::new();
    let paths: Vec<_> = (0..3)
        .map(|i| temp_file(&src, &format!("o{i}.bin"), &[1; 10]))
        .collect();
    send(&b, &phone, paths).await.unwrap();
    // Two of the PC's files take the last two slots; the third is held back by the two-at-once rule.
    let (h1, _s1, _r1) = accept(&phone).await;
    let (h2, _s2, _r2) = accept(&phone).await;
    assert!(matches!(
        (h1, h2),
        (FromPc::File { .. }, FromPc::File { .. })
    ));
    // All eight are taken: a new stream from the phone gets no handling until one is freed.
    let (mut more, mut more_recv) = phone.conn.open_bi().await.unwrap();
    write_frame(
        &mut more,
        &FromPhone::Text {
            text: "later".into(),
            sensitive: false,
        },
    )
    .await
    .unwrap();
    let _ = more.finish();
    assert!(timeout(
        Duration::from_millis(500),
        transfer::read_answer(&mut more_recv)
    )
    .await
    .is_err());
    assert!(b.seen.texts.lock().unwrap().is_empty());
    // One of the six ends: the waiting text goes through.
    let (mut s, _r) = open.remove(0);
    s.reset(0u32.into()).unwrap();
    assert_eq!(
        timeout(WAIT, transfer::read_answer(&mut more_recv))
            .await
            .unwrap(),
        Some(TransferAnswer::Saved)
    );
}

#[tokio::test]
async fn a_batch_of_files_that_each_take_longer_than_the_quiet_time_gets_one_notice() {
    let (b, phone) = bench(7).await;
    // Three files in flight together; the first ends while the others are still running, and
    // more than the quiet time (500 ms) goes by before they end.
    let mut open = Vec::new();
    for i in 0..3u32 {
        let (mut send, recv) = phone.conn.open_bi().await.unwrap();
        write_frame(
            &mut send,
            &file(20, i, 3, &format!("slow{i}.bin"), Some(10)),
        )
        .await
        .unwrap();
        send.write_all(b"12345").await.unwrap();
        open.push((send, recv));
    }
    until("all three started", || {
        b.seen
            .states(false)
            .iter()
            .filter(|s| **s == "waiting")
            .count()
            == 3
    })
    .await;
    let finish = |(mut send, mut recv): (quinn::SendStream, quinn::RecvStream)| async move {
        send.write_all(b"67890").await.unwrap();
        send.finish().unwrap();
        transfer::read_answer(&mut recv).await
    };
    assert_eq!(finish(open.remove(0)).await, Some(TransferAnswer::Saved));
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(
        b.seen.received.lock().unwrap().is_empty(),
        "no notice while a file of the batch still runs"
    );
    for one in open {
        assert_eq!(finish(one).await, Some(TransferAnswer::Saved));
    }
    until("the notice", || !b.seen.received.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let notices = b.seen.received.lock().unwrap().clone();
    assert_eq!(notices.len(), 1, "one notice per batch");
    assert_eq!((notices[0].saved, notices[0].total), (3, 3));
}

/// A scanner may hold a new file for a moment: the move waits it out.
#[cfg(windows)]
#[test]
fn a_new_file_held_for_a_moment_is_still_put_in_place() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = Folder::new();
    let from = dir.0.join(".anyleap-part-held.part");
    std::fs::write(&from, b"big").unwrap();
    // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE: a move is a sharing violation.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1 | 2)
        .open(&from)
        .unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        drop(held);
    });
    let to = place(&from, &dir.0, "final.bin").expect("the move waits for the hold to end");
    release.join().unwrap();
    assert_eq!(std::fs::read(to).unwrap(), b"big");
    assert_eq!(dir.names(), ["final.bin"]);
}

#[test]
fn leftovers_go_at_start_once_per_run_and_a_missing_folder_is_never_made() {
    let dir = Folder::new();
    let ours = dir.0.join(".anyleap-part-old.part");
    let theirs = dir.0.join("keep.part");
    std::fs::write(&ours, b"old").unwrap();
    std::fs::write(&theirs, b"keep").unwrap();
    clean_once(&dir.0);
    assert!(!ours.exists(), "the crash leftover is removed");
    assert!(theirs.exists(), "only this feature's own pattern goes");
    // A partial file of this run is never taken for a leftover by a later call.
    std::fs::write(&ours, b"in flight").unwrap();
    clean_once(&dir.0);
    assert!(ours.exists());
    // A folder that is not there is not made for this.
    let missing = dir.0.join("nope");
    clean_once(&missing);
    assert!(!missing.exists());
}
