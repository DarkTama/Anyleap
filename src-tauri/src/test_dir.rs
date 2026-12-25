//! Temporary folders for tests, removed when the guard drops: also after a panic, so a failing
//! or interrupted test leaves nothing behind in the temp folder.
use std::ops::Deref;
use std::path::{Path, PathBuf};

pub struct TempDir(PathBuf);

impl TempDir {
    /// A new empty folder `<temp>/<prefix>-<random>`.
    pub fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // A scanner or a file still open can hold a file for a moment on Windows.
        for _ in 0..5 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_removed_when_the_guard_drops_also_after_a_panic() {
        let kept = {
            let dir = TempDir::new("anyleap-guard-test");
            std::fs::write(dir.join("big.bin"), b"x").unwrap();
            let p = dir.path().to_path_buf();
            assert!(p.exists());
            drop(dir);
            p
        };
        assert!(!kept.exists(), "removed on a normal drop");

        let path = std::sync::Mutex::new(None::<PathBuf>);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let dir = TempDir::new("anyleap-guard-test");
            std::fs::write(dir.join("big.bin"), b"x").unwrap();
            *path.lock().unwrap() = Some(dir.path().to_path_buf());
            panic!("a test that fails");
        }));
        assert!(result.is_err());
        let p = path.lock().unwrap().clone().unwrap();
        assert!(!p.exists(), "removed after a panic");
    }
}
