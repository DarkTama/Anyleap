mod activity;
mod autostart;
mod battery_alert;
mod commands;
mod device_identity;
mod embed;
mod flex_adb;
mod flex_control;
mod flex_home;
mod flex_load;
mod flex_orientation;
mod flex_watch;
pub mod kvm;
mod mirror_keep_alive;
mod overlay;
mod phone_files;
mod phone_reconnect;
mod proc_util;
mod safe_file;
pub mod secure_watch;
mod session_windows;
#[cfg(test)]
mod test_dir;
// --- SPEC-27a ---
pub mod phone_hub;
// --- end SPEC-27a ---
pub mod phone_link;
// --- SPEC-49 ---
pub mod sar;
// --- end SPEC-49 ---
pub mod scroll_feel;
mod state;
pub mod transfer_paths;
pub mod vcam;
mod wheel_swipe;
use state::AppState;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Listener, Manager};

/// Asks the WebView to hold less memory while its window is hidden. Its scripts keep running,
/// so the background work in the main window goes on. An older WebView2 runtime stays as it is.
#[cfg(windows)]
fn set_webview_memory_low(win: &tauri::WebviewWindow, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use webview2_windows_core::Interface;

    let level = if low {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    let _ = win.with_webview(move |webview| {
        let set = || unsafe {
            webview
                .controller()
                .CoreWebView2()?
                .cast::<ICoreWebView2_19>()?
                .SetMemoryUsageTargetLevel(level)
        };
        if let Err(e) = set() {
            eprintln!("WebView memory level not set: {e}");
        }
    });
}

#[cfg(not(windows))]
fn set_webview_memory_low(_win: &tauri::WebviewWindow, _low: bool) {}

/// Hide the main window to the tray.
#[tauri::command]
fn hide_main_window(app: tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
        set_webview_memory_low(&win, true);
    }
}

/// Bring the main window back to the foreground (from tray / minimized).
fn show_main(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        set_webview_memory_low(&win, false);
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

#[tauri::command]
fn show_main_window(app: tauri::AppHandle) {
    show_main(&app);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // --- SPEC-25c ---
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            if let Some(raw_path) = kvm::open_on_linked::parse_open_on_linked_arg(&args) {
                let resolved = kvm::open_on_linked::resolve_cli_file_path(&raw_path, &cwd);
                kvm::open_on_linked::handle_cli_open_on_linked(app, resolved);
            } else if !autostart::has_flag(&args) {
                show_main(app);
            }
        }))
        // --- end SPEC-25c ---
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        .manage(AppState::default())
        .manage(kvm::prefs::PrefsState::default())
        .manage(kvm::link_engine::Engine::default())
        .manage(vcam::VcamState::default())
        .manage(vcam::preview::Preview::default())
        // --- SPEC-27a ---
        .manage(phone_hub::PhoneHubState::default())
        // --- end SPEC-27a ---
        .manage(phone_link::sound::PcSounds::default())
        .manage(phone_link::phone_sound::PhoneSounds::default())
        .manage(phone_link::phone_mic::PhoneMics::default())
        .invoke_handler(guard_companion_serials(tauri::generate_handler![
            activity::activity_add,
            activity::activity_clear,
            activity::session_label,
            commands::list_devices,
            commands::start_mirror,
            commands::stop_mirror,
            commands::list_sessions,
            flex_home::flex_home_state,
            flex_adb::flex_list_tasks,
            flex_adb::flex_switch_task,
            flex_adb::flex_close_task,
            flex_adb::flex_go_home,
            flex_adb::flex_all_apps,
            flex_adb::flex_load_sample,
            flex_orientation::set_flex_load_panel_open,
            flex_orientation::set_flex_load_panel_size,
            flex_orientation::set_flex_taskbar_height,
            commands::discover_wireless,
            commands::pair_device,
            commands::connect_device,
            commands::reconnect_wireless,
            phone_reconnect::report_device_error,
            commands::disconnect_device,
            commands::send_keyevent,
            commands::open_notifications,
            commands::restart_with_screen_off,
            commands::restart_with_audio_buffer,
            commands::mirror_rect,
            commands::toggle_device_orientation,
            flex_orientation::toggle_flex_orientation,
            commands::list_device_cameras,
            commands::start_camera_mirror,
            commands::send_camera_shortcut,
            commands::handle_dropped_files,
            commands::list_installed_apps,
            commands::launch_app,
            commands::take_screenshot,
            commands::save_screenshot,
            commands::save_frame_screenshot,
            commands::save_frame_recording,
            commands::get_system_resolution,
            commands::push_clipboard_image,
            commands::get_battery_info,
            commands::get_device_details,
            commands::run_connection_doctor,
            commands::reset_device_display,
            commands::open_url_on_device,
            commands::launch_app_window,
            commands::start_recording,
            commands::stop_recording,
            commands::place_call,
            commands::end_call,
            commands::get_call_active,
            wheel_swipe::set_wheel_swipe,
            wheel_swipe::set_scroll_feel,
            wheel_swipe::get_scroll_multiplier,
            wheel_swipe::get_scroll_style,
            embed::embed_mirror,
            embed::resize_embedded_mirror,
            embed::set_mirror_overlay_hole,
            embed::focus_embedded_mirror,
            kvm::commands::kvm_get_status,
            kvm::commands::kvm_start_server,
            kvm::commands::kvm_stop_server,
            kvm::commands::kvm_set_allow_control,
            kvm::prefs::kvm_prefs,
            kvm::prefs::kvm_prefs_import,
            kvm::prefs::kvm_update_settings,
            kvm::commands::kvm_get_discovered_peers,
            kvm::commands::kvm_pair_peer,
            kvm::commands::kvm_list_trusted,
            kvm::commands::kvm_forget_peer,
            kvm::commands::kvm_link,
            kvm::commands::kvm_unlink,
            kvm::commands::kvm_set_auto_link,
            kvm::commands::kvm_set_layout,
            kvm::commands::kvm_state,
            kvm::commands::kvm_set_pairing_open,
            kvm::commands::kvm_dismiss_layout_notice,
            kvm::commands::kvm_send_file,
            kvm::commands::kvm_emergency_release,
            kvm::commands::kvm_get_debug_log_path,
            kvm::commands::kvm_open_debug_log_folder,
            kvm::commands::kvm_delete_debug_logs,
            kvm::commands::open_app_data_folder,
            overlay::overlay_bar_state,
            overlay::overlay_bar_dismiss_notice,
            overlay::overlay_bar_dismiss_transfer,
            // --- SPEC-25c ---
            kvm::commands::kvm_open_url_on_linked,
            kvm::commands::kvm_open_file_on_linked,
            kvm::commands::kvm_cancel_transfer,
            // --- end SPEC-25c ---
            // --- SPEC-25b ---
            kvm::commands::kvm_get_audio_state,
            // --- /SPEC-25b ---
            // --- SPEC-25a ---
            kvm::commands::kvm_fetch_clip,
            // --- end SPEC-25a ---
            // --- SPEC-27a ---
            phone_hub::feed::phone_get_overview,
            phone_hub::flex_support::phone_flex_support,
            phone_hub::apps::phone_list_apps,
            phone_hub::apps::phone_open_app,
            phone_hub::apps::phone_get_pinned_apps,
            phone_hub::apps::phone_set_app_pinned,
            phone_hub::messages::phone_get_conversations,
            phone_hub::messages::phone_mark_conversation_read,
            phone_hub::media::phone_list_albums,
            phone_hub::media::phone_list_media,
            phone_hub::media::phone_media_thumbnail,
            phone_hub::media::phone_open_media,
            phone_hub::media::phone_copy_media,
            phone_hub::media::phone_save_media,
            phone_link::media::phone_gallery_state,
            phone_link::media::phone_cancel_media,
            phone_link::media::phone_app_icon,
            phone_hub::audio_only::phone_audio_start,
            phone_hub::audio_only::phone_audio_stop,
            phone_hub::vault::phone_set_notification_storage_config,
            phone_hub::vault::phone_get_vault_status,
            phone_hub::vault::phone_get_saved_notification_devices,
            phone_hub::vault::phone_get_saved_history_devices,
            phone_hub::vault::phone_get_saved_notification_packages,
            phone_hub::vault::phone_get_notification_history,
            phone_hub::vault::phone_set_notification_hidden,
            phone_hub::vault::phone_delete_app_notification_data,
            phone_hub::vault::phone_delete_all_notification_data,
            phone_hub::money::phone_get_transactions,
            phone_hub::money::phone_resolve_liability_event,
            phone_hub::money::phone_apply_transaction_correction,
            // --- end SPEC-27a ---
            // --- SPEC-31 ---
            transfer_paths::set_transfer_folders,
            transfer_paths::get_default_transfer_folders,
            // --- end SPEC-31 ---
            // --- SPEC-32 ---
            vcam::get_vcam_status,
            vcam::register_vcam,
            vcam::unregister_vcam,
            vcam::start_vcam_test,
            vcam::stop_vcam,
            vcam::set_vcam_mirror,
            vcam::set_vcam_framing,
            vcam::set_vcam_paused,
            vcam::preview::vcam_preview_watch,
            vcam::preview::vcam_preview_unwatch,
            vcam::preview::vcam_preview_drawn,
            vcam::capture_vcam_photo,
            vcam::update_vcam_settings,
            // --- end SPEC-32 ---
            // --- SPEC-35 ---
            phone_link::phone_link_start_pairing,
            phone_link::phone_link_cancel_pairing,
            phone_link::phone_link_list_phones,
            phone_link::phone_link_current_pin,
            phone_link::phone_link_unpair,
            phone_link::phone_link_answer,
            phone_link::phone_link_watch,
            phone_link::screen::screen_open,
            phone_link::screen::screen_start,
            phone_link::screen::screen_taken,
            phone_link::screen::screen_diag_note,
            phone_link::screen::screen_input,
            phone_link::screen::screen_stop,
            phone_link::screen::screen_active_windows,
            phone_link::screen::screen_close_window,
            phone_link::flex::flex_link_open,
            phone_link::flex::flex_link_start,
            phone_link::flex::flex_link_home,
            phone_link::flex::flex_link_follow,
            phone_link::flex::flex_link_turned,
            phone_link::sound::pc_sound_start,
            phone_link::sound::pc_sound_stop,
            phone_link::sound::pc_sound_set_also_play_on_pc,
            phone_link::sound::pc_sound_state,
            phone_link::phone_sound::phone_sound_start,
            phone_link::phone_sound::phone_sound_stop,
            phone_link::phone_sound::phone_sound_state,
            phone_link::phone_mic::phone_mic_start,
            phone_link::phone_mic::phone_mic_stop,
            phone_link::phone_mic::phone_mic_state,
            phone_link::phone_mic::phone_mic_outputs,
            phone_link::transfers::phone_link_send_files,
            phone_link::transfers::phone_link_cancel_transfer,
            phone_link::transfers::phone_link_can_send_files,
            phone_link::notifs::phone_link_dismiss,
            phone_link::notifs::phone_link_republish,
            phone_link::notifs::phone_link_reply,
            phone_link::dnd::phone_link_dnd,
            phone_link::install::phone_link_install_state,
            phone_link::install::phone_link_install_companion,
            phone_link::install::phone_link_open_companion,
            phone_link::money::phone_link_money_status,
            phone_link::money::phone_link_money_add,
            phone_link::money::phone_link_money_put,
            phone_link::money::phone_link_money_remove,
            phone_link::money_sources::phone_link_money_sources,
            phone_link::money_sources::phone_link_set_money_sources,
            phone_link::money_sources::phone_link_copy_money_sources,
            phone_link::money_sources::phone_link_money_covered,
            phone_link::dnd::phone_link_set_dnd,
            phone_link::settings::phone_link_settings,
            phone_link::settings::phone_link_set_forwarding,
            // --- end SPEC-35 ---
            // --- SPEC-49 ---
            sar::get_sar_status,
            // --- end SPEC-49 ---
            show_main_window,
            hide_main_window,
            autostart::autostart_state,
            autostart::autostart_set,
            autostart::show_on_next_start,
        ]))
        .setup(|app| {
            transfer_paths::init_defaults(app.path().download_dir().ok());
            if let Ok(log_dir) = app.path().app_log_dir() {
                let _ = kvm::debug_log::prune_expired_logs(
                    &log_dir,
                    kvm::debug_log::MAX_LOG_AGE,
                    std::time::SystemTime::now(),
                );
            }
            // The window is created hidden (tauri.conf.json), so a start in the tray
            // never flashes; every other start shows it here.
            if !autostart::init(app.handle()) {
                show_main(app.handle());
            } else if let Some(win) = app.get_webview_window("main") {
                set_webview_memory_low(&win, true);
            }
            // Wheel-to-swipe hook/worker/refresher threads (Windows no-ops elsewhere).
            wheel_swipe::init(app.handle());
            // --- SPEC-35 ---
            let screens = phone_link::screen::Screens::default();
            let screens_app = app.handle().clone();
            screens.on_change(std::sync::Arc::new(move |active| {
                let _ = tauri::Emitter::emit(
                    &screens_app,
                    phone_link::screen::HELPER_WINDOWS_EVENT,
                    active,
                );
            }));
            app.manage(screens);
            phone_link::init(app.handle());
            // --- end SPEC-35 ---
            // SPEC-38: reconnect wireless phones and watch batteries, also with no window.
            phone_reconnect::start(app.handle());
            // SPEC-38: the cursor badge, the administrator notice and the transfer bar.
            overlay::start(app.handle());
            session_windows::start(app.handle());
            // Staged files live 24 h at most, also when no link is made this run.
            kvm::staging::cleanup_expired_staging(
                &kvm::staging::default_staging_root(),
                kvm::staging::STAGING_MAX_AGE,
                std::time::SystemTime::now(),
            );
            // A crash may have left a controller's pointer images; "Allow" may be off now.
            kvm::cursor_scheme::clear_leftovers_of_an_earlier_run(
                &kvm::staging::default_staging_root(),
            );
            // --- SPEC-25b ---
            kvm::audio::restore_mute_from_crash_marker();
            // --- /SPEC-25b ---
            // --- SPEC-25c ---
            kvm::session_sync::init(app.handle());
            let _ = kvm::open_on_linked::sync_context_menu(
                kvm::open_on_linked::open_on_linked_menu_enabled(),
            );
            let cli_args: Vec<String> = std::env::args().collect();
            if let Some(raw_path) = kvm::open_on_linked::parse_open_on_linked_arg(&cli_args) {
                let cwd = std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let resolved = kvm::open_on_linked::resolve_cli_file_path(&raw_path, &cwd);
                kvm::open_on_linked::handle_cli_open_on_linked(app.handle(), resolved);
            }
            // --- end SPEC-25c ---

            // SPEC-38: the other PC's user ended the link, so no automatic try.
            let unlinked_app = app.handle().clone();
            app.listen_any("kvm-peer-unlinked", move |event| {
                if let Ok(id) = serde_json::from_str::<String>(event.payload()) {
                    unlinked_app
                        .state::<kvm::link_engine::Engine>()
                        .mark_unlinked(&id);
                }
            });
            // SPEC-38: after a change of the link, the window gets the newest snapshot.
            let state_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let host = kvm::commands::AppHost(state_app.clone());
                let engine = state_app.state::<kvm::link_engine::Engine>();
                loop {
                    engine.changed.notified().await;
                    let _ = state_app.emit("kvm-state", kvm::link_engine::snapshot(&engine, &host));
                }
            });

            // SPEC-38: the automatic link and monitor changes, every 2 s, also while the
            // window is hidden in the tray.
            let tick_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut monitors = kvm::monitors::get_local_monitors();
                let sweeping = std::sync::Arc::default();
                loop {
                    // The link settings are in use before the window has loaded. On the
                    // first start the window brings them over; after a read error this
                    // tries again.
                    if !kvm::prefs::applied(&tick_app) {
                        kvm::prefs::apply_once(&tick_app).await;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    // A big drop takes a while to delete: not on the async runtime.
                    kvm::staging::sweep_off_the_loop(
                        &sweeping,
                        kvm::staging::default_staging_root(),
                        std::time::SystemTime::now(),
                    );
                    let now = kvm::monitors::get_local_monitors();
                    if kvm::monitors::layout_changed(&mut monitors, now) {
                        let _ = tick_app.emit("kvm-monitors-changed", ());
                        kvm::commands::tell_controller_monitors(&tick_app, &monitors);
                    }
                    // Not awaited: a dial must not hold the loop. Ticks do not overlap.
                    let app = tick_app.clone();
                    tauri::async_runtime::spawn(async move {
                        if !kvm::prefs::applied(&app) {
                            return;
                        }
                        let engine = app.state::<kvm::link_engine::Engine>();
                        let host = kvm::commands::AppHost(app.clone());
                        kvm::link_engine::tick(&engine, &host).await;
                    });
                }
            });

            // System-tray icon: left-click restores the window; the menu offers
            // Show / Quit. Pairs with the frontend's close-to-tray handler.
            let show_i = MenuItem::with_id(app, "show", "Show AnyLeap", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;
            let _tray = TrayIconBuilder::with_id("main-tray")
                .icon(tauri::include_image!("icons/tray-32.png"))
                .tooltip("AnyLeap")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Kill any running scrcpy children when the *main* window is destroyed,
            // so we never leave orphan processes behind. Closing the floating
            // controls window (or hiding main to tray) must not touch sessions.
            if let tauri::WindowEvent::Destroyed = event {
                let label = window.label();
                // SPEC-38: its PIN dialog went with it.
                if label == "main" {
                    window
                        .state::<kvm::link_engine::Engine>()
                        .set_pairing_open(false);
                }
                phone_link::screen::window_destroyed(window.app_handle(), label);
                flex_orientation::remove_window_chrome(label);
                if label.starts_with("mirror-") {
                    let app = window.app_handle();
                    let removed_sessions = app
                        .try_state::<AppState>()
                        .and_then(|state| {
                            state
                                .end_sessions_matching(
                                    |s| {
                                        session_windows::ends_with_window(
                                            label,
                                            &s.serial,
                                            s.window,
                                            state.is_restarting_serial(&s.serial),
                                        )
                                    },
                                    state::FlexEndPath::WindowClose,
                                    false,
                                    true,
                                )
                                .ok()
                        })
                        .unwrap_or_default();
                    for (s, flex_req) in removed_sessions {
                        let _ = s.child.kill();
                        flex_watch::reset_backoff_for_serial(&s.serial);
                        mirror_keep_alive::reset_for_serial(&s.serial);
                        if let Some(state) = app.try_state::<AppState>() {
                            state.clear_woke_by_us(&s.serial);
                        }
                        embed::remove_embedded_scrcpy_hwnd_for_pid(&s.serial, s.pid);
                        if let Some(req) = flex_req {
                            let app_flex = app.clone();
                            tauri::async_runtime::spawn(async move {
                                commands::run_flex_end_cleanup(&app_flex, req).await;
                            });
                        }
                    }
                    // A start may have found this window still there and kept it.
                    session_windows::changed(app);
                    return;
                }
                if label != "main" {
                    return;
                }
                let app = window.app_handle();
                // --- SPEC-27a ---
                phone_hub::on_app_exit(app);
                // --- end SPEC-27a ---
                if let Some(state) = app.try_state::<AppState>() {
                    match state.end_sessions_matching(
                        |_| true,
                        state::FlexEndPath::WindowClose,
                        false,
                        true,
                    ) {
                        Ok(removed_sessions) => {
                            for (session, flex_req) in removed_sessions {
                                let _ = session.child.kill();
                                if let Some(req) = flex_req {
                                    let app_flex = app.clone();
                                    tauri::async_runtime::spawn(async move {
                                        commands::run_flex_end_cleanup(&app_flex, req).await;
                                    });
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!(
                                "Sessions mutex poisoned, could not kill child processes: {}",
                                e
                            );
                        }
                    }
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                // Before the link closes, so a phone that streams its camera hears of it.
                vcam::on_app_exit(app_handle);
                // Before the link closes, so a phone that shows its screen hears of it.
                phone_link::screen::on_app_exit(app_handle);
                // Before the link closes, so a phone playing PC sound hears of it and speakers restore.
                phone_link::sound::on_app_exit(app_handle);
                phone_link::phone_sound::on_app_exit(app_handle);
                phone_link::phone_mic::on_app_exit(app_handle);
                // Before the rest of the cleanup, so the phones hear it first.
                phone_link::on_app_exit(app_handle);
                // --- SPEC-27a ---
                phone_hub::on_app_exit(app_handle);
                // --- end SPEC-27a ---
                kvm::commands::on_app_exit(app_handle);
                kvm::audio::on_app_exit();
                kvm::debug_log::flush();
            }
        });
}

/// SPEC-35: a phone reached only over the Companion has no adb serial, so its stand-in
/// serial is refused here, before any command runs.
fn guard_companion_serials(
    handler: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        let refused = match invoke.message.payload() {
            tauri::ipc::InvokeBody::Json(args) => {
                phone_link::linking::companion_guard(invoke.message.command(), args).err()
            }
            _ => None,
        };
        match refused {
            Some(message) => {
                invoke.resolver.reject(message);
                true
            }
            None => handler(invoke),
        }
    }
}
