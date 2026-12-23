//! Phone link identity and paired-phone trust store, under `app_data_dir()/phone_link/`.

use anyleap_proto::settings::ForwardingAppWire;
use anyleap_proto::tls::{fingerprint, Identity};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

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

/// How long a removal waits for a phone that was offline.
pub const TOMBSTONE_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// A removed phone that has not been told yet. It grants nothing: such a phone is unpaired.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Tombstone {
    pub device_id: String,
    pub fingerprint: String,
    pub removed_at_ms: i64,
}

impl Tombstone {
    fn is_live(&self, now_ms: i64) -> bool {
        now_ms < self.removed_at_ms.saturating_add(TOMBSTONE_MS)
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn read_list<T: serde::de::DeserializeOwned>(path: &Path) -> Vec<T> {
    read_json(path)
}

// Temp file + rename so a crash mid-write cannot drop every entry.
fn write_list<T: Serialize>(path: &Path, list: &[T]) {
    write_json(path, list);
}

fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) {
    let tmp = path.with_extension("json.tmp");
    let result = serde_json::to_vec_pretty(value)
        .map_err(std::io::Error::other)
        .and_then(|json| {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&tmp, json)?;
            std::fs::rename(&tmp, path)
        });
    if let Err(e) = result {
        eprintln!("[phone-link] could not save the trust store: {e}");
    }
}

/// The last forwarding list each paired phone sent, in a file of its own: `PairedPhone` is
/// also sent to the UI. Survives link loss and restarts; a phone's entry goes when it is
/// unpaired. A missing or unreadable file loads empty, and the phone sends the list again
/// when it connects.
pub struct ForwardingStore {
    lists: Mutex<HashMap<String, Vec<ForwardingAppWire>>>,
    path: PathBuf,
}

impl ForwardingStore {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("forwarding.json");
        Self {
            lists: Mutex::new(read_json(&path)),
            path,
        }
    }

    pub fn get(&self, device_id: &str) -> Option<Vec<ForwardingAppWire>> {
        self.lists.lock().unwrap().get(device_id).cloned()
    }

    pub fn set(&self, device_id: &str, apps: Vec<ForwardingAppWire>) {
        let mut lists = self.lists.lock().unwrap();
        lists.insert(device_id.to_string(), apps);
        write_json(&self.path, &*lists);
    }

    pub fn remove(&self, device_id: &str) {
        let mut lists = self.lists.lock().unwrap();
        if lists.remove(device_id).is_some() {
            write_json(&self.path, &*lists);
        }
    }
}

pub struct PhoneTrustStore {
    phones: Mutex<Vec<PairedPhone>>,
    path: PathBuf,
    tombstones: Mutex<Vec<Tombstone>>,
    tombstone_path: PathBuf,
}

impl PhoneTrustStore {
    /// A missing or unreadable `phones.json` loads as an empty store (nothing is trusted).
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("phones.json");
        let tombstone_path = dir.join("tombstones.json");
        Self {
            phones: Mutex::new(read_list(&path)),
            path,
            tombstones: Mutex::new(read_list(&tombstone_path)),
            tombstone_path,
        }
    }

    fn save(&self, phones: &[PairedPhone]) {
        write_list(&self.path, phones);
    }

    /// Remove a phone that still has to learn about it.
    pub fn bury(&self, device_id: &str, now_ms: i64) {
        let Some(phone) = self.list().into_iter().find(|p| p.device_id == device_id) else {
            return;
        };
        {
            let mut t = self.tombstones.lock().unwrap();
            t.retain(|x| x.fingerprint != phone.fingerprint && x.is_live(now_ms));
            t.push(Tombstone {
                device_id: phone.device_id,
                fingerprint: phone.fingerprint,
                removed_at_ms: now_ms,
            });
            write_list(&self.tombstone_path, &t);
        }
        self.remove(device_id);
    }

    /// The phone was told, or is paired again.
    pub fn unbury(&self, fingerprint: &str) {
        let mut t = self.tombstones.lock().unwrap();
        let before = t.len();
        t.retain(|x| x.fingerprint != fingerprint);
        if t.len() != before {
            write_list(&self.tombstone_path, &t);
        }
    }

    pub fn is_buried(&self, fingerprint: &str, now_ms: i64) -> bool {
        self.tombstones
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.fingerprint == fingerprint && t.is_live(now_ms))
    }

    pub fn has_tombstones_at(&self, now_ms: i64) -> bool {
        self.tombstones
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.is_live(now_ms))
    }

    pub fn has_tombstones(&self) -> bool {
        self.has_tombstones_at(now_ms())
    }

    pub fn by_fingerprint(&self, fp: &str) -> Option<PairedPhone> {
        self.list().into_iter().find(|p| p.fingerprint == fp)
    }

    /// Insert or replace (by `device_id`).
    pub fn upsert(&self, p: PairedPhone) {
        self.unbury(&p.fingerprint);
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
    fn tombstones_persist_expire_and_clear_on_pairing() {
        let dir = temp_dir();
        let s = PhoneTrustStore::load(&dir);
        s.upsert(phone("a", "fa"));
        s.bury("a", 1_000);
        assert!(s.is_empty());
        let s = PhoneTrustStore::load(&dir);
        assert!(s.is_buried("fa", 1_000 + TOMBSTONE_MS - 1));
        assert!(!s.is_buried("fa", 1_000 + TOMBSTONE_MS));
        assert!(!s.has_tombstones_at(1_000 + TOMBSTONE_MS));
        assert!(s.has_tombstones_at(1_000));
        // Paired again: the old removal must not reach the new pairing.
        s.upsert(phone("a", "fa"));
        assert!(!s.has_tombstones_at(1_000));
        s.bury("a", 1_000);
        s.unbury("fa");
        assert!(!PhoneTrustStore::load(&dir).has_tombstones_at(1_000));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn apps(list: &[(&str, bool)]) -> Vec<ForwardingAppWire> {
        list.iter()
            .map(|(package, forwarded)| ForwardingAppWire {
                package: package.to_string(),
                label: "L".into(),
                forwarded: *forwarded,
                launcher: false,
            })
            .collect()
    }

    #[test]
    fn forwarding_lists_persist_per_phone_and_delete() {
        let dir = temp_dir();
        let s = ForwardingStore::load(&dir);
        assert_eq!(s.get("a"), None);
        s.set("a", apps(&[("p.one", false)]));
        s.set("b", apps(&[("p.two", true)]));
        s.set("a", apps(&[("p.one", true)]));
        let s = ForwardingStore::load(&dir);
        assert_eq!(s.get("a"), Some(apps(&[("p.one", true)])));
        assert_eq!(s.get("b"), Some(apps(&[("p.two", true)])));
        s.remove("a");
        let s = ForwardingStore::load(&dir);
        assert_eq!(s.get("a"), None);
        assert_eq!(s.get("b"), Some(apps(&[("p.two", true)])));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_forwarding_file_loads_empty() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("forwarding.json"), b"{not json").unwrap();
        assert_eq!(ForwardingStore::load(&dir).get("a"), None);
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
