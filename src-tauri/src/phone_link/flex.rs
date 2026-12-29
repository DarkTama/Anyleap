//! Flex through the phone helper (SPEC-45 §8): its window, its commands and the follow of a
//! turn, for a phone that `adb` does not reach. The stream is a session of `screen.rs`.

use super::screen::{flex_label, FlexShown, FlexState, Lookup, Screens, Sink};
use crate::flex_control::FlexError;
use crate::flex_orientation::{OrientationAction, OrientationObs};
use anyleap_proto::transfer::TransferAnswer;
use anyleap_proto::video::{check_flex, FlexAct, FlexWant};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::time::{sleep, Instant};

/// From the window to the first picture: the phone starts the display and the server.
const WAIT_LIVE: Duration = Duration::from_secs(100);
const LOOK: Duration = Duration::from_millis(100);
/// Told to a Flex window whose session ended, when something needs it again.
const ASK_AGAIN: &str = "flex-ask-again";

/// Whether this phone can do Flex for this PC now, without `adb`.
pub(crate) fn can_flex(app: &AppHandle, device_id: &str) -> bool {
    super::state(app)
        .ok()
        .and_then(|link| link.server())
        .and_then(|server| server.control(device_id))
        .is_some_and(|c| c.flex && c.allowed && c.helper)
}

/// Opens this phone's Flex window, or brings it to the front; one that ended asks again.
fn show_window(app: &AppHandle, device_id: &str) -> Result<(), String> {
    let label = flex_label(device_id);
    if let Some(window) = app.get_webview_window(&label) {
        let screens = app.state::<Screens>();
        let ended = screens
            .flex(&label)
            .is_some_and(|f| matches!(*f.shown.borrow(), FlexShown::Ended(_)));
        if ended {
            // What ended must not answer for the new one.
            screens.forget(&label);
            app.emit_to(label.as_str(), ASK_AGAIN, ())
                .map_err(|e| e.to_string())?;
        }
        let _ = window.unminimize();
        let _ = window.show();
        return window.set_focus().map_err(|e| e.to_string());
    }
    // A Flex of a window that was closed must not answer for this one.
    app.state::<Screens>().forget(&label);
    let phone = super::state(app)?
        .phones()
        .into_iter()
        .find(|p| p.phone.device_id == device_id)
        .ok_or("This phone is not paired")?
        .phone;
    let url = format!(
        "index.html?flexlink={}&name={}",
        crate::session_windows::encode(device_id),
        crate::session_windows::encode(&phone.name)
    );
    WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
        .title(format!("AnyLeap Flex \u{2014} {}", phone.name))
        .decorations(false)
        .inner_size(1000.0, 640.0)
        .resizable(true)
        .build()
        .map(|_| ())
        .map_err(|e| format!("The window could not be opened: {e}"))
}

/// Async, so that building the window does not block the main thread.
#[tauri::command]
pub async fn flex_link_open(app: AppHandle, device_id: String) -> Result<(), String> {
    show_window(&app, &device_id)
}

/// The Flex window asks for its display, in place of a running one.
#[tauri::command]
pub fn flex_link_start(
    app: AppHandle,
    window: WebviewWindow,
    device_id: String,
    want: FlexWant,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    if window.label() != flex_label(&device_id) {
        return Err("Not this phone's Flex window".into());
    }
    let want = check_flex(want).ok_or("Flex does not work with this size or these settings.")?;
    let lookup: Lookup = {
        let app = app.clone();
        Arc::new(move || super::state(&app).ok()?.server())
    };
    let sink: Sink = Arc::new(move |body| {
        // Fails only when the window is gone, which ends the session by itself.
        let _ = channel.send(body);
    });
    let number = rand::random::<u32>().max(1);
    app.state::<Screens>()
        .start_flex(&device_id, lookup, sink, FlexState::new(number, want));
    Ok(())
}

// SPEC-47's `FlexControl` over this way: Home and Open app here, the taskbar's and the load
// panel's in `flex_apps.rs`.

pub(crate) async fn home(app: &AppHandle, device_id: &str) -> Result<(), FlexError> {
    send(app, device_id, FlexAct::Home {}).await
}

pub(crate) async fn open(app: &AppHandle, device_id: &str, package: &str) -> Result<(), FlexError> {
    let package = package.to_string();
    send(app, device_id, FlexAct::Open { package }).await
}

async fn send(app: &AppHandle, device_id: &str, act: FlexAct) -> Result<(), FlexError> {
    let flex = app
        .state::<Screens>()
        .flex(&flex_label(device_id))
        .ok_or(FlexError::SessionNotFound)?;
    let server = super::state(app)
        .ok()
        .and_then(|link| link.server())
        .ok_or_else(|| FlexError::Unavailable("The phone is not connected.".into()))?;
    let home = matches!(act, FlexAct::Home {});
    answer(server.flex_do(device_id, flex.number, act).await, home)
}

fn answer(said: Result<TransferAnswer, String>, home: bool) -> Result<(), FlexError> {
    let unavailable = |text: &str| Err(FlexError::Unavailable(text.into()));
    match said {
        Ok(TransferAnswer::Saved) => Ok(()),
        Ok(TransferAnswer::Gone) => Err(FlexError::SessionNotFound),
        Ok(TransferAnswer::NotAllowed) => unavailable(
            "The phone did not allow it. Check May control this phone for this PC, and that the app is in the phone's app list.",
        ),
        Ok(_) if home => Err(FlexError::HomeUnavailable),
        Ok(_) => unavailable("The phone could not open the app."),
        Err(e) => Err(FlexError::Unavailable(e)),
    }
}

/// Waits until the Flex shows pictures; its refusal is the answer when it does not start.
async fn wait_live(
    look: impl Fn() -> Option<FlexShown>,
    window: impl Fn() -> bool,
) -> Result<(), String> {
    let end = Instant::now() + WAIT_LIVE;
    loop {
        match look() {
            Some(FlexShown::Live) => return Ok(()),
            Some(FlexShown::Ended(why)) => return Err(why),
            _ => {}
        }
        if !window() {
            return Err("The Flex window was closed.".into());
        }
        if Instant::now() >= end {
            return Err("The phone did not start Flex in time.".into());
        }
        sleep(LOOK).await;
    }
}

/// **Open app** without `adb`: in the Flex that runs, or after starting one. An app whose Flex
/// does not start is not opened later.
pub(crate) async fn open_app(
    app: &AppHandle,
    device_id: &str,
    package: &str,
) -> Result<(), String> {
    show_window(app, device_id)?;
    let label = flex_label(device_id);
    wait_live(
        || {
            let flex = app.state::<Screens>().flex(&label)?;
            let shown = flex.shown.borrow().clone();
            Some(shown)
        },
        || app.get_webview_window(&label).is_some(),
    )
    .await?;
    open(app, device_id, package)
        .await
        .map_err(|e| e.to_string())
}

/// **Home** in the Flex window.
#[tauri::command]
pub async fn flex_link_home(app: AppHandle, device_id: String) -> Result<(), String> {
    home(&app, &device_id).await.map_err(|e| e.to_string())
}

/// What the window does about the look taken of its picture.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "action")]
pub enum FlexFollow {
    None,
    /// The window takes this picture area.
    Swap {
        width: u32,
        height: u32,
    },
    /// The display is asked for the window's size again.
    Resize,
    Restart,
}

fn portrait((width, height): (u32, u32)) -> bool {
    height > width
}

/// The rules of `flex_orientation.rs`, unchanged, on what this PC can see: the display's size is
/// the picture's, and it counts as turned when its shape is not the one last asked for.
fn follow(
    flex: &FlexState,
    picture: (u32, u32),
    area: (u32, u32),
    top_app: Option<&str>,
    now_ms: u64,
) -> FlexFollow {
    let asked = *flex.want.lock().unwrap();
    let turned = portrait(picture) != portrait((asked.width, asked.height));
    let seen = OrientationObs {
        display_w: picture.0,
        display_h: picture.1,
        rotation: u8::from(turned),
        window_w: area.0,
        window_h: area.1,
        top_app,
    };
    match flex.tracker.lock().unwrap().step(seen, now_ms) {
        OrientationAction::None => FlexFollow::None,
        OrientationAction::AdaptWindow { target_w, target_h } => FlexFollow::Swap {
            width: target_w,
            height: target_h,
        },
        OrientationAction::ResyncSize { .. } => FlexFollow::Resize,
        OrientationAction::RestartInPlace => FlexFollow::Restart,
    }
}

pub(super) fn now_ms(flex: &FlexState) -> u64 {
    flex.born.elapsed().as_millis() as u64
}

/// Looked at by the window every few seconds; sizes in the display's pixels.
#[tauri::command]
pub async fn flex_link_follow(
    app: AppHandle,
    device_id: String,
    picture: (u32, u32),
    area: (u32, u32),
) -> FlexFollow {
    let Some(flex) = app.state::<Screens>().flex(&flex_label(&device_id)) else {
        return FlexFollow::None;
    };
    // Only a follow needs to know the top app: it is what says when the window goes back.
    let following = || flex.tracker.lock().unwrap().follow_active();
    let top = if following() {
        super::flex_apps::top_app(&app, &device_id).await
    } else {
        None
    };
    let action = follow(&flex, picture, area, top.as_deref(), now_ms(&flex));
    if matches!(action, FlexFollow::Swap { .. }) && following() {
        // This is the app that asked.
        let asking = super::flex_apps::top_app(&app, &device_id).await;
        flex.tracker
            .lock()
            .unwrap()
            .note_follow_app(asking.as_deref());
    }
    action
}

/// The user swapped portrait and landscape: follow stands back for a while.
#[tauri::command]
pub fn flex_link_turned(app: AppHandle, device_id: String, picture: (u32, u32)) {
    let Some(flex) = app.state::<Screens>().flex(&flex_label(&device_id)) else {
        return;
    };
    let asked = *flex.want.lock().unwrap();
    let turned = portrait(picture) != portrait((asked.width, asked.height));
    flex.tracker
        .lock()
        .unwrap()
        .notify_manual_switch(u8::from(turned), now_ms(&flex));
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyleap_proto::video::{FlexHomeWant, MirrorCodec};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn flex(width: u32, height: u32) -> Arc<FlexState> {
        let want = FlexWant {
            width,
            height,
            density: 0,
            fps: 60,
            bit_rate: 8_000_000,
            codec: MirrorCodec::H264,
            home: FlexHomeWant::Anyflex,
            taskbar: true,
            keep_on: true,
            restore_launcher: true,
            screen_off: false,
        };
        FlexState::new(7, want)
    }

    #[test]
    fn an_app_that_turns_the_display_swaps_the_window_after_two_looks() {
        let flex = flex(800, 1200);
        let area = (800, 1200);
        assert_eq!(
            follow(&flex, (800, 1200), area, None, 3_000),
            FlexFollow::None
        );
        assert_eq!(
            follow(&flex, (1200, 800), area, None, 6_000),
            FlexFollow::None
        );
        assert_eq!(
            follow(&flex, (1200, 800), area, None, 9_000),
            FlexFollow::Swap {
                width: 1200,
                height: 800
            }
        );
    }

    #[test]
    fn a_picture_that_keeps_another_shape_is_asked_again_then_started_again() {
        let flex = flex(1200, 800);
        // The window is upright, the display did not follow, and nothing was turned.
        let look = |at| follow(&flex, (1200, 800), (800, 1200), None, at);
        assert_eq!(look(3_000), FlexFollow::None);
        assert_eq!(look(6_000), FlexFollow::Resize);
        assert_eq!(look(9_000), FlexFollow::Restart);
    }

    #[test]
    fn the_resize_that_follows_a_turn_does_not_swap_back() {
        let flex = flex(800, 1200);
        let turned = |at| follow(&flex, (1200, 800), (800, 1200), None, at);
        assert_eq!(turned(3_000), FlexFollow::None);
        assert!(matches!(turned(6_000), FlexFollow::Swap { .. }));
        // The window took the shape, and the display was asked for it.
        flex.resized(1200, 800);
        for at in [9_000, 12_000, 15_000] {
            assert_eq!(
                follow(&flex, (1200, 800), (1200, 800), None, at),
                FlexFollow::None
            );
        }
    }

    #[test]
    fn a_turn_by_hand_is_left_alone_for_a_while() {
        let flex = flex(800, 1200);
        flex.tracker.lock().unwrap().notify_manual_switch(0, 1_000);
        for at in [2_000, 5_000, 8_000] {
            assert_eq!(
                follow(&flex, (1200, 800), (800, 1200), None, at),
                FlexFollow::None
            );
        }
    }

    #[test]
    fn the_window_goes_back_when_the_app_that_turned_it_leaves_the_top() {
        let flex = flex(800, 1200);
        let area = (800, 1200);
        for at in [3_000, 6_000] {
            follow(&flex, (1200, 800), area, None, at);
        }
        flex.tracker
            .lock()
            .unwrap()
            .note_follow_app(Some("app.video"));
        flex.resized(1200, 800);
        let look = |top, at| follow(&flex, (1200, 800), (1200, 800), Some(top), at);
        assert_eq!(look("app.video", 20_000), FlexFollow::None);
        assert_eq!(look("app.home", 23_000), FlexFollow::None);
        assert_eq!(
            look("app.home", 26_000),
            FlexFollow::Swap {
                width: 800,
                height: 1200
            }
        );
    }

    #[test]
    fn every_answer_of_the_phone_says_something() {
        assert_eq!(answer(Ok(TransferAnswer::Saved), true), Ok(()));
        assert_eq!(
            answer(Ok(TransferAnswer::Gone), true),
            Err(FlexError::SessionNotFound)
        );
        assert_eq!(
            answer(Ok(TransferAnswer::Failed), true),
            Err(FlexError::HomeUnavailable)
        );
        for said in [TransferAnswer::Failed, TransferAnswer::NotAllowed] {
            assert!(matches!(
                answer(Ok(said), false),
                Err(FlexError::Unavailable(_))
            ));
        }
        assert_eq!(
            answer(Err("off".into()), false),
            Err(FlexError::Unavailable("off".into()))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_waits_for_the_first_picture() {
        let looks = AtomicU32::new(0);
        let look = || match looks.fetch_add(1, Ordering::Relaxed) {
            0 => None,
            1 => Some(FlexShown::Asking),
            _ => Some(FlexShown::Live),
        };
        assert_eq!(wait_live(look, || true).await, Ok(()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_flex_that_does_not_start_is_the_error() {
        let refused = || Some(FlexShown::Ended("no".into()));
        assert_eq!(wait_live(refused, || true).await, Err("no".into()));
        assert!(wait_live(|| None, || false).await.is_err());
        let from = Instant::now();
        assert!(wait_live(|| Some(FlexShown::Asking), || true)
            .await
            .is_err());
        assert!(from.elapsed() >= WAIT_LIVE);
    }
}
