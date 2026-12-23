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
//!
//! It also takes what a phone shares (test-only, not the product's receiver): files go to
//! `received/` in the printed folder and are counted with their size and the start of their
//! SHA-256, texts are only counted. Setting `ANYLEAP_DEV_REFUSE=1` makes it answer every
//! stream with `NoSpace`.
use super::server::ServerEvent;
use super::streams::PhoneStream;
use super::PhoneLink;
use crate::phone_hub::vault::{NotificationStorageConfig, VaultStore};
use anyleap_proto::money::types::{TransactionRetention, TxClassification};
use anyleap_proto::transfer::{self, Cancel, FromPhone, TransferAnswer, TransferState};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
    // `ANYLEAP_DEV_DIR` keeps the identity and the paired phone between runs; it is not deleted.
    let keep = std::env::var("ANYLEAP_DEV_DIR")
        .ok()
        .map(std::path::PathBuf::from);
    let dir = keep.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("anyleap-dev-server-{}", uuid::Uuid::new_v4()))
    });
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

    let shared = Arc::new(Shared::default());
    let received = dir.join("received");
    std::fs::create_dir_all(&received).unwrap();
    let handler = (shared.clone(), received);
    link.set_stream_handler(Arc::new(move |stream| {
        tokio::spawn(receive(stream, handler.0.clone(), handler.1.clone()));
    }));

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
            "DEV t={}s phones={} connected={} overview={} batches={} configs={} rows={} ignored={} files={} texts={} bytes={} failed={}",
            started.elapsed().as_secs(),
            phones.len(),
            phones.iter().filter(|p| p.connected).count(),
            overviews.load(Ordering::Relaxed),
            batches.load(Ordering::Relaxed),
            configs.load(Ordering::Relaxed),
            rows.0,
            rows.1,
            shared.files.load(Ordering::Relaxed),
            shared.texts.load(Ordering::Relaxed),
            shared.bytes.load(Ordering::Relaxed),
            shared.failed.load(Ordering::Relaxed),
        );
    }
    if keep.is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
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

/// What the stand-in has taken from phones.
#[derive(Default)]
struct Shared {
    files: AtomicUsize,
    texts: AtomicUsize,
    bytes: AtomicU64,
    failed: AtomicUsize,
    /// Names the files apart: streams run side by side.
    seq: AtomicUsize,
}

/// The test-only receiver: counts, sizes and the start of a hash, never names or text.
async fn receive(mut s: PhoneStream, shared: Arc<Shared>, dir: std::path::PathBuf) {
    if std::env::var("ANYLEAP_DEV_REFUSE").is_ok() {
        transfer::refuse(&mut s.send, &mut s.recv, TransferAnswer::NoSpace).await;
        return;
    }
    let state = match &s.head {
        FromPhone::Text { text, sensitive } => {
            shared.texts.fetch_add(1, Ordering::Relaxed);
            println!("DEV text bytes={} sensitive={sensitive}", text.len());
            TransferState::Saved
        }
        FromPhone::File { size, .. } => {
            let n = shared.seq.fetch_add(1, Ordering::Relaxed);
            let part = dir.join(format!("{n}.part"));
            let file = tokio::fs::File::create(&part).await.unwrap();
            let space: transfer::Space = Arc::new(|| None);
            let state =
                transfer::pull(&mut s.recv, file, *size, &space, |_| {}, &Cancel::new()).await;
            if state == TransferState::Saved {
                let done = dir.join(format!("{n}.bin"));
                std::fs::rename(&part, &done).unwrap();
                let (len, sha) = hash_of(&done);
                shared.files.fetch_add(1, Ordering::Relaxed);
                shared.bytes.fetch_add(len, Ordering::Relaxed);
                println!("DEV file bytes={len} sha={}", &sha[..16]);
            } else {
                let _ = std::fs::remove_file(&part);
                shared.failed.fetch_add(1, Ordering::Relaxed);
                println!("DEV file not received: {state:?}");
            }
            state
        }
    };
    transfer::conclude(&mut s.send, &state).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), s.send.stopped()).await;
}

fn hash_of(path: &std::path::Path) -> (u64, String) {
    use std::io::Read;
    let mut file = std::fs::File::open(path).unwrap();
    let (mut hash, mut buf, mut len) = (Sha256::new(), vec![0u8; 1 << 20], 0u64);
    loop {
        let n = file.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        len += n as u64;
    }
    (
        len,
        hash.finalize().iter().map(|b| format!("{b:02x}")).collect(),
    )
}
