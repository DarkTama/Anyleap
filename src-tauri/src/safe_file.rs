//! Replacing a file on disk without losing it, for files another program may touch for a
//! moment (a virus scanner, an indexer). On Windows the replace then fails with "access denied"
//! or a sharing violation, and works a few milliseconds later.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Waits between the tries: 225 ms in all, well under the 5 s a phone waits to be welcomed.
const RETRY_WAITS_MS: [u64; 4] = [15, 30, 60, 120];

/// Move `tmp` over `path`, trying again a few times when the target is held for a moment.
pub fn replace(tmp: &Path, path: &Path) -> std::io::Result<()> {
    let mut tries = RETRY_WAITS_MS.iter();
    loop {
        match std::fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => match tries.next() {
                Some(ms) => std::thread::sleep(Duration::from_millis(*ms)),
                None => return Err(e),
            },
        }
    }
}

/// Write `bytes` to a temporary file of its own beside `path`, then put it in place. Two
/// writers never share a temporary file; a failed write leaves no temporary file behind.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{name}.tmp.{}.{seq}", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("anyleap-safe-file-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn writes_and_replaces_without_leftovers() {
        let d = dir();
        let p = d.join("a.json");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    /// The target held open for a moment, without delete sharing: the replace waits it out.
    #[cfg(windows)]
    #[test]
    fn waits_for_a_target_held_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = dir();
        let p = d.join("held.json");
        std::fs::write(&p, b"old").unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&p)
            .unwrap();
        // Alone, the replace is refused while the file is held.
        let probe = d.join("probe.tmp");
        std::fs::write(&probe, b"x").unwrap();
        assert!(std::fs::rename(&probe, &p).is_err());
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            drop(held);
        });
        write_atomic(&p, b"new").unwrap();
        release.join().unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(windows)]
    #[test]
    fn gives_up_when_the_target_stays_held() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = dir();
        let p = d.join("held.json");
        std::fs::write(&p, b"old").unwrap();
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&p)
            .unwrap();
        assert!(write_atomic(&p, b"new").is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }
}
