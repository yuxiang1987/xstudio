mod audio;
mod capture;
mod clock;
mod commands;
mod input;
mod media;
mod project;

use tauri::Manager;

fn position_recorder_island_bottom_center(window: &tauri::WebviewWindow) {
    let monitor = window
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| window.current_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let Ok(win_size) = window.outer_size() else {
        return;
    };
    let work_area = monitor.work_area();
    let work_h = work_area.size.height as i32;
    let win_h = win_size.height as i32;

    let x = work_area.position.x + ((work_area.size.width as i32) - (win_size.width as i32)) / 2;
    let target_bottom = work_area.position.y + (work_h as f64 * 0.63).round() as i32;
    let max_y = (work_area.position.y + work_h - win_h).max(work_area.position.y);
    let y = (target_bottom - win_h).clamp(work_area.position.y, max_y);

    let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(x, y)));
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if let Err(err) = media::ffmpeg_cmd::init_global_job_object() {
                eprintln!("[media] failed to initialize global Windows Job Object: {err}");
            }
            app.manage(media::hw_probe::EncoderProbeCache::default());
            app.manage(audio::MicPreviewManager::default());
            app.manage(media::export_pipeline::ExportManager::default());
            app.manage(commands::capture_cmd::RecordingManager::default());
            app.manage(input::hotkeys::HotkeyRegistryState::start(
                app.handle().clone(),
            ));

            let _ = project::storage::cleanup_projects_root_temp_files(
                &project::storage::default_projects_root(),
            );

            let recorder_island =
                app.get_webview_window(capture::window_affinity::RECORDER_ISLAND_LABEL);
            let region_selector =
                app.get_webview_window(capture::window_affinity::REGION_SELECTOR_LABEL);

            let recorder_verified = recorder_island
                .as_ref()
                .is_some_and(capture::window_affinity::apply_window_stealth);
            let region_verified = region_selector
                .as_ref()
                .is_some_and(capture::window_affinity::apply_window_stealth);

            let stealth_state =
                capture::window_affinity::StealthState::new(recorder_verified, region_verified);
            app.manage(stealth_state);

            if let Err(err) = capture::window_affinity::init_app_tray(
                app.handle(),
                stealth_state.is_all_verified(),
            ) {
                eprintln!("[tray] failed to initialize system tray icon: {err}");
            }

            if stealth_state.is_all_verified() {
                if let Some(window) = recorder_island {
                    position_recorder_island_bottom_center(&window);
                    let _ = window.show();
                }
            } else {
                eprintln!(
                    "[stealth] WDA_EXCLUDEFROMCAPTURE verification failed (recorder_island={}, region_selector={}); hiding floating windows and keeping tray fallback.",
                    recorder_verified, region_verified
                );
                capture::window_affinity::hide_floating_windows_if_unverified(
                    app.handle(),
                    &stealth_state,
                );
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                let label = window.label();
                if label == capture::window_affinity::RECORDER_ISLAND_LABEL
                    || label == "editor-main"
                {
                    window.app_handle().exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            // capture_cmd (10)
            commands::capture_cmd::list_capture_sources,
            commands::capture_cmd::get_hotkey_status,
            commands::capture_cmd::set_region_selector_state,
            commands::capture_cmd::raise_recorder_island,
            commands::capture_cmd::set_app_theme,
            commands::capture_cmd::switch_app_window,
            commands::capture_cmd::start_recording,
            commands::capture_cmd::cancel_countdown,
            commands::capture_cmd::pause_recording,
            commands::capture_cmd::resume_recording,
            commands::capture_cmd::stop_recording,
            // audio_cmd (3)
            commands::audio_cmd::list_audio_devices,
            commands::audio_cmd::set_mic_preview,
            commands::audio_cmd::load_waveform_peaks,
            // project_cmd (4)
            commands::project_cmd::save_raw_recording,
            commands::project_cmd::load_project,
            commands::project_cmd::load_pointer_track,
            commands::project_cmd::save_project,
            // export_cmd (4)
            commands::export_cmd::probe_hardware_encoders,
            commands::export_cmd::start_export_session,
            commands::export_cmd::finish_export_session,
            commands::export_cmd::cancel_export_session,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(hotkeys) = app_handle.try_state::<input::hotkeys::HotkeyRegistryState>()
                {
                    hotkeys.shutdown();
                }
            }
        });
}
