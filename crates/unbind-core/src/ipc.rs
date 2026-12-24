use crate::discovery::appx::remove_appx_package;
use crate::etw_tracker::EtwTrackerManager;
use crate::models::{
    CleanupOptions, CoreError, CoreResult, DevCacheCleanItemResult, DevCacheCleanOptions,
    DevCacheCleanReport, DevCacheCleanTarget, InstalledApp, LeftoverItem, StartupItem,
};
use crate::safety::{
    create_system_restore_point, delete_fs_item, normalize_fs_path,
    restore_registry_backup_contained,
};
use crate::startup::{delete_startup_item, set_startup_enabled};
use crate::uninstaller::{execute_cleanup, run_native_uninstaller, UninstallSessionManager};
use crate::unlocker::{find_locking_processes, terminate_processes};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static WORKER_ETW_MANAGER: OnceLock<EtwTrackerManager> = OnceLock::new();
static WORKER_UNINSTALL_MANAGER: OnceLock<UninstallSessionManager> = OnceLock::new();

pub fn worker_etw_manager() -> &'static EtwTrackerManager {
    WORKER_ETW_MANAGER.get_or_init(EtwTrackerManager::new)
}

pub fn worker_uninstall_manager() -> &'static UninstallSessionManager {
    WORKER_UNINSTALL_MANAGER.get_or_init(UninstallSessionManager::new)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", content = "payload", rename_all = "camelCase")]
pub enum WorkerRequest {
    Auth {
        token: String,
    },
    Ping,
    Shutdown,
    UninstallApp {
        app: Box<InstalledApp>,
        quiet: bool,
    },
    StartUninstallSession {
        app: Box<InstalledApp>,
        quiet: bool,
    },
    PollUninstallSession {
        session_id: String,
    },
    DetachUninstallSession {
        session_id: String,
    },
    CleanLeftovers {
        app_name: String,
        items: Vec<LeftoverItem>,
        options: CleanupOptions,
        backup_dir: String,
    },
    CheckLocks {
        paths: Vec<String>,
    },
    TerminateProcesses {
        pids: Vec<u32>,
    },
    SetStartupEnabled {
        item: StartupItem,
        enabled: bool,
    },
    DeleteStartupItem {
        item: StartupItem,
    },
    CreateRestorePoint {
        description: String,
    },
    RemoveAppxPackage {
        package_full_name: String,
    },
    RestoreRegistryBackup {
        path: String,
        #[serde(default)]
        backup_dir: String,
    },
    StartEtwTrack {
        session_id: String,
        track_msi_service: bool,
    },
    BindEtwRootPid {
        session_id: String,
        root_pid: u32,
    },
    PollEtwTrackStats {
        session_id: String,
    },
    StopEtwTrack {
        session_id: String,
    },
    CancelEtwTrack {
        session_id: String,
    },
    CleanDevCaches {
        targets: Vec<DevCacheCleanTarget>,
        options: DevCacheCleanOptions,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum WorkerResponse {
    Ok(serde_json::Value),
    Err(String),
}

const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> CoreResult<()> {
    let len = payload.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: Read>(reader: &mut R) -> CoreResult<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(CoreError::Ipc(format!("IPC frame exceeds limit: {}", len)));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(buf)
}

/// Dispatch a privileged WorkerRequest locally (used both in-process when already elevated,
/// and inside the `--elevated-worker` helper process).
pub fn dispatch_worker_request(req: WorkerRequest) -> WorkerResponse {
    let result: CoreResult<serde_json::Value> = (|| match req {
        WorkerRequest::Auth { .. } | WorkerRequest::Ping => Ok(serde_json::json!({ "pong": true })),
        WorkerRequest::Shutdown => {
            worker_etw_manager().stop_all_sessions();
            worker_uninstall_manager().detach_all();
            Ok(serde_json::json!({ "bye": true }))
        }
        WorkerRequest::UninstallApp { app, quiet } => {
            let res = run_native_uninstaller(&app, quiet)?;
            Ok(serde_json::to_value(res)?)
        }
        WorkerRequest::StartUninstallSession { app, quiet } => {
            let snap = worker_uninstall_manager().start_session(&app, quiet)?;
            Ok(serde_json::to_value(snap)?)
        }
        WorkerRequest::PollUninstallSession { session_id } => {
            let snap = worker_uninstall_manager()
                .poll_session(&session_id)
                .ok_or_else(|| {
                    CoreError::NotFound(format!("Uninstall session '{}' not found", session_id))
                })?;
            Ok(serde_json::to_value(snap)?)
        }
        WorkerRequest::DetachUninstallSession { session_id } => {
            let snap = worker_uninstall_manager()
                .detach_session(&session_id)
                .ok_or_else(|| {
                    CoreError::NotFound(format!("Uninstall session '{}' not found", session_id))
                })?;
            Ok(serde_json::to_value(snap)?)
        }
        WorkerRequest::CleanLeftovers {
            app_name,
            items,
            options,
            backup_dir,
        } => {
            let report = execute_cleanup(&app_name, &items, &options, Path::new(&backup_dir))?;
            Ok(serde_json::to_value(report)?)
        }
        WorkerRequest::CheckLocks { paths } => {
            let pbufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
            let locks = find_locking_processes(&pbufs)?;
            Ok(serde_json::to_value(locks)?)
        }
        WorkerRequest::TerminateProcesses { pids } => {
            let outcomes = terminate_processes(&pids)?;
            Ok(serde_json::to_value(outcomes)?)
        }
        WorkerRequest::SetStartupEnabled { item, enabled } => {
            set_startup_enabled(&item, enabled)?;
            Ok(serde_json::json!({ "updated": true }))
        }
        WorkerRequest::DeleteStartupItem { item } => {
            delete_startup_item(&item)?;
            Ok(serde_json::json!({ "deleted": true }))
        }
        WorkerRequest::CreateRestorePoint { description } => {
            let ok = create_system_restore_point(&description)?;
            Ok(serde_json::json!({ "created": ok }))
        }
        WorkerRequest::RemoveAppxPackage { package_full_name } => {
            remove_appx_package(&package_full_name)?;
            Ok(serde_json::json!({ "removed": true }))
        }
        WorkerRequest::RestoreRegistryBackup { path, backup_dir } => {
            if backup_dir.trim().is_empty() {
                return Err(CoreError::SafetyBlocked(
                    "Backup restore request missing required backup_dir containment root"
                        .to_string(),
                ));
            }
            restore_registry_backup_contained(Path::new(&path), Path::new(&backup_dir))?;
            Ok(serde_json::json!({ "restored": true }))
        }
        WorkerRequest::StartEtwTrack {
            session_id,
            track_msi_service,
        } => {
            let stats = worker_etw_manager().start_session(&session_id, track_msi_service)?;
            Ok(serde_json::to_value(stats)?)
        }
        WorkerRequest::BindEtwRootPid {
            session_id,
            root_pid,
        } => {
            let stats = worker_etw_manager().bind_root_pid(&session_id, root_pid)?;
            Ok(serde_json::to_value(stats)?)
        }
        WorkerRequest::PollEtwTrackStats { session_id } => {
            let stats = worker_etw_manager().poll_stats(&session_id);
            Ok(serde_json::to_value(stats)?)
        }
        WorkerRequest::StopEtwTrack { session_id } => {
            let capture = worker_etw_manager().stop_session(&session_id)?;
            Ok(serde_json::to_value(capture)?)
        }
        WorkerRequest::CancelEtwTrack { session_id } => {
            let stopped = worker_etw_manager().cancel_session(&session_id);
            Ok(serde_json::json!({ "cancelled": stopped }))
        }
        WorkerRequest::CleanDevCaches { targets, options } => {
            let report = execute_dev_cache_cleanup(&targets, &options);
            Ok(serde_json::to_value(report)?)
        }
    })();

    match result {
        Ok(val) => WorkerResponse::Ok(val),
        Err(err) => WorkerResponse::Err(err.to_string()),
    }
}

fn execute_dev_cache_cleanup(
    targets: &[DevCacheCleanTarget],
    options: &DevCacheCleanOptions,
) -> DevCacheCleanReport {
    // Delete deeper paths before shallower ancestors and deduplicate normalized paths.
    let mut ordered: Vec<&DevCacheCleanTarget> = targets.iter().collect();
    ordered.sort_by_key(|t| std::cmp::Reverse(t.path.len()));

    let mut seen: HashSet<String> = HashSet::new();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut freed_bytes = 0u64;
    let mut details = Vec::with_capacity(ordered.len());

    for target in ordered {
        let p = Path::new(&target.path);
        let norm_key = normalize_fs_path(p).to_ascii_lowercase();
        if !seen.insert(norm_key) {
            continue;
        }

        let existed = p.exists() || std::fs::symlink_metadata(p).is_ok();
        match delete_fs_item(p, options.use_recycle_bin, false) {
            Ok(_) => {
                succeeded += 1;
                let item_freed = if existed { target.size_bytes } else { 0 };
                freed_bytes = freed_bytes.saturating_add(item_freed);
                details.push(DevCacheCleanItemResult {
                    item_id: target.id.clone(),
                    path: target.path.clone(),
                    success: true,
                    freed_bytes: item_freed,
                    error: None,
                });
            }
            Err(err) => {
                failed += 1;
                details.push(DevCacheCleanItemResult {
                    item_id: target.id.clone(),
                    path: target.path.clone(),
                    success: false,
                    freed_bytes: 0,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    DevCacheCleanReport {
        succeeded,
        failed,
        freed_bytes,
        details,
    }
}

/// Run the standalone elevated worker loop: connects to the parent UI's Named Pipe,
/// authenticates with the session token, watches parent PID so it never becomes orphaned,
/// and serves privileged requests until Shutdown or disconnect.
#[cfg(windows)]
pub fn run_elevated_worker(pipe_name: &str, token: &str, parent_pid: u32) -> CoreResult<()> {
    use std::fs::OpenOptions;
    use std::time::Duration;

    // Spawn parent watchdog thread so this elevated process exits immediately if the UI terminates.
    if parent_pid > 4 {
        std::thread::spawn(move || {
            watch_parent_exit(parent_pid);
            // Always clean up any active ETW or uninstall tracking sessions before terminating the worker.
            worker_etw_manager().stop_all_sessions();
            worker_uninstall_manager().detach_all();
            std::process::exit(0);
        });
    }

    // Retry briefly while parent server transitions into listening state.
    let mut pipe = None;
    for _ in 0..40 {
        match OpenOptions::new().read(true).write(true).open(pipe_name) {
            Ok(f) => {
                pipe = Some(f);
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }

    let mut pipe = pipe.ok_or_else(|| {
        CoreError::Ipc(format!("Failed to connect to named pipe {}", pipe_name))
    })?;

    // Send initial authentication token so parent confirms identity.
    let auth_bytes = serde_json::to_vec(&WorkerRequest::Auth {
        token: token.to_string(),
    })?;
    write_frame(&mut pipe, &auth_bytes)?;

    // Wait for auth ack.
    let ack_raw = read_frame(&mut pipe)?;
    let ack: WorkerResponse = serde_json::from_slice(&ack_raw)?;
    if matches!(ack, WorkerResponse::Err(_)) {
        return Err(CoreError::Ipc("Worker authentication rejected".to_string()));
    }

    // Main RPC loop.
    while let Ok(req_bytes) = read_frame(&mut pipe) {
        let req: WorkerRequest = match serde_json::from_slice(&req_bytes) {
            Ok(r) => r,
            Err(e) => {
                let err_resp = serde_json::to_vec(&WorkerResponse::Err(e.to_string()))?;
                let _ = write_frame(&mut pipe, &err_resp);
                continue;
            }
        };

        let is_shutdown = matches!(req, WorkerRequest::Shutdown);
        let resp = dispatch_worker_request(req);
        let resp_bytes = serde_json::to_vec(&resp)?;
        if write_frame(&mut pipe, &resp_bytes).is_err() {
            break;
        }
        if is_shutdown {
            break;
        }
    }

    worker_etw_manager().stop_all_sessions();
    worker_uninstall_manager().detach_all();
    Ok(())
}

#[cfg(windows)]
fn watch_parent_exit(parent_pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
    };
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) {
            let _ = WaitForSingleObject(handle, INFINITE);
            let _ = CloseHandle(handle);
        }
    }
}

/// Run the standalone elevated worker loop on macOS: connects to the parent UI's
/// Unix Domain Socket, authenticates with the session token, watches parent PID
/// via `libc::kill(parent_pid, 0)` every 1 second so it never becomes orphaned,
/// and serves privileged requests until Shutdown or disconnect.
#[cfg(target_os = "macos")]
pub fn run_elevated_worker(socket_path: &str, token: &str, parent_pid: u32) -> CoreResult<()> {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    if parent_pid > 1 {
        let sock_cleanup = socket_path.to_string();
        std::thread::spawn(move || {
            watch_parent_exit_macos(parent_pid);
            let _ = std::fs::remove_file(&sock_cleanup);
            std::process::exit(0);
        });
    }

    // Retry briefly while parent listener finishes binding the Unix socket.
    let mut stream = None;
    for _ in 0..40 {
        match UnixStream::connect(socket_path) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }

    let mut stream = stream.ok_or_else(|| {
        CoreError::Ipc(format!("Failed to connect to Unix socket {}", socket_path))
    })?;

    // Send initial authentication token so parent confirms identity.
    let auth_bytes = serde_json::to_vec(&WorkerRequest::Auth {
        token: token.to_string(),
    })?;
    write_frame(&mut stream, &auth_bytes)?;

    // Wait for auth ack.
    let ack_raw = read_frame(&mut stream)?;
    let ack: WorkerResponse = serde_json::from_slice(&ack_raw)?;
    if matches!(ack, WorkerResponse::Err(_)) {
        return Err(CoreError::Ipc("Worker authentication rejected".to_string()));
    }

    // Main RPC loop.
    while let Ok(req_bytes) = read_frame(&mut stream) {
        let req: WorkerRequest = match serde_json::from_slice(&req_bytes) {
            Ok(r) => r,
            Err(e) => {
                let err_resp = serde_json::to_vec(&WorkerResponse::Err(e.to_string()))?;
                let _ = write_frame(&mut stream, &err_resp);
                continue;
            }
        };

        let is_shutdown = matches!(req, WorkerRequest::Shutdown);
        let resp = dispatch_worker_request(req);
        let resp_bytes = serde_json::to_vec(&resp)?;
        if write_frame(&mut stream, &resp_bytes).is_err() {
            break;
        }
        if is_shutdown {
            break;
        }
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn watch_parent_exit_macos(parent_pid: u32) {
    use std::time::Duration;

    let pid = parent_pid as libc::pid_t;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let rc = unsafe { libc::kill(pid, 0) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                break;
            }
        }
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn run_elevated_worker(_pipe_name: &str, _token: &str, _parent_pid: u32) -> CoreResult<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_ipc_framing_roundtrip() {
        let req = WorkerRequest::Ping;
        let bytes = serde_json::to_vec(&req).unwrap();
        let mut buf = Vec::new();
        write_frame(&mut buf, &bytes).unwrap();

        let mut cursor = Cursor::new(buf);
        let decoded = read_frame(&mut cursor).unwrap();
        assert_eq!(decoded, bytes);

        let resp = dispatch_worker_request(WorkerRequest::Ping);
        assert!(matches!(resp, WorkerResponse::Ok(_)));

        let missing_poll = dispatch_worker_request(WorkerRequest::PollUninstallSession {
            session_id: "non-existent-session".to_string(),
        });
        assert!(matches!(missing_poll, WorkerResponse::Err(_)));

        let missing_detach = dispatch_worker_request(WorkerRequest::DetachUninstallSession {
            session_id: "non-existent-session".to_string(),
        });
        assert!(matches!(missing_detach, WorkerResponse::Err(_)));
    }

    #[test]
    fn test_dispatch_clean_dev_caches_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let target_dir = dir.path().join("stale_target");
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::write(target_dir.join("artifact.o"), b"12345").unwrap();

        let req = WorkerRequest::CleanDevCaches {
            targets: vec![DevCacheCleanTarget {
                id: "cache-1".to_string(),
                path: target_dir.to_string_lossy().to_string(),
                size_bytes: 5,
                requires_elevation: false,
            }],
            options: DevCacheCleanOptions {
                use_recycle_bin: false,
            },
        };
        let resp = dispatch_worker_request(req);
        match resp {
            WorkerResponse::Ok(val) => {
                let report: DevCacheCleanReport = serde_json::from_value(val).unwrap();
                assert_eq!(report.succeeded, 1);
                assert_eq!(report.failed, 0);
                assert_eq!(report.freed_bytes, 5);
                assert!(!target_dir.exists());
            }
            WorkerResponse::Err(e) => panic!("unexpected error: {}", e),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_unix_socket_worker_roundtrip() {
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let sock_path = dir.path().join("worker.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let sock_str = sock_path.to_string_lossy().to_string();
        let token = "test-session-token-1234";

        let worker_sock = sock_str.clone();
        let worker_token = token.to_string();
        let handle = std::thread::spawn(move || {
            run_elevated_worker(&worker_sock, &worker_token, 0).unwrap();
        });

        let (mut server_stream, _) = listener.accept().unwrap();

        // Receive and verify Auth request.
        let auth_raw = read_frame(&mut server_stream).unwrap();
        let auth_req: WorkerRequest = serde_json::from_slice(&auth_raw).unwrap();
        match auth_req {
            WorkerRequest::Auth { token: got } => assert_eq!(got, token),
            other => panic!("expected Auth, got {:?}", other),
        }
        let ack = serde_json::to_vec(&WorkerResponse::Ok(serde_json::json!({"ok": true}))).unwrap();
        write_frame(&mut server_stream, &ack).unwrap();

        // Send Ping and verify response.
        let ping = serde_json::to_vec(&WorkerRequest::Ping).unwrap();
        write_frame(&mut server_stream, &ping).unwrap();
        let pong_raw = read_frame(&mut server_stream).unwrap();
        let pong: WorkerResponse = serde_json::from_slice(&pong_raw).unwrap();
        assert!(matches!(pong, WorkerResponse::Ok(_)));

        // Send Shutdown and verify worker exits cleanly.
        let shutdown = serde_json::to_vec(&WorkerRequest::Shutdown).unwrap();
        write_frame(&mut server_stream, &shutdown).unwrap();
        let bye_raw = read_frame(&mut server_stream).unwrap();
        let bye: WorkerResponse = serde_json::from_slice(&bye_raw).unwrap();
        assert!(matches!(bye, WorkerResponse::Ok(_)));

        handle.join().unwrap();
    }

    #[test]
    fn test_worker_restore_backup_enforces_containment() {
        let dir = tempfile::tempdir().unwrap();
        let backups = dir.path().join("backups");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let outside_backup = outside.join("rogue.plist.json");
        std::fs::write(&outside_backup, "{}").unwrap();

        // Missing backup_dir must be rejected.
        let missing_dir = dispatch_worker_request(WorkerRequest::RestoreRegistryBackup {
            path: outside_backup.to_string_lossy().to_string(),
            backup_dir: String::new(),
        });
        assert!(matches!(missing_dir, WorkerResponse::Err(_)));

        // Path escaping backup_dir must be rejected.
        let escaped = dispatch_worker_request(WorkerRequest::RestoreRegistryBackup {
            path: outside_backup.to_string_lossy().to_string(),
            backup_dir: backups.to_string_lossy().to_string(),
        });
        assert!(matches!(escaped, WorkerResponse::Err(_)));

        // Parent traversal path must be rejected.
        let traversal = backups.join("..").join("outside").join("rogue.plist.json");
        let traversed = dispatch_worker_request(WorkerRequest::RestoreRegistryBackup {
            path: traversal.to_string_lossy().to_string(),
            backup_dir: backups.to_string_lossy().to_string(),
        });
        assert!(matches!(traversed, WorkerResponse::Err(_)));

        #[cfg(unix)]
        {
            let link_path = backups.join("escape-link.plist.json");
            std::os::unix::fs::symlink(&outside_backup, &link_path).unwrap();
            let linked = dispatch_worker_request(WorkerRequest::RestoreRegistryBackup {
                path: link_path.to_string_lossy().to_string(),
                backup_dir: backups.to_string_lossy().to_string(),
            });
            assert!(matches!(linked, WorkerResponse::Err(_)));
        }
    }
}
