mod audio;
mod capture;
mod clock;
mod commands;
mod input;
mod media;
mod project;

use tauri::Manager;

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

            if stealth_state.is_all_verified() {
                if let Some(window) = recorder_island {
                    let _ = window.show();
                }
            } else {
                eprintln!(
                    "[stealth] WDA_EXCLUDEFROMCAPTURE verification failed (recorder_island={}, region_selector={}); hiding floating windows and initializing tray fallback.",
                    recorder_verified, region_verified
                );
                capture::window_affinity::hide_floating_windows_if_unverified(
                    app.handle(),
                    &stealth_state,
                );
                if let Err(err) = capture::window_affinity::init_fallback_tray(app.handle()) {
                    eprintln!("[stealth] failed to initialize fallback tray icon: {err}");
                }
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
            commands::capture_cmd::set_app_theme,
            commands::capture_cmd::switch_app_window,
            commands::capture_cmd::start_recording,
            commands::capture_cmd::cancel_countdown,
            commands::capture_cmd::pause_recording,
            commands::capture_cmd::resume_recording,
            commands::capture_cmd::add_live_marker,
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
