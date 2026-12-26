mod commands;
mod elevation;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod self_update;
mod tray;

use chrono::Utc;
use commands::AppState;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Emitter, Manager, PhysicalPosition, PhysicalSize, RunEvent, WindowEvent};
use unbind_core::agent::{clear_gui_runtime_state, write_gui_runtime_state, GuiRuntimeState};
use unbind_core::models::WindowBounds;
use unbind_core::portable::AppStorage;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliAction {
    pub action: String,
    pub path: String,
}

/// Parse Explorer context menu CLI invocations (`--force-remove <path>` / `--track-install <path>`).
pub fn parse_cli_action(args: &[String]) -> Option<CliAction> {
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--force-remove" if i + 1 < args.len() => {
                let p = args[i + 1].trim().to_string();
                if !p.is_empty() {
                    return Some(CliAction {
                        action: "forceRemove".to_string(),
                        path: p,
                    });
                }
                i += 2;
            }
            "--track-install" if i + 1 < args.len() => {
                let p = args[i + 1].trim().to_string();
                if !p.is_empty() {
                    return Some(CliAction {
                        action: "trackInstall".to_string(),
                        path: p,
                    });
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    None
}

fn restore_window_bounds(window: &tauri::WebviewWindow, bounds: &WindowBounds) {
    if bounds.width < 800 || bounds.height < 540 {
        return;
    }

    // Verify saved position intersects at least one active monitor so unplugged displays
    // never leave the window stranded off-screen.
    let mut pos_valid = false;
    if let Ok(monitors) = window.available_monitors() {
        for m in monitors {
            let mp = m.position();
            let ms = m.size();
            let right = mp.x + ms.width as i32;
            let bottom = mp.y + ms.height as i32;
            if bounds.x >= mp.x - 100
                && bounds.x < right - 120
                && bounds.y >= mp.y - 40
                && bounds.y < bottom - 120
            {
                pos_valid = true;
                break;
            }
        }
    }

    let _ = window.set_size(PhysicalSize::new(bounds.width, bounds.height));
    if pos_valid {
        let _ = window.set_position(PhysicalPosition::new(bounds.x, bounds.y));
    }
    if bounds.maximized {
        let _ = window.maximize();
    }
}

pub(crate) fn persist_window_bounds(window: &tauri::Window, state: &AppState) {
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let storage = state.current_storage();
    let mut settings = storage.load_settings();

    if maximized {
        if let Some(prev) = settings.window_bounds.as_mut() {
            prev.maximized = true;
        } else {
            settings.window_bounds = Some(WindowBounds {
                width: 1220,
                height: 780,
                x: 100,
                y: 100,
                maximized: true,
            });
        }
    } else if let (Ok(size), Ok(pos)) = (window.outer_size(), window.outer_position()) {
        if size.width >= 800 && size.height >= 540 {
            settings.window_bounds = Some(WindowBounds {
                width: size.width,
                height: size.height,
                x: pos.x,
                y: pos.y,
                maximized: false,
            });
        }
    }

    if let Err(err) = storage.save_settings(&settings) {
        tracing::warn!(error = %err, "failed to persist window bounds");
    }
}

pub(crate) fn persist_main_window_bounds(app: &tauri::AppHandle, state: &AppState) {
    if let Some(win) = app.get_webview_window("main") {
        persist_window_bounds(&win.as_ref().window(), state);
    }
}

pub(crate) fn update_gui_runtime_state(app: &tauri::AppHandle, state: &AppState) {
    let storage = state.current_storage();
    let settings = storage.load_settings();
    let main_window_visible = app
        .get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    write_gui_runtime_state(
        &storage,
        &GuiRuntimeState {
            pid: std::process::id(),
            main_window_visible,
            tray_active: app.tray_by_id(tray::TRAY_ID).is_some(),
            close_to_tray: settings.close_to_tray,
            updated_at: Utc::now().to_rfc3339(),
        },
    );
}

struct ProfileInstanceLock {
    lock_path: PathBuf,
}

impl ProfileInstanceLock {
    fn acquire(storage: &AppStorage) -> Option<Self> {
        let lock_path = storage.run_dir().join("gui.lock");
        let _ = AppStorage::ensure_dirs(&storage.data_dir);
        if let Ok(existing) = std::fs::read_to_string(&lock_path) {
            if let Ok(pid) = existing.trim().parse::<u32>() {
                if pid != std::process::id() && is_other_pid_alive(pid) {
                    return None;
                }
            }
        }
        if std::fs::write(&lock_path, format!("{}\n", std::process::id())).is_ok() {
            Some(Self { lock_path })
        } else {
            None
        }
    }
}

impl Drop for ProfileInstanceLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

fn is_other_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        const STILL_ACTIVE: u32 = 259;
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return false;
            };
            let mut exit_code = 0u32;
            let ok = GetExitCodeProcess(handle, &mut exit_code).is_ok();
            let _ = CloseHandle(handle);
            ok && exit_code == STILL_ACTIVE
        }
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = pid;
        false
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run(initial_cli_action: Option<CliAction>) {
    run_with_storage(AppStorage::detect(), initial_cli_action);
}

pub fn run_with_storage(storage: AppStorage, initial_cli_action: Option<CliAction>) {
    let custom_profile = storage.custom_profile;
    let _profile_lock = if custom_profile {
        match ProfileInstanceLock::acquire(&storage) {
            Some(lock) => Some(lock),
            None => {
                tracing::warn!(
                    profile = %storage.data_dir.display(),
                    "another Unbind GUI instance is already running for this profile"
                );
                return;
            }
        }
    } else {
        None
    };

    let watcher_stop = Arc::new(AtomicBool::new(false));
    let watcher_stop_for_setup = Arc::clone(&watcher_stop);
    let app_state = AppState::with_storage(storage, initial_cli_action);

    let mut builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    if !custom_profile {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            tray::show_main_window(app);
            if let Some(action) = parse_cli_action(&argv) {
                if let Some(state) = app.try_state::<AppState>() {
                    if let Ok(mut guard) = state.pending_cli_action.lock() {
                        *guard = Some(action.clone());
                    }
                }
                let _ = app.emit("cli://action", action);
            }
        }));
    }

    let app = builder
        .manage(app_state)
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    let _ = window_vibrancy::apply_mica(&window, None)
                        .or_else(|_| window_vibrancy::apply_acrylic(&window, Some((18, 18, 22, 180))));
                }
                if let Some(state) = app.try_state::<AppState>() {
                    let settings = state.current_storage().load_settings();
                    if let Some(bounds) = &settings.window_bounds {
                        restore_window_bounds(&window, bounds);
                    }
                }
            }
            tray::setup_tray(app)?;

            if let Some(state) = app.try_state::<AppState>() {
                update_gui_runtime_state(app.handle(), &state);
            }

            // Watch `settings.json` for external CLI/MCP mutations so the running GUI refreshes live.
            let watch_handle = app.handle().clone();
            std::thread::spawn(move || {
                let mut last_mtime = watch_handle
                    .try_state::<AppState>()
                    .and_then(|s| std::fs::metadata(s.current_storage().settings_file()).ok())
                    .and_then(|m| m.modified().ok());
                while !watcher_stop_for_setup.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    let Some(state) = watch_handle.try_state::<AppState>() else {
                        break;
                    };
                    let storage = state.current_storage();
                    let cur_mtime = std::fs::metadata(storage.settings_file())
                        .ok()
                        .and_then(|m| m.modified().ok());
                    if cur_mtime.is_some() && cur_mtime != last_mtime {
                        last_mtime = cur_mtime;
                        if let Ok(updated) = storage.load_settings_checked() {
                            let _ = watch_handle.emit("settings://changed", &updated);
                            tray::update_tray_tooltip(&watch_handle);
                            update_gui_runtime_state(&watch_handle, &state);
                        }
                    }
                }
            });

            // Clean up any leftover `.old` executable or expired updater temp artifacts asynchronously.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                if let Ok(exe) = std::env::current_exe() {
                    unbind_core::updater::cleanup_stale_update_artifacts(&exe);
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                let mut hide_to_tray = false;
                if let Some(state) = window.try_state::<AppState>() {
                    persist_window_bounds(window, &state);
                    let settings = state.current_storage().load_settings();
                    if settings.close_to_tray && !state.tray.is_exiting() {
                        hide_to_tray = true;
                    } else {
                        state.tray.mark_exiting();
                    }
                }
                if hide_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                    #[cfg(target_os = "macos")]
                    tray::set_macos_dock_visible(window.app_handle(), false);
                    tray::update_tray_tooltip(window.app_handle());
                    if let Some(state) = window.try_state::<AppState>() {
                        update_gui_runtime_state(window.app_handle(), &state);
                    }
                } else {
                    window.app_handle().exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_system_status,
            commands::get_settings,
            commands::save_settings,
            commands::get_tray_snapshot,
            commands::resize_tray_menu,
            commands::hide_tray_menu,
            commands::preview_tray_menu,
            commands::execute_tray_action,
            commands::list_apps,
            commands::resolve_app_sizes,
            commands::get_app_icons,
            commands::elevate_session,
            commands::run_uninstall,
            commands::start_uninstall_session,
            commands::poll_uninstall_session,
            commands::detach_uninstall_session,
            commands::scan_app_leftovers,
            commands::scan_force_target,
            commands::clean_leftovers,
            commands::find_running_app_processes,
            commands::check_file_locks,
            commands::terminate_locking_processes,
            commands::list_startup_items,
            commands::set_startup_enabled,
            commands::delete_startup_item,
            commands::start_install_track,
            commands::poll_install_track_stats,
            commands::finish_install_track,
            commands::cancel_install_track,
            commands::list_active_track_sessions,
            commands::list_install_traces,
            commands::get_trace_leftovers,
            commands::delete_install_trace,
            commands::export_install_trace,
            commands::import_install_trace,
            commands::list_portable_apps,
            commands::get_portable_app_icons,
            commands::launch_portable_app,
            commands::create_portable_shortcut,
            commands::check_winget_updates,
            commands::run_winget_upgrade,
            commands::list_registry_backups,
            commands::preview_registry_backup,
            commands::restore_registry_backup,
            commands::delete_registry_backup,
            commands::list_operation_logs,
            commands::clear_operation_logs,
            commands::create_restore_point,
            commands::open_backups_folder,
            commands::open_path_in_explorer,
            commands::open_key_in_regedit,
            commands::open_external_url,
            commands::open_release_url,
            commands::export_apps,
            commands::save_inventory_baseline,
            commands::list_inventory_baselines,
            commands::delete_inventory_baseline,
            commands::export_inventory_baseline,
            commands::inspect_baseline_file,
            commands::diff_inventory_baseline,
            commands::diff_baseline_file,
            commands::get_shell_integration_status,
            commands::set_shell_integration,
            commands::check_for_updates,
            commands::get_update_state,
            commands::download_update,
            commands::cancel_update_download,
            commands::install_staged_update,
            commands::consume_update_outcome,
            commands::take_pending_cli_action,
            commands::scan_dev_caches,
            commands::cancel_dev_cache_scan,
            commands::clean_dev_caches,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Unbind");

    app.run(move |app_handle, event| match event {
        RunEvent::Exit => {
            watcher_stop.store(true, Ordering::Relaxed);
            unbind_core::ipc::worker_etw_manager().stop_all_sessions();
            unbind_core::ipc::worker_uninstall_manager().detach_all();
            if let Some(state) = app_handle.try_state::<AppState>() {
                clear_gui_runtime_state(&state.current_storage());
                state.uninstall_sessions.detach_all();
                state.elevation.shutdown();
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows,
            ..
        } => {
            if !has_visible_windows {
                tray::show_main_window(app_handle);
            } else if let Some(win) = app_handle.get_webview_window("main") {
                if !win.is_visible().unwrap_or(true) {
                    tray::show_main_window(app_handle);
                }
            }
        }
        _ => {}
    });
}
