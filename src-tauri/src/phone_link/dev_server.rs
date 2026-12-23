//! A stand-in PC for an emulator or another test phone: the real phone link on loopback, a
//! temporary vault, nothing announced on the LAN, nothing touching the app's own data.
//!
//! ```text
//! ANYLEAP_DEV_PORT=7710 ANYLEAP_DEV_SECONDS=600 \
//!   cargo test --manifest-path src-tauri/Cargo.toml --lib phone_link::dev_server -- --ignored --nocapture
//! ```
//!
//! It prints the PIN (the window closes after a while: create the file `pair` to open a new
//! one), then one line of counts a second. Creating the file `correct` in the
//! printed folder makes the PC ignore its first phone row, the way the Money view does.
//! Only counts are printed: no names, texts or amounts.
use super::server::ServerEvent;
use super::PhoneLink;
use crate::phone_hub::vault::{NotificationStorageConfig, VaultStore};
use anyleap_proto::money::types::{TransactionRetention, TxClassification};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn env_num(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a server for a phone on this machine; run by hand"]
async fn dev_server() {
    let port = env_num("ANYLEAP_DEV_PORT", 7710) as u16;
    let seconds = env_num("ANYLEAP_DEV_SECONDS", 600);
    let dir = std::env::temp_dir().join(format!("anyleap-dev-server-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    let (overviews, batches, configs) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );
    let (o, b, c) = (overviews.clone(), batches.clone(), configs.clone());
    let link = PhoneLink::new(&dir, SocketAddr::from(([127, 0, 0, 1], port)), move |e| {
        let counter = match e {
            ServerEvent::Overview { .. } => &o,
            ServerEvent::MoneyBatch { .. } => &b,
            ServerEvent::MoneyConfig { .. } => &c,
            _ => return,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    })
    .unwrap();

    let mut store = VaultStore::new_with_dir(dir.join("vault"));
    store
        .apply_config(
            NotificationStorageConfig {
                history_enabled: true,
                transaction_retention: TransactionRetention::Forever,
                ..Default::default()
            },
            1_700_000_000,
        )
        .unwrap();
    let vault = Arc::new(Mutex::new(store));
    let access = vault.clone();
    link.set_money_vault(Arc::new(move |f| f(&mut access.lock().unwrap())));

    let (pin, _token, _) = link.start_pairing().await.unwrap();
    println!("DEV port={port} pin={pin} dir={}", dir.display());

    let started = Instant::now();
    let flag = dir.join("correct");
    let again = dir.join("pair");
    while started.elapsed() < Duration::from_secs(seconds) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if again.exists() {
            let _ = std::fs::remove_file(&again);
            // The window closes after a while and the server with it: this opens a new one.
            match link.start_pairing().await {
                Ok((pin, ..)) => println!("DEV pin={pin}"),
                Err(e) => println!("DEV pairing failed: {e}"),
            }
        }
        if flag.exists() {
            let _ = std::fs::remove_file(&flag);
            correct_first_row(&link, &vault);
        }
        let phones = link.phones();
        let rows = {
            let mut v = vault.lock().unwrap();
            let _ = v.ensure_loaded();
            let all = &v.transactions_vault().transactions;
            let ignored = all
                .iter()
                .filter(|t| t.classification == TxClassification::Ignored)
                .count();
            (all.len(), ignored)
        };
        println!(
            "DEV t={}s phones={} connected={} overview={} batches={} configs={} rows={} ignored={}",
            started.elapsed().as_secs(),
            phones.len(),
            phones.iter().filter(|p| p.connected).count(),
            overviews.load(Ordering::Relaxed),
            batches.load(Ordering::Relaxed),
            configs.load(Ordering::Relaxed),
            rows.0,
            rows.1,
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// One correction made on the PC: the first phone row becomes Ignored and goes to the phone.
fn correct_first_row(link: &Arc<PhoneLink>, vault: &Arc<Mutex<VaultStore>>) {
    let mut v = vault.lock().unwrap();
    let _ = v.ensure_loaded();
    let ids: Vec<String> = v
        .transactions_vault()
        .transactions
        .iter()
        .map(|t| t.id.clone())
        .collect();
    let Some(id) = ids.into_iter().find(|id| v.is_phone_row(id)) else {
        println!("DEV correction: no phone row yet");
        return;
    };
    let done = crate::phone_hub::money::apply_transaction_correction_in_vault(
        &mut v,
        &id,
        Some(TxClassification::Ignored),
        None,
        false,
    );
    let waiting = v.take_to_send();
    println!(
        "DEV correction: applied={} phones_waiting={}",
        done.is_ok(),
        waiting.len()
    );
    drop(v);
    for device in waiting {
        let link = Arc::clone(link);
        tokio::spawn(async move { link.send_corrections(&device).await });
    }
}
