use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

use crate::phone_hub::feed::PhoneHubNotification;
use crate::phone_hub::PhoneHubState;
use crate::phone_link::money::{self as phone_money, PhoneSyncs};
use anyleap_proto::money::manual::{check_manual, is_by_hand, new_manual_id, ManualTx};

pub use anyleap_proto::money::types::{
    make_dedupe_id, AppNotificationPolicy, CorrectionRule, LiabilityEvent, LiabilityEventStatus,
    LiabilityEventType, MoneySourceConfig, MoneySourceType, RetentionPolicy, StoredTransaction,
    TransactionRetention, TransactionsVault, TransferHint, TxClassification, TxDirection,
    VAULT_VERSION,
};

/// Said for a row by hand that fails `check_manual`; it names no value.
const BAD_MANUAL: &str =
    "The phone would not take this. Check the amount, currency, category, note and date.";

pub const HISTORY_VAULT_FILENAME: &str = "phone_hub_history.v1.dpapi";
pub const TRANSACTIONS_VAULT_FILENAME: &str = "phone_hub_transactions.v1.dpapi";
pub const VAULT_ENTROPY: &[u8] = b"AnyLeap.PhoneHub.Vault.v1";
pub const VAULT_DECRYPT_FAILED_PREFIX: &str = "VAULT_DECRYPT_FAILED:";
pub const HISTORY_CAPACITY: usize = 5_000;
const SECS_PER_DAY: i64 = 86_400;
#[cfg(test)]
const MS_PER_DAY: i64 = 86_400_000;

static ATOMIC_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn default_version_v2() -> u32 {
    2
}

fn default_vault_version() -> u32 {
    VAULT_VERSION
}

fn default_transfer_window() -> u32 {
    anyleap_proto::money::wire::DEFAULT_TRANSFER_WINDOW_MINUTES
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationStorageConfig {
    #[serde(default = "default_version_v2")]
    pub version: u32,
    #[serde(default)]
    pub history_enabled: bool,
    #[serde(default)]
    pub transaction_retention: TransactionRetention,
    #[serde(default = "default_transfer_window")]
    pub transfer_match_window_minutes: u32,
    #[serde(default)]
    pub large_income_threshold_by_currency: HashMap<String, i64>,
    #[serde(default)]
    pub per_app: HashMap<String, AppNotificationPolicy>,
}

impl Default for NotificationStorageConfig {
    fn default() -> Self {
        Self {
            version: 2,
            history_enabled: false,
            transaction_retention: TransactionRetention::OneYear,
            transfer_match_window_minutes: default_transfer_window(),
            large_income_threshold_by_currency: HashMap::new(),
            per_app: HashMap::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredNotification {
    pub dedupe_id: String,
    pub hw_serial: String,
    pub key: String,
    pub package: String,
    pub app_label: String,
    pub title: String,
    pub text: String,
    pub posted_unix: i64,
    pub captured_unix: i64,
    #[serde(default)]
    pub hidden_local: bool,
    /// Saved only because the phone asked for history: it follows the phone's days, not
    /// this PC's rules.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_phone: bool,
}

/// What one phone said about notification history.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneHistory {
    /// `None`: this PC decides. `Some(0)`: off. `Some(n)`: every notification, n days.
    pub rule: Option<u16>,
    /// The days last chosen: what was saved for the phone goes on expiring after them.
    pub keep_days: u16,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryVault {
    #[serde(default = "default_vault_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<StoredNotification>,
    /// By the serial the phone's history is kept under.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub phones: BTreeMap<String, PhoneHistory>,
}

impl Default for HistoryVault {
    fn default() -> Self {
        Self {
            version: VAULT_VERSION,
            entries: Vec::new(),
            phones: BTreeMap::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeleteResult {
    pub deleted_notifications: usize,
    pub deleted_transactions: usize,
    pub deleted_liability_events: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    pub history_enabled: bool,
    pub vault_error: Option<String>,
    pub saved_hw_serials: Vec<String>,
}

#[cfg(windows)]
pub fn dpapi_protect_with_entropy(plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut input_buf = plaintext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input_buf.len())
            .map_err(|_| "Vault payload too large".to_string())?,
        pbData: if input_buf.is_empty() {
            std::ptr::null_mut()
        } else {
            input_buf.as_mut_ptr()
        },
    };
    let mut entropy_buf = entropy.to_vec();
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(entropy_buf.len()).map_err(|_| "Entropy too large".to_string())?,
        pbData: if entropy_buf.is_empty() {
            std::ptr::null_mut()
        } else {
            entropy_buf.as_mut_ptr()
        },
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    let entropy_opt = (!entropy.is_empty()).then_some(&entropy_blob as *const CRYPT_INTEGER_BLOB);

    // SAFETY: Blobs point to live stack/vec buffers for the duration of CryptProtectData,
    // and out_blob.pbData is released via LocalFree before returning.
    unsafe {
        CryptProtectData(
            &in_blob,
            None,
            entropy_opt,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| format!("DPAPI encryption failed: {e}"))?;

        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let encrypted = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        Ok(encrypted)
    }
}

#[cfg(windows)]
pub fn dpapi_unprotect_with_entropy(ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if ciphertext.is_empty() {
        return Err(format!(
            "{VAULT_DECRYPT_FAILED_PREFIX} Unable to decrypt local vault for this Windows user (empty file)"
        ));
    }

    let mut input_buf = ciphertext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input_buf.len())
            .map_err(|_| "Vault payload too large".to_string())?,
        pbData: input_buf.as_mut_ptr(),
    };
    let mut entropy_buf = entropy.to_vec();
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(entropy_buf.len()).map_err(|_| "Entropy too large".to_string())?,
        pbData: if entropy_buf.is_empty() {
            std::ptr::null_mut()
        } else {
            entropy_buf.as_mut_ptr()
        },
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    let entropy_opt = (!entropy.is_empty()).then_some(&entropy_blob as *const CRYPT_INTEGER_BLOB);

    // SAFETY: Blobs point to live vec buffers for the duration of CryptUnprotectData,
    // and out_blob.pbData is released via LocalFree before returning.
    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            entropy_opt,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| {
            format!(
                "{VAULT_DECRYPT_FAILED_PREFIX} Unable to decrypt local vault for this Windows user ({e})"
            )
        })?;

        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let decrypted = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        Ok(decrypted)
    }
}

#[cfg(not(windows))]
pub fn dpapi_protect_with_entropy(_plaintext: &[u8], _entropy: &[u8]) -> Result<Vec<u8>, String> {
    Err("Encrypted local vault is only supported on Windows".to_string())
}

#[cfg(not(windows))]
pub fn dpapi_unprotect_with_entropy(
    _ciphertext: &[u8],
    _entropy: &[u8],
) -> Result<Vec<u8>, String> {
    Err("Encrypted local vault is only supported on Windows".to_string())
}

pub fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    dpapi_protect_with_entropy(plaintext, VAULT_ENTROPY)
}

pub fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    dpapi_unprotect_with_entropy(ciphertext, VAULT_ENTROPY)
}

pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid vault file path".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed to create vault directory: {e}"))?;

    let seq = ATOMIC_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("vault.dpapi");
    let tmp_path = parent.join(format!("{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> Result<(), String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| format!("Failed to open temp vault file: {e}"))?;
        file.write_all(bytes)
            .map_err(|e| format!("Failed to write temp vault file: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("Failed to sync temp vault file: {e}"))?;
        drop(file);
        crate::safe_file::replace(&tmp_path, path)
            .map_err(|e| format!("Failed to finalize atomic vault write: {e}"))?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

fn encrypt_and_write<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let json = serde_json::to_vec(value).map_err(|e| format!("Failed to serialize vault: {e}"))?;
    let encrypted = dpapi_protect(&json)?;
    atomic_write_bytes(path, &encrypted)
}

/// A transactions file as it is: read and decrypted, never written.
#[cfg(test)]
pub(crate) fn read_transactions_file(
    path: &Path,
) -> Result<(TransactionsVault, PhoneSyncs), String> {
    read_and_decrypt::<TxFile>(path).map(|f| (f.vault, f.phone_sync))
}

fn read_and_decrypt<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed to read vault file: {e}"))?;
    let plaintext = dpapi_unprotect(&bytes)?;
    serde_json::from_slice(&plaintext).map_err(|e| {
        format!("{VAULT_DECRYPT_FAILED_PREFIX} Unable to parse decrypted vault JSON ({e})")
    })
}

fn normalize_retention_days(days: u32) -> i64 {
    match days {
        7 | 30 | 90 => days as i64,
        _ => 30,
    }
}

pub fn prune_expired_history(
    vault: &mut HistoryVault,
    per_app: &HashMap<String, AppNotificationPolicy>,
    now_unix: i64,
) -> bool {
    let before = vault.entries.len();
    vault.entries.retain(|entry| {
        // A phone's entries follow its days (`prune_marked_history`), not this PC's rules.
        if entry.by_phone {
            return true;
        }
        let Some(policy) = per_app.get(&entry.package) else {
            return true;
        };
        match policy.retention {
            RetentionPolicy::History => {
                let days = normalize_retention_days(policy.retention_days);
                let cutoff = now_unix.saturating_sub(days.saturating_mul(SECS_PER_DAY));
                age_of(entry) >= cutoff
            }
            RetentionPolicy::Transactions => false,
            RetentionPolicy::None => true,
        }
    });
    vault.entries.len() != before
}

fn age_of(entry: &StoredNotification) -> i64 {
    if entry.posted_unix > 0 {
        entry.posted_unix
    } else {
        entry.captured_unix
    }
}

/// Whether a phone's entry is past the days that phone last chose.
fn marked_expired(
    entry: &StoredNotification,
    phones: &BTreeMap<String, PhoneHistory>,
    now_unix: i64,
) -> bool {
    let days = phones.get(&entry.hw_serial).map_or(0, |p| p.keep_days);
    entry.by_phone && days > 0 && age_of(entry) < now_unix - i64::from(days) * SECS_PER_DAY
}

fn prune_marked_history(vault: &mut HistoryVault, now_unix: i64) -> bool {
    let before = vault.entries.len();
    let HistoryVault {
        entries, phones, ..
    } = vault;
    entries.retain(|e| !marked_expired(e, phones, now_unix));
    entries.len() != before
}

/// `HISTORY_CAPACITY` for this PC's own entries, and as much again for each phone's marked
/// ones, so those never push out the others.
pub fn enforce_history_capacity(vault: &mut HistoryVault) -> bool {
    if vault.entries.len() <= HISTORY_CAPACITY {
        return false;
    }
    vault.entries.sort_by(|a, b| {
        b.posted_unix
            .cmp(&a.posted_unix)
            .then_with(|| b.captured_unix.cmp(&a.captured_unix))
            .then_with(|| a.dedupe_id.cmp(&b.dedupe_id))
    });
    let before = vault.entries.len();
    let mut kept: HashMap<Option<String>, usize> = HashMap::new();
    vault.entries.retain(|e| {
        let n = kept
            .entry(e.by_phone.then(|| e.hw_serial.clone()))
            .or_default();
        *n += 1;
        *n <= HISTORY_CAPACITY
    });
    vault.entries.len() != before
}

pub use anyleap_proto::money::retention::{
    enforce_transactions_capacity, prune_expired_transactions, TRANSACTIONS_CAPACITY,
};

/// The transactions file: the vault as it always was, plus what this PC knows about each
/// phone's Money. Flattened, so a file without the sync state is the same bytes as before.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TxFileRef<'a> {
    #[serde(flatten)]
    vault: &'a TransactionsVault,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    phone_sync: &'a PhoneSyncs,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxFile {
    #[serde(flatten)]
    vault: TransactionsVault,
    #[serde(default)]
    phone_sync: PhoneSyncs,
}

#[derive(Default)]
pub struct VaultStore {
    base_dir: Option<PathBuf>,
    loaded: bool,
    vault_error: Option<String>,
    config: NotificationStorageConfig,
    /// The app's settings are in; until then `config` is the default, not the user's choice.
    configured: bool,
    history: HistoryVault,
    transactions: TransactionsVault,
    /// What each paired phone's Money has given this vault, by device id.
    phone_sync: PhoneSyncs,
    /// The apps a connected Companion reads for Money, by the name its history is kept under.
    /// Memory only: it ends with the link.
    money_covered: HashMap<String, HashSet<String>>,
    /// Phones that send no Money to this PC, by the name their history is kept under.
    /// Memory only, like `money_covered`.
    money_blocked: HashSet<String>,
    /// Phones with a correction to send, collected until a command hands them to the link.
    to_send: HashSet<String>,
    /// Rows added by hand in this run that never went out. Memory only: not knowing is safe,
    /// the phone is then told to delete a row it does not have.
    unsent: HashSet<String>,
    /// Rows added here that a phone refused, since the app started, by device id.
    money_refused: HashMap<String, u32>,
    seen_dedupe_ids: HashSet<String>,
}

impl VaultStore {
    pub fn new_with_dir(base_dir: PathBuf) -> Self {
        Self {
            base_dir: Some(base_dir),
            ..Default::default()
        }
    }

    pub fn base_dir(&self) -> Option<&PathBuf> {
        self.base_dir.as_ref()
    }

    pub fn transactions_vault_mut(&mut self) -> &mut TransactionsVault {
        &mut self.transactions
    }

    pub fn save_transactions_vault(&mut self) -> Result<(), String> {
        let tx_path = self.transactions_path()?;
        self.write_transactions(&tx_path)?;
        self.rebuild_seen_dedupe_ids();
        Ok(())
    }

    /// The one place the transactions file is written: rows and phone sync state together.
    fn write_transactions(&self, path: &Path) -> Result<(), String> {
        encrypt_and_write(
            path,
            &TxFileRef {
                vault: &self.transactions,
                phone_sync: &self.phone_sync,
            },
        )
    }

    /// Drop what is in memory, so the next use reads the last good file again. For a write
    /// that failed after the rows had already changed.
    fn reload_after_failed_write(&mut self) {
        self.loaded = false;
        self.transactions = TransactionsVault::default();
        self.phone_sync = PhoneSyncs::new();
        self.seen_dedupe_ids.clear();
    }

    /// Save, and undo what is in memory when that fails.
    fn save_or_reload(&mut self) -> Result<(), String> {
        let saved = self
            .transactions_path()
            .and_then(|path| self.write_transactions(&path));
        match saved {
            Ok(()) => {
                self.rebuild_seen_dedupe_ids();
                Ok(())
            }
            Err(e) => {
                self.reload_after_failed_write();
                Err(e)
            }
        }
    }

    /// Run `f` on this PC's own rows only (the phone's rows keep what the phone made of them).
    pub fn with_own_rows<R>(&mut self, f: impl FnOnce(&mut TransactionsVault) -> R) -> R {
        phone_money::without_phone_rows(&mut self.transactions, &self.phone_sync, f)
    }

    /// What to ask this phone: its book and the last change stored. A paired phone's Money is
    /// kept whether history is on or off. `None` before the settings are in: storing also ages
    /// out this PC's rows, and its retention is not known yet.
    pub fn money_cursor(&mut self, device_id: &str) -> Result<Option<phone_money::Ask>, String> {
        if !self.configured {
            return Ok(None);
        }
        self.ensure_loaded()?;
        Ok(Some(
            self.phone_sync
                .get(device_id)
                .map_or((None, 0), |s| (s.epoch.clone(), s.seq)),
        ))
    }

    /// Store one batch of a phone's Money. `Ok(None)`: nothing was stored (the settings are not
    /// in yet) or nothing more is to be asked. A failed write leaves the cursor where it was.
    pub fn store_money_batch(
        &mut self,
        device_id: &str,
        names: &phone_money::Names,
        batch: anyleap_proto::money::wire::MoneyBatch,
        now_ms: i64,
    ) -> Result<Option<phone_money::Ask>, String> {
        if !self.configured {
            return Ok(None);
        }
        self.ensure_loaded()?;
        let sync = self.phone_sync.entry(device_id.to_string()).or_default();
        let stored = phone_money::store_batch(&mut self.transactions, sync, batch, names, now_ms);
        let refused = stored.refused;
        let pruned = self.prune_rows(self.config.transaction_retention, now_ms);
        if stored.changed || pruned {
            // ponytail: the whole file is encrypted and rewritten per batch, with the vault lock
            // held. Measured (release): 3,000 rows into 3,000 in six batches ~0.6 s in all (20 to
            // 210 ms each), a 500-row batch into 50,000 rows ~1.75 s, most of it DPAPI. Split
            // the file or save once per exchange if a batch has to stay under a second there.
            self.save_or_reload()?;
        }
        if refused > 0 {
            *self.money_refused.entry(device_id.to_string()).or_default() += refused;
        }
        Ok(stored.ask)
    }

    /// Keep a phone's Money settings; its nicknames are laid over this vault's.
    pub fn store_money_config(
        &mut self,
        device_id: &str,
        cfg: anyleap_proto::money::wire::MoneyConfigWire,
    ) -> Result<(), String> {
        self.ensure_loaded()?;
        let sync = self.phone_sync.entry(device_id.to_string()).or_default();
        if phone_money::store_config(&mut self.transactions, sync, cfg) {
            // The phone may keep less than before. This PC's rows are not judged here.
            self.prune_rows(TransactionRetention::Forever, now_unix_ms());
            self.save_or_reload()?;
        }
        Ok(())
    }

    fn prune_rows(&mut self, pc: TransactionRetention, now_ms: i64) -> bool {
        phone_money::prune_by_owner(&mut self.transactions, &mut self.phone_sync, pc, now_ms)
    }

    /// The corrections this phone can be told about now.
    pub fn money_pending(&mut self, device_id: &str) -> Vec<anyleap_proto::money::wire::MoneyOp> {
        if self.ensure_loaded().is_err() {
            return Vec::new();
        }
        self.phone_sync
            .get(device_id)
            .map(phone_money::sendable)
            .unwrap_or_default()
    }

    /// What only this PC has of a phone's Money. `None`: nothing is to be offered (this PC's
    /// own rows are hidden, or the phone's book has not arrived yet).
    pub fn money_older(
        &mut self,
        device_id: &str,
        serial: &str,
        phone: &str,
        now_unix: i64,
        by_hand: bool,
    ) -> Option<phone_money::Older> {
        if !self.config.history_enabled {
            return None;
        }
        self.ensure_loaded().ok()?;
        let sync = self.phone_sync.get(device_id).filter(|s| s.complete)?;
        Some(phone_money::older_rows(
            &self.transactions,
            sync,
            serial,
            phone,
            now_unix,
            by_hand,
        ))
    }

    /// The phone took these rows.
    pub fn money_older_sent(
        &mut self,
        device_id: &str,
        rows: &[phone_money::OlderRow],
    ) -> Result<(), String> {
        self.ensure_loaded()?;
        let Some(sync) = self.phone_sync.get_mut(device_id) else {
            return Ok(());
        };
        phone_money::sent_rows(&self.transactions, sync, rows);
        self.save_or_reload()
    }

    /// The phone answered a correction.
    pub fn finish_money_correction(
        &mut self,
        device_id: &str,
        op: &anyleap_proto::money::wire::MoneyOp,
        result: anyleap_proto::notif::ActionResult,
    ) -> Result<(), String> {
        let Some(sync) = self.phone_sync.get_mut(device_id) else {
            return Ok(());
        };
        let waiting = sync.pending.len() + sync.pending_rows.len();
        let refused = phone_money::finish(&mut self.transactions, sync, op, result);
        if sync.pending.len() + sync.pending_rows.len() == waiting {
            return Ok(());
        }
        self.save_or_reload()?;
        if refused {
            *self.money_refused.entry(device_id.to_string()).or_default() += 1;
        }
        Ok(())
    }

    /// A correction of a row that came from a phone: applied here at once and kept for that
    /// phone. Returns `(device id, correction)` when `id` is such a row.
    pub fn correct_phone_row(
        &mut self,
        id: &str,
        make: impl FnOnce(&str) -> anyleap_proto::money::wire::MoneyOp,
    ) -> Result<Option<(String, anyleap_proto::money::wire::MoneyOp)>, String> {
        self.ensure_loaded()?;
        let Some(device) = phone_money::owner_of(&self.phone_sync, id).map(str::to_string) else {
            return Ok(None);
        };
        let op = make(id);
        phone_money::overlay(&mut self.transactions, "", &op);
        if let Some(sync) = self.phone_sync.get_mut(&device) {
            phone_money::queue(sync, op.clone());
        }
        self.save_or_reload()?;
        self.to_send.insert(device.clone());
        Ok(Some((device, op)))
    }

    /// Add (empty id) or change a row by hand of the phone `device_id`, whose rows are kept
    /// under `serial`: here at once, and waiting for the phone. Errors name no value.
    pub fn put_manual(
        &mut self,
        device_id: &str,
        serial: &str,
        mut tx: ManualTx,
        now_unix: i64,
    ) -> Result<(), String> {
        self.ensure_loaded()?;
        let new = tx.id.is_empty();
        if new {
            // Trimming to make room would push out a row that stays gone if the phone refuses.
            if self.transactions.transactions.len() >= TRANSACTIONS_CAPACITY {
                return Err("This PC's Money is full. The transaction was not added.".into());
            }
            tx.id = new_manual_id();
        } else {
            self.manual_row(device_id, serial, &tx.id)?;
        }
        let retention = self
            .phone_sync
            .get(device_id)
            .and_then(|s| s.config.as_ref())
            .map_or(TransactionRetention::Forever, |c| c.retention);
        if !check_manual(&tx, retention, now_unix) {
            return Err(BAD_MANUAL.into());
        }
        let sync = self.phone_sync.entry(device_id.to_string()).or_default();
        let id = tx.id.clone();
        let op = anyleap_proto::money::wire::MoneyOp::Put { tx };
        phone_money::overlay(&mut self.transactions, serial, &op);
        sync.from_phone.insert(id.clone());
        phone_money::queue(sync, op);
        self.save_or_reload()?;
        if new {
            self.unsent.insert(id);
        }
        Ok(())
    }

    /// The row with `id`, which must be one added by hand and of the phone `device_id`,
    /// whose history is kept under `serial`.
    fn manual_row(&self, device_id: &str, serial: &str, id: &str) -> Result<(), String> {
        let stand_in = crate::phone_link::linking::companion_serial(device_id);
        let sent_here = || {
            let sync = self.phone_sync.get(device_id);
            sync.is_some_and(|s| s.from_phone.contains(id))
        };
        self.transactions
            .transactions
            .iter()
            .any(|t| {
                t.id == id
                    && is_by_hand(t)
                    && (t.hw_serial == serial || t.hw_serial == stand_in || sent_here())
            })
            .then_some(())
            .ok_or_else(|| "This transaction is no longer there.".to_string())
    }

    /// Delete a row added by hand, here at once and on the phone once it is there.
    pub fn remove_manual(&mut self, device_id: &str, serial: &str, id: &str) -> Result<(), String> {
        self.ensure_loaded()?;
        self.manual_row(device_id, serial, id)?;
        let never_sent = self.unsent.contains(id);
        let sync = self.phone_sync.entry(device_id.to_string()).or_default();
        phone_money::remove_row(&mut self.transactions, sync, id, never_sent);
        self.save_or_reload()?;
        self.unsent.remove(id);
        Ok(())
    }

    /// The rows added, edited or deleted by hand that wait for this phone, oldest first.
    pub fn money_rows_waiting(
        &mut self,
        device_id: &str,
    ) -> Vec<anyleap_proto::money::wire::MoneyOp> {
        if self.ensure_loaded().is_err() {
            return Vec::new();
        }
        self.phone_sync
            .get(device_id)
            .map(|s| s.pending_rows.clone())
            .unwrap_or_default()
    }

    /// Asked right before `op` goes out. `false`: it no longer waits, so it is not sent.
    pub fn money_row_goes(
        &mut self,
        device_id: &str,
        op: &anyleap_proto::money::wire::MoneyOp,
    ) -> bool {
        let waits = self.money_rows_waiting(device_id).contains(op);
        if let (true, anyleap_proto::money::wire::MoneyOp::Put { tx }) = (waits, op) {
            self.unsent.remove(&tx.id);
        }
        waits
    }

    /// Rows added here that the phone refused, since the app started.
    pub fn money_refused(&self, device_id: &str) -> u32 {
        self.money_refused.get(device_id).copied().unwrap_or(0)
    }

    /// The phones that now have a correction waiting.
    pub fn take_to_send(&mut self) -> Vec<String> {
        self.to_send.drain().collect()
    }

    /// Both rows came from the same phone, or both are this PC's own.
    pub fn same_owner(&mut self, a: &str, b: &str) -> bool {
        self.ensure_loaded().is_ok()
            && phone_money::owner_of(&self.phone_sync, a)
                == phone_money::owner_of(&self.phone_sync, b)
    }

    /// Whether a phone sent this row.
    pub fn is_phone_row(&mut self, id: &str) -> bool {
        self.ensure_loaded().is_ok() && phone_money::owner_of(&self.phone_sync, id).is_some()
    }

    /// What this PC knows of a phone's Money (`None` before the first batch or settings).
    pub fn money_sync_of(&mut self, device_id: &str) -> Option<phone_money::PhoneMoneySync> {
        self.ensure_loaded().ok()?;
        self.phone_sync.get(device_id).cloned()
    }

    /// The phone's last Money settings, without copying its row list.
    pub fn money_config_of(
        &mut self,
        device_id: &str,
    ) -> Option<anyleap_proto::money::wire::MoneyConfigWire> {
        self.ensure_loaded().ok()?;
        self.phone_sync.get(device_id)?.config.clone()
    }

    /// `(last batch ms, apps with an enabled source, corrections waiting)` of a phone, without
    /// copying its row list. The apps are `None` until the phone's settings are known.
    pub fn money_overview_of(&mut self, device_id: &str) -> Option<(i64, Option<usize>, usize)> {
        self.ensure_loaded().ok()?;
        let sync = self.phone_sync.get(device_id)?;
        let apps = sync.config.as_ref().map(|c| {
            c.apps
                .iter()
                .filter(|a| a.sources.iter().any(|s| s.enabled))
                .count()
        });
        Some((
            sync.last_batch_ms,
            apps,
            sync.pending.len() + sync.pending_rows.len(),
        ))
    }

    /// The apps a connected phone reads for Money, under the name its history is kept under;
    /// `None` when the link is gone.
    pub fn set_money_covered(&mut self, serial: &str, apps: Option<HashSet<String>>) {
        match apps {
            Some(apps) => self.money_covered.insert(serial.to_string(), apps),
            None => self.money_covered.remove(serial),
        };
    }

    /// Whether a connected phone reads `package` for Money, under `serial`.
    #[cfg(test)]
    pub fn money_covers(&self, serial: &str, package: &str) -> bool {
        self.money_covered
            .get(serial)
            .is_some_and(|apps| apps.contains(package))
    }

    /// What a phone says about notification history, under the serial it is kept under.
    pub fn set_phone_history(
        &mut self,
        serial: &str,
        rule: Option<u16>,
        now_unix: i64,
    ) -> Result<(), String> {
        if rule.is_none() && !self.has_history_file() {
            return Ok(());
        }
        self.ensure_loaded()?;
        let old = self.history.phones.get(serial).copied();
        let new = PhoneHistory {
            rule,
            keep_days: rule
                .filter(|&d| d > 0)
                .unwrap_or_else(|| old.map_or(0, |p| p.keep_days)),
        };
        let changed = old.unwrap_or_default() != new;
        if changed {
            self.history.phones.insert(serial.to_string(), new);
        }
        if prune_marked_history(&mut self.history, now_unix) || changed {
            self.write_history()?;
            self.rebuild_seen_dedupe_ids();
        }
        Ok(())
    }

    /// The phone under `serial` sends no Money: its notifications are not read for it here.
    #[cfg(test)]
    pub(crate) fn money_blocked(&self, serial: &str) -> bool {
        self.money_blocked.contains(serial)
    }

    pub fn set_money_blocked(&mut self, serial: &str, blocked: bool) {
        if blocked {
            self.money_blocked.insert(serial.to_string());
        } else {
            self.money_blocked.remove(serial);
        }
    }

    /// The phones with notification history that can be shown.
    pub fn history_serials(&self) -> Vec<String> {
        let on = self.config.history_enabled;
        let mut set: HashSet<String> = self
            .history
            .entries
            .iter()
            .filter(|e| on || e.by_phone)
            .map(|e| e.hw_serial.clone())
            .collect();
        set.remove("");
        let mut out: Vec<String> = set.into_iter().collect();
        out.sort();
        out
    }

    fn has_history_file(&self) -> bool {
        self.loaded || self.history_path().is_ok_and(|p| p.exists())
    }

    fn write_history(&self) -> Result<(), String> {
        encrypt_and_write(&self.history_path()?, &self.history)
    }

    pub fn set_base_dir_if_unset(&mut self, dir: PathBuf) {
        if self.base_dir.is_none() {
            self.base_dir = Some(dir);
        }
    }

    pub fn config(&self) -> &NotificationStorageConfig {
        &self.config
    }

    pub fn vault_error(&self) -> Option<&str> {
        self.vault_error.as_deref()
    }

    pub fn history_vault(&self) -> &HistoryVault {
        &self.history
    }

    pub fn transactions_vault(&self) -> &TransactionsVault {
        &self.transactions
    }

    pub fn history_path(&self) -> Result<PathBuf, String> {
        self.base_dir
            .as_ref()
            .map(|d| d.join(HISTORY_VAULT_FILENAME))
            .ok_or_else(|| "Vault base directory is not initialized".to_string())
    }

    pub fn transactions_path(&self) -> Result<PathBuf, String> {
        self.base_dir
            .as_ref()
            .map(|d| d.join(TRANSACTIONS_VAULT_FILENAME))
            .ok_or_else(|| "Vault base directory is not initialized".to_string())
    }

    fn rebuild_seen_dedupe_ids(&mut self) {
        self.seen_dedupe_ids.clear();
        // Not the phone's entries: they say nothing about what this PC has read for Money.
        for entry in self.history.entries.iter().filter(|e| !e.by_phone) {
            self.seen_dedupe_ids.insert(entry.dedupe_id.clone());
        }
        for tx in &self.transactions.transactions {
            self.seen_dedupe_ids.insert(tx.dedupe_id.clone());
        }
        for ev in &self.transactions.liability_events {
            self.seen_dedupe_ids.insert(ev.dedupe_id.clone());
        }
    }

    pub fn ensure_loaded(&mut self) -> Result<(), String> {
        if let Some(ref err) = self.vault_error {
            return Err(err.clone());
        }
        if self.loaded {
            return Ok(());
        }

        let hist_path = self.history_path()?;
        let tx_path = self.transactions_path()?;

        let loaded_history = if hist_path.exists() {
            match read_and_decrypt::<HistoryVault>(&hist_path) {
                Ok(v) => v,
                Err(e) => {
                    self.vault_error = Some(e.clone());
                    return Err(e);
                }
            }
        } else {
            HistoryVault::default()
        };

        let loaded_transactions = if tx_path.exists() {
            match read_and_decrypt::<TxFile>(&tx_path) {
                Ok(v) => v,
                Err(e) => {
                    self.vault_error = Some(e.clone());
                    return Err(e);
                }
            }
        } else {
            TxFile {
                vault: TransactionsVault::default(),
                phone_sync: PhoneSyncs::new(),
            }
        };

        self.history = loaded_history;
        self.transactions = loaded_transactions.vault;
        self.phone_sync = loaded_transactions.phone_sync;
        self.rebuild_seen_dedupe_ids();
        self.loaded = true;
        Ok(())
    }

    /// The ids of the rows that came from a phone.
    pub fn phone_row_ids(&self) -> HashSet<String> {
        self.phone_sync
            .values()
            .flat_map(|s| s.from_phone.iter().cloned())
            .collect()
    }

    /// For every transaction a phone sent: that phone's large-income limit for its currency,
    /// in minor units, 0 when the phone has none.
    pub fn phone_large_income(&self) -> HashMap<String, i64> {
        let mut out = HashMap::new();
        for sync in self.phone_sync.values() {
            let limits = sync.config.as_ref().map(|c| c.large_income.as_slice());
            for tx in &self.transactions.transactions {
                if sync.from_phone.contains(&tx.id) {
                    let limit = limits
                        .into_iter()
                        .flatten()
                        .find(|l| l.currency == tx.currency)
                        .map_or(0, |l| l.minor);
                    out.insert(tx.id.clone(), limit);
                }
            }
        }
        out
    }

    /// The names the phones' settings give their sub-accounts.
    pub fn phone_nicknames(&self) -> HashMap<String, String> {
        self.phone_sync
            .values()
            .filter_map(|s| s.config.as_ref())
            .flat_map(|c| &c.nicknames)
            .map(|n| (n.sub_account.clone(), n.name.clone()))
            .collect()
    }

    /// The phones something can be shown for. With history off that is only Money a phone sent.
    pub fn saved_hw_serials(&self) -> Vec<String> {
        let mut set: HashSet<String> = HashSet::new();
        let txs = &self.transactions.transactions;
        if self.config.history_enabled {
            set.extend(self.history.entries.iter().map(|e| e.hw_serial.clone()));
            set.extend(txs.iter().map(|t| t.hw_serial.clone()));
        } else {
            set.extend(self.history_serials());
            let phone = self.phone_row_ids();
            let events = &self.transactions.liability_events;
            set.extend(
                txs.iter()
                    .filter(|t| phone.contains(&t.id))
                    .map(|t| t.hw_serial.clone()),
            );
            set.extend(
                events
                    .iter()
                    .filter(|e| phone.contains(&e.id))
                    .map(|e| e.hw_serial.clone()),
            );
        }
        set.remove("");
        let mut out: Vec<String> = set.into_iter().collect();
        out.sort();
        out
    }

    pub fn saved_packages(&self) -> Vec<String> {
        let mut set: HashSet<String> = HashSet::new();
        for entry in &self.history.entries {
            if !entry.package.is_empty() {
                set.insert(entry.package.clone());
            }
        }
        for tx in &self.transactions.transactions {
            if !tx.package.is_empty() {
                set.insert(tx.package.clone());
            }
        }
        for ev in &self.transactions.liability_events {
            if !ev.package.is_empty() {
                set.insert(ev.package.clone());
            }
        }
        for rule in &self.transactions.correction_rules {
            if !rule.package.is_empty() {
                set.insert(rule.package.clone());
            }
        }
        let mut out: Vec<String> = set.into_iter().collect();
        out.sort();
        out
    }

    /// Read the files so the saved phones can be listed. With history off only what a phone
    /// asked for can be listed, so nothing is read without a file, and a file that cannot be
    /// read is not an error.
    pub fn load_for_listing(&mut self) -> Result<(), String> {
        if self.config.history_enabled {
            return self.ensure_loaded();
        }
        if self.has_history_file() || self.transactions_path().is_ok_and(|p| p.exists()) {
            let _ = self.ensure_loaded();
        }
        Ok(())
    }

    pub fn status(&self) -> VaultStatus {
        VaultStatus {
            history_enabled: self.config.history_enabled,
            vault_error: self.vault_error.clone(),
            saved_hw_serials: if self.loaded {
                self.saved_hw_serials()
            } else {
                Vec::new()
            },
        }
    }

    pub fn apply_config(
        &mut self,
        config: NotificationStorageConfig,
        now_unix: i64,
    ) -> Result<VaultStatus, String> {
        let prev_window = self.config.transfer_match_window_minutes;
        self.config = config;
        self.configured = true;
        if !self.config.history_enabled {
            // This PC's history stays as it is and no file is made. Transactions and what the
            // phones asked for are still aged out.
            self.load_for_listing()?;
            if self.loaded && prune_marked_history(&mut self.history, now_unix) {
                // Tried again with the next one if it fails.
                let _ = self.write_history();
            }
            if self.loaded
                && self.prune_rows(
                    self.config.transaction_retention,
                    now_unix.saturating_mul(1000),
                )
            {
                // A save that fails is tried again with the next one; the settings are in.
                let _ = self.save_or_reload();
            }
            return Ok(self.status());
        }

        self.ensure_loaded()?;

        let tx_path = self.transactions_path()?;
        if !tx_path.exists() {
            self.write_transactions(&tx_path)?;
        }

        let mut history_dirty =
            prune_expired_history(&mut self.history, &self.config.per_app, now_unix);
        history_dirty |= prune_marked_history(&mut self.history, now_unix);
        history_dirty |= enforce_history_capacity(&mut self.history);

        let now_ms = now_unix.saturating_mul(1000);
        let mut tx_dirty = self.prune_rows(self.config.transaction_retention, now_ms);
        if prev_window != self.config.transfer_match_window_minutes {
            tx_dirty |= phone_money::recompute_own(
                &mut self.transactions,
                &self.phone_sync,
                self.config.transfer_match_window_minutes,
            );
        }
        tx_dirty |= enforce_transactions_capacity(&mut self.transactions);

        if history_dirty {
            let hist_path = self.history_path()?;
            encrypt_and_write(&hist_path, &self.history)?;
            self.rebuild_seen_dedupe_ids();
        }
        if tx_dirty {
            self.write_transactions(&tx_path)?;
            self.rebuild_seen_dedupe_ids();
        }

        Ok(self.status())
    }

    /// Move everything saved under `from` to `to`; what `to` already has is dropped.
    /// Returns how many entries `from` had.
    pub fn rekey_device(&mut self, from: &str, to: &str) -> Result<usize, String> {
        self.ensure_loaded()?;
        let prefix = format!("{from}::");
        let renamed = |id: &str| match id.strip_prefix(&prefix) {
            Some(rest) => format!("{to}::{rest}"),
            None => id.to_string(),
        };

        // Moves `$list` over and says how many entries that touched.
        macro_rules! rekey {
            ($list:expr) => {{
                let mut taken: HashSet<String> = $list
                    .iter()
                    .filter(|e| e.hw_serial == to)
                    .map(|e| e.dedupe_id.clone())
                    .collect();
                let mut moved = 0;
                $list.retain_mut(|e| {
                    if e.hw_serial != from {
                        return true;
                    }
                    moved += 1;
                    e.hw_serial = to.to_string();
                    e.dedupe_id = renamed(&e.dedupe_id);
                    taken.insert(e.dedupe_id.clone())
                });
                moved
            }};
        }

        let history = rekey!(self.history.entries);
        let days = self.history.phones.remove(from);
        let days_moved = days.is_some();
        if let Some(days) = days {
            self.history.phones.insert(to.to_string(), days);
        }
        // A phone's own rows are not dropped when the PC already has them under `to`: they are
        // twins, and the phone's row wins.
        let device = from.strip_prefix(crate::phone_link::linking::SERIAL_PREFIX);
        let sent = device
            .and_then(|d| self.phone_sync.get(d))
            .map(|s| s.from_phone.clone())
            .unwrap_or_default();
        let mut phone_rows = Vec::new();
        if !sent.is_empty() {
            let (txs, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.transactions.transactions)
                .into_iter()
                .partition(|t| t.hw_serial == from && sent.contains(&t.id));
            self.transactions.transactions = rest;
            phone_rows.extend(
                txs.into_iter()
                    .map(anyleap_proto::money::wire::MoneyRecord::Tx),
            );
            let (evs, rest): (Vec<_>, Vec<_>) =
                std::mem::take(&mut self.transactions.liability_events)
                    .into_iter()
                    .partition(|e| e.hw_serial == from && sent.contains(&e.id));
            self.transactions.liability_events = rest;
            phone_rows.extend(
                evs.into_iter()
                    .map(anyleap_proto::money::wire::MoneyRecord::Event),
            );
            // They are merged again below; the merge adds them back as the phone's.
            if let Some(sync) = device.and_then(|d| self.phone_sync.get_mut(d)) {
                sync.from_phone.clear();
            }
        }
        let moved_phone_rows = phone_rows.len();
        let money = rekey!(self.transactions.transactions)
            + rekey!(self.transactions.liability_events)
            + moved_phone_rows;
        if let Some(sync) = device.and_then(|d| self.phone_sync.get_mut(d)) {
            phone_money::merge_records(
                &mut self.transactions,
                sync,
                phone_rows,
                &phone_money::Names { from, to },
            );
        }
        if history > 0 || days_moved {
            let path = self.history_path()?;
            encrypt_and_write(&path, &self.history)?;
        }
        if money > 0 {
            phone_money::recompute_own(
                &mut self.transactions,
                &self.phone_sync,
                self.config.transfer_match_window_minutes,
            );
            let path = self.transactions_path()?;
            self.write_transactions(&path)?;
        }
        self.rebuild_seen_dedupe_ids();
        Ok(history + money)
    }

    /// Ingest a batch of polled notifications.
    /// Returns `Ok(true)` if any encrypted vault file was written to disk, `Ok(false)` on idle/no-op.
    pub fn ingest_notifications(
        &mut self,
        hw_serial: &str,
        items: &[PhoneHubNotification],
        now_unix: i64,
    ) -> Result<bool, String> {
        let history_on = self.config.history_enabled;
        if !history_on && !self.has_history_file() {
            return Ok(false);
        }
        self.ensure_loaded()?;
        let rule = self.history.phones.get(hw_serial).and_then(|p| p.rule);
        if !history_on && rule.is_none_or(|d| d == 0) {
            if prune_marked_history(&mut self.history, now_unix) {
                self.write_history()?;
                return Ok(true);
            }
            return Ok(false);
        }
        let kept: HashSet<String> = self
            .history
            .entries
            .iter()
            .map(|e| e.dedupe_id.clone())
            .collect();

        let has_any_enabled_source = self.config.per_app.values().any(|p| {
            p.retention != RetentionPolicy::None && p.money_sources.iter().any(|s| s.enabled)
        });
        let loaded_rules = if has_any_enabled_source {
            Some(crate::phone_hub::money::load_rules_for_dir(
                self.base_dir.as_deref(),
            ))
        } else {
            None
        };

        let mut history_dirty = prune_marked_history(&mut self.history, now_unix);
        let mut tx_dirty = false;
        for item in items {
            let dedupe_id = make_dedupe_id(hw_serial, &item.key, item.identity_unix);
            // The same notification, as a Companion stored it before it sent its `when`.
            let by_post_time = make_dedupe_id(hw_serial, &item.key, item.posted_unix);
            let fresh = !self.seen_dedupe_ids.contains(&dedupe_id)
                && !self.seen_dedupe_ids.contains(&by_post_time);
            // This PC's own rules for the app; none while history is off.
            let policy = self
                .config
                .per_app
                .get(&item.package)
                .filter(|p| history_on && p.retention != RetentionPolicy::None);

            if !kept.contains(&dedupe_id) && !kept.contains(&by_post_time) && rule != Some(0) {
                // What this PC saves under its own rules stays its own. The rest is saved only
                // because the phone asks, unless it is already past the phone's days.
                let own = fresh && policy.is_some_and(|p| p.retention == RetentionPolicy::History);
                let by_phone = !own
                    && rule.is_some_and(|days| {
                        item.posted_unix >= now_unix - i64::from(days) * SECS_PER_DAY
                    });
                if own || by_phone {
                    self.history.entries.push(StoredNotification {
                        dedupe_id: dedupe_id.clone(),
                        hw_serial: hw_serial.to_string(),
                        key: item.key.clone(),
                        package: item.package.clone(),
                        app_label: item.app_label.clone(),
                        title: item.title.clone(),
                        text: item.text.clone(),
                        posted_unix: item.posted_unix,
                        captured_unix: now_unix,
                        hidden_local: false,
                        by_phone,
                    });
                    history_dirty = true;
                }
            }
            let Some(policy) = policy.filter(|_| fresh) else {
                continue;
            };

            // A connected Companion reads the apps in its own settings; the rest stay here.
            let phone_reads = self.money_blocked.contains(hw_serial)
                || self
                    .money_covered
                    .get(hw_serial)
                    .is_some_and(|apps| apps.contains(&item.package));
            if policy.money_sources.iter().any(|s| s.enabled) && !phone_reads {
                if let Some(ref rules) = loaded_rules {
                    match crate::phone_hub::money::parse_notification_for_sources(
                        rules,
                        hw_serial,
                        item,
                        policy,
                        now_unix,
                        &self.transactions.rule_salt,
                    ) {
                        Some(crate::phone_hub::money::ParsedMoneyOutcome::Transaction(mut tx)) => {
                            crate::phone_hub::money::apply_matching_correction_rule(
                                &mut tx,
                                &self.transactions.correction_rules,
                            );
                            if !self
                                .transactions
                                .transactions
                                .iter()
                                .any(|existing| existing.id == tx.id)
                            {
                                self.transactions.transactions.push(tx);
                                tx_dirty = true;
                            }
                        }
                        Some(crate::phone_hub::money::ParsedMoneyOutcome::LiabilityEvent(ev))
                            if !self
                                .transactions
                                .liability_events
                                .iter()
                                .any(|existing| existing.id == ev.id) =>
                        {
                            self.transactions.liability_events.push(ev);
                            tx_dirty = true;
                        }
                        _ => {}
                    }
                }
            }

            self.seen_dedupe_ids.insert(dedupe_id);
        }

        if !history_dirty && !tx_dirty {
            return Ok(false);
        }

        if history_dirty {
            if history_on {
                prune_expired_history(&mut self.history, &self.config.per_app, now_unix);
            }
            enforce_history_capacity(&mut self.history);
            self.write_history()?;
        }
        // Money this PC parses, and its aging, stay under this PC's switch.
        if !history_on {
            return Ok(true);
        }

        if tx_dirty {
            phone_money::recompute_own(
                &mut self.transactions,
                &self.phone_sync,
                self.config.transfer_match_window_minutes,
            );
            self.prune_rows(
                self.config.transaction_retention,
                now_unix.saturating_mul(1000),
            );
            enforce_transactions_capacity(&mut self.transactions);
            let tx_path = self.transactions_path()?;
            self.write_transactions(&tx_path)?;
        } else {
            let tx_pruned = self.prune_rows(
                self.config.transaction_retention,
                now_unix.saturating_mul(1000),
            );
            if tx_pruned {
                let tx_path = self.transactions_path()?;
                self.write_transactions(&tx_path)?;
            }
        }

        Ok(true)
    }

    pub fn get_history(
        &mut self,
        hw_serial: &str,
        limit: usize,
        before_unix: Option<i64>,
    ) -> Result<Vec<StoredNotification>, String> {
        // With history off only what a phone asked for is shown.
        let history_on = self.config.history_enabled;
        if history_on {
            self.ensure_loaded()?;
        } else if !self.has_history_file() || self.ensure_loaded().is_err() {
            return Ok(Vec::new());
        }
        let now = now_unix_secs();

        let mut items: Vec<StoredNotification> = self
            .history
            .entries
            .iter()
            .filter(|n| {
                n.hw_serial == hw_serial
                    && before_unix.is_none_or(|before| n.posted_unix < before)
                    && (history_on || n.by_phone)
                    && !marked_expired(n, &self.history.phones, now)
            })
            .cloned()
            .collect();

        items.sort_by(|a, b| {
            b.posted_unix
                .cmp(&a.posted_unix)
                .then_with(|| b.captured_unix.cmp(&a.captured_unix))
                .then_with(|| a.dedupe_id.cmp(&b.dedupe_id))
        });
        items.truncate(limit.clamp(1, HISTORY_CAPACITY));
        Ok(items)
    }

    pub fn set_notification_hidden(&mut self, dedupe_id: &str, hidden: bool) -> Result<(), String> {
        let history_on = self.config.history_enabled;
        if !history_on && !self.has_history_file() {
            return Ok(());
        }
        self.ensure_loaded()?;

        let Some(entry) = self
            .history
            .entries
            .iter_mut()
            .find(|n| n.dedupe_id == dedupe_id && (history_on || n.by_phone))
        else {
            return Ok(());
        };
        if entry.hidden_local == hidden {
            return Ok(());
        }
        entry.hidden_local = hidden;
        let hist_path = self.history_path()?;
        encrypt_and_write(&hist_path, &self.history)
    }

    pub fn delete_for_package(
        &mut self,
        package: &str,
        hw_serial: Option<&str>,
        delete_rules: bool,
    ) -> Result<DeleteResult, String> {
        let hist_path = self.history_path()?;
        let tx_path = self.transactions_path()?;
        if !self.loaded && !hist_path.exists() && !tx_path.exists() {
            return Ok(DeleteResult::default());
        }
        self.ensure_loaded()?;

        let matches_target = |pkg: &str, serial: &str| {
            pkg == package && hw_serial.is_none_or(|target| serial == target)
        };

        let hist_before = self.history.entries.len();
        self.history
            .entries
            .retain(|n| !matches_target(&n.package, &n.hw_serial));
        let deleted_notifications = hist_before - self.history.entries.len();

        let tx_before = self.transactions.transactions.len();
        self.transactions
            .transactions
            .retain(|tx| !matches_target(&tx.package, &tx.hw_serial));
        let deleted_transactions = tx_before - self.transactions.transactions.len();

        let ev_before = self.transactions.liability_events.len();
        self.transactions
            .liability_events
            .retain(|ev| !matches_target(&ev.package, &ev.hw_serial));
        let deleted_liability_events = ev_before - self.transactions.liability_events.len();

        if deleted_transactions > 0 || deleted_liability_events > 0 {
            let alive: HashSet<String> = self
                .transactions
                .transactions
                .iter()
                .map(|t| t.id.clone())
                .chain(
                    self.transactions
                        .liability_events
                        .iter()
                        .map(|e| e.id.clone()),
                )
                .collect();
            phone_money::forget_rows(&mut self.phone_sync, |id| !alive.contains(id));
        }

        let mut rules_removed = false;
        if delete_rules {
            let rules_before = self.transactions.correction_rules.len();
            self.transactions
                .correction_rules
                .retain(|r| r.package != package);
            rules_removed = self.transactions.correction_rules.len() != rules_before;
        }

        if deleted_notifications > 0 && hist_path.exists() {
            encrypt_and_write(&hist_path, &self.history)?;
        }
        if (deleted_transactions > 0 || deleted_liability_events > 0 || rules_removed)
            && tx_path.exists()
        {
            self.write_transactions(&tx_path)?;
        }

        self.rebuild_seen_dedupe_ids();

        Ok(DeleteResult {
            deleted_notifications,
            deleted_transactions,
            deleted_liability_events,
        })
    }

    pub fn delete_all(&mut self) -> Result<DeleteResult, String> {
        // The cursors outlive the rows, so what was deleted does not come back.
        if !self.loaded {
            if let Some(file) = self
                .transactions_path()
                .ok()
                .filter(|p| p.exists())
                .and_then(|p| read_and_decrypt::<TxFile>(&p).ok())
            {
                self.phone_sync = file.phone_sync;
            }
            if let Some(history) = self
                .history_path()
                .ok()
                .filter(|p| p.exists())
                .and_then(|p| read_and_decrypt::<HistoryVault>(&p).ok())
            {
                self.history.phones = history.phones;
            }
        }
        let result = if self.loaded {
            DeleteResult {
                deleted_notifications: self.history.entries.len(),
                deleted_transactions: self.transactions.transactions.len(),
                deleted_liability_events: self.transactions.liability_events.len(),
            }
        } else {
            DeleteResult::default()
        };

        if let Ok(hist_path) = self.history_path() {
            if hist_path.exists() {
                fs::remove_file(&hist_path)
                    .map_err(|e| format!("Failed to delete history vault: {e}"))?;
            }
        }
        if let Ok(tx_path) = self.transactions_path() {
            if tx_path.exists() {
                fs::remove_file(&tx_path)
                    .map_err(|e| format!("Failed to delete transactions vault: {e}"))?;
            }
        }

        // What the phones asked for outlives the entries, like their cursors.
        let phones = std::mem::take(&mut self.history.phones);
        self.history = HistoryVault::default();
        self.history.phones = phones;
        self.transactions = TransactionsVault::default();
        phone_money::forget_rows(&mut self.phone_sync, |_| true);
        for sync in self.phone_sync.values_mut() {
            sync.pending_rows.clear();
        }
        self.unsent.clear();
        self.seen_dedupe_ids.clear();
        self.vault_error = None;
        self.loaded = true;

        // With history off the file is only kept for a phone's cursor.
        if self.config.history_enabled || !self.phone_sync.is_empty() {
            if let Ok(tx_path) = self.transactions_path() {
                self.write_transactions(&tx_path)?;
            }
        }

        if !self.history.phones.is_empty() {
            self.write_history()?;
        }

        Ok(result)
    }
}

pub(crate) fn ensure_vault_dir(app: &AppHandle, store: &mut VaultStore) -> Result<(), String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("Failed to resolve local app data dir: {e}"))?;
    store.set_base_dir_if_unset(dir);
    Ok(())
}

pub(crate) fn ingest_notifications_into_vault(
    app: &AppHandle,
    state: &PhoneHubState,
    hw_serial: &str,
    items: &[PhoneHubNotification],
) {
    let Ok(mut store) = state.notification_vault.lock() else {
        return;
    };
    if ensure_vault_dir(app, &mut store).is_err() {
        return;
    }
    match store.ingest_notifications(hw_serial, items, now_unix_secs()) {
        Ok(true) => {
            #[cfg(debug_assertions)]
            eprintln!(
                "[phone_hub::vault] persisted batch hw_serial={} count={}",
                hw_serial,
                items.len()
            );
        }
        Ok(false) => {}
        Err(_e) => {
            #[cfg(debug_assertions)]
            eprintln!("[phone_hub::vault] skipped persist due to vault error");
        }
    }
}

#[tauri::command]
pub fn phone_set_notification_storage_config(
    app: AppHandle,
    state: State<'_, PhoneHubState>,
    config: NotificationStorageConfig,
) -> Result<VaultStatus, String> {
    let mut store = state
        .notification_vault
        .lock()
        .map_err(crate::state::poison_error)?;
    ensure_vault_dir(&app, &mut store)?;
    let status = store.apply_config(config, now_unix_secs())?;
    drop(store);
    // A phone that connected before the settings were in has not been asked yet.
    if let Some(link) = app.try_state::<std::sync::Arc<crate::phone_link::PhoneLink>>() {
        link.money_resync();
    }
    Ok(status)
}

#[tauri::command]
pub async fn phone_get_vault_status(app: AppHandle) -> Result<VaultStatus, String> {
    crate::phone_hub::money::run_blocking(move || {
        let state = app.state::<PhoneHubState>();
        let mut store = state
            .notification_vault
            .lock()
            .map_err(crate::state::poison_error)?;
        ensure_vault_dir(&app, &mut store)?;
        let _ = store.load_for_listing();
        Ok(store.status())
    })
    .await
}

#[tauri::command]
pub async fn phone_get_saved_notification_devices(app: AppHandle) -> Result<Vec<String>, String> {
    crate::phone_hub::money::run_blocking(move || {
        let state = app.state::<PhoneHubState>();
        let mut store = state
            .notification_vault
            .lock()
            .map_err(crate::state::poison_error)?;
        ensure_vault_dir(&app, &mut store)?;
        store.load_for_listing()?;
        Ok(store.saved_hw_serials())
    })
    .await
}

/// The phones with notification history to show, which may be fewer than the phones above.
#[tauri::command]
pub async fn phone_get_saved_history_devices(app: AppHandle) -> Result<Vec<String>, String> {
    crate::phone_hub::money::run_blocking(move || {
        let state = app.state::<PhoneHubState>();
        let mut store = state
            .notification_vault
            .lock()
            .map_err(crate::state::poison_error)?;
        ensure_vault_dir(&app, &mut store)?;
        store.load_for_listing()?;
        Ok(store.history_serials())
    })
    .await
}

#[tauri::command]
pub async fn phone_get_saved_notification_packages(app: AppHandle) -> Result<Vec<String>, String> {
    crate::phone_hub::money::run_blocking(move || {
        let state = app.state::<PhoneHubState>();
        let mut store = state
            .notification_vault
            .lock()
            .map_err(crate::state::poison_error)?;
        ensure_vault_dir(&app, &mut store)?;
        if !store.loaded {
            let hist_exists = store.history_path().map(|p| p.exists()).unwrap_or(false);
            let tx_exists = store
                .transactions_path()
                .map(|p| p.exists())
                .unwrap_or(false);
            if !hist_exists && !tx_exists {
                return Ok(Vec::new());
            }
            store.ensure_loaded()?;
        }
        Ok(store.saved_packages())
    })
    .await
}

#[tauri::command]
pub async fn phone_get_notification_history(
    app: AppHandle,
    hw_serial: String,
    limit: Option<usize>,
    before_unix: Option<i64>,
) -> Result<Vec<StoredNotification>, String> {
    crate::phone_hub::money::run_blocking(move || {
        let state = app.state::<PhoneHubState>();
        let mut store = state
            .notification_vault
            .lock()
            .map_err(crate::state::poison_error)?;
        ensure_vault_dir(&app, &mut store)?;
        store.get_history(&hw_serial, limit.unwrap_or(200), before_unix)
    })
    .await
}

#[tauri::command]
pub fn phone_set_notification_hidden(
    app: AppHandle,
    state: State<'_, PhoneHubState>,
    dedupe_id: String,
    hidden: bool,
) -> Result<(), String> {
    let mut store = state
        .notification_vault
        .lock()
        .map_err(crate::state::poison_error)?;
    ensure_vault_dir(&app, &mut store)?;
    store.set_notification_hidden(&dedupe_id, hidden)
}

#[tauri::command]
pub fn phone_delete_app_notification_data(
    app: AppHandle,
    state: State<'_, PhoneHubState>,
    package: String,
    hw_serial: Option<String>,
    delete_rules: Option<bool>,
) -> Result<DeleteResult, String> {
    let mut store = state
        .notification_vault
        .lock()
        .map_err(crate::state::poison_error)?;
    ensure_vault_dir(&app, &mut store)?;
    store.delete_for_package(
        &package,
        hw_serial.as_deref(),
        delete_rules.unwrap_or(false),
    )
}

#[tauri::command]
pub fn phone_delete_all_notification_data(
    app: AppHandle,
    state: State<'_, PhoneHubState>,
) -> Result<DeleteResult, String> {
    let mut store = state
        .notification_vault
        .lock()
        .map_err(crate::state::poison_error)?;
    ensure_vault_dir(&app, &mut store)?;
    store.delete_all()
}

#[cfg(all(test, windows))]
#[path = "vault_history_tests.rs"]
mod history_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "anyleap_vault_test_{tag}_{}_{}",
            std::process::id(),
            ATOMIC_TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn transactions_vault_json_round_trips_byte_for_byte() {
        // Made-up data only. The stored format must not change when the engine moves.
        let fixture = include_str!("testdata/money_vault_pin.json");
        let vault: TransactionsVault = serde_json::from_str(fixture).unwrap();
        assert_eq!(vault.transactions.len(), 2);
        assert_eq!(vault.liability_events.len(), 1);
        assert_eq!(serde_json::to_string(&vault).unwrap(), fixture);
    }

    #[test]
    fn the_file_with_sync_state_keeps_the_pinned_bytes_when_there_is_none() {
        // The wrapper around the vault must not change a file that has no sync state.
        let fixture = include_str!("testdata/money_vault_pin.json");
        let file: TxFile = serde_json::from_str(fixture).unwrap();
        assert!(file.phone_sync.is_empty());
        let again = TxFileRef {
            vault: &file.vault,
            phone_sync: &file.phone_sync,
        };
        assert_eq!(serde_json::to_string(&again).unwrap(), fixture);
    }

    fn make_notif(
        pkg: &str,
        key: &str,
        title: &str,
        text: &str,
        posted_unix: i64,
    ) -> PhoneHubNotification {
        PhoneHubNotification {
            key: key.to_string(),
            package: pkg.to_string(),
            app_label: "Example App".to_string(),
            title: title.to_string(),
            text: text.to_string(),
            posted_unix,
            identity_unix: posted_unix,
            dismissable: false,
        }
    }

    fn history_policy(days: u32) -> AppNotificationPolicy {
        AppNotificationPolicy {
            retention: RetentionPolicy::History,
            retention_days: days,
            money_sources: Vec::new(),
            sensitive: false,
        }
    }

    fn transactions_policy() -> AppNotificationPolicy {
        AppNotificationPolicy {
            retention: RetentionPolicy::Transactions,
            retention_days: 30,
            money_sources: vec![MoneySourceConfig {
                id: "src_1".to_string(),
                source_type: MoneySourceType::Bank,
                rule_template: "generic_bank".to_string(),
                enabled: true,
                label: None,
            }],
            sensitive: true,
        }
    }

    #[test]
    fn rekey_device_moves_entries_and_dedupe_stays_unique() {
        let dir = temp_test_dir("rekey");
        let mut store = VaultStore::new_with_dir(dir.clone());
        let mut config = NotificationStorageConfig {
            history_enabled: true,
            ..Default::default()
        };
        config
            .per_app
            .insert("com.example.chat".into(), history_policy(30));
        let now = now_unix_secs();
        store.apply_config(config.clone(), now).unwrap();
        let note = |key: &str| make_notif("com.example.chat", key, "T", "B", now);
        // `k1` was captured both before and after the phone was linked.
        store
            .ingest_notifications("companion-a", &[note("k1"), note("k2")], now)
            .unwrap();
        store
            .ingest_notifications("HW1", &[note("k1")], now)
            .unwrap();

        assert_eq!(store.rekey_device("companion-a", "HW1"), Ok(2));
        let ids = |s: &VaultStore| {
            let mut ids: Vec<String> = s
                .history_vault()
                .entries
                .iter()
                .map(|e| {
                    assert_eq!(e.hw_serial, "HW1");
                    e.dedupe_id.clone()
                })
                .collect();
            ids.sort();
            ids
        };
        let expected = vec![
            make_dedupe_id("HW1", "k1", now),
            make_dedupe_id("HW1", "k2", now),
        ];
        assert_eq!(ids(&store), expected);
        // Seen under the new name, and on disk.
        assert_eq!(
            store.ingest_notifications("HW1", &[note("k2")], now),
            Ok(false)
        );
        let mut reloaded = VaultStore::new_with_dir(dir.clone());
        reloaded.ensure_loaded().unwrap();
        assert_eq!(ids(&reloaded), expected);
        assert_eq!(store.rekey_device("companion-a", "HW1"), Ok(0));
        let _ = fs::remove_dir_all(dir);
    }

    fn make_tx(id: &str, pkg: &str, ts_ms: i64) -> StoredTransaction {
        StoredTransaction {
            id: id.to_string(),
            dedupe_id: format!("HW1::{id}::100"),
            hw_serial: "HW1".to_string(),
            package: pkg.to_string(),
            source_id: "src_1".to_string(),
            app_label: "Example Bank".to_string(),
            source_type: MoneySourceType::Bank,
            sub_account: None,
            direction: TxDirection::Out,
            amount_minor: 5_000_000,
            scale: 2,
            currency: "IDR".to_string(),
            category: "Spending".to_string(),
            classification: TxClassification::Normal,
            manual_classification: None,
            manual_category: None,
            transfer_pair_id: None,
            linked_liability_event_id: None,
            linked_liability_source_id: None,
            linked_sub_account: None,
            transfer_hint: None,
            similarity_hash: None,
            statement_due_minor: None,
            statement_due_unix: None,
            timestamp_ms: ts_ms,
            rule_id: "r1".to_string(),
            note: None,
        }
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_round_trip_tamper_and_wrong_entropy() {
        let secret = br#"{"hello":"vault","amount":12345}"#;
        let encrypted = dpapi_protect(secret).expect("dpapi_protect should succeed");
        assert_ne!(encrypted.as_slice(), secret);

        let decrypted = dpapi_unprotect(&encrypted).expect("dpapi_unprotect should succeed");
        assert_eq!(decrypted, secret);

        // Tamper detection
        let mut tampered = encrypted.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        let tamper_err = dpapi_unprotect(&tampered).unwrap_err();
        assert!(tamper_err.starts_with(VAULT_DECRYPT_FAILED_PREFIX));

        // Wrong entropy fails
        let wrong_entropy_err =
            dpapi_unprotect_with_entropy(&encrypted, b"Wrong.Entropy.v1").unwrap_err();
        assert!(wrong_entropy_err.starts_with(VAULT_DECRYPT_FAILED_PREFIX));
    }

    #[test]
    fn atomic_write_creates_target_without_leftover_temp_files() {
        let dir = temp_test_dir("atomic");
        let target = dir.join("sample.v1.dpapi");
        atomic_write_bytes(&target, b"payload-1").unwrap();
        atomic_write_bytes(&target, b"payload-2").unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"payload-2");
        let entries: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["sample.v1.dpapi".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn master_switch_off_writes_nothing_to_disk() {
        let dir = temp_test_dir("master_off");
        let mut store = VaultStore::new_with_dir(dir.clone());
        let mut per_app = HashMap::new();
        per_app.insert("com.example.bank".to_string(), history_policy(30));
        let cfg = NotificationStorageConfig {
            history_enabled: false,
            per_app,
            ..Default::default()
        };

        store.apply_config(cfg, 1_700_000_000).unwrap();
        let item = make_notif("com.example.bank", "k1", "Title", "Body", 1_700_000_000);
        let wrote = store
            .ingest_notifications("HW1", &[item], 1_700_000_000)
            .unwrap();
        assert!(!wrote);
        assert!(!dir.join(HISTORY_VAULT_FILENAME).exists());
        assert!(!dir.join(TRANSACTIONS_VAULT_FILENAME).exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn dedupe_and_zero_idle_writes_and_post_time_update() {
        let dir = temp_test_dir("dedupe");
        let mut store = VaultStore::new_with_dir(dir.clone());
        let mut per_app = HashMap::new();
        per_app.insert("com.example.chat".to_string(), history_policy(30));
        per_app.insert(
            "com.example.shop".to_string(),
            AppNotificationPolicy::default(),
        );
        let cfg = NotificationStorageConfig {
            history_enabled: true,
            per_app,
            ..Default::default()
        };
        store.apply_config(cfg, 1_700_000_000).unwrap();

        // Transactions shell created once on opt-in
        let tx_path = dir.join(TRANSACTIONS_VAULT_FILENAME);
        assert!(tx_path.exists());

        let n_chat = make_notif("com.example.chat", "k1", "Alex", "Hey", 1_700_000_010);
        let n_shop = make_notif("com.example.shop", "k2", "Promo", "Deal", 1_700_000_010);
        let wrote = store
            .ingest_notifications("HW1", &[n_chat.clone(), n_shop.clone()], 1_700_000_012)
            .unwrap();
        assert!(wrote);
        assert_eq!(store.history_vault().entries.len(), 1);

        let hist_path = dir.join(HISTORY_VAULT_FILENAME);
        let mtime1 = fs::metadata(&hist_path).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(25));

        // Identical poll -> deduped, zero disk writes
        let wrote_idle = store
            .ingest_notifications("HW1", &[n_chat, n_shop], 1_700_000_022)
            .unwrap();
        assert!(!wrote_idle);
        let mtime2 = fs::metadata(&hist_path).unwrap().modified().unwrap();
        assert_eq!(mtime1, mtime2);

        // Updated postTime on same key -> recorded once
        let n_chat_updated =
            make_notif("com.example.chat", "k1", "Alex", "Hey again", 1_700_000_030);
        let wrote_update = store
            .ingest_notifications("HW1", &[n_chat_updated], 1_700_000_032)
            .unwrap();
        assert!(wrote_update);
        assert_eq!(store.history_vault().entries.len(), 2);

        // Reload from disk in fresh store and verify DPAPI persistence & zero plaintext
        let raw_bytes = fs::read(&hist_path).unwrap();
        let raw_lossy = String::from_utf8_lossy(&raw_bytes);
        assert!(!raw_lossy.contains("Hey again"));
        assert!(!raw_lossy.contains("com.example.chat"));

        let mut reloaded = VaultStore::new_with_dir(dir.clone());
        let mut per_app2 = HashMap::new();
        per_app2.insert("com.example.chat".to_string(), history_policy(30));
        let cfg2 = NotificationStorageConfig {
            history_enabled: true,
            per_app: per_app2,
            ..Default::default()
        };
        reloaded.apply_config(cfg2, 1_700_000_040).unwrap();
        let items = reloaded.get_history("HW1", 50, None).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].text, "Hey again");

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_notification_stored_by_post_time_is_not_stored_again_by_when() {
        let dir = temp_test_dir("upgrade_identity");
        let mut store = VaultStore::new_with_dir(dir.clone());
        let now = 1_700_000_000_i64;
        let mut per_app = HashMap::new();
        per_app.insert("com.example.chat".to_string(), history_policy(30));
        let cfg = NotificationStorageConfig {
            history_enabled: true,
            per_app,
            ..Default::default()
        };
        store.apply_config(cfg, now).unwrap();
        // Before: identified by the post time. After: the phone sends its `when` too.
        let before = make_notif("com.example.chat", "k1", "Alex", "hi", now);
        let mut after = before.clone();
        after.identity_unix = now - 90;
        store.ingest_notifications("HW1", &[before], now).unwrap();
        store.ingest_notifications("HW1", &[after], now).unwrap();
        assert_eq!(store.history_vault().entries.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn transactions_only_stores_zero_raw_text_and_downgrades_preserve_transactions() {
        let dir = temp_test_dir("downgrade");
        let mut store = VaultStore::new_with_dir(dir.clone());
        let now = 1_700_000_000_i64;
        let mut per_app = HashMap::new();
        per_app.insert("com.example.bank".to_string(), history_policy(30));
        per_app.insert("com.example.txonly".to_string(), transactions_policy());
        let mut cfg = NotificationStorageConfig {
            history_enabled: true,
            per_app,
            ..Default::default()
        };
        store.apply_config(cfg.clone(), now).unwrap();

        let bank_notif = make_notif("com.example.bank", "k1", "Debit", "Secret text", now);
        let tx_only_notif = make_notif(
            "com.example.txonly",
            "k2",
            "OTP 123456",
            "Top secret body",
            now,
        );
        store
            .ingest_notifications("HW1", &[bank_notif, tx_only_notif], now)
            .unwrap();
        assert_eq!(store.history_vault().entries.len(), 1);
        assert_eq!(store.history_vault().entries[0].package, "com.example.bank");

        // Seed a derived transaction in TransactionsVault to verify downgrade & pruning independence
        store
            .transactions
            .transactions
            .push(make_tx("tx1", "com.example.bank", now * 1000));
        encrypt_and_write(&dir.join(TRANSACTIONS_VAULT_FILENAME), &store.transactions).unwrap();

        // Downgrade com.example.bank: history -> transactions purges history but keeps transactions
        cfg.per_app
            .insert("com.example.bank".to_string(), transactions_policy());
        store.apply_config(cfg, now + 10).unwrap();
        assert!(store.history_vault().entries.is_empty());
        assert_eq!(store.transactions_vault().transactions.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn independent_pruning_windows_and_rule_survival() {
        let now_unix = 2_000_000_000_i64;
        let now_ms = now_unix * 1000;
        let mut hist = HistoryVault::default();
        hist.entries.push(StoredNotification {
            dedupe_id: "d1".into(),
            hw_serial: "HW1".into(),
            key: "k1".into(),
            package: "com.example.seven".into(),
            app_label: "Seven".into(),
            title: "Old".into(),
            text: "Old".into(),
            posted_unix: now_unix - 8 * SECS_PER_DAY,
            captured_unix: now_unix - 8 * SECS_PER_DAY,
            hidden_local: false,
            by_phone: false,
        });
        hist.entries.push(StoredNotification {
            dedupe_id: "d2".into(),
            hw_serial: "HW1".into(),
            key: "k2".into(),
            package: "com.example.seven".into(),
            app_label: "Seven".into(),
            title: "Fresh".into(),
            text: "Fresh".into(),
            posted_unix: now_unix - 3 * SECS_PER_DAY,
            captured_unix: now_unix - 3 * SECS_PER_DAY,
            hidden_local: false,
            by_phone: false,
        });

        let mut per_app = HashMap::new();
        per_app.insert("com.example.seven".to_string(), history_policy(7));
        assert!(prune_expired_history(&mut hist, &per_app, now_unix));
        assert_eq!(hist.entries.len(), 1);
        assert_eq!(hist.entries[0].dedupe_id, "d2");

        // Transactions pruning: 1y (365d), 2y (730d), forever; correction_rules always survive
        let mut tx_vault = TransactionsVault::default();
        tx_vault.transactions.push(make_tx(
            "t_400d",
            "com.example.bank",
            now_ms - 400 * MS_PER_DAY,
        ));
        tx_vault.transactions.push(make_tx(
            "t_800d",
            "com.example.bank",
            now_ms - 800 * MS_PER_DAY,
        ));
        tx_vault.transactions.push(make_tx(
            "t_recent",
            "com.example.bank",
            now_ms - 10 * MS_PER_DAY,
        ));
        tx_vault.correction_rules.push(CorrectionRule {
            id: "rule_1".into(),
            package: "com.example.bank".into(),
            direction: TxDirection::Out,
            similarity_hash: "hash1".into(),
            classification: Some(TxClassification::Transfer),
            category: None,
            created_unix: now_unix - 900 * SECS_PER_DAY,
        });

        let mut tx_forever = tx_vault.clone();
        assert!(!prune_expired_transactions(
            &mut tx_forever,
            TransactionRetention::Forever,
            now_ms
        ));
        assert_eq!(tx_forever.transactions.len(), 3);

        let mut tx_2y = tx_vault.clone();
        assert!(prune_expired_transactions(
            &mut tx_2y,
            TransactionRetention::TwoYears,
            now_ms
        ));
        assert_eq!(tx_2y.transactions.len(), 2);
        assert_eq!(tx_2y.correction_rules.len(), 1);

        assert!(prune_expired_transactions(
            &mut tx_vault,
            TransactionRetention::OneYear,
            now_ms
        ));
        assert_eq!(tx_vault.transactions.len(), 1);
        assert_eq!(tx_vault.transactions[0].id, "t_recent");
        assert_eq!(tx_vault.correction_rules.len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn delete_for_package_and_delete_all_and_fail_closed_recovery() {
        let dir = temp_test_dir("delete");
        let mut store = VaultStore::new_with_dir(dir.clone());
        let now = 1_700_000_000_i64;
        let mut per_app = HashMap::new();
        per_app.insert("com.example.a".to_string(), history_policy(30));
        per_app.insert("com.example.b".to_string(), history_policy(30));
        let cfg = NotificationStorageConfig {
            history_enabled: true,
            per_app,
            ..Default::default()
        };
        store.apply_config(cfg.clone(), now).unwrap();

        let n_a = make_notif("com.example.a", "k1", "A", "hello A", now);
        let n_b = make_notif("com.example.b", "k2", "B", "hello B", now);
        store.ingest_notifications("HW1", &[n_a, n_b], now).unwrap();
        assert_eq!(
            store.saved_packages(),
            vec!["com.example.a".to_string(), "com.example.b".to_string()]
        );

        let del_a = store
            .delete_for_package("com.example.a", None, true)
            .unwrap();
        assert_eq!(del_a.deleted_notifications, 1);
        assert_eq!(store.history_vault().entries.len(), 1);
        assert_eq!(store.history_vault().entries[0].package, "com.example.b");
        assert_eq!(store.saved_packages(), vec!["com.example.b".to_string()]);

        // Tamper history file on disk and confirm a fresh store fails closed without overwriting
        let hist_path = dir.join(HISTORY_VAULT_FILENAME);
        fs::write(&hist_path, b"corrupted-bytes").unwrap();
        let mut broken = VaultStore::new_with_dir(dir.clone());
        let err = broken.apply_config(cfg, now).unwrap_err();
        assert!(err.starts_with(VAULT_DECRYPT_FAILED_PREFIX));

        // Delete all clears corrupted file and reinitializes cleanly
        broken.delete_all().unwrap();
        assert!(!hist_path.exists());
        assert!(broken.vault_error().is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
