pub mod leftover;
#[cfg(target_os = "macos")]
pub mod macos_leftover;

#[cfg(not(target_os = "macos"))]
use crate::discovery::appx::remove_appx_package;
use crate::models::{
    CleanupItemResult, CleanupOptions, CleanupReport, CoreError, CoreResult, InstalledApp,
    LeftoverItem, LeftoverKind, RegistryBackupExportResult, RegistryBackupItemStatus,
    RegistryCleanupAction, UninstallExecutionResult, UninstallOutcome,
};
#[cfg(not(target_os = "macos"))]
use crate::models::AppKind;
#[cfg(not(windows))]
use crate::safety::export_registry_backup;
#[cfg(windows)]
use crate::safety::{export_registry_backup_with_reader, RegistryExportReader, WinRegExportReader};
use crate::safety::{
    create_system_restore_point, delete_fs_item, delete_registry_item, restore_registry_value,
};
use crate::unlocker::{find_locking_processes, terminate_processes};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn is_inno_setup_command(command_line: Option<&str>) -> bool {
    let Some(cmd) = command_line else {
        return false;
    };
    let lower = cmd.to_ascii_lowercase();
    lower.contains("unins0") || lower.contains("inno")
}

/// Classify a native uninstaller execution into a canonical outcome shared by single and batch
/// uninstall workflows. Only `Succeeded` and `RebootRequired` allow automatic leftover scanning.
pub fn classify_uninstall_outcome(
    launched: bool,
    exit_code: Option<i32>,
    timed_out: bool,
    still_running: bool,
    command_line: Option<&str>,
) -> UninstallOutcome {
    if !launched {
        return UninstallOutcome::Failed;
    }
    if timed_out || still_running {
        return UninstallOutcome::StillRunning;
    }
    let Some(code) = exit_code else {
        return UninstallOutcome::Failed;
    };

    // Win32 STILL_ACTIVE (259) indicates process has not terminated.
    if code == 259 {
        return UninstallOutcome::StillRunning;
    }

    match code {
        0 => UninstallOutcome::Succeeded,
        // Standard Windows Installer / WiX Burn / InstallShield reboot-required success codes:
        // 3010 = ERROR_SUCCESS_REBOOT_REQUIRED
        // 1641 = ERROR_SUCCESS_REBOOT_INITIATED
        // 3011 = ERROR_SUCCESS_RESTART_REQUIRED
        3010 | 1641 | 3011 => UninstallOutcome::RebootRequired,
        // Standard user cancellation codes:
        // 1602 = ERROR_INSTALL_USEREXIT
        // 1223 = ERROR_CANCELLED
        // -2147023673 = 0x800704C7 (HRESULT_FROM_WIN32(ERROR_CANCELLED))
        // -2147023294 = 0x80070642 (HRESULT_FROM_WIN32(ERROR_INSTALL_USEREXIT))
        // -1073741510 = 0xC000013A (STATUS_CONTROL_C_EXIT)
        1602 | 1223 | -2147023673 | -2147023294 | -1073741510 => UninstallOutcome::Cancelled,
        // Inno Setup user cancel codes (2 = cancel before uninstall, 5 = cancel during uninstall)
        2 | 5 if is_inno_setup_command(command_line) => UninstallOutcome::Cancelled,
        _ => UninstallOutcome::Failed,
    }
}

pub fn build_uninstall_execution_result(
    launched: bool,
    exit_code: Option<i32>,
    timed_out: bool,
    still_running: bool,
    command_line: Option<&str>,
    custom_message: Option<String>,
) -> UninstallExecutionResult {
    let outcome = classify_uninstall_outcome(
        launched,
        exit_code,
        timed_out,
        still_running,
        command_line,
    );
    let can_scan_leftovers = matches!(
        outcome,
        UninstallOutcome::Succeeded | UninstallOutcome::RebootRequired
    );
    let message = custom_message.unwrap_or_else(|| match outcome {
        UninstallOutcome::Succeeded => format!(
            "Uninstaller completed successfully (exit code {})",
            exit_code.unwrap_or(0)
        ),
        UninstallOutcome::RebootRequired => format!(
            "Uninstaller completed and requires a system reboot (exit code {})",
            exit_code.unwrap_or(3010)
        ),
        UninstallOutcome::Cancelled => match exit_code {
            Some(code) => format!("Uninstaller was cancelled by the user (exit code {})", code),
            None => "Uninstaller was cancelled by the user".to_string(),
        },
        UninstallOutcome::StillRunning => {
            if timed_out {
                "Uninstaller timed out and may still be running".to_string()
            } else {
                format!(
                    "Uninstaller is still running (exit code {})",
                    exit_code.unwrap_or(259)
                )
            }
        }
        UninstallOutcome::Failed => match exit_code {
            Some(code) => format!("Uninstaller failed with exit code {}", code),
            None => "Uninstaller failed to complete".to_string(),
        },
    });

    UninstallExecutionResult {
        launched,
        exit_code,
        timed_out,
        outcome,
        can_scan_leftovers,
        message,
    }
}

/// Run an application's native uninstaller (Win32/MSI/Store on Windows, Homebrew Cask / review flow on macOS).
#[cfg(not(target_os = "macos"))]
pub fn run_native_uninstaller(
    app: &InstalledApp,
    quiet: bool,
) -> CoreResult<UninstallExecutionResult> {
    if app.kind == AppKind::StoreApp {
        if app.package_full_name.is_empty() {
            return Err(CoreError::InvalidInput(
                "Missing Store package_full_name".to_string(),
            ));
        }
        remove_appx_package(&app.package_full_name)?;
        return Ok(build_uninstall_execution_result(
            true,
            Some(0),
            false,
            false,
            None,
            Some(format!("Removed Store package {}", app.name)),
        ));
    }

    let raw_cmd = if quiet && !app.quiet_uninstall_string.trim().is_empty() {
        app.quiet_uninstall_string.trim().to_string()
    } else if !app.uninstall_string.trim().is_empty() {
        app.uninstall_string.trim().to_string()
    } else if !app.product_code.is_empty() {
        if quiet {
            format!("msiexec.exe /X{} /qn /norestart", app.product_code)
        } else {
            format!("msiexec.exe /X{}", app.product_code)
        }
    } else {
        return Err(CoreError::InvalidInput(format!(
            "No uninstall command found for '{}'. Use Force Removal instead.",
            app.name
        )));
    };

    // Normalize MSI `/I{GUID}` uninstall strings to `/X{GUID}` so it directly uninstalls rather than repair.
    let cmd = normalize_msi_uninstall_command(&raw_cmd, quiet);
    run_command_with_job_tree_wait(&cmd, 600)
}

#[cfg(target_os = "macos")]
pub fn run_native_uninstaller(
    app: &InstalledApp,
    _quiet: bool,
) -> CoreResult<UninstallExecutionResult> {
    let norm_loc = crate::safety::normalize_fs_path(Path::new(&app.install_location))
        .to_ascii_lowercase();
    if app.is_system_component
        || app.bundle_id.to_ascii_lowercase().starts_with("com.apple.")
        || norm_loc.starts_with("/system/")
    {
        return Err(CoreError::SafetyBlocked(format!(
            "Protected macOS system application '{}' cannot be uninstalled",
            app.name
        )));
    }

    if app.package_manager == crate::models::PackageManagerKind::Homebrew
        && !app.cask_token.trim().is_empty()
    {
        let token = app.cask_token.trim();
        let valid_token = !token.starts_with('-')
            && token.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'@' | b'+' | b'.')
            });
        if valid_token {
            if let Some(brew_bin) = find_brew_binary_macos() {
                let output = std::process::Command::new(&brew_bin)
                    .args(["uninstall", "--cask", token])
                    .env("HOMEBREW_NO_AUTO_UPDATE", "1")
                    .env("HOMEBREW_NO_ENV_HINTS", "1")
                    .env("NONINTERACTIVE", "1")
                    .output()?;
                let exit_code = output.status.code();
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                if output.status.success() {
                    return Ok(build_uninstall_execution_result(
                        true,
                        exit_code.or(Some(0)),
                        false,
                        false,
                        None,
                        Some(format!("Uninstalled Homebrew Cask '{}'", token)),
                    ));
                }
                let lower_err = stderr.to_ascii_lowercase();
                if lower_err.contains("permission denied") || lower_err.contains("sudo") {
                    return Err(CoreError::ElevationRequired(format!(
                        "Administrator privileges required to uninstall Homebrew Cask '{}'",
                        token
                    )));
                }
                let summary = stderr
                    .lines()
                    .chain(stdout.lines())
                    .rfind(|l| !l.trim().is_empty())
                    .unwrap_or("brew uninstall exited with non-zero status")
                    .trim()
                    .to_string();
                return Ok(build_uninstall_execution_result(
                    true,
                    exit_code.or(Some(1)),
                    false,
                    false,
                    None,
                    Some(summary),
                ));
            }
        }
    }

    Ok(build_uninstall_execution_result(
        true,
        Some(0),
        false,
        false,
        None,
        Some(format!(
            "Ready to remove {} and review macOS leftovers",
            app.name
        )),
    ))
}

#[cfg(target_os = "macos")]
fn find_brew_binary_macos() -> Option<PathBuf> {
    for candidate in ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    let out = std::process::Command::new("/usr/bin/which")
        .arg("brew")
        .output()
        .ok()?;
    if out.status.success() {
        let path_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !path_str.is_empty() {
            let p = PathBuf::from(path_str);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
fn normalize_msi_uninstall_command(cmd: &str, quiet: bool) -> String {
    let lower = cmd.to_lowercase();
    if lower.contains("msiexec") {
        if let Some(guid) = crate::discovery::win32::extract_guid(cmd) {
            if quiet {
                return format!("msiexec.exe /X{} /qn /norestart", guid);
            }
            if lower.contains("/i") && !lower.contains("/x") {
                return format!("msiexec.exe /X{}", guid);
            }
        }
    }
    cmd.to_string()
}

/// Launch a command line via Win32 `CreateProcessW`, attach it to an anonymous Job Object so that
/// spawned child uninstallers (e.g. Inno Setup / NSIS temp helpers) are tracked as a group,
/// and wait until all processes in the job have terminated.
#[cfg(windows)]
pub fn run_command_with_job_tree_wait(
    command_line: &str,
    timeout_secs: u64,
) -> CoreResult<UninstallExecutionResult> {
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::time::{Duration, Instant};
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW,
    };
    use windows::Win32::System::Threading::{
        CreateProcessW, GetExitCodeProcess, ResumeThread, WaitForSingleObject,
        CREATE_SUSPENDED, PROCESS_INFORMATION, STARTUPINFOW,
    };

    let expanded = crate::discovery::win32::expand_env_vars(command_line);
    let mut cmd_wide: Vec<u16> = std::ffi::OsStr::new(&expanded)
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();

        // Create suspended so we can assign to Job Object before any child spawns.
        let created = CreateProcessW(
            PCWSTR::null(),
            PWSTR(cmd_wide.as_mut_ptr()),
            None,
            None,
            false,
            CREATE_SUSPENDED,
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        );

        if let Err(err) = created {
            let win_err = GetLastError().0;
            // ERROR_ELEVATION_REQUIRED = 740
            if win_err == 740 || err.code().0 as u32 == 0x800702E4 {
                return Err(CoreError::ElevationRequired(
                    "Uninstaller requires Administrator privileges".to_string(),
                ));
            }
            return Err(CoreError::WinApi(format!(
                "Failed to launch uninstaller '{}': {}",
                expanded, err
            )));
        }

        // Attach to anonymous Job Object (best effort; if already in non-nestable job, still wait on root process).
        let job: Option<HANDLE> = CreateJobObjectW(None, PCWSTR::null()).ok();
        let job_attached = if let Some(j) = job {
            AssignProcessToJobObject(j, pi.hProcess).is_ok()
        } else {
            false
        };

        let _ = ResumeThread(pi.hThread);
        let _ = CloseHandle(pi.hThread);

        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        let mut timed_out = false;

        // Wait for root uninstaller process to exit.
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                timed_out = true;
                break;
            }
            let slice_ms = rem.as_millis().min(500) as u32;
            if WaitForSingleObject(pi.hProcess, slice_ms) == WAIT_OBJECT_0 {
                break;
            }
        }

        let mut exit_code_raw: u32 = 0;
        let exit_code = if !timed_out && GetExitCodeProcess(pi.hProcess, &mut exit_code_raw).is_ok()
        {
            Some(exit_code_raw as i32)
        } else {
            None
        };
        let _ = CloseHandle(pi.hProcess);

        let mut still_running = timed_out;
        if job_attached && !timed_out {
            if let Some(j) = job {
                // Brief grace period to let child spawn register.
                std::thread::sleep(Duration::from_millis(350));
                loop {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        still_running = true;
                        break;
                    }
                    let active_count = query_job_process_count(j);
                    if active_count == 0 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }

        if let Some(j) = job {
            let _ = CloseHandle(j);
        }

        Ok(build_uninstall_execution_result(
            true,
            exit_code,
            timed_out,
            still_running,
            Some(&expanded),
            None,
        ))
    }
}

#[cfg(windows)]
unsafe fn query_job_process_count(job: windows::Win32::Foundation::HANDLE) -> u32 {
    use windows::Win32::System::JobObjects::{
        JobObjectBasicProcessIdList, QueryInformationJobObject, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    };
    let mut buf = [0u64; 512];
    let mut ret_len = 0u32;
    let res = QueryInformationJobObject(
        job,
        JobObjectBasicProcessIdList,
        buf.as_mut_ptr() as *mut _,
        std::mem::size_of_val(&buf) as u32,
        Some(&mut ret_len),
    );
    if res.is_ok() {
        let list = &*(buf.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST);
        list.NumberOfProcessIdsInList
    } else {
        0
    }
}

#[cfg(not(windows))]
pub fn run_command_with_job_tree_wait(
    command_line: &str,
    _timeout_secs: u64,
) -> CoreResult<UninstallExecutionResult> {
    Ok(build_uninstall_execution_result(
        true,
        Some(0),
        false,
        false,
        Some(command_line),
        Some("Mock exited".to_string()),
    ))
}

/// Safely execute cleanup of user-selected leftover items with optional `.reg` backup,
/// System Restore Point, Restart Manager unlocking, Recycle Bin deletion, and reboot fallback.
pub fn execute_cleanup(
    app_name: &str,
    items: &[LeftoverItem],
    options: &CleanupOptions,
    backup_dir: &Path,
) -> CoreResult<CleanupReport> {
    #[cfg(windows)]
    {
        execute_cleanup_with_hooks(
            app_name,
            items,
            options,
            backup_dir,
            &WinRegExportReader,
            delete_fs_item,
        )
    }
    #[cfg(not(windows))]
    {
        execute_cleanup_inner(
            app_name,
            items,
            options,
            backup_dir,
            || export_registry_backup(items, app_name, backup_dir),
            delete_fs_item,
        )
    }
}

/// Execute cleanup with injectable registry backup reader and filesystem deletion hook
/// (shared between production and isolated fault-injection tests).
#[cfg(windows)]
pub fn execute_cleanup_with_hooks<FFsDelete>(
    app_name: &str,
    items: &[LeftoverItem],
    options: &CleanupOptions,
    backup_dir: &Path,
    reg_reader: &dyn RegistryExportReader,
    fs_delete_fn: FFsDelete,
) -> CoreResult<CleanupReport>
where
    FFsDelete: FnMut(&Path, bool, bool) -> CoreResult<bool>,
{
    execute_cleanup_inner(
        app_name,
        items,
        options,
        backup_dir,
        || export_registry_backup_with_reader(items, app_name, backup_dir, reg_reader),
        fs_delete_fn,
    )
}

fn execute_cleanup_inner<FBackup, FFsDelete>(
    app_name: &str,
    items: &[LeftoverItem],
    options: &CleanupOptions,
    _backup_dir: &Path,
    backup_fn: FBackup,
    mut fs_delete_fn: FFsDelete,
) -> CoreResult<CleanupReport>
where
    FBackup: FnOnce() -> CoreResult<RegistryBackupExportResult>,
    FFsDelete: FnMut(&Path, bool, bool) -> CoreResult<bool>,
{
    let mut restore_point_created = false;
    if options.create_restore_point {
        let desc = format!("Unbind - Before cleaning {}", app_name);
        if let Ok(created) = create_system_restore_point(&desc) {
            restore_point_created = created;
        }
    }

    let backup_result = if options.backup_registry {
        Some(backup_fn()?)
    } else {
        None
    };

    let reg_backup_path = backup_result
        .as_ref()
        .and_then(|r| r.backup_path.as_ref())
        .map(|p| p.to_string_lossy().to_string());

    let mut backup_status_by_id: HashMap<&str, &RegistryBackupItemStatus> = HashMap::new();
    let mut incomplete_registry_backups: Vec<RegistryBackupItemStatus> = Vec::new();
    if let Some(ref br) = backup_result {
        for status in &br.items {
            backup_status_by_id.insert(status.item_id.as_str(), status);
            if !status.complete {
                incomplete_registry_backups.push(status.clone());
            }
        }
    }

    // Optionally unlock files before deleting.
    if options.terminate_locking_processes {
        let fs_paths: Vec<PathBuf> = items
            .iter()
            .filter(|i| {
                matches!(
                    i.kind,
                    LeftoverKind::Directory
                        | LeftoverKind::File
                        | LeftoverKind::Shortcut
                        | LeftoverKind::PreferencePlist
                        | LeftoverKind::LaunchAgent
                        | LeftoverKind::LaunchDaemon
                )
            })
            .map(|i| PathBuf::from(&i.path))
            .collect();
        if let Ok(locks) = find_locking_processes(&fs_paths) {
            let pids: Vec<u32> = locks.into_iter().map(|l| l.pid).collect();
            if !pids.is_empty() {
                let _ = terminate_processes(&pids);
            }
        }
    }

    // Delete services, LaunchDaemons, LaunchAgents, and scheduled tasks first so running
    // background jobs release file locks before directory removal, then delete deeper paths first.
    let mut ordered: Vec<&LeftoverItem> = items.iter().collect();
    ordered.sort_by_key(|a| {
        let phase = match a.kind {
            LeftoverKind::Service | LeftoverKind::LaunchDaemon | LeftoverKind::LaunchAgent => 0u8,
            LeftoverKind::ScheduledTask => 1u8,
            _ => 2u8,
        };
        (phase, std::cmp::Reverse(a.path.len()))
    });

    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut scheduled_for_reboot = 0usize;
    let mut freed_bytes = 0u64;
    let mut details = Vec::with_capacity(ordered.len());

    for item in ordered {
        let is_registry_backed_kind = matches!(
            item.kind,
            LeftoverKind::RegistryKey | LeftoverKind::RegistryValue | LeftoverKind::Service
        );

        if options.backup_registry && is_registry_backed_kind {
            if let Some(status) = backup_status_by_id.get(item.id.as_str()) {
                if !status.complete {
                    let omitted: Vec<String> = status
                        .issues
                        .iter()
                        .map(|iss| format!("{} ({})", iss.key_path, iss.detail))
                        .collect();
                    let err_msg = format!(
                        "Registry backup incomplete for {}; deletion blocked. Omitted/failed keys: {}",
                        item.path,
                        omitted.join("; ")
                    );
                    failed += 1;
                    details.push(CleanupItemResult {
                        item_id: item.id.clone(),
                        path: item.path.clone(),
                        success: false,
                        scheduled_for_reboot: false,
                        error: Some(err_msg),
                        recycle_bin_failed: false,
                        backup_incomplete: true,
                    });
                    continue;
                }
            }
        }

        let outcome = match item.kind {
            LeftoverKind::Service => delete_windows_service(&item.path).map(|()| false),
            LeftoverKind::RegistryKey => delete_registry_item(&item.path, None).map(|()| false),
            LeftoverKind::RegistryValue => {
                if item.reg_action == Some(RegistryCleanupAction::RestorePreviousValue) {
                    match (item.value_name.as_deref(), item.previous_reg_value.as_ref()) {
                        (Some(val_name), Some(prev)) => {
                            restore_registry_value(&item.path, val_name, prev).map(|()| false)
                        }
                        _ => Err(CoreError::SafetyBlocked(format!(
                            "Cannot restore modified registry value {} without preserved previous data",
                            item.path
                        ))),
                    }
                } else {
                    delete_registry_item(&item.path, item.value_name.as_deref()).map(|()| false)
                }
            }
            LeftoverKind::LaunchAgent => delete_launchd_item(
                Path::new(&item.path),
                false,
                options.use_recycle_bin,
                options.schedule_reboot_on_lock,
            ),
            LeftoverKind::LaunchDaemon => delete_launchd_item(
                Path::new(&item.path),
                true,
                options.use_recycle_bin,
                options.schedule_reboot_on_lock,
            ),
            LeftoverKind::Directory
            | LeftoverKind::File
            | LeftoverKind::Shortcut
            | LeftoverKind::PreferencePlist => fs_delete_fn(
                Path::new(&item.path),
                options.use_recycle_bin,
                options.schedule_reboot_on_lock,
            ),
            LeftoverKind::ScheduledTask => delete_scheduled_task(&item.path).map(|()| false),
        };

        match outcome {
            Ok(is_reboot) => {
                succeeded += 1;
                if is_reboot {
                    scheduled_for_reboot += 1;
                } else {
                    freed_bytes = freed_bytes.saturating_add(item.size_bytes);
                }
                details.push(CleanupItemResult {
                    item_id: item.id.clone(),
                    path: item.path.clone(),
                    success: true,
                    scheduled_for_reboot: is_reboot,
                    error: None,
                    recycle_bin_failed: false,
                    backup_incomplete: false,
                });
            }
            Err(err) => {
                let is_recycle_fail = matches!(err, CoreError::RecycleBinFailed(_));
                failed += 1;
                details.push(CleanupItemResult {
                    item_id: item.id.clone(),
                    path: item.path.clone(),
                    success: false,
                    scheduled_for_reboot: false,
                    error: Some(err.to_string()),
                    recycle_bin_failed: is_recycle_fail,
                    backup_incomplete: false,
                });
            }
        }
    }

    Ok(CleanupReport {
        succeeded,
        failed,
        scheduled_for_reboot,
        freed_bytes,
        reg_backup_path,
        restore_point_created,
        details,
        incomplete_registry_backups,
    })
}

#[cfg(target_os = "macos")]
fn delete_launchd_item(
    plist_path: &Path,
    is_daemon: bool,
    use_recycle_bin: bool,
    schedule_reboot_on_lock: bool,
) -> CoreResult<bool> {
    if crate::safety::is_protected_path(plist_path) {
        return Err(CoreError::SafetyBlocked(format!(
            "Protected launchd plist cannot be deleted: {}",
            plist_path.display()
        )));
    }
    if plist_path.exists() {
        bootout_launchd_plist(plist_path, is_daemon);
    }
    delete_fs_item(plist_path, use_recycle_bin, schedule_reboot_on_lock)
}

#[cfg(target_os = "macos")]
fn bootout_launchd_plist(plist_path: &Path, is_daemon: bool) {
    let lower = crate::safety::normalize_fs_path(plist_path).to_ascii_lowercase();
    let domain = if is_daemon || lower.starts_with("/library/launchdaemons/") {
        "system".to_string()
    } else {
        let uid = unsafe { libc::geteuid() };
        format!("gui/{}", uid)
    };
    let _ = std::process::Command::new("/bin/launchctl")
        .arg("bootout")
        .arg(&domain)
        .arg(plist_path)
        .output();
}

#[cfg(not(target_os = "macos"))]
fn delete_launchd_item(
    plist_path: &Path,
    _is_daemon: bool,
    use_recycle_bin: bool,
    schedule_reboot_on_lock: bool,
) -> CoreResult<bool> {
    delete_fs_item(plist_path, use_recycle_bin, schedule_reboot_on_lock)
}

#[cfg(windows)]
fn delete_scheduled_task(task_name: &str) -> CoreResult<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let out = std::process::Command::new("schtasks.exe")
        .args(["/Delete", "/TN", task_name, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.to_lowercase().contains("access is denied") {
            Err(CoreError::ElevationRequired(format!(
                "Access denied deleting scheduled task {}",
                task_name
            )))
        } else {
            Err(CoreError::WinApi(format!(
                "Failed to delete scheduled task {}: {}",
                task_name,
                stderr.trim()
            )))
        }
    }
}

#[cfg(not(windows))]
fn delete_scheduled_task(_task_name: &str) -> CoreResult<()> {
    Ok(())
}

/// Extract service short name from `HKLM\SYSTEM\CurrentControlSet\Services\<Name>` or bare `<Name>`.
#[cfg(windows)]
fn extract_service_name(service_ref: &str) -> Option<&str> {
    let trimmed = service_ref.trim().trim_end_matches('\\');
    if trimmed.is_empty() {
        return None;
    }
    let name = trimmed.rsplit('\\').next().unwrap_or(trimmed).trim();
    if name.is_empty() || name.eq_ignore_ascii_case("services") {
        None
    } else {
        Some(name)
    }
}

/// Stop and unregister a Windows Service cleanly through Service Control Manager (SCM).
/// Falls back to registry cleanup only if SCM reports the service record no longer exists.
#[cfg(windows)]
fn delete_windows_service(service_ref: &str) -> CoreResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::time::{Duration, Instant};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        GetLastError, ERROR_ACCESS_DENIED, ERROR_SERVICE_DOES_NOT_EXIST,
    };
    use windows::Win32::System::Services::{
        CloseServiceHandle, ControlService, DeleteService, OpenSCManagerW, OpenServiceW,
        QueryServiceStatus, SC_MANAGER_ALL_ACCESS, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS,
        SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED,
    };

    const SERVICE_DELETE_RIGHT: u32 = 0x0001_0000; // Win32 DELETE

    let svc_name = extract_service_name(service_ref)
        .ok_or_else(|| CoreError::InvalidInput(format!("Invalid service target: {}", service_ref)))?;

    let wide: Vec<u16> = std::ffi::OsStr::new(svc_name)
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        let scm = match OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) {
            Ok(h) => h,
            Err(e) => {
                if GetLastError() == ERROR_ACCESS_DENIED {
                    return Err(CoreError::ElevationRequired(format!(
                        "Administrator privileges required to manage Windows Service '{}'",
                        svc_name
                    )));
                }
                return Err(CoreError::WinApi(format!(
                    "OpenSCManagerW failed for '{}': {}",
                    svc_name, e
                )));
            }
        };

        let svc_res = OpenServiceW(
            scm,
            PCWSTR(wide.as_ptr()),
            SERVICE_STOP | SERVICE_QUERY_STATUS | SERVICE_DELETE_RIGHT,
        );

        let svc = match svc_res {
            Ok(h) => h,
            Err(e) => {
                let last = GetLastError();
                let _ = CloseServiceHandle(scm);
                if last == ERROR_ACCESS_DENIED {
                    return Err(CoreError::ElevationRequired(format!(
                        "Access denied opening service '{}'",
                        svc_name
                    )));
                }
                if last == ERROR_SERVICE_DOES_NOT_EXIST {
                    // Orphan registry key only: clean via guarded registry deletion if full path.
                    if service_ref.contains('\\') {
                        return delete_registry_item(service_ref, None);
                    }
                    return Ok(());
                }
                return Err(CoreError::WinApi(format!(
                    "OpenServiceW failed for '{}': {}",
                    svc_name, e
                )));
            }
        };

        let mut status = SERVICE_STATUS::default();
        if QueryServiceStatus(svc, &mut status).is_ok() && status.dwCurrentState != SERVICE_STOPPED
        {
            let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut status);
            let deadline = Instant::now() + Duration::from_secs(8);
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(200));
                if QueryServiceStatus(svc, &mut status).is_ok()
                    && status.dwCurrentState == SERVICE_STOPPED
                {
                    break;
                }
            }
        }

        let del_res = DeleteService(svc);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);

        del_res.map_err(|e| {
            CoreError::WinApi(format!("DeleteService failed for '{}': {}", svc_name, e))
        })?;
        Ok(())
    }
}

#[cfg(not(windows))]
fn delete_windows_service(_service_ref: &str) -> CoreResult<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ConfidenceLevel;
    #[cfg(windows)]
    use crate::models::RegistryBackupIssueKind;
    use crate::safety::delete_fs_item_with;
    #[cfg(windows)]
    use crate::safety::RegistryExportKey;
    use std::fs;
    use tempfile::tempdir;
    #[cfg(windows)]
    use uuid::Uuid;
    #[cfg(windows)]
    use winreg::enums::*;
    #[cfg(windows)]
    use winreg::{RegKey, RegValue};

    #[cfg(windows)]
    struct RegCleanupGuard(String);
    #[cfg(windows)]
    impl Drop for RegCleanupGuard {
        fn drop(&mut self) {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let _ = hkcu.delete_subkey_all(&self.0);
        }
    }

    #[test]
    fn test_classify_uninstall_outcome_codes_and_timeout() {
        // Success and reboot-required vendor codes
        let ok = build_uninstall_execution_result(true, Some(0), false, false, None, None);
        assert_eq!(ok.outcome, UninstallOutcome::Succeeded);
        assert!(ok.can_scan_leftovers);
        assert!(ok.is_success());

        for code in [3010, 1641, 3011] {
            let reboot =
                build_uninstall_execution_result(true, Some(code), false, false, None, None);
            assert_eq!(reboot.outcome, UninstallOutcome::RebootRequired);
            assert!(reboot.can_scan_leftovers);
            assert!(reboot.is_success());
        }

        // User cancellation codes (MSI 1602, Win32 1223, HRESULT variants, Inno Setup 2/5)
        for code in [1602, 1223, -2147023673, -2147023294] {
            let cancelled =
                build_uninstall_execution_result(true, Some(code), false, false, None, None);
            assert_eq!(cancelled.outcome, UninstallOutcome::Cancelled);
            assert!(!cancelled.can_scan_leftovers);
            assert!(!cancelled.is_success());
        }

        let inno_cancel = build_uninstall_execution_result(
            true,
            Some(2),
            false,
            false,
            Some("\"C:\\Apps\\Demo\\unins000.exe\""),
            None,
        );
        assert_eq!(inno_cancel.outcome, UninstallOutcome::Cancelled);
        assert!(!inno_cancel.can_scan_leftovers);

        // Generic non-Inno exit code 2 or 1603 must be Failed
        let generic_fail = build_uninstall_execution_result(
            true,
            Some(2),
            false,
            false,
            Some("C:\\Apps\\Demo\\uninstall.exe"),
            None,
        );
        assert_eq!(generic_fail.outcome, UninstallOutcome::Failed);
        assert!(!generic_fail.can_scan_leftovers);

        let msi_fail = build_uninstall_execution_result(true, Some(1603), false, false, None, None);
        assert_eq!(msi_fail.outcome, UninstallOutcome::Failed);
        assert!(!msi_fail.can_scan_leftovers);

        // Timeout / StillRunning must block leftover scanning even if root had exit code 0
        let timed_out = build_uninstall_execution_result(true, Some(0), true, true, None, None);
        assert_eq!(timed_out.outcome, UninstallOutcome::StillRunning);
        assert!(!timed_out.can_scan_leftovers);

        let still_active =
            build_uninstall_execution_result(true, Some(259), false, false, None, None);
        assert_eq!(still_active.outcome, UninstallOutcome::StillRunning);
        assert!(!still_active.can_scan_leftovers);

        // Not launched -> Failed
        let not_launched = build_uninstall_execution_result(false, None, false, false, None, None);
        assert_eq!(not_launched.outcome, UninstallOutcome::Failed);
        assert!(!not_launched.can_scan_leftovers);
    }

    #[cfg(windows)]
    #[test]
    fn test_run_command_with_job_tree_wait_real_exit_codes_and_timeout() {
        let ok = run_command_with_job_tree_wait("cmd.exe /C exit 0", 10).unwrap();
        assert_eq!(ok.outcome, UninstallOutcome::Succeeded);
        assert!(ok.can_scan_leftovers);

        let reboot_3010 = run_command_with_job_tree_wait("cmd.exe /C exit 3010", 10).unwrap();
        assert_eq!(reboot_3010.outcome, UninstallOutcome::RebootRequired);
        assert!(reboot_3010.can_scan_leftovers);

        let reboot_1641 = run_command_with_job_tree_wait("cmd.exe /C exit 1641", 10).unwrap();
        assert_eq!(reboot_1641.outcome, UninstallOutcome::RebootRequired);
        assert!(reboot_1641.can_scan_leftovers);

        let cancel_1602 = run_command_with_job_tree_wait("cmd.exe /C exit 1602", 10).unwrap();
        assert_eq!(cancel_1602.outcome, UninstallOutcome::Cancelled);
        assert!(!cancel_1602.can_scan_leftovers);

        let cancel_1223 = run_command_with_job_tree_wait("cmd.exe /C exit 1223", 10).unwrap();
        assert_eq!(cancel_1223.outcome, UninstallOutcome::Cancelled);
        assert!(!cancel_1223.can_scan_leftovers);

        let fail_1603 = run_command_with_job_tree_wait("cmd.exe /C exit 1603", 10).unwrap();
        assert_eq!(fail_1603.outcome, UninstallOutcome::Failed);
        assert!(!fail_1603.can_scan_leftovers);

        // Short-lived child process that runs ~2s while timeout is 1s -> StillRunning, then exits cleanly.
        let timed_out =
            run_command_with_job_tree_wait("cmd.exe /C ping -n 3 127.0.0.1 >nul", 1).unwrap();
        assert!(timed_out.timed_out);
        assert_eq!(timed_out.outcome, UninstallOutcome::StillRunning);
        assert!(!timed_out.can_scan_leftovers);
    }

    #[cfg(windows)]
    #[test]
    fn test_execute_cleanup_blocks_deep_registry_tree_when_backup_incomplete() {
        let dir = tempdir().unwrap();
        let deep_subkey = format!("Software\\Unbind_DeepBlock_{}", Uuid::new_v4().simple());
        let shallow_subkey = format!("Software\\Unbind_ShallowOk_{}", Uuid::new_v4().simple());
        let _guard_deep = RegCleanupGuard(deep_subkey.clone());
        let _guard_shallow = RegCleanupGuard(shallow_subkey.clone());

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let mut cur = deep_subkey.clone();
        for level in 0..=26 {
            let (k, _) = hkcu.create_subkey(&cur).unwrap();
            k.set_value("Depth", &(level as u32)).unwrap();
            if level < 26 {
                cur = format!("{}\\D{:02}", cur, level + 1);
            }
        }
        let deepest_subkey = cur.clone();

        let (sk, _) = hkcu.create_subkey(&shallow_subkey).unwrap();
        sk.set_value("Name", &"Shallow").unwrap();
        drop(sk);

        let items = vec![
            LeftoverItem {
                id: "deep".into(),
                kind: LeftoverKind::RegistryKey,
                path: format!("HKCU\\{}", deep_subkey),
                value_name: None,
                size_bytes: 0,
                confidence: ConfidenceLevel::High,
                reason: "Deep key".into(),
                reason_code: "test".into(),
                reason_param: None,
                selected_by_default: true,
                requires_elevation: false,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            },
            LeftoverItem {
                id: "shallow".into(),
                kind: LeftoverKind::RegistryKey,
                path: format!("HKCU\\{}", shallow_subkey),
                value_name: None,
                size_bytes: 0,
                confidence: ConfidenceLevel::High,
                reason: "Shallow key".into(),
                reason_code: "test".into(),
                reason_param: None,
                selected_by_default: true,
                requires_elevation: false,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            },
        ];

        let opts = CleanupOptions {
            use_recycle_bin: false,
            backup_registry: true,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };

        let report = execute_cleanup("DeepTreeCheck", &items, &opts, dir.path()).unwrap();
        assert_eq!(report.succeeded, 1, "Shallow key should still be deleted");
        assert_eq!(report.failed, 1, "Deep key deletion must be blocked");
        assert_eq!(report.incomplete_registry_backups.len(), 1);
        assert_eq!(report.incomplete_registry_backups[0].item_id, "deep");
        assert!(report.incomplete_registry_backups[0]
            .issues
            .iter()
            .any(|i| i.kind == RegistryBackupIssueKind::DepthLimitExceeded));

        let deep_detail = report.details.iter().find(|d| d.item_id == "deep").unwrap();
        assert!(!deep_detail.success);
        assert!(deep_detail.backup_incomplete);
        assert!(deep_detail
            .error
            .as_deref()
            .unwrap_or("")
            .contains("D25"));

        // Verify deep tree was preserved completely intact (including level 26), while shallow was deleted.
        assert!(hkcu.open_subkey(&deep_subkey).is_ok());
        assert!(hkcu.open_subkey(&deepest_subkey).is_ok());
        assert!(hkcu.open_subkey(&shallow_subkey).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn test_execute_cleanup_blocks_registry_tree_on_subkey_read_failure() {
        struct FailChildKey {
            inner: Box<dyn RegistryExportKey>,
            blocked_child: String,
        }

        impl RegistryExportKey for FailChildKey {
            fn enum_values(&self) -> Vec<std::io::Result<(String, RegValue<'_>)>> {
                self.inner.enum_values()
            }

            fn enum_subkey_names(&self) -> Vec<std::io::Result<String>> {
                self.inner.enum_subkey_names()
            }

            fn open_subkey(&self, name: &str) -> std::io::Result<Box<dyn RegistryExportKey>> {
                if name.eq_ignore_ascii_case(&self.blocked_child) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "Simulated ACL deny on subkey",
                    ));
                }
                let child = self.inner.open_subkey(name)?;
                Ok(Box::new(FailChildKey {
                    inner: child,
                    blocked_child: self.blocked_child.clone(),
                }))
            }

            fn get_raw_value(&self, name: &str) -> std::io::Result<RegValue<'_>> {
                self.inner.get_raw_value(name)
            }
        }

        struct FailChildReader {
            blocked_child: String,
        }

        impl RegistryExportReader for FailChildReader {
            fn open_root_key(
                &self,
                hive: &str,
                subkey: &str,
            ) -> std::io::Result<Box<dyn RegistryExportKey>> {
                let inner = WinRegExportReader.open_root_key(hive, subkey)?;
                Ok(Box::new(FailChildKey {
                    inner,
                    blocked_child: self.blocked_child.clone(),
                }))
            }
        }

        let dir = tempdir().unwrap();
        let root_subkey = format!("Software\\Unbind_ReadFail_{}", Uuid::new_v4().simple());
        let _guard = RegCleanupGuard(root_subkey.clone());

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (good, _) = hkcu.create_subkey(format!("{}\\GoodSub", root_subkey)).unwrap();
        good.set_value("Ok", &"1").unwrap();
        let (locked, _) = hkcu.create_subkey(format!("{}\\LockedSub", root_subkey)).unwrap();
        locked.set_value("Secret", &"Keep").unwrap();
        drop(good);
        drop(locked);

        let item = LeftoverItem {
            id: "tree-1".into(),
            kind: LeftoverKind::RegistryKey,
            path: format!("HKCU\\{}", root_subkey),
            value_name: None,
            size_bytes: 0,
            confidence: ConfidenceLevel::High,
            reason: "Subkey fail test".into(),
            reason_code: "test".into(),
            reason_param: None,
            selected_by_default: true,
            requires_elevation: false,
            provenance: None,
            reg_action: None,
            previous_reg_value: None,
        };

        let opts = CleanupOptions {
            use_recycle_bin: false,
            backup_registry: true,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };
        let reader = FailChildReader {
            blocked_child: "LockedSub".to_string(),
        };

        let report = execute_cleanup_with_hooks(
            "SubkeyReadFail",
            &[item],
            &opts,
            dir.path(),
            &reader,
            delete_fs_item,
        )
        .unwrap();

        assert_eq!(report.succeeded, 0);
        assert_eq!(report.failed, 1);
        assert_eq!(report.incomplete_registry_backups.len(), 1);
        assert!(report.incomplete_registry_backups[0].issues.iter().any(|i| {
            i.kind == RegistryBackupIssueKind::KeyOpenFailed && i.key_path.ends_with("\\LockedSub")
        }));
        assert!(report.details[0].backup_incomplete);
        // Entire key tree must remain untouched in HKCU!
        assert!(hkcu.open_subkey(&root_subkey).is_ok());
        assert!(hkcu.open_subkey(format!("{}\\LockedSub", root_subkey)).is_ok());
    }

    #[test]
    fn test_execute_cleanup_recycle_failure_requires_explicit_permanent_delete() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("protected_by_recycle.dat");
        fs::write(&file, b"precious-data").unwrap();

        let item = LeftoverItem {
            id: "fs-1".into(),
            kind: LeftoverKind::File,
            path: file.to_string_lossy().to_string(),
            value_name: None,
            size_bytes: 13,
            confidence: ConfidenceLevel::High,
            reason: "Test file".into(),
            reason_code: "test".into(),
            reason_param: None,
            selected_by_default: true,
            requires_elevation: false,
            provenance: None,
            reg_action: None,
            previous_reg_value: None,
        };

        let recycle_opts = CleanupOptions {
            use_recycle_bin: true,
            backup_registry: false,
            create_restore_point: false,
            schedule_reboot_on_lock: true,
            terminate_locking_processes: false,
        };

        let mut direct_ran = false;
        let mut reboot_ran = false;
        let report = execute_cleanup_inner(
            "RecycleFailApp",
            std::slice::from_ref(&item),
            &recycle_opts,
            dir.path(),
            || Ok(RegistryBackupExportResult::default()),
            |p, use_recycle, sched_reboot| {
                delete_fs_item_with(
                    p,
                    use_recycle,
                    sched_reboot,
                    |_| Err("Recycle Bin disabled on volume".to_string()),
                    |_| {
                        direct_ran = true;
                        Ok(())
                    },
                    |_| {
                        reboot_ran = true;
                        Ok(())
                    },
                )
            },
        )
        .unwrap();

        assert_eq!(report.succeeded, 0);
        assert_eq!(report.failed, 1);
        assert_eq!(report.scheduled_for_reboot, 0);
        assert!(report.details[0].recycle_bin_failed);
        assert!(!direct_ran);
        assert!(!reboot_ran);
        assert!(file.exists());
        assert_eq!(fs::read(&file).unwrap(), b"precious-data");

        // Separate explicit user choice: use_recycle_bin = false permanently removes the file.
        let perm_opts = CleanupOptions {
            use_recycle_bin: false,
            ..recycle_opts
        };
        let perm_report = execute_cleanup("RecycleFailApp", &[item], &perm_opts, dir.path()).unwrap();
        assert_eq!(perm_report.succeeded, 1);
        assert_eq!(perm_report.failed, 0);
        assert!(!file.exists());
    }
}
