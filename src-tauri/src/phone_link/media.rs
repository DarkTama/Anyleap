//! The phone's Gallery and apps over the Companion. The phone lists what its user allowed
//! (`MediaList`), and serves a thumbnail or an original by id; this file keeps the list per
//! phone, asks for pictures on streams of its own, and keeps what came on disk under names
//! that no id can steer. Names, ids, pictures and package names are never logged.
use super::server::LinkServer;
use super::transfer_names::safe_name;
use super::transfers::{clean_once, create_partial, place, FreeSpace};
use crate::transfer_paths::ResolvedReceiveDir;
use anyleap_proto::transfer::{
    self, may_open, Cancel, FromPc, MediaItemWire, MediaMode, Space, TransferAnswer, TransferState,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::timeout;

/// Event: what a phone allows, or its list, changed. Carries the device id.
pub const MEDIA_EVENT: &str = "phone-link-media";
/// Event: progress of a picture or video being saved or opened.
pub const MEDIA_PROGRESS_EVENT: &str = "phone-link-media-progress";

/// The size thumbnails are asked for, and the most one may weigh.
pub const THUMB_PX: u32 = 320;
pub const MAX_THUMB_BYTES: u64 = 2 * 1024 * 1024;
/// Icons are asked for at this size and may weigh this much.
pub const ICON_PX: u32 = 96;
pub const MAX_ICON_BYTES: u64 = 256 * 1024;
/// Thumbnail and icon requests at once per phone, so sharing and the control stream keep slots.
pub const THUMBS_AT_ONCE: usize = 4;
pub const ICONS_AT_ONCE: usize = 2;
/// The list has a limit of its own: a big gallery takes longer than an ordinary answer.
const LIST_WAIT: Duration = Duration::from_secs(180);
const MAX_ITEMS: u32 = 100_000;
const MAX_ID_BYTES: usize = 256;
const MAX_TEXT_CHARS: usize = 255;
/// What opened originals may use on disk.
const ORIGINALS_CAP_BYTES: u64 = 500 * 1024 * 1024;
const THUMB_CAP_BYTES: u64 = 100 * 1024 * 1024;
const REFUSED: quinn::VarInt = quinn::VarInt::from_u32(2);

/// Where the Gallery gets its pictures from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Road {
    Companion,
    /// The phone is reached over the Companion and photos are off: nothing to show.
    Off,
    Nothing,
}

/// The road for one call. `companion` is the protocol version and the last announced mode of a
/// connected Companion. The Companion is used when it speaks version 7 and photos are not off.
pub fn choose_road(companion: Option<(u32, Option<MediaMode>)>) -> Road {
    match companion {
        Some((proto, mode)) if may_open(proto) => match mode {
            Some(MediaMode::All | MediaMode::Limited | MediaMode::Chosen) => Road::Companion,
            Some(MediaMode::Off) | None => Road::Off,
        },
        _ => Road::Nothing,
    }
}

/// Why something from the phone could not be had. Never carries a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    Off,
    Offline(String),
    NotAllowed,
    Gone,
    NoSpace,
    TooLarge,
    Cancelled,
    Failed,
}

impl MediaError {
    pub fn message(&self) -> String {
        match self {
            Self::Off => "Photos are off on this phone".into(),
            Self::Offline(why) => why.clone(),
            Self::NotAllowed => "The phone no longer lets this PC see it".into(),
            Self::Gone => "It is no longer on the phone".into(),
            Self::NoSpace => "There is not enough room on this PC".into(),
            Self::TooLarge => "The phone sent more than expected".into(),
            Self::Cancelled => "Cancelled".into(),
            Self::Failed => "The phone could not give it. Try again".into(),
        }
    }
}

/// The phone's list as this PC holds it.
pub struct Snapshot {
    pub version: String,
    pub items: Vec<MediaItemWire>,
}

/// Progress of a save or an open, for the view.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaProgress {
    pub device_id: String,
    pub id: String,
    /// `running`, `saved`, `failed` or `cancelled`.
    pub state: &'static str,
    pub done: u64,
    pub size: Option<u64>,
}

/// Where it comes from and goes, so tests give it temporary folders.
#[derive(Clone)]
pub struct MediaEnv {
    pub cache_root: PathBuf,
    /// Caps of the two caches, kept apart so thumbnails and originals never push each other out.
    pub thumb_cap: u64,
    pub original_cap: u64,
    pub free_space: FreeSpace,
    /// Called with the device id when what the view shows may have changed.
    pub changed: Arc<dyn Fn(&str) + Send + Sync>,
    pub progress: Arc<dyn Fn(MediaProgress) + Send + Sync>,
}

#[derive(Default)]
struct Device {
    mode: Option<MediaMode>,
    list: Option<Arc<Snapshot>>,
    /// Counts finished list fetches; a request that waited reuses what another one fetched.
    generation: u64,
}

/// Icons kept for this run, by (device, package); `None` is a miss.
type IconMemory = HashMap<(String, String), Option<Arc<Vec<u8>>>>;

#[derive(Default)]
pub struct MediaHub {
    env: Mutex<Option<MediaEnv>>,
    devices: Mutex<HashMap<String, Device>>,
    fetching: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    thumb_slots: Mutex<HashMap<String, Arc<Semaphore>>>,
    icon_slots: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// Icons of this run; `None` for an app that has none to give.
    icons: Mutex<IconMemory>,
    active: Mutex<HashMap<(String, String), Cancel>>,
    /// Counts thumbnails written; the cache is looked at only every `EVICT_EVERY`.
    thumbs_written: AtomicU64,
}

/// How many thumbnails are written between two looks at the size of their cache.
const EVICT_EVERY: u64 = 32;

/// `abcd…` of a SHA-256, so no id or name ever becomes a file name.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(parts: &[&str], stamp: i64) -> String {
    let mut h = Sha256::new();
    for part in parts {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    h.update(stamp.to_le_bytes());
    hex(&h.finalize())
}

/// The cache folder under the app's cache dir, and the two folders in it. The front end loads
/// thumbnails through the asset protocol, so `tauri.conf.json` allows exactly
/// `$APPCACHE/{CACHE_FOLDER}/{THUMB_FOLDER}/**` and nothing of the originals.
pub const CACHE_FOLDER: &str = "phone_link_media";
pub const THUMB_FOLDER: &str = "thumbs";
pub const ORIGINAL_FOLDER: &str = "originals";

/// The folder of one phone's thumbnails; a hash of its device id under `thumbs`.
pub fn thumb_dir(root: &Path, device_id: &str) -> PathBuf {
    root.join(THUMB_FOLDER).join(&digest(&[device_id], 0)[..32])
}

/// The folder of one phone's originals (and the downloads on their way) under `originals`.
pub fn original_dir(root: &Path, device_id: &str) -> PathBuf {
    root.join(ORIGINAL_FOLDER)
        .join(&digest(&[device_id], 0)[..32])
}

/// The file name of a cached thumbnail or original: a hash of device, road, kind, id and
/// modified time, never the id. The road is part of it so the two roads share no entry.
pub fn cache_name(
    device_id: &str,
    road: &str,
    kind: &str,
    id: &str,
    modified_ms: i64,
    ext: &str,
) -> String {
    format!(
        "{}.{ext}",
        digest(&[device_id, road, kind, id], modified_ms)
    )
}

fn thumb_name(device_id: &str, item: &MediaItemWire) -> String {
    cache_name(
        device_id,
        "companion",
        "thumb",
        &item.id,
        item.modified_ms,
        "jpg",
    )
}

/// The extension an original is opened with, from its name and kind; none when it is not one
/// of the media types the Gallery opens.
fn original_ext(item: &MediaItemWire) -> Option<&'static str> {
    let kind = if item.video { "video" } else { "photo" };
    crate::phone_hub::media::allowed_media_extension(&item.name, kind)
}

fn original_name(device_id: &str, item: &MediaItemWire) -> Option<String> {
    let ext = original_ext(item)?;
    Some(cache_name(
        device_id,
        "companion",
        "orig",
        &item.id,
        item.modified_ms,
        ext,
    ))
}

/// Camera RAW, TIFF, JPEG XL and video containers this PC does not open itself but saves.
const SAVE_ONLY_EXTENSIONS: &[&str] = &[
    "3fr", "arw", "cr2", "cr3", "crw", "dcr", "dng", "erf", "iiq", "kdc", "mef", "mos", "mrw",
    "nef", "nrw", "orf", "pef", "raf", "raw", "rw2", "rwl", "sr2", "srf", "srw", "x3f", "tif",
    "tiff", "jxl", "3g2", "avi", "flv", "m2ts", "m2v", "mpeg", "mpg", "mts", "ts", "vob", "wmv",
];

/// Whether a file of this name may be saved: pictures and videos only, so the phone cannot
/// have a program saved as one.
fn savable(name: &str) -> bool {
    use crate::phone_hub::media::allowed_media_extension;
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    allowed_media_extension(name, "photo").is_some()
        || allowed_media_extension(name, "video").is_some()
        || ext.is_some_and(|e| SAVE_ONLY_EXTENSIONS.contains(&e.as_str()))
}

/// The list as it is let in: bounded, with ids that can be asked for, each id once.
fn clean_items(items: Vec<MediaItemWire>) -> Vec<MediaItemWire> {
    let mut seen = HashSet::new();
    let cut = |s: String| -> String { s.chars().take(MAX_TEXT_CHARS).collect() };
    items
        .into_iter()
        .filter(|i| !i.id.is_empty() && i.id.len() <= MAX_ID_BYTES)
        .filter(|i| seen.insert(i.id.clone()))
        .map(|mut i| {
            i.name = cut(i.name);
            i.album = cut(i.album);
            i.mime = i.mime.chars().take(128).collect();
            i
        })
        .collect()
}

/// Removes what is cached for pictures that are not in `items` (any more), and what is left
/// over from an earlier run. Hidden files are downloads on their way and stay.
fn collect_garbage(dir: &Path, expected: &HashSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with('.') && !expected.contains(name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn no_space_known() -> Space {
    Arc::new(|| None)
}

impl MediaHub {
    pub fn set_env(&self, env: MediaEnv) {
        *self.env.lock().unwrap() = Some(env);
    }

    fn env(&self) -> Result<MediaEnv, MediaError> {
        self.env.lock().unwrap().clone().ok_or(MediaError::Failed)
    }

    /// The last mode a connected phone announced.
    pub fn mode(&self, device_id: &str) -> Option<MediaMode> {
        self.devices
            .lock()
            .unwrap()
            .get(device_id)
            .and_then(|d| d.mode)
    }

    /// The list this PC holds, without asking the phone.
    pub fn held(&self, device_id: &str) -> Option<Arc<Snapshot>> {
        self.devices
            .lock()
            .unwrap()
            .get(device_id)
            .and_then(|d| d.list.clone())
    }

    fn changed(&self, device_id: &str) {
        if let Ok(env) = self.env() {
            (env.changed)(device_id);
        }
    }

    /// The connection ended: the mode and the list in memory go with it. What is cached on
    /// disk stays until the phone says Off or a newer list no longer has it.
    pub fn forget(&self, device_id: &str) {
        self.devices.lock().unwrap().remove(device_id);
        self.fetching.lock().unwrap().remove(device_id);
        let gone: Vec<Cancel> = self
            .active
            .lock()
            .unwrap()
            .iter()
            .filter(|((d, _), _)| d == device_id)
            .map(|(_, c)| c.clone())
            .collect();
        gone.iter().for_each(Cancel::cancel);
        // The view reads its road and list again: the Companion road is gone with the connection.
        self.changed(device_id);
    }

    /// The phone announced its mode. The same mode again means the allowed set changed: a
    /// list that is held is asked for again, and what is gone leaves the disk cache too.
    pub fn announce(self: &Arc<Self>, server: &Arc<LinkServer>, device_id: &str, mode: MediaMode) {
        let held = {
            let mut devices = self.devices.lock().unwrap();
            let device = devices.entry(device_id.to_string()).or_default();
            device.mode = Some(mode);
            if mode == MediaMode::Off {
                device.list = None;
                device.generation += 1;
            }
            device.list.is_some()
        };
        let (hub, server, device_id) =
            (Arc::clone(self), Arc::clone(server), device_id.to_string());
        tokio::spawn(async move {
            if mode == MediaMode::Off {
                hub.wipe_disk(&device_id).await;
            } else if held {
                let _ = hub.list(&server, &device_id, true).await;
            }
            hub.changed(&device_id);
        });
    }

    async fn wipe_disk(&self, device_id: &str) {
        let Ok(env) = self.env() else { return };
        let dirs = [
            thumb_dir(&env.cache_root, device_id),
            original_dir(&env.cache_root, device_id),
        ];
        let _ = tokio::task::spawn_blocking(move || {
            dirs.iter().for_each(|d| {
                let _ = std::fs::remove_dir_all(d);
            })
        })
        .await;
    }

    fn fetch_lock(&self, device_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.fetching
            .lock()
            .unwrap()
            .entry(device_id.to_string())
            .or_default()
            .clone()
    }

    /// The phone's list. Without `refresh` the one in memory is used when there is one; with
    /// it the phone is asked with the version held, and `Unchanged` keeps the list. Requests
    /// that come together share one fetch. A list cut short leaves the old one in place.
    pub async fn list(
        &self,
        server: &Arc<LinkServer>,
        device_id: &str,
        refresh: bool,
    ) -> Result<Arc<Snapshot>, MediaError> {
        let seen = {
            let devices = self.devices.lock().unwrap();
            let device = devices.get(device_id);
            if device.and_then(|d| d.mode) == Some(MediaMode::Off) {
                return Err(MediaError::Off);
            }
            if !refresh {
                if let Some(list) = device.and_then(|d| d.list.clone()) {
                    return Ok(list);
                }
            }
            device.map_or(0, |d| d.generation)
        };
        let lock = self.fetch_lock(device_id);
        let _turn = lock.lock().await;
        {
            // Another request fetched while this one waited: take its list.
            let devices = self.devices.lock().unwrap();
            if let Some(device) = devices.get(device_id) {
                if device.generation != seen {
                    if let Some(list) = device.list.clone() {
                        return Ok(list);
                    }
                }
            }
        }
        self.fetch(server, device_id).await
    }

    async fn fetch(
        &self,
        server: &Arc<LinkServer>,
        device_id: &str,
    ) -> Result<Arc<Snapshot>, MediaError> {
        let held = self.held(device_id);
        let known = held.as_ref().map(|l| l.version.clone());
        let (answer, mut recv, _permit) = server
            .request_within(device_id, FromPc::MediaList { known }, LIST_WAIT)
            .await
            .map_err(MediaError::Offline)?;
        match answer {
            TransferAnswer::Unchanged => {
                let list = held.ok_or(MediaError::Failed)?;
                self.bump(device_id);
                Ok(list)
            }
            TransferAnswer::List { version, total } => {
                if total > MAX_ITEMS {
                    let _ = recv.stop(REFUSED);
                    return Err(MediaError::Failed);
                }
                let items = timeout(LIST_WAIT, transfer::read_items(&mut recv, total))
                    .await
                    .ok()
                    .flatten()
                    .ok_or(MediaError::Failed)?;
                let list = Arc::new(Snapshot {
                    version: version.clone(),
                    items: clean_items(items),
                });
                {
                    let mut devices = self.devices.lock().unwrap();
                    let device = devices.entry(device_id.to_string()).or_default();
                    // Photos were turned off while the list came: it is not kept.
                    if device.mode == Some(MediaMode::Off) {
                        return Err(MediaError::Off);
                    }
                    device.list = Some(list.clone());
                    device.generation += 1;
                }
                let changed = held.as_ref().is_none_or(|h| h.version != version);
                self.tidy(device_id, &list).await;
                if changed && held.is_some() {
                    self.changed(device_id);
                }
                Ok(list)
            }
            TransferAnswer::NotAllowed => Err(MediaError::NotAllowed),
            _ => Err(MediaError::Failed),
        }
    }

    fn bump(&self, device_id: &str) {
        if let Some(d) = self.devices.lock().unwrap().get_mut(device_id) {
            d.generation += 1;
        }
    }

    /// Drops what a newer list no longer has from the disk cache.
    async fn tidy(&self, device_id: &str, list: &Arc<Snapshot>) {
        let Ok(env) = self.env() else { return };
        let (thumbs, originals) = (
            thumb_dir(&env.cache_root, device_id),
            original_dir(&env.cache_root, device_id),
        );
        let (list, device_id) = (list.clone(), device_id.to_string());
        let _ = tokio::task::spawn_blocking(move || {
            let t = list
                .items
                .iter()
                .map(|i| thumb_name(&device_id, i))
                .collect();
            let o = list
                .items
                .iter()
                .filter_map(|i| original_name(&device_id, i))
                .collect();
            collect_garbage(&thumbs, &t);
            collect_garbage(&originals, &o);
        })
        .await;
    }

    fn find(&self, device_id: &str, id: &str) -> Option<MediaItemWire> {
        self.held(device_id)?
            .items
            .iter()
            .find(|i| i.id == id)
            .cloned()
    }

    /// A picture the phone says is gone: out of the list in memory and the cache.
    fn drop_item(&self, device_id: &str, id: &str) {
        let removed = {
            let mut devices = self.devices.lock().unwrap();
            let Some(device) = devices.get_mut(device_id) else {
                return;
            };
            let Some(list) = device.list.clone() else {
                return;
            };
            let items: Vec<MediaItemWire> =
                list.items.iter().filter(|i| i.id != id).cloned().collect();
            let removed = items.len() != list.items.len();
            device.list = Some(Arc::new(Snapshot {
                version: list.version.clone(),
                items,
            }));
            removed
        };
        if removed {
            self.changed(device_id);
        }
    }

    /// The phone refused something it had listed: its allowed set changed. The list is asked
    /// for again, in the background.
    fn refresh_later(self: &Arc<Self>, server: &Arc<LinkServer>, device_id: &str) {
        let (hub, server, device_id) =
            (Arc::clone(self), Arc::clone(server), device_id.to_string());
        tokio::spawn(async move {
            let _ = hub.list(&server, &device_id, true).await;
            hub.changed(&device_id);
        });
    }

    fn slots(
        map: &Mutex<HashMap<String, Arc<Semaphore>>>,
        device_id: &str,
        n: usize,
    ) -> Arc<Semaphore> {
        map.lock()
            .unwrap()
            .entry(device_id.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(n)))
            .clone()
    }

    /// The path of a thumbnail on disk, asking the phone for it when it is not there. `None`
    /// (not an error) when the picture is gone or no longer allowed: the view takes it out.
    pub async fn thumb(
        self: &Arc<Self>,
        server: &Arc<LinkServer>,
        device_id: &str,
        id: &str,
    ) -> Result<Option<PathBuf>, MediaError> {
        let env = self.env()?;
        let item = self.find(device_id, id).ok_or(MediaError::Gone)?;
        let dir = thumb_dir(&env.cache_root, device_id);
        let path = dir.join(thumb_name(device_id, &item));
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
            return Ok(Some(path));
        }
        let _slot = Self::slots(&self.thumb_slots, device_id, THUMBS_AT_ONCE)
            .acquire_owned()
            .await
            .map_err(|_| MediaError::Failed)?;
        let bytes = match self
            .small_bytes(
                server,
                device_id,
                FromPc::MediaThumb {
                    id: id.to_string(),
                    max_px: THUMB_PX,
                },
                MAX_THUMB_BYTES,
            )
            .await
        {
            Ok(bytes) => bytes,
            Err(MediaError::Gone) => {
                self.drop_item(device_id, id);
                return Ok(None);
            }
            Err(MediaError::NotAllowed) => {
                self.refresh_later(server, device_id);
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let target = path.clone();
        tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(target.parent().unwrap_or(Path::new(".")))?;
            crate::safe_file::write_atomic(&target, &bytes)
        })
        .await
        .map_err(|_| MediaError::Failed)?
        .map_err(|_| MediaError::Failed)?;
        // Not a walk after every thumbnail: a look at the size of the thumbnails every few.
        if self
            .thumbs_written
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(EVICT_EVERY)
        {
            let (root, cap) = (env.cache_root.join(THUMB_FOLDER), env.thumb_cap);
            let _ = tokio::task::spawn_blocking(move || {
                crate::phone_files::evict_dir_to_cap(&root, cap)
            })
            .await;
        }
        Ok(Some(path))
    }

    /// A small answer into memory: refused when it announces more than `limit`, or no size.
    async fn small_bytes(
        &self,
        server: &Arc<LinkServer>,
        device_id: &str,
        head: FromPc,
        limit: u64,
    ) -> Result<Vec<u8>, MediaError> {
        let (answer, mut recv, _permit) = server
            .request(device_id, head)
            .await
            .map_err(MediaError::Offline)?;
        match answer {
            TransferAnswer::Bytes {
                size: Some(size), ..
            } if size <= limit => {
                let mut bytes = Vec::with_capacity(size as usize);
                let state = transfer::pull(
                    &mut recv,
                    &mut bytes,
                    Some(size),
                    &no_space_known(),
                    |_| {},
                    &Cancel::new(),
                )
                .await;
                match state {
                    TransferState::Saved => Ok(bytes),
                    // The announced size and the bytes disagree.
                    _ => Err(MediaError::Failed),
                }
            }
            TransferAnswer::Bytes { .. } => {
                let _ = recv.stop(REFUSED);
                Err(MediaError::TooLarge)
            }
            TransferAnswer::Gone => Err(MediaError::Gone),
            TransferAnswer::NotAllowed => Err(MediaError::NotAllowed),
            _ => Err(MediaError::Failed),
        }
    }

    /// An app's icon, kept in memory for this run. `None` when the phone has none to give.
    pub async fn icon(
        &self,
        server: &Arc<LinkServer>,
        device_id: &str,
        package: &str,
    ) -> Result<Option<Arc<Vec<u8>>>, MediaError> {
        let key = (device_id.to_string(), package.to_string());
        if let Some(found) = self.icons.lock().unwrap().get(&key) {
            return Ok(found.clone());
        }
        let _slot = Self::slots(&self.icon_slots, device_id, ICONS_AT_ONCE)
            .acquire_owned()
            .await
            .map_err(|_| MediaError::Failed)?;
        let got = self
            .small_bytes(
                server,
                device_id,
                FromPc::AppIcon {
                    package: package.to_string(),
                    max_px: ICON_PX,
                },
                MAX_ICON_BYTES,
            )
            .await;
        let value = match got {
            Ok(bytes) => Some(Arc::new(bytes)),
            Err(MediaError::Gone | MediaError::NotAllowed) => None,
            Err(e) => return Err(e),
        };
        self.icons.lock().unwrap().insert(key, value.clone());
        Ok(value)
    }

    fn begin(&self, device_id: &str, id: &str) -> Cancel {
        let cancel = Cancel::new();
        self.active
            .lock()
            .unwrap()
            .insert((device_id.to_string(), id.to_string()), cancel.clone());
        cancel
    }

    fn end(&self, device_id: &str, id: &str) {
        self.active
            .lock()
            .unwrap()
            .remove(&(device_id.to_string(), id.to_string()));
    }

    /// Cancels a save or an open of this picture. `false` when none runs.
    pub fn cancel(&self, device_id: &str, id: &str) -> bool {
        match self
            .active
            .lock()
            .unwrap()
            .get(&(device_id.to_string(), id.to_string()))
        {
            Some(cancel) => {
                cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Reads the original into the file `partial` names. The caller makes it permanent.
    #[allow(clippy::too_many_arguments)]
    async fn download(
        self: &Arc<Self>,
        server: &Arc<LinkServer>,
        env: &MediaEnv,
        device_id: &str,
        id: &str,
        partial: &Path,
        space_dir: PathBuf,
        cancel: &Cancel,
    ) -> Result<(), MediaError> {
        let progress = |state: &'static str, done: u64, size: Option<u64>| {
            (env.progress)(MediaProgress {
                device_id: device_id.to_string(),
                id: id.to_string(),
                state,
                done,
                size,
            });
        };
        let ended = |e: MediaError| {
            progress(
                if e == MediaError::Cancelled {
                    "cancelled"
                } else {
                    "failed"
                },
                0,
                None,
            );
            e
        };
        let (answer, mut recv, _permit) = tokio::select! {
            _ = cancel.cancelled() => return Err(ended(MediaError::Cancelled)),
            r = server.request(device_id, FromPc::MediaOriginal { id: id.to_string() }) => {
                r.map_err(|e| ended(MediaError::Offline(e)))?
            }
        };
        let size = match answer {
            TransferAnswer::Bytes { size, .. } => size,
            TransferAnswer::Gone => {
                self.drop_item(device_id, id);
                return Err(ended(MediaError::Gone));
            }
            TransferAnswer::NotAllowed => {
                self.refresh_later(server, device_id);
                return Err(ended(MediaError::NotAllowed));
            }
            _ => return Err(ended(MediaError::Failed)),
        };
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(partial)
            .await
            .map_err(|_| ended(MediaError::Failed))?;
        let mut file = file;
        let space: Space = {
            let (free, at) = (env.free_space.clone(), space_dir);
            Arc::new(move || free(&at))
        };
        let report = |state: TransferState| {
            if let TransferState::Running { done } = state {
                progress("running", done, size);
            }
        };
        let state = transfer::pull(&mut recv, &mut file, size, &space, report, cancel).await;
        drop(file);
        match state {
            TransferState::Saved => Ok(()),
            TransferState::Cancelled => Err(ended(MediaError::Cancelled)),
            TransferState::Failed {
                why: TransferAnswer::NoSpace,
            } => Err(ended(MediaError::NoSpace)),
            _ => Err(ended(MediaError::Failed)),
        }
    }

    /// The original in the cache, fetched when it is not there; for opening on this PC.
    pub async fn original(
        self: &Arc<Self>,
        server: &Arc<LinkServer>,
        device_id: &str,
        id: &str,
    ) -> Result<PathBuf, MediaError> {
        let env = self.env()?;
        let item = self.find(device_id, id).ok_or(MediaError::Gone)?;
        let name = original_name(device_id, &item).ok_or(MediaError::Failed)?;
        let dir = original_dir(&env.cache_root, device_id);
        let target = dir.join(name);
        if std::fs::metadata(&target).is_ok_and(|m| m.len() > 0) {
            return Ok(target);
        }
        std::fs::create_dir_all(&dir).map_err(|_| MediaError::Failed)?;
        let partial = dir.join(format!(".dl-{}.part", uuid::Uuid::new_v4()));
        std::fs::File::create(&partial).map_err(|_| MediaError::Failed)?;
        let cancel = self.begin(device_id, id);
        let done = self
            .download(server, &env, device_id, id, &partial, dir.clone(), &cancel)
            .await;
        self.end(device_id, id);
        let moved = match done {
            Ok(()) => {
                let (from, to) = (partial.clone(), target.clone());
                tokio::task::spawn_blocking(move || crate::safe_file::replace(&from, &to))
                    .await
                    .is_ok_and(|r| r.is_ok())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&partial);
                return Err(e);
            }
        };
        if !moved {
            let _ = std::fs::remove_file(&partial);
            (env.progress)(done_event(device_id, id, "failed"));
            return Err(MediaError::Failed);
        }
        (env.progress)(done_event(device_id, id, "saved"));
        let (root, cap) = (env.cache_root.join(ORIGINAL_FOLDER), env.original_cap);
        let _ =
            tokio::task::spawn_blocking(move || crate::phone_files::evict_dir_to_cap(&root, cap))
                .await;
        Ok(target)
    }

    /// Saves the original into `dir` under the name the phone gave, made safe: through a
    /// partial file, never over an existing file. Returns the final path.
    pub async fn save(
        self: &Arc<Self>,
        server: &Arc<LinkServer>,
        device_id: &str,
        id: &str,
        dir: &ResolvedReceiveDir,
    ) -> Result<PathBuf, MediaError> {
        let env = self.env()?;
        let item = self.find(device_id, id).ok_or(MediaError::Gone)?;
        let name = safe_name(&item.name);
        if !savable(&name) {
            return Err(MediaError::Failed);
        }
        let folder = dir.path.clone();
        let made = {
            let folder = folder.clone();
            tokio::task::spawn_blocking(move || {
                clean_once(&folder);
                create_partial(&folder)
            })
            .await
        };
        let Ok(Ok((file, partial))) = made else {
            return Err(MediaError::Failed);
        };
        drop(file);
        let cancel = self.begin(device_id, id);
        let done = self
            .download(
                server,
                &env,
                device_id,
                id,
                &partial,
                folder.clone(),
                &cancel,
            )
            .await;
        self.end(device_id, id);
        if let Err(e) = done {
            let _ = std::fs::remove_file(&partial);
            return Err(e);
        }
        let (from, to_dir) = (partial.clone(), folder);
        let placed = tokio::task::spawn_blocking(move || place(&from, &to_dir, &name)).await;
        match placed {
            Ok(Ok(path)) => {
                (env.progress)(done_event(device_id, id, "saved"));
                Ok(path)
            }
            _ => {
                let _ = std::fs::remove_file(&partial);
                (env.progress)(done_event(device_id, id, "failed"));
                Err(MediaError::Failed)
            }
        }
    }
}

fn done_event(device_id: &str, id: &str, state: &'static str) -> MediaProgress {
    MediaProgress {
        device_id: device_id.to_string(),
        id: id.to_string(),
        state,
        done: 0,
        size: None,
    }
}

// --- The app: where it all lives, which road a call takes, the commands ---------------------

use super::PhoneLink;
use crate::phone_files::PullResult;
use crate::phone_hub::apps::PhoneApp;
use crate::phone_hub::media::{Album, MediaItem};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct MediaChanged {
    device_id: String,
}

/// The cache of this PC's app, the events of the view.
pub fn app_env(app: &AppHandle) -> MediaEnv {
    let cache_root = app
        .path()
        .app_cache_dir()
        .map(|d| d.join(CACHE_FOLDER))
        .unwrap_or_else(|_| std::env::temp_dir().join("anyleap-phone-link-media"));
    let (changed, progress) = (app.clone(), app.clone());
    MediaEnv {
        cache_root,
        thumb_cap: THUMB_CAP_BYTES,
        original_cap: ORIGINALS_CAP_BYTES,
        free_space: Arc::new(super::transfers::free_bytes),
        changed: Arc::new(move |device_id| {
            let _ = changed.emit(
                MEDIA_EVENT,
                MediaChanged {
                    device_id: device_id.to_string(),
                },
            );
        }),
        progress: Arc::new(move |p| {
            let _ = progress.emit(MEDIA_PROGRESS_EVENT, p);
        }),
    }
}

/// What a call to the phone is served by.
pub enum Pick {
    Companion {
        server: Arc<LinkServer>,
        hub: Arc<MediaHub>,
        device_id: String,
    },
    Off,
    Nothing,
}

/// The road for this serial, now.
pub fn pick(app: &AppHandle, serial: &str) -> Pick {
    let link = super::state(app).ok();
    let companion = link.as_ref().and_then(|l| l.companion_media(serial));
    let road = choose_road(companion.as_ref().map(|(_, proto, mode)| (*proto, *mode)));
    match (road, link, companion) {
        (Road::Companion, Some(link), Some((device_id, _, _))) => match link.server() {
            Some(server) => Pick::Companion {
                server,
                hub: link.media().clone(),
                device_id,
            },
            None => Pick::Nothing,
        },
        (Road::Off, ..) => Pick::Off,
        _ => Pick::Nothing,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GalleryState {
    /// `companion`, `off` or `nothing`.
    road: &'static str,
    mode: Option<MediaMode>,
}

/// Which road the Gallery of this phone takes, and what the phone allows.
#[tauri::command]
pub fn phone_gallery_state(app: AppHandle, serial: String) -> GalleryState {
    let mode = super::state(&app)
        .ok()
        .and_then(|l| l.companion_media(&serial))
        .and_then(|(_, _, m)| m);
    let road = match pick(&app, &serial) {
        Pick::Companion { .. } => "companion",
        Pick::Off => "off",
        Pick::Nothing => "nothing",
    };
    GalleryState { road, mode }
}

/// A picture of the phone's list in the shape the Gallery already knows. No path: the Companion
/// road is asked by id.
pub fn to_media_item(w: &MediaItemWire) -> MediaItem {
    MediaItem {
        id: w.id.clone(),
        kind: if w.video { "video" } else { "photo" }.to_string(),
        name: w.name.clone(),
        album: w.album.clone(),
        path: String::new(),
        date_taken_ms: if w.taken_ms > 0 {
            w.taken_ms
        } else {
            w.modified_ms
        },
        date_modified: w.modified_ms / 1000,
        size_bytes: w.size,
        width: w.width,
        height: w.height,
        duration_ms: w.duration_ms,
    }
}

fn items_of(list: &Snapshot) -> Vec<MediaItem> {
    list.items.iter().map(to_media_item).collect()
}

/// Albums from the phone's list, asked for again.
pub async fn companion_albums(
    hub: &Arc<MediaHub>,
    server: &Arc<LinkServer>,
    device_id: &str,
) -> Result<Vec<Album>, String> {
    let list = hub
        .list(server, device_id, true)
        .await
        .map_err(|e| e.message())?;
    Ok(crate::phone_hub::media::aggregate_albums(&items_of(&list)))
}

/// One page, from the list in memory; the first page asks the phone again.
pub async fn companion_page(
    hub: &Arc<MediaHub>,
    server: &Arc<LinkServer>,
    device_id: &str,
    (kind, album, offset, limit): (&str, Option<&str>, u32, u32),
) -> Result<crate::phone_hub::media::MediaPage, String> {
    let list = hub
        .list(server, device_id, offset == 0)
        .await
        .map_err(|e| e.message())?;
    Ok(crate::phone_hub::media::filter_and_page_media(
        &items_of(&list),
        kind,
        album,
        offset,
        limit,
    ))
}

/// The Companion's picture: gone, refused or not there is `None`, never an error per tile.
pub async fn companion_thumbnail(
    hub: &Arc<MediaHub>,
    server: &Arc<LinkServer>,
    device_id: &str,
    id: &str,
) -> Result<Option<String>, String> {
    match hub.thumb(server, device_id, id).await {
        Ok(path) => Ok(path.map(|p| p.display().to_string())),
        Err(MediaError::Gone | MediaError::NotAllowed | MediaError::Off) => Ok(None),
        Err(e) => Err(e.message()),
    }
}

/// Saves into the folder `dest` names, or the receive folder; the result has the shape of
/// `PullResult`.
pub async fn companion_save(
    hub: &Arc<MediaHub>,
    server: &Arc<LinkServer>,
    device_id: &str,
    id: &str,
    dest: Option<&str>,
) -> Result<PullResult, String> {
    let dest = dest
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let dir = tokio::task::spawn_blocking(move || match dest {
        Some(explicit) => crate::transfer_paths::prepare_receive_dir_at(&explicit),
        None => crate::transfer_paths::prepare_receive_dir(),
    })
    .await
    .map_err(|_| "Could not prepare the folder".to_string())??;
    let path = hub
        .save(server, device_id, id, &dir)
        .await
        .map_err(|e| e.message())?;
    Ok(PullResult {
        saved_path: path.display().to_string(),
        fallback_from: dir.fallback_from.map(|p| p.display().to_string()),
    })
}

/// Stops a save or an open that runs.
#[tauri::command]
pub fn phone_cancel_media(app: AppHandle, serial: String, id: String) -> bool {
    match pick(&app, &serial) {
        Pick::Companion { hub, device_id, .. } => hub.cancel(&device_id, &id),
        _ => false,
    }
}

/// The apps of a Companion phone that have an icon to ask for. `None` when the phone is not
/// reached over the Companion at version 7, or listed none: the `adb` list stays as it is.
pub fn companion_apps(app: &AppHandle, serial: &str) -> Option<Vec<PhoneApp>> {
    let link = super::state(app).ok()?;
    let (device_id, proto, _) = link.companion_media(serial)?;
    if !may_open(proto) {
        return None;
    }
    let launchable: Vec<PhoneApp> = link
        .forwarding
        .get(&device_id)?
        .into_iter()
        .filter(|a| a.launcher)
        .map(|a| PhoneApp {
            package: a.package,
            label: a.label,
            system: false,
        })
        .collect();
    (!launchable.is_empty()).then_some(launchable)
}

/// What kind of picture the bytes are, from their first bytes.
fn sniff_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else {
        "image/webp"
    }
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// An app's icon as a `data:` url, one at a time (two at once on the wire). `None` when the
/// phone has none to give.
#[tauri::command]
pub async fn phone_app_icon(
    app: AppHandle,
    serial: String,
    package: String,
) -> Result<Option<String>, String> {
    let Pick::Companion {
        server,
        hub,
        device_id,
    } = pick_any_companion(&app, &serial)
    else {
        return Ok(None);
    };
    let link = super::state(&app)?;
    // Only an app the phone listed with a launcher entry is asked for.
    let known = link
        .forwarding
        .get(&device_id)
        .is_some_and(|apps| apps.iter().any(|a| a.launcher && a.package == package));
    if !known {
        return Ok(None);
    }
    let icon = hub
        .icon(&server, &device_id, &package)
        .await
        .map_err(|e| e.message())?;
    Ok(icon.map(|bytes| format!("data:{};base64,{}", sniff_mime(&bytes), base64(&bytes))))
}

/// The connected Companion of a serial at version 7, whatever the photo mode: icons do not
/// depend on it.
fn pick_any_companion(app: &AppHandle, serial: &str) -> Pick {
    let Some(link) = super::state(app).ok() else {
        return Pick::Nothing;
    };
    match (link.companion_media(serial), link.server()) {
        (Some((device_id, proto, _)), Some(server)) if may_open(proto) => Pick::Companion {
            server,
            hub: link.media().clone(),
            device_id,
        },
        _ => Pick::Nothing,
    }
}

impl PhoneLink {
    /// For tests and callers that hold a link: the list of a phone, as the Gallery sees it.
    #[allow(dead_code)]
    pub(crate) fn gallery_hub(&self) -> &Arc<MediaHub> {
        &self.media
    }
}

#[cfg(test)]
mod glue_tests {
    use super::*;

    #[test]
    fn base64_matches_the_known_vectors() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), want, "{input}");
        }
    }

    #[test]
    fn a_picture_is_named_by_its_first_bytes_and_no_path_goes_to_the_view() {
        assert_eq!(sniff_mime(&[0x89, b'P', b'N', b'G', 1]), "image/png");
        assert_eq!(sniff_mime(&[0xFF, 0xD8, 0xFF]), "image/jpeg");
        let w = MediaItemWire {
            id: "img:1".into(),
            video: true,
            name: "a.mp4".into(),
            album: "Camera".into(),
            mime: "video/mp4".into(),
            taken_ms: 0,
            modified_ms: 5_000,
            size: 3,
            width: 1,
            height: 2,
            duration_ms: Some(9),
        };
        let item = to_media_item(&w);
        assert_eq!(item.path, "");
        assert_eq!(item.kind, "video");
        // No taken time: the modified time stands in.
        assert_eq!(item.date_taken_ms, 5_000);
    }
}
