use super::server::{SoundRefusal, RETRY_SECS};
use super::sound::{
    check_pc_sound_vs_phone_audio, check_screen_sound_conflict, refusal_text, session,
    session_with_wall, stream_audio_with, valid_sound_format, PcSounds, Played, Sink,
};
use super::streams_tests::{phone, rig};
use crate::commands::{check_mirror_vs_pc_sound, check_session_args_vs_pc_sound};
use crate::kvm::audio::{
    MuteEndpointOps, MuteHolder, SoundCaptureEvent, SpeakerMuteState, LINKED_MUTE_MUTED,
    LINKED_MUTE_UNMUTED,
};
use anyleap_proto::audio::{read_sound_frame, AUDIO_PACKET_BYTES, PC_SOUND_PROTO};
use anyleap_proto::framing::{read_frame, write_frame};
use anyleap_proto::transfer::{FromPc, TransferAnswer};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::time::{advance, pause, timeout};

type Events = Arc<Mutex<Vec<(String, Option<String>)>>>;

fn collect_sink() -> (Sink, Events) {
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

    for label in ["Mirror", "Flex"] {
        let err = check_mirror_vs_pc_sound(false, true, false, label).unwrap_err();
        assert!(err.contains("PC sound on this phone"));
        assert!(err.contains(&format!("before starting {label} with sound")));
        assert!(check_mirror_vs_pc_sound(true, true, false, label).is_ok());

        let err = check_mirror_vs_pc_sound(false, false, true, label).unwrap_err();
        assert!(err.contains("phone's sound on this PC"));
        assert!(err.contains(&format!("before starting {label} with sound")));
        assert!(check_mirror_vs_pc_sound(true, false, true, label).is_ok());
    }

    assert!(check_session_args_vs_pc_sound("camera", &[], "Mirror", true, true).is_ok());
    assert!(
        check_session_args_vs_pc_sound("display", &["--no-audio".into()], "Flex", true, true,)
            .is_ok()
    );
    assert!(check_session_args_vs_pc_sound(
        "display",
        &["--no-audio-playback".into()],
        "Mirror",
        true,
        false,
    )
    .is_ok());
    assert!(
        check_session_args_vs_pc_sound("display", &[], "Flex", true, false)
            .unwrap_err()
            .contains("starting Flex with sound")
    );
    assert!(
        check_session_args_vs_pc_sound("display", &[], "Mirror", false, true)
            .unwrap_err()
            .contains("phone's sound on this PC")
    );

    assert!(check_screen_sound_conflict(true, false, false, false)
        .unwrap_err()
        .contains("PC sound"));
    assert!(check_screen_sound_conflict(false, true, false, false)
        .unwrap_err()
        .contains("debugging"));
    assert!(check_screen_sound_conflict(false, false, true, false)
        .unwrap_err()
        .contains("Audio only"));
    assert!(check_screen_sound_conflict(false, false, false, true)
        .unwrap_err()
        .contains("microphone"));
    assert!(check_screen_sound_conflict(false, false, false, false).is_ok());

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
        self.state.lock().unwrap().release(
            MuteHolder::PcSound("phone".into()),
            &mut *ops,
            &self.marker_path,
        );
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
                .acquire(MuteHolder::PcSound("phone".into()), &mut *o, &path_c);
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

#[tokio::test]
async fn session_generation_prevents_stale_updates_and_stop_clearing() {
    let sounds = Arc::new(PcSounds::default());
    let mut gen1 = 0u64;
    let mut gen2 = 0u64;
    let (stopped2_rx, stop1_tx_holder) = (
        Arc::new(Mutex::new(None)),
        Arc::new(Mutex::new(None::<tokio::sync::oneshot::Receiver<bool>>)),
    );

    sounds.start_with(
        "dev1",
        false,
        |_| {},
        |g, stopped, _before, _mute| {
            gen1 = g;
            *stop1_tx_holder.lock().unwrap() = Some(stopped);
            None
        },
    );
    sounds.update_state_for("dev1", gen1, None, |s| {
        s.state = "live".to_string();
        s.pc_speakers = LINKED_MUTE_MUTED.to_string();
    });

    // Restart while active: new generation gets its own entry and stop channel.
    sounds.start_with(
        "dev1",
        true,
        |_| {},
        |g, stopped, _before, _mute| {
            gen2 = g;
            *stopped2_rx.lock().unwrap() = Some(stopped);
            None
        },
    );
    assert_ne!(gen1, gen2);
    let stopped1 = stop1_tx_holder.lock().unwrap().take().unwrap();
    assert_eq!(stopped1.await, Ok(false));

    // Late Speakers / ended update or finish_gen from gen1 must not clobber gen2.
    sounds.update_state_for("dev1", gen1, None, |s| {
        s.state = "ended".to_string();
        s.pc_speakers = LINKED_MUTE_MUTED.to_string();
    });
    sounds.finish_gen("dev1", gen1);
    let st = sounds.state("dev1");
    assert_eq!(st.state, "asking");
    assert_eq!(st.pc_speakers, LINKED_MUTE_UNMUTED);
    assert!(sounds.is_active("dev1"));

    // gen2's stop sender is still intact and delivers Stop(true).
    sounds.stop_with("dev1", |_| {});
    let stopped2: tokio::sync::oneshot::Receiver<bool> =
        stopped2_rx.lock().unwrap().take().unwrap();
    assert_eq!(stopped2.await, Ok(true));
    assert_eq!(sounds.state("dev1").state, "idle");
    assert!(!sounds.is_active("dev1"));
}

#[tokio::test]
async fn immediate_refusal_after_insert_before_spawn_marks_ended_and_not_active() {
    let sounds = Arc::new(PcSounds::default());
    let done = Arc::new(Mutex::new(None));
    let done_c = Arc::clone(&done);
    let sounds_c = Arc::clone(&sounds);

    sounds.start_with(
        "dev-imm",
        false,
        |initial| {
            assert_eq!(initial.state, "asking");
        },
        move |gen, _stopped, _before, _mute| {
            // Entry already exists in `sounds`, so immediate refusal is preserved.
            let handle = tokio::spawn(async move {
                sounds_c.update_state_for("dev-imm", gen, None, |s| {
                    s.state = "ended".to_string();
                    s.why = Some(refusal_text(SoundRefusal::TooOld, false).to_string());
                });
                sounds_c.finish_gen("dev-imm", gen);
            });
            *done_c.lock().unwrap() = Some(handle);
            None
        },
    );

    let task = done.lock().unwrap().take().unwrap();
    task.await.unwrap();
    let st = sounds.state("dev-imm");
    assert_eq!(st.state, "ended");
    assert_eq!(
        st.why.as_deref(),
        Some("Update the Companion on the phone to play PC sound on it.")
    );
    assert!(!sounds.is_active("dev-imm"));
}

#[tokio::test]
async fn stop_advances_generation_so_late_speakers_cannot_overwrite_idle() {
    let sounds = PcSounds::default();
    let mut gen = 0u64;
    sounds.start_with(
        "dev-stop",
        false,
        |_| {},
        |g, _stopped, _before, _mute| {
            gen = g;
            None
        },
    );
    sounds.update_state_for("dev-stop", gen, None, |s| {
        s.state = "live".to_string();
        s.pc_speakers = LINKED_MUTE_MUTED.to_string();
    });

    sounds.stop_with("dev-stop", |_| {});
    assert_eq!(sounds.state("dev-stop").state, "idle");

    // Late Speakers/ended event from the stopping capture thread must be ignored.
    sounds.update_state_for("dev-stop", gen, None, |s| {
        s.pc_speakers = LINKED_MUTE_MUTED.to_string();
    });
    sounds.update_state_for("dev-stop", gen, None, |s| {
        s.state = "ended".to_string();
    });
    let st = sounds.state("dev-stop");
    assert_eq!(st.state, "idle");
    assert_eq!(st.pc_speakers, LINKED_MUTE_UNMUTED);
}

#[tokio::test]
async fn capture_failure_before_select_returns_failed_not_clean() {
    let rig = rig().await;
    let phone = phone(&rig, PC_SOUND_PROTO).await;

    let phone_task = tokio::spawn(async move {
        let (mut p_send, mut p_recv) = phone.conn.accept_bi().await.unwrap();
        let _head = read_frame::<_, FromPc>(&mut p_recv).await.unwrap().unwrap();
        write_frame(
            &mut p_send,
            &TransferAnswer::Bytes {
                size: None,
                mime: String::new(),
            },
        )
        .await
        .unwrap();
        // Keep stream open until PC closes after reporting capture failure.
        let _ = read_sound_frame(&mut p_recv).await;
    });

    let stream = rig
        .server
        .open_sound(&phone.device_id, false)
        .await
        .unwrap();
    let played = stream_audio_with(
        stream,
        crate::kvm::audio::CaptureSource::SystemExceptSelf,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        "test:fail".to_string(),
        |_id, _src, _stop, _mute, queue, on_ev| {
            // Emit Failed before exiting and closing queue.
            on_ev(SoundCaptureEvent::Failed("capture broke".to_string()));
            queue.close();
        },
    )
    .await;

    assert_eq!(played, Played::Failed("capture broke".to_string()));
    let _ = timeout(Duration::from_secs(2), phone_task).await;
}

#[tokio::test]
async fn lost_reports_had_audio_false_before_any_frame_sent_and_true_after() {
    // Case 1: phone drops stream before any frame is written -> had_audio: false.
    {
        let rig = rig().await;
        let phone = phone(&rig, PC_SOUND_PROTO).await;
        // A reset may overtake the answer, so it waits until the PC has read it.
        let (opened, answer_read) = tokio::sync::oneshot::channel::<()>();
        let phone_task = tokio::spawn(async move {
            let (mut p_send, mut p_recv) = phone.conn.accept_bi().await.unwrap();
            let _ = read_frame::<_, FromPc>(&mut p_recv).await;
            write_frame(
                &mut p_send,
                &TransferAnswer::Bytes {
                    size: None,
                    mime: String::new(),
                },
            )
            .await
            .unwrap();
            answer_read.await.unwrap();
            let _ = p_send.reset(1u32.into());
            let _ = p_recv.stop(1u32.into());
        });

        let stream = rig
            .server
            .open_sound(&phone.device_id, false)
            .await
            .unwrap();
        opened.send(()).unwrap();
        let played = stream_audio_with(
            stream,
            crate::kvm::audio::CaptureSource::SystemExceptSelf,
            Arc::new(AtomicBool::new(false)),
            Arc::new(|_| {}),
            "test:lost0".to_string(),
            |_id, _src, stop, _mute, queue, _on_ev| {
                while !stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                queue.close();
            },
        )
        .await;
        assert_eq!(played, Played::Lost { had_audio: false });
        let _ = timeout(Duration::from_secs(2), phone_task).await;
    }

    // Case 2: phone receives at least one frame then drops -> had_audio: true.
    {
        let rig = rig().await;
        let phone = phone(&rig, PC_SOUND_PROTO).await;
        let phone_task = tokio::spawn(async move {
            let (mut p_send, mut p_recv) = phone.conn.accept_bi().await.unwrap();
            let _ = read_frame::<_, FromPc>(&mut p_recv).await;
            write_frame(
                &mut p_send,
                &TransferAnswer::Bytes {
                    size: None,
                    mime: String::new(),
                },
            )
            .await
            .unwrap();
            let frame = timeout(Duration::from_secs(2), read_sound_frame(&mut p_recv))
                .await
                .unwrap()
                .unwrap();
            assert!(frame.is_some());
            let _ = p_send.reset(1u32.into());
            let _ = p_recv.stop(1u32.into());
        });

        let stream = rig
            .server
            .open_sound(&phone.device_id, false)
            .await
            .unwrap();
        let played = stream_audio_with(
            stream,
            crate::kvm::audio::CaptureSource::SystemExceptSelf,
            Arc::new(AtomicBool::new(false)),
            Arc::new(|_| {}),
            "test:lost1".to_string(),
            |_id, _src, stop, _mute, queue, _on_ev| {
                queue.push(0, vec![0u8; AUDIO_PACKET_BYTES]);
                while !stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                queue.close();
            },
        )
        .await;
        assert_eq!(played, Played::Lost { had_audio: true });
        let _ = timeout(Duration::from_secs(2), phone_task).await;
    }
}

#[tokio::test]
async fn virtual_mode_reports_output_device_and_leaves_speakers_unmuted() {
    let sounds = Arc::new(PcSounds::default());
    let captured = Arc::new(Mutex::new(None));
    let init_c = Arc::clone(&captured);
    let mut gen = 0u64;
    sounds.start_with_mode(
        "dev-sar",
        false,
        crate::sar::PcSoundMode::Virtual,
        move |state| *init_c.lock().unwrap() = Some(state.clone()),
        |g, _stopped, _before, _mute| {
            gen = g;
            None
        },
    );
    let initial = captured.lock().unwrap().clone().unwrap();
    assert_eq!(initial.mode, "virtual");
    // Output device mode never mutes the PC's physical speakers.
    assert_eq!(initial.pc_speakers, LINKED_MUTE_UNMUTED);
    assert!(!initial.also_play_on_pc);
    sounds.update_state_for("dev-sar", gen, None, |s| {
        s.state = "live".to_string();
    });
    assert_eq!(sounds.state("dev-sar").mode, "virtual");
    assert_eq!(sounds.state("dev-sar").pc_speakers, LINKED_MUTE_UNMUTED);

    // The all-PC path keeps its mute-by-default behavior.
    let other = Arc::new(PcSounds::default());
    let captured_all = Arc::new(Mutex::new(None));
    let all_c = Arc::clone(&captured_all);
    other.start_with_mode(
        "dev-all",
        false,
        crate::sar::PcSoundMode::AllPc,
        move |state| *all_c.lock().unwrap() = Some(state.clone()),
        |_g, _stopped, _before, _mute| None,
    );
    let all = captured_all.lock().unwrap().clone().unwrap();
    assert_eq!(all.mode, "all_pc");
    assert_eq!(all.pc_speakers, LINKED_MUTE_MUTED);
}
