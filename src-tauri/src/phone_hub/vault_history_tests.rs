//! Notification history a phone asks its PCs to keep (SPEC-35).

use super::*;
use std::path::{Path, PathBuf};

const DAY: i64 = 86_400;
const CHAT: &str = "com.example.chat";
const BANK: &str = "com.example.bank";

/// Reading leaves out expired entries by the real clock, so the tests start at it.
static NOW: std::sync::LazyLock<i64> = std::sync::LazyLock::new(now_unix_secs);

fn folder(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("anyleap_history_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn settings(history_enabled: bool) -> NotificationStorageConfig {
    let policy = |retention| AppNotificationPolicy {
        retention,
        retention_days: 30,
        money_sources: Vec::new(),
        sensitive: false,
    };
    NotificationStorageConfig {
        history_enabled,
        per_app: [
            (CHAT.to_string(), policy(RetentionPolicy::History)),
            (BANK.to_string(), policy(RetentionPolicy::Transactions)),
        ]
        .into(),
        ..Default::default()
    }
}

fn store_in(dir: &Path, history_enabled: bool) -> VaultStore {
    let mut store = VaultStore::new_with_dir(dir.to_path_buf());
    store.apply_config(settings(history_enabled), *NOW).unwrap();
    store
}

fn note(key: &str, package: &str, posted: i64) -> PhoneHubNotification {
    PhoneHubNotification {
        key: key.into(),
        package: package.into(),
        app_label: "Example".into(),
        title: "Title".into(),
        text: "Text".into(),
        posted_unix: posted,
        identity_unix: posted,
        dismissable: false,
    }
}

fn keys(store: &mut VaultStore, serial: &str) -> Vec<String> {
    let mut keys: Vec<_> = store
        .get_history(serial, 9999, None)
        .unwrap()
        .into_iter()
        .map(|n| n.key)
        .collect();
    keys.sort();
    keys
}

fn marked(store: &VaultStore, key: &str) -> bool {
    let entries = &store.history_vault().entries;
    entries.iter().find(|n| n.key == key).unwrap().by_phone
}

#[test]
fn a_phones_days_save_every_notification_with_history_off() {
    // The serial of a phone never seen over adb, and of one with adb off.
    for serial in ["companion-dev1", "HW1"] {
        let dir = folder(&format!("saves_{serial}"));
        let mut store = store_in(&dir, false);
        store.set_phone_history(serial, Some(30), *NOW).unwrap();
        store
            .ingest_notifications(
                serial,
                &[
                    note("chat", CHAT, *NOW),
                    note("other", "com.example.x", *NOW),
                ],
                *NOW,
            )
            .unwrap();
        // A new run reads it back, offline.
        let mut again = store_in(&dir, false);
        assert_eq!(keys(&mut again, serial), ["chat", "other"]);
        assert!(marked(&again, "chat"));
        assert_eq!(again.history_serials(), vec![serial.to_string()]);
        assert_eq!(again.status().saved_hw_serials, vec![serial.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn what_this_pc_saves_itself_is_not_marked_and_outlives_the_phones_days() {
    let dir = folder("own");
    let mut store = store_in(&dir, true);
    store.set_phone_history("HW1", Some(7), *NOW).unwrap();
    store
        .ingest_notifications(
            "HW1",
            &[note("chat", CHAT, *NOW), note("bank", BANK, *NOW)],
            *NOW,
        )
        .unwrap();
    assert!(!marked(&store, "chat"), "this PC would have saved it");
    assert!(marked(&store, "bank"), "only the phone asked for it");
    // Eight days on: the phone's entry goes, this PC's stays.
    store.apply_config(settings(true), *NOW + 8 * DAY).unwrap();
    assert_eq!(keys(&mut store, "HW1"), ["chat"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn marked_entries_expire_with_history_off_and_off_keeps_them_until_then() {
    for rule in [Some(0), None] {
        let dir = folder(&format!("stop_{}", rule.is_some()));
        let mut store = store_in(&dir, false);
        store.set_phone_history("HW1", Some(7), *NOW).unwrap();
        store
            .ingest_notifications("HW1", &[note("a", CHAT, *NOW)], *NOW)
            .unwrap();
        store.set_phone_history("HW1", rule, *NOW + DAY).unwrap();
        store
            .ingest_notifications("HW1", &[note("b", CHAT, *NOW + DAY)], *NOW + DAY)
            .unwrap();
        assert_eq!(keys(&mut store, "HW1"), ["a"], "{rule:?}");
        store.apply_config(settings(false), *NOW + 8 * DAY).unwrap();
        assert!(store.history_vault().entries.is_empty(), "{rule:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn off_on_the_phone_stops_this_pcs_own_history_too_and_none_brings_it_back() {
    let dir = folder("off_own");
    let mut store = store_in(&dir, true);
    store.set_phone_history("HW1", Some(0), *NOW).unwrap();
    store
        .ingest_notifications("HW1", &[note("a", CHAT, *NOW)], *NOW)
        .unwrap();
    assert!(store.history_vault().entries.is_empty());
    store.set_phone_history("HW1", None, *NOW).unwrap();
    store
        .ingest_notifications("HW1", &[note("b", CHAT, *NOW)], *NOW)
        .unwrap();
    assert_eq!(keys(&mut store, "HW1"), ["b"]);
    assert!(!marked(&store, "b"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_notification_older_than_the_days_is_not_saved() {
    let dir = folder("old");
    let mut store = store_in(&dir, false);
    store.set_phone_history("HW1", Some(7), *NOW).unwrap();
    store
        .ingest_notifications("HW1", &[note("a", CHAT, *NOW - 8 * DAY)], *NOW)
        .unwrap();
    assert!(store.history_vault().entries.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_history_off_and_no_rule_nothing_is_read_or_written() {
    let dir = folder("nothing");
    let mut store = store_in(&dir, false);
    store.set_phone_history("HW1", None, *NOW).unwrap();
    store
        .ingest_notifications("HW1", &[note("a", CHAT, *NOW)], *NOW)
        .unwrap();
    assert!(!dir.join(HISTORY_VAULT_FILENAME).exists());
    assert!(!dir.join(TRANSACTIONS_VAULT_FILENAME).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn marked_entries_have_their_own_cap_per_phone() {
    let entry = |key: String, by_phone, serial: &str, posted| StoredNotification {
        dedupe_id: key.clone(),
        hw_serial: serial.into(),
        key,
        package: CHAT.into(),
        app_label: String::new(),
        title: String::new(),
        text: String::new(),
        posted_unix: posted,
        captured_unix: posted,
        hidden_local: false,
        by_phone,
    };
    let mut vault = HistoryVault::default();
    for i in 0..HISTORY_CAPACITY as i64 {
        vault
            .entries
            .push(entry(format!("own{i}"), false, "HW1", i));
    }
    // Newer than everything of this PC's, and more than the cap for one phone.
    for i in 0..=HISTORY_CAPACITY as i64 {
        let posted = 1_000_000 + i;
        vault
            .entries
            .push(entry(format!("a{i}"), true, "HW1", posted));
    }
    vault.entries.push(entry("b".into(), true, "HW2", 1));
    assert!(enforce_history_capacity(&mut vault));
    let count = |by_phone, serial: &str| {
        let of = |n: &&StoredNotification| n.by_phone == by_phone && n.hw_serial == serial;
        vault.entries.iter().filter(of).count()
    };
    assert_eq!(count(false, "HW1"), HISTORY_CAPACITY);
    assert_eq!(count(true, "HW1"), HISTORY_CAPACITY);
    assert_eq!(count(true, "HW2"), 1);
}

#[test]
fn hide_and_delete_reach_marked_entries_with_history_off() {
    let dir = folder("hide");
    let mut store = store_in(&dir, false);
    store.set_phone_history("HW1", Some(30), *NOW).unwrap();
    store
        .ingest_notifications("HW1", &[note("a", CHAT, *NOW), note("b", BANK, *NOW)], *NOW)
        .unwrap();
    let id = store.history_vault().entries[0].dedupe_id.clone();
    store.set_notification_hidden(&id, true).unwrap();
    assert!(store_in(&dir, false)
        .get_history("HW1", 10, None)
        .unwrap()
        .iter()
        .any(|n| n.hidden_local));
    store.delete_for_package(CHAT, None, false).unwrap();
    assert_eq!(keys(&mut store, "HW1"), ["b"]);
    store.delete_all().unwrap();
    assert!(store.history_vault().entries.is_empty());
    // What the phone asked still holds, also after a restart.
    let mut again = store_in(&dir, false);
    again
        .ingest_notifications("HW1", &[note("c", CHAT, *NOW)], *NOW)
        .unwrap();
    assert_eq!(keys(&mut again, "HW1"), ["c"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_phones_days_move_with_its_history_to_the_hardware_serial() {
    for saved_first in [true, false] {
        let dir = folder(&format!("rekey_{saved_first}"));
        let mut store = store_in(&dir, false);
        store
            .set_phone_history("companion-dev1", Some(30), *NOW)
            .unwrap();
        if saved_first {
            store
                .ingest_notifications("companion-dev1", &[note("a", CHAT, *NOW)], *NOW)
                .unwrap();
        }
        store.rekey_device("companion-dev1", "HW1").unwrap();
        let mut again = store_in(&dir, false);
        again
            .ingest_notifications("HW1", &[note("b", CHAT, *NOW)], *NOW)
            .unwrap();
        let want: &[&str] = if saved_first { &["a", "b"] } else { &["b"] };
        assert_eq!(keys(&mut again, "HW1"), want);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn an_old_file_loads_and_keeps_every_entry() {
    let dir = folder("old_file");
    let old = serde_json::json!({
        "version": 1,
        "entries": [{
            "dedupeId": "HW1::a::1", "hwSerial": "HW1", "key": "a", "package": CHAT,
            "appLabel": "", "title": "", "text": "", "postedUnix": *NOW, "capturedUnix": *NOW,
        }],
    });
    encrypt_and_write(&dir.join(HISTORY_VAULT_FILENAME), &old).unwrap();
    let mut store = store_in(&dir, true);
    assert_eq!(keys(&mut store, "HW1"), ["a"]);
    assert!(!marked(&store, "a"));
    assert!(store.history_vault().phones.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_blocked_phones_notifications_are_not_read_for_money_here() {
    let dir = folder("blocked");
    let mut config = settings(true);
    config.per_app.get_mut(BANK).unwrap().money_sources = vec![MoneySourceConfig {
        id: "bank_1".into(),
        source_type: MoneySourceType::Bank,
        rule_template: "generic_bank".into(),
        enabled: true,
        label: None,
    }];
    let mut store = VaultStore::new_with_dir(dir.clone());
    store.apply_config(config, *NOW).unwrap();
    let mut spent = note("bank", BANK, *NOW);
    spent.title = "Financial Diary".into();
    spent.text = "You spent IDR 5000.00 at Groceries.".into();
    store.set_money_blocked("HW1", true);
    store
        .ingest_notifications("HW1", std::slice::from_ref(&spent), *NOW)
        .unwrap();
    assert!(store.transactions_vault().transactions.is_empty());
    store.set_money_blocked("HW1", false);
    spent.identity_unix += 1;
    spent.posted_unix += 1;
    store.ingest_notifications("HW1", &[spent], *NOW).unwrap();
    assert_eq!(store.transactions_vault().transactions.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
