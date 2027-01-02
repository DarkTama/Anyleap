//! The Gallery and apps over the real link on loopback, with temporary folders. A raw stand-in
//! phone answers the PC's requests from a script; the installed app's folders, the real receive
//! folder and the real clipboard are never touched.
use super::media::*;
use super::streams_tests::{phone, rig, Phone, Rig};
use super::transfers::FreeSpace;
use crate::transfer_paths::ResolvedReceiveDir;
use anyleap_proto::framing::write_frame;
use anyleap_proto::phone::PhoneMsg;
use anyleap_proto::transfer::{self, Cancel, FromPc, MediaItemWire, MediaMode, TransferAnswer};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(8);

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("anyleap-media-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Every file under the folder, as paths relative to it, sorted.
    fn files(&self) -> Vec<String> {
        fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    out.push(
                        path.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, &self.0, &mut out);
        out.sort();
        out
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn item(id: &str, name: &str, video: bool) -> MediaItemWire {
    MediaItemWire {
        id: id.into(),
        video,
        name: name.into(),
        album: "Camera".into(),
        mime: if video { "video/mp4" } else { "image/jpeg" }.into(),
        taken_ms: 1_000,
        modified_ms: 2_000,
        size: 10,
        width: 4,
        height: 3,
        duration_ms: video.then_some(1_000),
    }
}

/// What the stand-in phone does for one id.
#[derive(Clone)]
enum Act {
    Bytes(Vec<u8>),
    Gone,
    NotAllowed,
    /// Announces this many bytes and sends them (for a thumbnail over the limit).
    Announce(u64),
    /// Announces `size` and sends fewer.
    Short {
        size: u64,
        send: usize,
    },
    /// Answers only when the test lets it.
    Hold(Vec<u8>),
}

#[derive(Default)]
struct Script {
    version: String,
    items: Vec<MediaItemWire>,
    acts: HashMap<String, Act>,
    list_delay: Duration,
    /// Send only this many items of the list and then reset.
    cut_list_after: Option<usize>,
    /// Close the whole connection while the list is being sent.
    drop_link_on_list: bool,
    known: Vec<Option<String>>,
    originals: usize,
}

struct Stand {
    script: Mutex<Script>,
    lists: AtomicUsize,
    thumbs_now: AtomicUsize,
    thumbs_max: AtomicUsize,
    release: Notify,
}

impl Stand {
    fn new(items: Vec<MediaItemWire>, version: &str) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(Script {
                version: version.into(),
                items,
                ..Script::default()
            }),
            lists: AtomicUsize::new(0),
            thumbs_now: AtomicUsize::new(0),
            thumbs_max: AtomicUsize::new(0),
            release: Notify::new(),
        })
    }

    fn act(&self, id: &str, act: Act) {
        self.script.lock().unwrap().acts.insert(id.into(), act);
    }
}

type Open = (quinn::SendStream, quinn::RecvStream);

async fn bytes_answer(send: quinn::SendStream, size: Option<u64>, body: Vec<u8>) {
    let answer = TransferAnswer::Bytes {
        size,
        mime: "image/jpeg".into(),
    };
    transfer::serve(
        send,
        &answer,
        Some(std::io::Cursor::new(body)),
        |_| {},
        &Cancel::new(),
    )
    .await;
}

async fn answer_only(mut send: quinn::SendStream, mut recv: quinn::RecvStream, a: TransferAnswer) {
    transfer::refuse(&mut send, &mut recv, a).await;
}

async fn serve_one(conn: quinn::Connection, stand: Arc<Stand>, (send, mut recv): Open) {
    let Some(head) = transfer::read_head::<FromPc>(&mut recv).await else {
        return;
    };
    match head {
        FromPc::MediaList { known } => {
            stand.lists.fetch_add(1, Ordering::SeqCst);
            let (delay, version, items, cut, drop_link) = {
                let mut s = stand.script.lock().unwrap();
                s.known.push(known.clone());
                (
                    s.list_delay,
                    s.version.clone(),
                    s.items.clone(),
                    s.cut_list_after,
                    s.drop_link_on_list,
                )
            };
            tokio::time::sleep(delay).await;
            if known.as_deref() == Some(version.as_str()) {
                answer_only(send, recv, TransferAnswer::Unchanged).await;
            } else if drop_link {
                conn.close(9u32.into(), b"gone");
            } else if let Some(n) = cut {
                let mut send = send;
                let total = items.len() as u32;
                write_frame(&mut send, &TransferAnswer::List { version, total })
                    .await
                    .unwrap();
                write_frame(&mut send, &items[..n].to_vec()).await.unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
                send.reset(0u32.into()).unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
            } else {
                transfer::serve_list(send, version, items).await.unwrap();
            }
        }
        FromPc::MediaThumb { id, .. } => {
            let now = stand.thumbs_now.fetch_add(1, Ordering::SeqCst) + 1;
            stand.thumbs_max.fetch_max(now, Ordering::SeqCst);
            let act = stand.script.lock().unwrap().acts.get(&id).cloned();
            reply(send, recv, act, &stand).await;
            stand.thumbs_now.fetch_sub(1, Ordering::SeqCst);
        }
        FromPc::MediaOriginal { id } => {
            stand.script.lock().unwrap().originals += 1;
            let act = stand.script.lock().unwrap().acts.get(&id).cloned();
            reply(send, recv, act, &stand).await;
        }
        FromPc::AppIcon { package, .. } => {
            let act = stand.script.lock().unwrap().acts.get(&package).cloned();
            reply(send, recv, act, &stand).await;
        }
        // The camera, screen, PC sound and Flex are no part of these tests.
        FromPc::Cameras {}
        | FromPc::Camera { .. }
        | FromPc::CameraEnd {}
        | FromPc::Screen { .. }
        | FromPc::Mirror { .. }
        | FromPc::ScreenEnd {}
        | FromPc::PcSound { .. }
        | FromPc::PcSoundEnd {}
        | FromPc::PhoneSound { .. }
        | FromPc::PhoneSoundEnd {}
        | FromPc::PhoneMic { .. }
        | FromPc::PhoneMicEnd {}
        | FromPc::Flex { .. }
        | FromPc::FlexDo { .. }
        | FromPc::FlexEnd { .. } => {}
        FromPc::File { .. } => {
            answer_only(send, recv, TransferAnswer::NotAllowed).await;
        }
    }
}

async fn reply(send: quinn::SendStream, recv: quinn::RecvStream, act: Option<Act>, stand: &Stand) {
    match act {
        Some(Act::Bytes(b)) => bytes_answer(send, Some(b.len() as u64), b).await,
        Some(Act::Gone) => answer_only(send, recv, TransferAnswer::Gone).await,
        Some(Act::NotAllowed) | None => answer_only(send, recv, TransferAnswer::NotAllowed).await,
        Some(Act::Announce(n)) => bytes_answer(send, Some(n), vec![1u8; n as usize]).await,
        Some(Act::Short { size, send: n }) => bytes_answer(send, Some(size), vec![1u8; n]).await,
        Some(Act::Hold(b)) => {
            stand.release.notified().await;
            bytes_answer(send, Some(b.len() as u64), b).await
        }
    }
}

/// The stand-in answers every stream the PC opens on `phone`'s connection.
fn start_phone(phone: &Phone, stand: &Arc<Stand>) {
    let (conn, stand) = (phone.conn.clone(), stand.clone());
    tokio::spawn(async move {
        while let Ok(open) = conn.accept_bi().await {
            tokio::spawn(serve_one(conn.clone(), stand.clone(), open));
        }
    });
}

#[derive(Default, Clone)]
struct Seen {
    changed: Arc<Mutex<Vec<String>>>,
    progress: Arc<Mutex<Vec<MediaProgress>>>,
    free: Arc<Mutex<Option<u64>>>,
}

struct Bench {
    rig: Rig,
    hub: Arc<MediaHub>,
    stand: Arc<Stand>,
    seen: Seen,
    cache: Folder,
    phone: Phone,
}

async fn bench(items: Vec<MediaItemWire>) -> Bench {
    bench_caps(items, u64::MAX, u64::MAX).await
}

async fn bench_caps(items: Vec<MediaItemWire>, thumb_cap: u64, original_cap: u64) -> Bench {
    let rig = rig().await;
    let phone = phone(&rig, 7).await;
    let stand = Stand::new(items, "v1");
    start_phone(&phone, &stand);
    let (hub, seen, cache) = (
        Arc::new(MediaHub::default()),
        Seen::default(),
        Folder::new(),
    );
    let free = seen.free.clone();
    let free_space: FreeSpace = Arc::new(move |_| *free.lock().unwrap());
    let (changed, progress) = (seen.changed.clone(), seen.progress.clone());
    hub.set_env(MediaEnv {
        cache_root: cache.0.clone(),
        thumb_cap,
        original_cap,
        free_space,
        changed: Arc::new(move |d| changed.lock().unwrap().push(d.to_string())),
        progress: Arc::new(move |p| progress.lock().unwrap().push(p)),
    });
    Bench {
        rig,
        hub,
        stand,
        seen,
        cache,
        phone,
    }
}

impl Bench {
    fn id(&self) -> &str {
        &self.phone.device_id
    }

    async fn list(&self, refresh: bool) -> Result<Arc<Snapshot>, MediaError> {
        self.hub.list(&self.rig.server, self.id(), refresh).await
    }

    async fn thumb(&self, id: &str) -> Result<Option<PathBuf>, MediaError> {
        self.hub.thumb(&self.rig.server, self.id(), id).await
    }

    fn changes(&self) -> usize {
        self.seen.changed.lock().unwrap().len()
    }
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

fn jpeg() -> Vec<u8> {
    vec![0xFF, 0xD8, 1, 2, 3, 0xFF, 0xD9]
}

// --- road, names -----------------------------------------------------------------------

#[test]
fn the_road_is_chosen_per_call() {
    use MediaMode::*;
    let table = [
        // companion: proto + last mode -> road
        (Some((7, Some(All))), Road::Companion),
        (Some((7, Some(Limited))), Road::Companion),
        (Some((7, Some(Chosen))), Road::Companion),
        (Some((7, Some(Off))), Road::Off),
        (Some((7, None)), Road::Off),
        (Some((6, Some(All))), Road::Nothing),
        (None, Road::Nothing),
    ];
    for (companion, want) in table {
        assert_eq!(choose_road(companion), want, "{companion:?}");
    }
}

#[test]
fn a_cache_name_is_a_hash_for_any_id_and_the_roads_never_share_one() {
    let hostile = [
        "../../evil",
        "C:\\Windows\\system32\\x",
        "a\0b",
        "con",
        "img:1/../../2",
        &"x".repeat(300),
        "",
        "..",
    ];
    let mut seen = std::collections::HashSet::new();
    for id in hostile {
        let name = cache_name("dev", "companion", "thumb", id, 5, "jpg");
        let (stem, ext) = name.rsplit_once('.').unwrap();
        assert_eq!(ext, "jpg");
        assert_eq!(stem.len(), 64, "{name}");
        assert!(stem.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
        assert!(seen.insert(name), "two ids gave one name");
    }
    let base = cache_name("dev", "companion", "thumb", "img:1", 5, "jpg");
    for other in [
        cache_name("dev2", "companion", "thumb", "img:1", 5, "jpg"),
        cache_name("dev", "adb", "thumb", "img:1", 5, "jpg"),
        cache_name("dev", "companion", "orig", "img:1", 5, "jpg"),
        cache_name("dev", "companion", "thumb", "img:1", 6, "jpg"),
        cache_name("dev", "companion", "thumb", "img:2", 5, "jpg"),
    ] {
        assert_ne!(base, other);
    }
    assert_ne!(
        thumb_dir(std::path::Path::new("r"), "a"),
        thumb_dir(std::path::Path::new("r"), "b")
    );
}

// --- the list ----------------------------------------------------------------------------

#[tokio::test]
async fn every_mode_but_off_lists_and_off_drops_the_list_and_the_cache() {
    let b = bench(vec![item("img:1", "a.jpg", false)]).await;
    b.stand.act("img:1", Act::Bytes(jpeg()));
    for mode in [MediaMode::All, MediaMode::Limited, MediaMode::Chosen] {
        b.hub.announce(&b.rig.server, b.id(), mode);
        until("announced", || b.hub.mode(b.id()) == Some(mode)).await;
        let list = b.list(true).await.unwrap();
        assert_eq!(list.items.len(), 1);
    }
    let thumb = b.thumb("img:1").await.unwrap().unwrap();
    assert!(thumb.exists());
    let before = b.changes();
    b.hub.announce(&b.rig.server, b.id(), MediaMode::Off);
    until("told", || b.changes() > before).await;
    assert!(
        b.hub.held(b.id()).is_none(),
        "the list in memory is dropped"
    );
    assert_eq!(b.list(false).await.err(), Some(MediaError::Off));
    until("the cache is wiped", || b.cache.files().is_empty()).await;
}

#[tokio::test]
async fn unchanged_keeps_the_list_and_the_version_is_sent_back() {
    let b = bench(vec![item("img:1", "a.jpg", false)]).await;
    let first = b.list(false).await.unwrap();
    let second = b.list(true).await.unwrap();
    assert!(
        Arc::ptr_eq(&first, &second),
        "Unchanged keeps the list as it is"
    );
    assert_eq!(
        b.stand.script.lock().unwrap().known,
        [None, Some("v1".to_string())]
    );
}

#[tokio::test]
async fn a_list_cut_short_keeps_the_old_one() {
    let b = bench(vec![item("a", "a.jpg", false), item("b", "b.jpg", false)]).await;
    let first = b.list(false).await.unwrap();
    {
        let mut s = b.stand.script.lock().unwrap();
        s.version = "v2".into();
        s.items = vec![
            item("a", "a.jpg", false),
            item("b", "b.jpg", false),
            item("c", "c.jpg", false),
        ];
        s.cut_list_after = Some(1);
    }
    assert!(b.list(true).await.is_err());
    let kept = b.hub.held(b.id()).unwrap();
    assert!(Arc::ptr_eq(&first, &kept));
    assert_eq!(kept.version, "v1");
}

#[tokio::test]
async fn the_link_lost_during_the_list_is_an_error_and_keeps_the_old_list() {
    let b = bench(vec![item("a", "a.jpg", false)]).await;
    let first = b.list(false).await.unwrap();
    {
        let mut s = b.stand.script.lock().unwrap();
        s.version = "v2".into();
        s.drop_link_on_list = true;
    }
    assert!(b.list(true).await.is_err());
    assert!(Arc::ptr_eq(&first, &b.hub.held(b.id()).unwrap()));
}

#[tokio::test]
async fn requests_that_come_together_share_one_fetch() {
    let b = bench(vec![item("a", "a.jpg", false)]).await;
    b.stand.script.lock().unwrap().list_delay = Duration::from_millis(300);
    let (a, c, d) = tokio::join!(b.list(false), b.list(false), b.list(true));
    assert!(a.is_ok() && c.is_ok() && d.is_ok());
    assert_eq!(b.stand.lists.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn photos_turned_off_while_the_list_comes_leaves_nothing() {
    let b = bench(vec![item("a", "a.jpg", false)]).await;
    b.stand.script.lock().unwrap().list_delay = Duration::from_millis(400);
    let pending = {
        let (hub, server, id) = (b.hub.clone(), b.rig.server.clone(), b.id().to_string());
        tokio::spawn(async move { hub.list(&server, &id, false).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    b.hub.announce(&b.rig.server, b.id(), MediaMode::Off);
    let got = pending.await.unwrap();
    assert_eq!(got.err(), Some(MediaError::Off));
    assert!(b.hub.held(b.id()).is_none());
}

#[tokio::test]
async fn the_same_mode_again_asks_again_and_what_is_gone_leaves_view_and_cache() {
    let b = bench(vec![item("a", "a.jpg", false), item("b", "b.jpg", false)]).await;
    b.stand.act("a", Act::Bytes(jpeg()));
    b.stand.act("b", Act::Bytes(jpeg()));
    b.list(false).await.unwrap();
    let (ta, tb) = (
        b.thumb("a").await.unwrap().unwrap(),
        b.thumb("b").await.unwrap().unwrap(),
    );
    assert!(ta.exists() && tb.exists());
    // The user took picture b away on the phone; the mode stays the same.
    {
        let mut s = b.stand.script.lock().unwrap();
        s.version = "v2".into();
        s.items = vec![item("a", "a.jpg", false)];
    }
    let before = b.changes();
    b.hub.announce(&b.rig.server, b.id(), MediaMode::Chosen);
    until("the view is told", || b.changes() > before).await;
    let list = b.hub.held(b.id()).unwrap();
    assert_eq!(
        list.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["a"]
    );
    assert!(ta.exists(), "what is still allowed stays cached");
    assert!(!tb.exists(), "what is gone leaves the disk cache");
    assert_eq!(
        b.stand
            .script
            .lock()
            .unwrap()
            .known
            .last()
            .unwrap()
            .as_deref(),
        Some("v1"),
        "it asked with the version it holds"
    );
}

#[tokio::test]
async fn the_connection_ending_drops_the_mode_and_the_list() {
    let b = bench(vec![item("a", "a.jpg", false)]).await;
    b.hub.announce(&b.rig.server, b.id(), MediaMode::All);
    b.list(false).await.unwrap();
    b.hub.forget(b.id());
    assert_eq!(b.hub.mode(b.id()), None);
    assert!(b.hub.held(b.id()).is_none());
}

#[tokio::test]
async fn the_mode_the_phone_announces_reaches_the_server_events() {
    let b = bench(vec![]).await;
    let mut events = b.rig.server.subscribe();
    let mut phone = b.phone;
    write_frame(
        &mut phone.control.0,
        &PhoneMsg::MediaAccess {
            mode: MediaMode::Chosen,
        },
    )
    .await
    .unwrap();
    let got = timeout(WAIT, async {
        loop {
            if let Ok(super::server::ServerEvent::MediaAccess { device_id, mode }) =
                events.recv().await
            {
                return (device_id, mode);
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(got, (phone.device_id.clone(), MediaMode::Chosen));
}

// --- thumbnails -------------------------------------------------------------------------

#[tokio::test]
async fn a_thumbnail_is_cached_under_a_hash_for_a_hostile_id() {
    let hostile = "../../evil\\..\\x:y";
    let b = bench(vec![item(hostile, "..\\..\\a.jpg", false)]).await;
    b.stand.act(hostile, Act::Bytes(jpeg()));
    b.list(false).await.unwrap();
    let path = b.thumb(hostile).await.unwrap().unwrap();
    assert!(path.starts_with(&b.cache.0));
    assert_eq!(std::fs::read(&path).unwrap(), jpeg());
    for file in b.cache.files() {
        let name = file.rsplit(['\\', '/']).next().unwrap();
        assert!(!name.contains("evil") && name.len() == 68, "{file}");
    }
    // The second ask does not go to the phone.
    let again = b.thumb(hostile).await.unwrap().unwrap();
    assert_eq!(path, again);
}

#[tokio::test]
async fn a_thumbnail_over_the_limit_or_of_the_wrong_size_is_refused_and_leaves_nothing() {
    let b = bench(vec![
        item("big", "a.jpg", false),
        item("short", "b.jpg", false),
    ])
    .await;
    b.stand.act("big", Act::Announce(MAX_THUMB_BYTES + 1));
    b.stand.act(
        "short",
        Act::Short {
            size: 100,
            send: 50,
        },
    );
    b.list(false).await.unwrap();
    assert_eq!(b.thumb("big").await.err(), Some(MediaError::TooLarge));
    assert_eq!(b.thumb("short").await.err(), Some(MediaError::Failed));
    assert!(b.cache.files().is_empty(), "{:?}", b.cache.files());
}

#[tokio::test]
async fn gone_takes_the_item_out_and_not_allowed_asks_the_list_again() {
    let b = bench(vec![item("a", "a.jpg", false), item("b", "b.jpg", false)]).await;
    b.stand.act("a", Act::Gone);
    b.stand.act("b", Act::NotAllowed);
    b.list(false).await.unwrap();
    let before = b.changes();
    // Neither is an error for the view: no toast per picture.
    assert_eq!(b.thumb("a").await, Ok(None));
    assert!(b
        .hub
        .held(b.id())
        .unwrap()
        .items
        .iter()
        .all(|i| i.id != "a"));
    assert!(b.changes() > before);
    let lists = b.stand.lists.load(Ordering::SeqCst);
    assert_eq!(b.thumb("b").await, Ok(None));
    until("the list is asked again", || {
        b.stand.lists.load(Ordering::SeqCst) > lists
    })
    .await;
}

#[tokio::test]
async fn thumbnails_take_at_most_four_slots_so_eight_are_shared_with_everything_else() {
    let items: Vec<_> = (0..8)
        .map(|i| item(&format!("i{i}"), "a.jpg", false))
        .collect();
    let b = bench(items).await;
    for i in 0..8 {
        b.stand.act(&format!("i{i}"), Act::Hold(jpeg()));
    }
    b.list(false).await.unwrap();
    let mut asks = Vec::new();
    for i in 0..8 {
        let (hub, server, id) = (b.hub.clone(), b.rig.server.clone(), b.id().to_string());
        asks.push(tokio::spawn(async move {
            hub.thumb(&server, &id, &format!("i{i}")).await
        }));
    }
    until("four thumbnails are asked", || {
        b.stand.thumbs_now.load(Ordering::SeqCst) == 4
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        b.stand.thumbs_now.load(Ordering::SeqCst),
        4,
        "never more than four"
    );
    // Four slots are still free for a file and the rest: all of them can be taken now.
    let mut taken = Vec::new();
    for _ in 0..4 {
        taken.push(b.rig.server.open_stream(b.id()).await.unwrap());
    }
    let ninth = timeout(Duration::from_millis(300), b.rig.server.open_stream(b.id())).await;
    assert!(ninth.is_err(), "the eight slots are all in use now");
    drop(taken);
    // `notify_one` keeps one permit at most, so a release that comes before its holder waits
    // is lost: keep releasing until each ask is answered.
    for mut ask in asks {
        let answer = timeout(WAIT, async {
            loop {
                b.stand.release.notify_one();
                tokio::select! {
                    done = &mut ask => break done,
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                }
            }
        })
        .await
        .expect("every thumbnail is answered once released");
        assert!(answer.unwrap().unwrap().is_some());
    }
    assert!(b.stand.thumbs_max.load(Ordering::SeqCst) <= 4);
}

// --- originals, saves ----------------------------------------------------------------

fn dir_of(folder: &Folder) -> ResolvedReceiveDir {
    ResolvedReceiveDir {
        path: folder.0.clone(),
        fallback_from: None,
    }
}

#[tokio::test]
async fn a_save_goes_through_a_partial_file_under_a_safe_name_and_never_replaces() {
    let b = bench(vec![item("v", "..\\..\\bad:name?.mp4", true)]).await;
    b.stand.act("v", Act::Bytes(b"movie".to_vec()));
    b.list(false).await.unwrap();
    let out = Folder::new();
    let one = b
        .hub
        .save(&b.rig.server, b.id(), "v", &dir_of(&out))
        .await
        .unwrap();
    let two = b
        .hub
        .save(&b.rig.server, b.id(), "v", &dir_of(&out))
        .await
        .unwrap();
    assert_eq!(std::fs::read(&one).unwrap(), b"movie");
    assert_ne!(one, two, "a second save never replaces the first");
    let mut names = out.files();
    names.sort();
    assert_eq!(names, ["bad_name_ (1).mp4", "bad_name_.mp4"]);
    let last = b.seen.progress.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.state, "saved");
}

#[tokio::test]
async fn a_save_of_what_is_not_a_picture_or_video_asks_nothing_and_leaves_no_file() {
    let b = bench(vec![item("x", "picture.jpg.exe", false)]).await;
    b.stand.act("x", Act::Bytes(b"program".to_vec()));
    b.list(false).await.unwrap();
    let out = Folder::new();
    let saved = b.hub.save(&b.rig.server, b.id(), "x", &dir_of(&out)).await;
    assert_eq!(saved, Err(MediaError::Failed));
    assert!(out.files().is_empty());
    assert!(
        b.seen.progress.lock().unwrap().is_empty(),
        "nothing was downloaded"
    );
}

#[tokio::test]
async fn a_camera_format_that_cannot_be_opened_here_is_still_saved() {
    let b = bench(vec![item("r", "IMG.dng", false)]).await;
    b.stand.act("r", Act::Bytes(b"raw".to_vec()));
    b.list(false).await.unwrap();
    let out = Folder::new();
    let saved = b.hub.save(&b.rig.server, b.id(), "r", &dir_of(&out)).await;
    assert_eq!(std::fs::read(saved.unwrap()).unwrap(), b"raw");
}

#[tokio::test]
async fn a_save_with_the_wrong_size_or_no_room_leaves_no_file() {
    let b = bench(vec![item("s", "a.mp4", true), item("n", "b.mp4", true)]).await;
    b.stand.act(
        "s",
        Act::Short {
            size: 100,
            send: 10,
        },
    );
    b.stand.act("n", Act::Bytes(vec![0; 1000]));
    b.list(false).await.unwrap();
    let out = Folder::new();
    assert_eq!(
        b.hub
            .save(&b.rig.server, b.id(), "s", &dir_of(&out))
            .await
            .err(),
        Some(MediaError::Failed)
    );
    *b.seen.free.lock().unwrap() = Some(10);
    assert_eq!(
        b.hub
            .save(&b.rig.server, b.id(), "n", &dir_of(&out))
            .await
            .err(),
        Some(MediaError::NoSpace)
    );
    assert!(out.files().is_empty(), "{:?}", out.files());
}

#[tokio::test]
async fn cancelling_a_big_save_stops_it_and_leaves_no_file() {
    let b = bench(vec![item("v", "big.mp4", true)]).await;
    b.stand.act("v", Act::Hold(vec![7; 1000]));
    b.list(false).await.unwrap();
    let out = Folder::new();
    let task = {
        let (hub, server, id, dir) = (
            b.hub.clone(),
            b.rig.server.clone(),
            b.id().to_string(),
            dir_of(&out),
        );
        tokio::spawn(async move { hub.save(&server, &id, "v", &dir).await })
    };
    until("the save runs", || {
        b.stand.thumbs_now.load(Ordering::SeqCst) == 0
            && b.stand.script.lock().unwrap().originals == 1
    })
    .await;
    assert!(b.hub.cancel(b.id(), "v"));
    assert_eq!(task.await.unwrap().err(), Some(MediaError::Cancelled));
    assert!(out.files().is_empty(), "{:?}", out.files());
    assert!(!b.hub.cancel(b.id(), "v"), "nothing is left to cancel");
}

#[tokio::test]
async fn an_original_is_cached_for_opening_and_a_picture_gone_is_told() {
    let b = bench(vec![item("p", "a.jpg", false), item("g", "b.jpg", false)]).await;
    b.stand.act("p", Act::Bytes(b"pixels".to_vec()));
    b.stand.act("g", Act::Gone);
    b.list(false).await.unwrap();
    let path = b.hub.original(&b.rig.server, b.id(), "p").await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"pixels");
    let again = b.hub.original(&b.rig.server, b.id(), "p").await.unwrap();
    assert_eq!(path, again);
    assert_eq!(
        b.stand.script.lock().unwrap().originals,
        1,
        "the second open came from the cache"
    );
    assert_eq!(
        b.hub.original(&b.rig.server, b.id(), "g").await.err(),
        Some(MediaError::Gone)
    );
    assert!(
        b.cache.files().iter().all(|f| !f.contains(".part")),
        "{:?}",
        b.cache.files()
    );
}

// --- the two caches ----------------------------------------------------------------------

fn cached(b: &Bench, folder: &str) -> Vec<String> {
    b.cache
        .files()
        .into_iter()
        .filter(|f| f.replace('\\', "/").starts_with(&format!("{folder}/")))
        .collect()
}

#[tokio::test]
async fn thumbnails_alone_stay_under_their_cap() {
    let many: Vec<_> = (0..70)
        .map(|n| item(&format!("t{n}"), &format!("{n}.jpg"), false))
        .collect();
    let b = bench_caps(many, 10 * 1000, u64::MAX).await;
    for n in 0..70 {
        b.stand.act(&format!("t{n}"), Act::Bytes(vec![7u8; 1000]));
    }
    b.list(false).await.unwrap();
    for n in 0..70 {
        let path = b.thumb(&format!("t{n}")).await.unwrap().unwrap();
        assert!(path.exists(), "the thumbnail just written stays");
    }
    let left = cached(&b, "thumbs").len();
    // Looked at every 32nd write, so up to 31 may follow the last look.
    assert!(left <= 10 + 31, "{left} thumbnails left over a cap of 10");
    assert!(left < 70);
}

#[tokio::test]
async fn originals_and_thumbnails_never_push_each_other_out() {
    let items = vec![
        item("p", "a.jpg", false),
        item("q", "b.jpg", false),
        item("v", "c.mp4", true),
    ];
    // Room for one thumbnail, none for an original beyond the newest.
    let b = bench_caps(items, 1000, 100).await;
    b.stand.act("p", Act::Bytes(vec![1u8; 1000]));
    b.stand.act("q", Act::Bytes(vec![2u8; 1000]));
    b.list(false).await.unwrap();
    let thumb = b.thumb("p").await.unwrap().unwrap();
    let first = b.hub.original(&b.rig.server, b.id(), "p").await.unwrap();
    let second = b.hub.original(&b.rig.server, b.id(), "q").await.unwrap();
    assert!(thumb.exists(), "an original never pushes a thumbnail out");
    assert!(second.exists(), "the original just opened stays");
    assert!(!first.exists(), "the older original makes room");
    let t2 = b.thumb("q").await.unwrap().unwrap();
    assert!(t2.exists() && second.exists() && cached(&b, "thumbs").len() == 2);
}

#[tokio::test]
async fn an_original_bigger_than_its_cap_survives_until_it_is_opened() {
    let b = bench_caps(vec![item("v", "big.mp4", true)], u64::MAX, 100).await;
    b.stand.act("v", Act::Bytes(vec![9u8; 5000]));
    b.list(false).await.unwrap();
    let path = b.hub.original(&b.rig.server, b.id(), "v").await.unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 5000);
}

#[tokio::test]
async fn the_connection_ending_tells_the_view() {
    let b = bench(vec![]).await;
    b.hub.announce(&b.rig.server, b.id(), MediaMode::All);
    until("the announce was told", || {
        !b.seen.changed.lock().unwrap().is_empty()
    })
    .await;
    b.seen.changed.lock().unwrap().clear();
    b.hub.forget(b.id());
    assert_eq!(*b.seen.changed.lock().unwrap(), [b.id().to_string()]);
}

#[test]
fn the_asset_scope_covers_the_thumbnails_and_never_the_originals() {
    let conf: serde_json::Value =
        serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let scope: Vec<String> = conf["app"]["security"]["assetProtocol"]["scope"]
        .as_array()
        .expect("an asset scope")
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let thumbs = format!("$APPCACHE/{CACHE_FOLDER}/{THUMB_FOLDER}/**");
    assert!(scope.contains(&thumbs), "{scope:?} lacks {thumbs}");
    // A scope entry that would also let the originals through: the whole cache folder, or the
    // originals folder itself.
    for entry in &scope {
        let e = entry.trim_end_matches("/**").trim_end_matches('/');
        assert!(
            e != format!("$APPCACHE/{CACHE_FOLDER}")
                && !e.contains(ORIGINAL_FOLDER)
                && e != "$APPCACHE"
                && !e.contains('*'),
            "{entry} reaches the originals"
        );
    }
}

#[tokio::test]
async fn no_part_of_a_thumbnail_path_starts_with_a_dot() {
    let b = bench(vec![item("a", "a.jpg", false)]).await;
    b.stand.act("a", Act::Bytes(jpeg()));
    b.list(false).await.unwrap();
    let path = b.thumb("a").await.unwrap().unwrap();
    let below = path.strip_prefix(&b.cache.0).unwrap();
    assert!(below.starts_with(THUMB_FOLDER));
    for part in below.components() {
        let part = part.as_os_str().to_string_lossy();
        assert!(!part.starts_with('.'), "{part}: `**` skips dotted parts");
    }
}

// --- icons ---------------------------------------------------------------------------------

#[tokio::test]
async fn icons_come_one_by_one_two_at_a_time_and_are_kept_for_the_run() {
    let b = bench(vec![]).await;
    for p in ["p.one", "p.two", "p.none", "p.big"] {
        b.stand.act(p, Act::Bytes(vec![1, 2, 3]));
    }
    b.stand.act("p.none", Act::Gone);
    b.stand.act("p.big", Act::Announce(MAX_ICON_BYTES + 1));
    let one = b.hub.icon(&b.rig.server, b.id(), "p.one").await.unwrap();
    assert_eq!(one.as_deref(), Some(&vec![1, 2, 3]));
    let again = b
        .hub
        .icon(&b.rig.server, b.id(), "p.one")
        .await
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&one.unwrap(), &again));
    assert_eq!(b.hub.icon(&b.rig.server, b.id(), "p.none").await, Ok(None));
    assert_eq!(
        b.hub.icon(&b.rig.server, b.id(), "p.big").await.err(),
        Some(MediaError::TooLarge)
    );
}
