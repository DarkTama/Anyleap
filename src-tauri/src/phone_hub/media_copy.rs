//! "Copy" in the Gallery: the original goes on the clipboard as a file, a photo as a picture
//! too. The file is a copy of its own, so the media cache may evict what it was made from.

use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageReader};

/// Larger pictures go as a file only: their bitmap would take hundreds of megabytes.
const MAX_PICTURE_PIXELS: u64 = 64_000_000;
const MAX_STEM_CHARS: usize = 80;

/// The phone's file name made safe to show in Explorer, with the fetched file's extension.
fn safe_name(name: &str, ext: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut stem: String = cleaned
        .trim_matches([' ', '.'])
        .chars()
        .take(MAX_STEM_CHARS)
        .collect();
    stem.truncate(stem.trim_end_matches([' ', '.']).len());
    if stem.is_empty() {
        let video = crate::phone_hub::media::allowed_media_extension(&format!("a.{ext}"), "video");
        stem = if video.is_some() { "video" } else { "photo" }.to_string();
    }
    // Windows keeps these for devices, whatever follows the first dot.
    let device = stem.split('.').next().unwrap_or("").to_ascii_uppercase();
    let numbered = |prefix: &str| {
        device
            .strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()))
    };
    if ["CON", "PRN", "AUX", "NUL"].contains(&device.as_str()) || numbered("COM") || numbered("LPT")
    {
        stem.insert(0, '_');
    }
    format!("{stem}.{ext}")
}

/// `CF_DIB`: a 24-bit bottom-up bitmap, transparency flattened onto white.
fn dib_from_image(img: &DynamicImage) -> Vec<u8> {
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    let row = (width as usize * 3).next_multiple_of(4);
    let size = row * height as usize;
    let mut out = Vec::with_capacity(40 + size);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.resize(40, 0);
    for y in (0..height).rev() {
        for x in 0..width {
            let [r, g, b, a] = rgba.get_pixel(x, y).0;
            let over = |c: u8| {
                ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8
            };
            out.extend_from_slice(&[over(b), over(g), over(r)]);
        }
        out.resize(out.len() + row - width as usize * 3, 0);
    }
    out
}

/// The picture to paste, turned as the camera says; `None` for a video or a photo this PC
/// cannot decode.
fn photo_dib(path: &Path) -> Option<Vec<u8>> {
    let ext = path.extension()?.to_str()?;
    crate::phone_hub::media::allowed_media_extension(&format!("a.{ext}"), "photo")?;
    let mut decoder = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PICTURE_PIXELS {
        return None;
    }
    let turn = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turn) = turn {
        img.apply_orientation(turn);
    }
    Some(dib_from_image(&img))
}

/// Copies `source` into a new folder of its own under `root`, so an earlier copy with the
/// same name is not overwritten while the clipboard still points at it.
fn stage(root: &Path, source: &Path, name: &str) -> std::io::Result<PathBuf> {
    let ext = source.extension().and_then(|e| e.to_str()).unwrap_or("bin");
    let dir = root.join(uuid::Uuid::new_v4().simple().to_string());
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(safe_name(name, &ext.to_ascii_lowercase()));
    if let Err(e) = std::fs::copy(source, &target) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(target)
}

/// Removes every earlier copy.
fn keep_only(root: &Path, newest: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if Some(entry.path().as_path()) != newest.parent() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Puts a fetched original on the clipboard from a copy of its own under `root`.
pub(crate) fn copy_to_clipboard(root: &Path, source: &Path, name: &str) -> Result<(), String> {
    let file = stage(root, source, name).map_err(|e| format!("Could not copy the file: {e}"))?;
    let dib = photo_dib(&file);
    if let Err(e) = crate::kvm::clipboard::set_clipboard_media(&file, dib.as_deref()) {
        if let Some(dir) = file.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
        return Err(e);
    }
    keep_only(root, &file);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anyleap-copy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_copy_gets_a_safe_readable_name() {
        assert_eq!(safe_name("Beach day (2).JPG", "jpg"), "Beach day (2).jpg");
        assert_eq!(safe_name("..\\..\\a/b:c?.png", "png"), "_.._a_b_c_.png");
        assert_eq!(safe_name("", "mp4"), "video.mp4");
        assert_eq!(safe_name(" . ", "jpg"), "photo.jpg");
        assert_eq!(safe_name("con.jpg", "jpg"), "_con.jpg");
        // Whatever the phone calls it, the type is the fetched file's.
        assert_eq!(safe_name("run.exe", "jpg"), "run.jpg");
        assert!(safe_name(&"a".repeat(500), "jpg").len() <= 84);
    }

    #[test]
    fn a_picture_keeps_its_pixels_and_loses_transparency_to_white() {
        let mut img = image::RgbaImage::new(3, 2);
        img.put_pixel(0, 0, image::Rgba([200, 10, 20, 255]));
        img.put_pixel(2, 1, image::Rgba([1, 2, 3, 255]));
        let dib = dib_from_image(&image::DynamicImage::ImageRgba8(img));
        let png = crate::embed::dib_to_png(&dib).unwrap();
        let back = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(back.dimensions(), (3, 2));
        assert_eq!(back.get_pixel(0, 0).0, [200, 10, 20]);
        assert_eq!(back.get_pixel(2, 1).0, [1, 2, 3]);
        assert_eq!(back.get_pixel(1, 0).0, [255, 255, 255]);
    }

    #[test]
    fn only_a_photo_that_decodes_is_a_picture() {
        let dir = scratch();
        let good = dir.join("a.png");
        image::RgbImage::new(2, 2).save(&good).unwrap();
        assert!(photo_dib(&good).is_some());
        let broken = dir.join("b.jpg");
        std::fs::write(&broken, b"not a picture").unwrap();
        assert!(photo_dib(&broken).is_none());
        // A video is never decoded, whatever is in it.
        let video = dir.join("c.mp4");
        std::fs::copy(&good, &video).unwrap();
        assert!(photo_dib(&video).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_newest_copy_is_kept() {
        let dir = scratch();
        let source = dir.join("cached.jpg");
        std::fs::write(&source, b"one").unwrap();
        let root = dir.join("clip");
        let first = stage(&root, &source, "Holiday.jpg").unwrap();
        assert_eq!(first.file_name().unwrap(), "Holiday.jpg");
        keep_only(&root, &first);
        let second = stage(&root, &source, "Holiday.jpg").unwrap();
        assert_ne!(first, second);
        keep_only(&root, &second);
        assert!(!first.exists());
        // The media cache may drop the source: the copy stays.
        std::fs::remove_file(&source).unwrap();
        assert_eq!(std::fs::read(&second).unwrap(), b"one");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
