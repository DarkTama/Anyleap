use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::phone_hub::validate_serial;
use crate::phone_link::media::{self as companion, Pick};

const MAX_MEDIA_LIMIT: u32 = 200;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub name: String,
    pub photo_count: u32,
    pub video_count: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub album: String,
    pub path: String,
    pub date_taken_ms: i64,
    #[serde(skip, default)]
    pub date_modified: i64,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub duration_ms: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MediaPage {
    pub items: Vec<MediaItem>,
    pub total: u32,
}

pub fn aggregate_albums(items: &[MediaItem]) -> Vec<Album> {
    let mut map: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for item in items {
        let entry = map.entry(item.album.clone()).or_insert((0, 0));
        if item.kind == "video" {
            entry.1 = entry.1.saturating_add(1);
        } else {
            entry.0 = entry.0.saturating_add(1);
        }
    }
    let mut albums: Vec<Album> = map
        .into_iter()
        .map(|(name, (photo_count, video_count))| Album {
            name,
            photo_count,
            video_count,
        })
        .collect();
    albums.sort_by(|a, b| {
        let ta = a.photo_count + a.video_count;
        let tb = b.photo_count + b.video_count;
        tb.cmp(&ta).then_with(|| a.name.cmp(&b.name))
    });
    albums
}

pub fn filter_and_page_media(
    items: &[MediaItem],
    kind: &str,
    album: Option<&str>,
    offset: u32,
    limit: u32,
) -> MediaPage {
    let mut filtered: Vec<MediaItem> = items
        .iter()
        .filter(|item| {
            let kind_ok = match kind {
                "photo" => item.kind == "photo",
                "video" => item.kind == "video",
                _ => true,
            };
            let album_ok = album.is_none_or(|a| a.is_empty() || item.album == a);
            kind_ok && album_ok
        })
        .cloned()
        .collect();

    filtered.sort_by(|a, b| {
        b.date_taken_ms
            .cmp(&a.date_taken_ms)
            .then_with(|| a.name.cmp(&b.name))
    });

    let total = filtered.len() as u32;
    let capped_limit = limit.min(MAX_MEDIA_LIMIT) as usize;
    let paged = filtered
        .into_iter()
        .skip(offset as usize)
        .take(capped_limit)
        .collect();

    MediaPage {
        items: paged,
        total,
    }
}

#[tauri::command]
pub async fn phone_list_albums(app: AppHandle, serial: String) -> Result<Vec<Album>, String> {
    validate_serial(&serial)?;
    match companion::pick(&app, &serial) {
        Pick::Companion {
            server,
            hub,
            device_id,
        } => companion::companion_albums(&hub, &server, &device_id).await,
        Pick::Off | Pick::Nothing => Ok(Vec::new()),
    }
}

#[tauri::command]
pub async fn phone_list_media(
    app: AppHandle,
    serial: String,
    kind: String,
    album: Option<String>,
    offset: u32,
    limit: u32,
) -> Result<MediaPage, String> {
    validate_serial(&serial)?;
    match companion::pick(&app, &serial) {
        Pick::Companion {
            server,
            hub,
            device_id,
        } => {
            companion::companion_page(
                &hub,
                &server,
                &device_id,
                (&kind, album.as_deref(), offset, limit.min(MAX_MEDIA_LIMIT)),
            )
            .await
        }
        Pick::Off | Pick::Nothing => Ok(MediaPage {
            items: Vec::new(),
            total: 0,
        }),
    }
}

#[tauri::command]
pub async fn phone_media_thumbnail(
    app: AppHandle,
    serial: String,
    id: String,
) -> Result<Option<String>, String> {
    validate_serial(&serial)?;
    match companion::pick(&app, &serial) {
        Pick::Companion {
            server,
            hub,
            device_id,
        } => companion::companion_thumbnail(&hub, &server, &device_id, &id).await,
        Pick::Off | Pick::Nothing => Ok(None),
    }
}

/// Saves a picture or video of the phone into a folder (`dest`, or the receive folder).
#[tauri::command]
pub async fn phone_save_media(
    app: AppHandle,
    serial: String,
    id: String,
    dest: Option<String>,
) -> Result<crate::phone_files::PullResult, String> {
    validate_serial(&serial)?;
    match companion::pick(&app, &serial) {
        Pick::Companion {
            server,
            hub,
            device_id,
        } => companion::companion_save(&hub, &server, &device_id, &id, dest.as_deref()).await,
        Pick::Off => Err(companion::MediaError::Off.message()),
        Pick::Nothing => Err("The phone is not connected".to_string()),
    }
}

pub fn allowed_media_extension(name: &str, kind: &str) -> Option<&'static str> {
    let trimmed = name.trim_end_matches(['.', ' ']);
    let ext = Path::new(trimmed)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();

    match kind {
        "photo" => match ext.as_str() {
            "jpg" => Some("jpg"),
            "jpeg" => Some("jpeg"),
            "png" => Some("png"),
            "gif" => Some("gif"),
            "webp" => Some("webp"),
            "heic" => Some("heic"),
            "heif" => Some("heif"),
            "bmp" => Some("bmp"),
            "avif" => Some("avif"),
            _ => None,
        },
        "video" => match ext.as_str() {
            "mp4" => Some("mp4"),
            "m4v" => Some("m4v"),
            "mov" => Some("mov"),
            "3gp" => Some("3gp"),
            "mkv" => Some("mkv"),
            "webm" => Some("webm"),
            _ => None,
        },
        _ => None,
    }
}

#[tauri::command]
pub async fn phone_open_media(app: AppHandle, serial: String, id: String) -> Result<(), String> {
    let path = fetch_original(&app, &serial, &id).await?;
    app.opener()
        .open_path(path.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| format!("Failed to open media: {e}"))
}

/// Puts one item on the clipboard. `name` is only what the copy is called.
#[tauri::command]
pub async fn phone_copy_media(
    app: AppHandle,
    serial: String,
    id: String,
    name: String,
) -> Result<(), String> {
    let path = fetch_original(&app, &serial, &id).await?;
    let root = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("Failed to resolve app cache dir: {e}"))?
        .join("phone_clipboard");
    tokio::task::spawn_blocking(move || super::media_copy::copy_to_clipboard(&root, &path, &name))
        .await
        .map_err(|e| format!("Copy failed: {e}"))?
}

/// The original of one item as a file on this PC.
async fn fetch_original(
    app: &AppHandle,
    serial: &str,
    id: &str,
) -> Result<std::path::PathBuf, String> {
    validate_serial(serial)?;
    match companion::pick(app, serial) {
        Pick::Companion {
            server,
            hub,
            device_id,
        } => hub
            .original(&server, &device_id, id)
            .await
            .map_err(|e| e.message()),
        Pick::Off => Err(companion::MediaError::Off.message()),
        Pick::Nothing => Err("The phone is not connected".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, name: &str, album: &str, taken_ms: i64) -> MediaItem {
        MediaItem {
            id: name.to_string(),
            kind: kind.to_string(),
            name: name.to_string(),
            album: album.to_string(),
            path: String::new(),
            date_taken_ms: taken_ms,
            date_modified: taken_ms / 1000,
            size_bytes: 1,
            width: 1,
            height: 1,
            duration_ms: None,
        }
    }

    fn library() -> Vec<MediaItem> {
        vec![
            item("photo", "chat.jpg", "Chat Images", 1000),
            item("photo", "beach.jpg", "Camera", 4000),
            item("photo", "shot.png", "Screenshots", 500),
            item("video", "clip.mp4", "Chat Video", 2000),
            item("video", "demo.mp4", "Screen Recordings", 5000),
        ]
    }

    #[test]
    fn album_aggregation_counts() {
        let albums = aggregate_albums(&library());
        assert_eq!(albums.len(), 5);
        let camera = albums.iter().find(|a| a.name == "Camera").unwrap();
        assert_eq!((camera.photo_count, camera.video_count), (1, 0));
        let chat = albums.iter().find(|a| a.name == "Chat Video").unwrap();
        assert_eq!((chat.photo_count, chat.video_count), (0, 1));
    }

    #[test]
    fn paging_offset_limit_and_kind_filter() {
        let all = library();
        let names = |page: &MediaPage| {
            page.items
                .iter()
                .map(|i| i.name.clone())
                .collect::<Vec<_>>()
        };

        let page1 = filter_and_page_media(&all, "all", None, 0, 2);
        assert_eq!(page1.total, 5);
        assert_eq!(names(&page1), ["demo.mp4", "beach.jpg"]);
        let page2 = filter_and_page_media(&all, "all", None, 2, 2);
        assert_eq!(names(&page2), ["clip.mp4", "chat.jpg"]);

        let videos = filter_and_page_media(&all, "video", None, 0, 500);
        assert_eq!(videos.total, 2);
        assert!(videos.items.iter().all(|m| m.kind == "video"));
        let chat = filter_and_page_media(&all, "photo", Some("Chat Images"), 0, 50);
        assert_eq!(chat.total, 1);
    }

    #[test]
    fn allowed_media_extension_accepts_allow_listed_case_insensitively() {
        let photo_exts = [
            "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp", "avif",
        ];
        for ext in photo_exts {
            assert_eq!(
                allowed_media_extension(&format!("image.{ext}"), "photo"),
                Some(ext)
            );
            assert_eq!(
                allowed_media_extension(&format!("IMAGE.{}", ext.to_ascii_uppercase()), "photo"),
                Some(ext)
            );
        }

        let video_exts = ["mp4", "m4v", "mov", "3gp", "mkv", "webm"];
        for ext in video_exts {
            assert_eq!(
                allowed_media_extension(&format!("clip.{ext}"), "video"),
                Some(ext)
            );
            assert_eq!(
                allowed_media_extension(&format!("CLIP.{}", ext.to_ascii_uppercase()), "video"),
                Some(ext)
            );
        }
    }

    #[test]
    fn allowed_media_extension_rejects_dangerous_and_invalid_names() {
        let dangerous = [
            "exe", "hta", "lnk", "ps1", "bat", "cmd", "js", "scr", "msi", "com", "vbs",
        ];
        for ext in dangerous {
            assert_eq!(
                allowed_media_extension(&format!("payload.{ext}"), "photo"),
                None
            );
            assert_eq!(
                allowed_media_extension(&format!("payload.{}", ext.to_ascii_uppercase()), "video"),
                None
            );
        }

        // Double extension judged by the last extension.
        assert_eq!(allowed_media_extension("photo.jpg.exe", "photo"), None);
        assert_eq!(
            allowed_media_extension("archive.exe.jpg", "photo"),
            Some("jpg")
        );

        // Trailing dots and spaces are trimmed before checking.
        assert_eq!(allowed_media_extension("video.mp4.", "video"), Some("mp4"));
        assert_eq!(
            allowed_media_extension("video.mp4.  ", "video"),
            Some("mp4")
        );
        assert_eq!(allowed_media_extension("payload.hta.", "photo"), None);

        // Missing extension.
        assert_eq!(allowed_media_extension("photo", "photo"), None);
        assert_eq!(allowed_media_extension("", "photo"), None);
        assert_eq!(allowed_media_extension("...", "video"), None);
        assert_eq!(allowed_media_extension(".jpg", "photo"), None);

        // Kind mismatch: only allow extensions from the requested kind's list.
        assert_eq!(allowed_media_extension("clip.mp4", "photo"), None);
        assert_eq!(allowed_media_extension("pic.jpg", "video"), None);
        assert_eq!(allowed_media_extension("pic.jpg", "other"), None);
    }
}
