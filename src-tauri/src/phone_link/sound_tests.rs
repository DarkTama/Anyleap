use super::server::{SoundRefusal, RETRY_SECS};
use super::sound::{
    check_pc_sound_vs_phone_audio, refusal_text, session, session_with_wall, valid_sound_format,
    Played, Sink,
};
use super::streams_tests::{phone, rig};
use crate::commands::check_mirror_vs_pc_sound;
use crate::kvm::audio::{MuteEndpointOps, MuteHolder, SpeakerMuteState};
use anyleap_proto::audio::PC_SOUND_PROTO;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::time::{advance, pause, timeout};

fn collect_sink() -> (Sink, Arc<Mutex<Vec<(String, Option<String>)>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev = Arc::clone(&events);
    let sink: Sink = Arc::new(move |state, why| {
        ev.lock()
            .unwrap()
            .push((state.to_string(), why.map(str::to_string)));
    });
    (sink, events)
}

#[tokio::test]
async fn wifi_gone_and_back_retries_without_reasking_and_keeps_going() {
    pause();
    let (sink, events) = collect_sink();
    let tries = Arc::new(Mutex::new(Vec::<bool>::new()));
    let tries_c = Arc::clone(&tries);
    let step = Arc::new(Mutex::new(0usize));
    let step_c = Arc::clone(&step);

    session(
        &sink,
        move |retry| {
            let tries_c = Arc::clone(&tries_c);
            let step_c = Arc::clone(&step_c);
            async move {
                tries_c.lock().unwrap().push(retry);
                let mut idx = step_c.lock().unwrap();
                *idx += 1;
                match *idx {
                    1 => Ok(1),
                    2 => Err(SoundRefusal::Offline),
                    3 => Ok(2),
                    _ => Err(SoundRefusal::Declined),
                }
            }
        },
        move |id| async move {
            match id {
                1 => Played::Lost { had_audio: true },
                _ => Played::Clean,
            }
        },
    )
    .await;

    assert_eq!(*tries.lock().unwrap(), vec![false, true, true]);
    let states: Vec<_> = events
        .lock()
        .unwrap()
        .iter()
        .map(|(s, _)| s.as_str().to_string())
        .collect();
    assert_eq!(states, vec!["asking", "live", "lost", "live", "ended"]);
}

#[tokio::test]
async fn phone_stop_ends_session_and_post_stop_retry_does_not_restart() {
    pause();
    let (sink, events) = collect_sink();
    let calls = Arc::new(Mutex::new(0usize));
    let calls_c = Arc::clone(&calls);

    // Case 1: clean stop while connected -> ends immediately, never retries.
    session(
        &sink,
        move |_| {
            let calls_c = Arc::clone(&calls_c);
            async move {
                *calls_c.lock().unwrap() += 1;
                Ok(1)
            }
        },
        |_| async { Played::Clean },
    )
    .await;
    assert_eq!(*calls.lock().unwrap(), 1);
    assert_eq!(
        events.lock().unwrap().last().unwrap(),
        &(
            "ended".to_string(),
            Some("Stopped on the phone.".to_string())
        )
    );

    // Case 2: stream dropped, user tapped Stop on phone -> retry gets Declined -> stops.
    let (sink2, events2) = collect_sink();
    let retries = Arc::new(Mutex::new(Vec::new()));
    let retries_c = Arc::clone(&retries);
    session(
        &sink2,
        move |retry| {
            let retries_c = Arc::clone(&retries_c);
            async move {
                retries_c.lock().unwrap().push(retry);
                if !retry {
                    Ok(1)
                } else {
                    Err(SoundRefusal::Declined)
                }
            }
        },
        |_| async { Played::Lost { had_audio: true } },
    )
    .await;
    assert_eq!(*retries.lock().unwrap(), vec![false, true]);
    assert_eq!(
        events2.lock().unwrap().last().unwrap(),
        &(
            "ended".to_string(),
            Some("Stopped on the phone.".to_string())
        )
    );
}

#[tokio::test]
async fn outage_past_55s_stops_retrying_and_ends() {
    pause();
    let (sink, events) = collect_sink();
    let tries = Arc::new(Mutex::new(0usize));
    let tries_c = Arc::clone(&tries);

    let fut = session(
        &sink,
        move |retry| {
            let tries_c = Arc::clone(&tries_c);
            async move {
                *tries_c.lock().unwrap() += 1;
                if !retry {
                    Ok(1)
                } else {
                    Err(SoundRefusal::Offline)
                }
            }
        },
        |_| async { Played::Lost { had_audio: true } },
    );
    tokio::pin!(fut);
    // Advance past all retry backoff intervals (2 + 5 + 10 + 20 = 37 s) and 55 s cap.
    for _ in 0..70 {
        advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
    }
    fut.await;

    assert_eq!(*tries.lock().unwrap(), 1 + RETRY_SECS.len());
    let last = events.lock().unwrap().last().unwrap().clone();
    assert_eq!(last.0, "ended");
    assert!(last.1.unwrap().contains("connection to the phone was lost"));
}

#[tokio::test]
async fn older_peer_and_busy_and_permission_refusals_report_clear_text() {
    assert!(refusal_text(SoundRefusal::TooOld, false).contains("Update the Companion"));
    assert!(refusal_text(SoundRefusal::Busy, false).contains("Another computer"));
    assert!(refusal_text(SoundRefusal::Declined, false).contains("Allow"));
    assert!(refusal_text(SoundRefusal::Declined, true).contains("Stopped on the phone"));

    let (sink, events) = collect_sink();
    session(
        &sink,
        |_| async { Err::<(), _>(SoundRefusal::TooOld) },
        |_| async { Played::Clean },
    )
    .await;
    assert_eq!(
        events.lock().unwrap().last().unwrap().1.as_deref(),
        Some("Update the Companion on the phone to play PC sound on it.")
    );
}

#[tokio::test]
async fn capture_failure_ends_without_retrying() {
    pause();
    let (sink, events) = collect_sink();
    let opens = Arc::new(Mutex::new(0usize));
    let opens_c = Arc::clone(&opens);
    session(
        &sink,
        move |_| {
            let opens_c = Arc::clone(&opens_c);
            async move {
                *opens_c.lock().unwrap() += 1;
                Ok(1)
            }
        },
        |_| async { Played::Failed("PC sound capture is unavailable.".to_string()) },
    )
    .await;
    assert_eq!(*opens.lock().unwrap(), 1);
    assert_eq!(
        events.lock().unwrap().last().unwrap(),
        &(
            "ended".to_string(),
            Some("PC sound capture is unavailable.".to_string())
        )
    );
}

#[test]
fn mutual_exclusion_and_protocol_version() {
    assert!(check_pc_sound_vs_phone_audio(true, false)
        .unwrap_err()
        .contains("Audio only"));
    assert!(check_pc_sound_vs_phone_audio(false, true)
        .unwrap_err()
        .contains("Mirror with sound"));
    assert!(check_pc_sound_vs_phone_audio(false, false).is_ok());
    assert!(check_mirror_vs_pc_sound(false, true)
        .unwrap_err()
        .contains("PC sound on this phone"));
    assert!(check_mirror_vs_pc_sound(true, true).is_ok());
    assert_eq!(PC_SOUND_PROTO, 13);
    assert!(valid_sound_format(48_000, 2, 5));
    assert!(!valid_sound_format(44_100, 2, 5));
}

#[tokio::test]
async fn pc_sleep_past_deadline_ends_on_wake_without_retrying() {
    pause();
    let (sink, events) = collect_sink();
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let wall_offset = Arc::new(Mutex::new(Duration::ZERO));
    let wall_c = Arc::clone(&wall_offset);
    let opens = Arc::new(Mutex::new(0usize));
    let opens_c = Arc::clone(&opens);

    let fut = session_with_wall(
        &sink,
        move |_| {
            let opens_c = Arc::clone(&opens_c);
            async move {
                *opens_c.lock().unwrap() += 1;
                Ok(1)
            }
        },
        move |_| {
            let wall_c = Arc::clone(&wall_c);
            async move {
                // Simulate PC sleeping for 2 minutes while the stream dropped.
                *wall_c.lock().unwrap() = Duration::from_secs(120);
                Played::Lost { had_audio: true }
            }
        },
        move || base + *wall_offset.lock().unwrap(),
    );
    fut.await;

    assert_eq!(*opens.lock().unwrap(), 1);
    let last = events.lock().unwrap().last().unwrap().clone();
    assert_eq!(last.0, "ended");
    assert!(last.1.unwrap().contains("connection to the phone was lost"));
}

#[tokio::test]
async fn an_older_companion_is_never_asked_over_the_server() {
    let rig = rig().await;
    let phone = phone(&rig, PC_SOUND_PROTO - 1).await;
    let got = rig.server.open_sound(&phone.device_id, false).await;
    assert_eq!(got.err(), Some(SoundRefusal::TooOld));
    rig.server.end_sound(&phone.device_id).await;
    assert!(timeout(Duration::from_millis(400), phone.conn.accept_bi())
        .await
        .is_err());
}

struct AbortFakeOps {
    muted: HashMap<String, bool>,
}

impl MuteEndpointOps for AbortFakeOps {
    fn default_endpoint(&mut self) -> Option<(String, bool)> {
        Some(("ep-abort".into(), *self.muted.get("ep-abort")?))
    }

    fn is_muted(&mut self, endpoint_id: &str) -> Option<bool> {
        self.muted.get(endpoint_id).copied()
    }

    fn set_muted(&mut self, endpoint_id: &str, muted: bool) -> bool {
        self.muted.insert(endpoint_id.to_string(), muted);
        true
    }
}

struct AbortMuteGuard {
    state: Arc<Mutex<SpeakerMuteState>>,
    ops: Arc<Mutex<AbortFakeOps>>,
    marker_path: std::path::PathBuf,
}

impl Drop for AbortMuteGuard {
    fn drop(&mut self) {
        let mut ops = self.ops.lock().unwrap();
        self.state
            .lock()
            .unwrap()
            .release(MuteHolder::PcSound, &mut *ops, &self.marker_path);
    }
}

#[tokio::test]
async fn speakers_are_put_back_after_task_abort() {
    let dir = std::env::temp_dir().join(format!("anyleap-abort-mute-{}", std::process::id()));
    let marker_path = dir.join("audio_mute_marker.json");
    let _ = std::fs::remove_dir_all(&dir);

    let state = Arc::new(Mutex::new(SpeakerMuteState::default()));
    let ops = Arc::new(Mutex::new(AbortFakeOps {
        muted: HashMap::from([("ep-abort".to_string(), false)]),
    }));

    let started = Arc::new(AtomicBool::new(false));
    let started_c = Arc::clone(&started);
    let state_c = Arc::clone(&state);
    let ops_c = Arc::clone(&ops);
    let path_c = marker_path.clone();

    let handle = tokio::spawn(async move {
        {
            let mut o = ops_c.lock().unwrap();
            state_c
                .lock()
                .unwrap()
                .acquire(MuteHolder::PcSound, &mut *o, &path_c);
        }
        let _guard = AbortMuteGuard {
            state: state_c,
            ops: ops_c,
            marker_path: path_c,
        };
        started_c.store(true, Ordering::Release);
        std::future::pending::<()>().await;
    });

    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    assert_eq!(ops.lock().unwrap().muted.get("ep-abort"), Some(&true));

    handle.abort();
    let _ = handle.await;

    assert_eq!(ops.lock().unwrap().muted.get("ep-abort"), Some(&false));
    assert!(!marker_path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
