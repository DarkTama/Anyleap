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
//!
//! It can also ask the phone for things, to try the phone's side by hand: lines written to the
//! file `ask` in the printed folder are run, one task each, against the first connected phone
//! (`list|<known>`, `thumb|<id>|<px>`, `orig|<id>`, `icon|<package or first>|<px>`,
//! `send|<path>|<name>|<mime>|<batch>|<index>|<count>|<cut after n bytes, or 0>`). Only
//! counts, sizes and answer names are printed; what came back is saved under `ask-out/`.
use super::server::ServerEvent;
use super::streams::PhoneStream;
use super::PhoneLink;
use crate::phone_hub::vault::{NotificationStorageConfig, VaultStore};
use anyleap_proto::framing::{read_frame_capped, write_frame};
use anyleap_proto::money::types::{TransactionRetention, TxClassification};
use anyleap_proto::transfer::{
    self, Cancel, FromPc, FromPhone, MediaItemWire, TransferAnswer, TransferState,
};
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
    let launcher_apps = Arc::new(Mutex::new(Vec::<String>::new()));
    let la = launcher_apps.clone();
    // The size of the phone's latest notification set (the walk's release run checks one arrives).
    let notifs = Arc::new(AtomicUsize::new(0));
    let nt = notifs.clone();
    let link = PhoneLink::new(&dir, SocketAddr::from(([127, 0, 0, 1], port)), move |e| {
        if let ServerEvent::ForwardingApps { apps, .. } = &e {
            *la.lock().unwrap() = apps
                .iter()
                .filter(|a| a.launcher)
                .map(|a| a.package.clone())
                .collect();
            println!(
                "DEV apps={} launcher={}",
                apps.len(),
                la.lock().unwrap().len()
            );
        }
        if let ServerEvent::Notifications { items, .. } = &e {
            nt.store(items.len(), Ordering::Relaxed);
        }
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
    // The encrypted vault exists only on Windows: elsewhere (the emulator walk on a Linux runner)
    // the stand-in runs without Money rows.
    if let Err(e) = store.apply_config(
        NotificationStorageConfig {
            history_enabled: true,
            transaction_retention: TransactionRetention::Forever,
            ..Default::default()
        },
        1_700_000_000,
    ) {
        println!("DEV money vault unavailable: {}", e.len());
    }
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
    let asks = dir.join("ask");
    let out_dir = dir.join("ask-out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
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
        if let Ok(text) = std::fs::read_to_string(&asks) {
            let _ = std::fs::remove_file(&asks);
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let n = asked.fetch_add(1, Ordering::Relaxed);
                tokio::spawn(ask(
                    link.clone(),
                    line.trim().to_string(),
                    out_dir.clone(),
                    n,
                    launcher_apps.clone(),
                ));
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
            "DEV t={}s phones={} connected={} overview={} batches={} configs={} rows={} ignored={} notifs={} files={} texts={} bytes={} failed={}",
            started.elapsed().as_secs(),
            phones.len(),
            phones.iter().filter(|p| p.connected).count(),
            overviews.load(Ordering::Relaxed),
            batches.load(Ordering::Relaxed),
            configs.load(Ordering::Relaxed),
            rows.0,
            rows.1,
            notifs.load(Ordering::Relaxed),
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

/// One thing the stand-in PC asks the first connected phone. Prints answer names and sizes only.
async fn ask(
    link: Arc<PhoneLink>,
    line: String,
    out: std::path::PathBuf,
    n: usize,
    apps: Arc<Mutex<Vec<String>>>,
) {
    let parts: Vec<&str> = line.split('|').collect();
    let cmd = parts[0];
    let say = |what: String| println!("DEV ask#{n} {cmd} {what}");
    let (Some(server), Some(device)) = (
        link.server(),
        link.phones()
            .into_iter()
            .find(|p| p.connected)
            .map(|p| p.phone.device_id),
    ) else {
        return say("no phone".into());
    };
    let arg = |i: usize| parts.get(i).copied().unwrap_or("");
    let num = |i: usize| arg(i).parse::<u64>().unwrap_or(0);
    let started = Instant::now();
    match cmd {
        "list" => {
            let known = Some(arg(1).to_string()).filter(|k| !k.is_empty());
            match server.request(&device, FromPc::MediaList { known }).await {
                Ok((TransferAnswer::List { version, total }, mut recv, _permit)) => {
                    let mut items: Vec<MediaItemWire> = Vec::new();
                    while items.len() < total as usize {
                        match read_frame_capped::<_, Vec<MediaItemWire>>(&mut recv, 4 << 20).await {
                            Ok(Some(chunk)) if !chunk.is_empty() => items.extend(chunk),
                            _ => break,
                        }
                    }
                    let json = serde_json::to_string(
                        &items
                            .iter()
                            .map(|i| {
                                (
                                    &i.id,
                                    i.video,
                                    i.size,
                                    i.modified_ms,
                                    i.taken_ms,
                                    i.width,
                                    i.height,
                                )
                            })
                            .collect::<Vec<_>>(),
                    )
                    .unwrap();
                    let _ = std::fs::write(out.join(format!("list-{n}.json")), json);
                    say(format!(
                        "answer=List total={total} got={} version={} ms={}",
                        items.len(),
                        version,
                        started.elapsed().as_millis()
                    ));
                }
                Ok((other, ..)) => say(format!("answer={other:?}")),
                Err(e) => say(format!("error={e}")),
            }
        }
        "thumb" | "orig" | "icon" => {
            let head = match cmd {
                "thumb" => FromPc::MediaThumb {
                    id: arg(1).to_string(),
                    max_px: num(2) as u32,
                },
                "orig" => FromPc::MediaOriginal {
                    id: arg(1).to_string(),
                },
                _ => {
                    let package = if arg(1) == "first" {
                        apps.lock().unwrap().first().cloned().unwrap_or_default()
                    } else {
                        arg(1).to_string()
                    };
                    FromPc::AppIcon {
                        package,
                        max_px: num(2) as u32,
                    }
                }
            };
            match server.request(&device, head).await {
                Ok((TransferAnswer::Bytes { size, mime }, mut recv, _permit)) => {
                    let path = out.join(format!("{n}.bin"));
                    let mut file = tokio::fs::File::create(&path).await.unwrap();
                    let copied = tokio::io::copy(&mut recv, &mut file).await;
                    drop(file);
                    let (len, sha) = hash_of(&path);
                    say(format!(
                        "answer=Bytes announced={size:?} got={len} copy={} mime={mime} sha={} ms={}",
                        copied.is_ok(),
                        &sha[..16],
                        started.elapsed().as_millis()
                    ));
                }
                Ok((other, ..)) => say(format!("answer={other:?}")),
                Err(e) => say(format!("error={e}")),
            }
        }
        "send" => {
            let path = std::path::PathBuf::from(arg(1));
            let size = std::fs::metadata(&path).map(|m| m.len()).ok();
            let head = FromPc::File {
                batch: num(4),
                index: num(5) as u32,
                count: num(6) as u32,
                name: arg(2).to_string(),
                mime: arg(3).to_string(),
                size,
            };
            let cut = num(7);
            let (permit, mut send, recv) = match server.open_stream(&device).await {
                Ok(s) => s,
                Err(e) => return say(format!("error={e}")),
            };
            let file = tokio::fs::File::open(&path).await.unwrap();
            if cut == 0 {
                let state = transfer::push(send, recv, &head, file, |_| {}, &Cancel::new()).await;
                say(format!(
                    "state={state:?} ms={}",
                    started.elapsed().as_millis()
                ));
            } else {
                use tokio::io::AsyncReadExt;
                write_frame(&mut send, &head).await.unwrap();
                let mut buf = vec![0u8; cut as usize];
                let got = file.take(cut).read_exact(&mut buf).await.is_ok();
                let _ = tokio::io::AsyncWriteExt::write_all(&mut send, &buf).await;
                // Cut halfway: the stream is reset, not finished.
                let _ = send.reset(quinn::VarInt::from_u32(7));
                say(format!("cut after={cut} read={got}"));
            }
            drop(permit);
        }
        other => say(format!("unknown command {}", other.len())),
    }
}
