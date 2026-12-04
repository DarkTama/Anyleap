//! Phone link identity and paired-phone trust store, under `app_data_dir()/phone_link/`.

use anyleap_proto::tls::{fingerprint, Identity};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct LinkIdentity {
    pub id: Identity,
}

impl LinkIdentity {
    /// Load `identity.der` / `identity.key` from `dir`, generating them on first use.
    /// The key is never logged.
    pub fn load_or_create(dir: &Path) -> Result<Self, String> {
        let (cp, kp) = (dir.join("identity.der"), dir.join("identity.key"));
        if let (Ok(cert), Ok(key)) = (std::fs::read(&cp), std::fs::read(&kp)) {
            return Ok(Self {
                id: Identity::from_der(cert, key),
            });
        }
        let id = Identity::generate()?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::write(&cp, &id.cert).map_err(|e| e.to_string())?;
        std::fs::write(&kp, &id.key).map_err(|e| e.to_string())?;
        Ok(Self { id })
    }

    /// First 16 hex characters of the certificate fingerprint.
    pub fn pc_id(&self) -> String {
        self.fingerprint().chars().take(16).collect()
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.id.cert)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PairedPhone {
    pub device_id: String,
    pub name: String,
    pub fingerprint: String,
    pub last_address: Option<String>,
    pub paired_at_ms: i64,
    /// The adb hardware serial of this phone, once known.
    #[serde(default)]
    pub hw_serial: Option<String>,
    /// adb hardware serials the user said are not this phone.
    #[serde(default)]
    pub not_same: Vec<String>,
}

pub struct PhoneTrustStore {
    phones: Mutex<Vec<PairedPhone>>,
    path: PathBuf,
}

impl PhoneTrustStore {
    /// A missing or unreadable `phones.json` loads as an empty store (nothing is trusted).
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("phones.json");
        let phones = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            phones: Mutex::new(phones),
            path,
        }
    }

    // Temp file + rename so a crash mid-write cannot drop every pairing.
    fn save(&self, phones: &[PairedPhone]) {
        let tmp = self.path.with_extension("json.tmp");
        let result = serde_json::to_vec_pretty(phones)
            .map_err(std::io::Error::other)
            .and_then(|json| {
                if let Some(dir) = self.path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&tmp, json)?;
                std::fs::rename(&tmp, &self.path)
            });
        if let Err(e) = result {
            eprintln!("[phone-link] could not save the trust store: {e}");
        }
    }

    pub fn by_fingerprint(&self, fp: &str) -> Option<PairedPhone> {
        self.list().into_iter().find(|p| p.fingerprint == fp)
    }

    /// Insert or replace (by `device_id`).
    pub fn upsert(&self, p: PairedPhone) {
        let mut g = self.phones.lock().unwrap();
        g.retain(|x| x.device_id != p.device_id);
        g.push(p);
        self.save(&g);
    }

    pub fn remove(&self, device_id: &str) -> bool {
        let mut g = self.phones.lock().unwrap();
        let before = g.len();
        g.retain(|x| x.device_id != device_id);
        let removed = g.len() != before;
        if removed {
            self.save(&g);
        }
        removed
    }

    /// Change one paired phone in place. `false` when it is not paired.
    pub fn update(&self, device_id: &str, change: impl FnOnce(&mut PairedPhone)) -> bool {
        let mut g = self.phones.lock().unwrap();
        let Some(phone) = g.iter_mut().find(|x| x.device_id == device_id) else {
            return false;
        };
        change(phone);
        self.save(&g);
        true
    }

    pub fn list(&self) -> Vec<PairedPhone> {
        self.phones.lock().unwrap().clone()
    }

    pub fn is_empty(&self) -> bool {
        self.phones.lock().unwrap().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn temp_dir() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("anyleap-phone-link-{}", uuid::Uuid::new_v4()))
    }

    fn phone(id: &str, fp: &str) -> PairedPhone {
        PairedPhone {
            device_id: id.into(),
            name: "Test phone".into(),
            fingerprint: fp.into(),
            last_address: Some("127.0.0.1".into()),
            paired_at_ms: 1,
            hw_serial: None,
            not_same: Vec::new(),
        }
    }

    #[test]
    fn identity_persists_across_loads() {
        let dir = temp_dir();
        let a = LinkIdentity::load_or_create(&dir).unwrap();
        let b = LinkIdentity::load_or_create(&dir).unwrap();
        assert_eq!(a.fingerprint(), b.fingerprint());
        assert_eq!(a.pc_id(), a.fingerprint()[..16]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trust_store_round_trips_and_removes() {
        let dir = temp_dir();
        let s = PhoneTrustStore::load(&dir);
        assert!(s.is_empty());
        s.upsert(phone("a", "fa"));
        s.upsert(phone("b", "fb"));
        s.upsert(phone("b", "fb"));
        let s = PhoneTrustStore::load(&dir);
        assert_eq!(s.list().len(), 2);
        assert_eq!(s.by_fingerprint("fb"), Some(phone("b", "fb")));
        assert!(s.remove("b"));
        assert!(!s.remove("b"));
        assert_eq!(PhoneTrustStore::load(&dir).by_fingerprint("fb"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_trust_file_loads_empty() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("phones.json"), b"{not json").unwrap();
        assert!(PhoneTrustStore::load(&dir).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
