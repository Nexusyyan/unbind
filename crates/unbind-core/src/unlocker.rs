use crate::models::{CoreResult, LockingProcessInfo, RunningProcessInfo};
#[cfg(windows)]
use crate::models::CoreError;
#[cfg(any(windows, target_os = "macos"))]
use crate::safety::{is_protected_path, normalize_fs_path};
#[cfg(any(windows, target_os = "macos"))]
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Inspect which running Windows processes currently hold open file locks on any of the given
/// files or files inside the given directories, using the Windows Restart Manager API.
#[cfg(windows)]
pub fn find_locking_processes(paths: &[PathBuf]) -> CoreResult<Vec<LockingProcessInfo>> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::RestartManager::{
        RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
        RM_PROCESS_INFO,
    };

    // Collect concrete file paths (expand directories up to a safe cap).
    let mut files: Vec<PathBuf> = Vec::new();
    for p in paths {
        if p.is_file() {
            files.push(p.clone());
        } else if p.is_dir() {
            for entry in walkdir::WalkDir::new(p)
                .max_depth(6)
                .into_iter()
                .flatten()
                .take(400)
            {
                if entry.file_type().is_file() {
                    // Prioritize executables, DLLs, and open data files.
                    files.push(entry.into_path());
                    if files.len() >= 256 {
                        break;
                    }
                }
            }
        }
        if files.len() >= 256 {
            break;
        }
    }

    if files.is_empty() {
        return Ok(Vec::new());
    }

    let wide_storage: Vec<Vec<u16>> = files
        .iter()
        .map(|p| p.as_os_str().encode_wide().chain(Some(0)).collect())
        .collect();
    let ptrs: Vec<PCWSTR> = wide_storage
        .iter()
        .map(|w| PCWSTR(w.as_ptr()))
        .collect();

    unsafe {
        let mut session: u32 = 0;
        let mut session_key = [0u16; (CCH_RM_SESSION_KEY + 1) as usize];
        let start_err = RmStartSession(&mut session, 0, PWSTR(session_key.as_mut_ptr()));
        if start_err != ERROR_SUCCESS {
            return Err(CoreError::WinApi(format!(
                "RmStartSession failed with error {:?}",
                start_err
            )));
        }

        let reg_err = RmRegisterResources(session, Some(&ptrs), None, None);
        if reg_err != ERROR_SUCCESS {
            let _ = RmEndSession(session);
            return Err(CoreError::WinApi(format!(
                "RmRegisterResources failed with error {:?}",
                reg_err
            )));
        }

        let mut needed: u32 = 0;
        let mut count: u32 = 0;
        let mut reboot_reasons: u32 = 0;
        let first_err = RmGetList(
            session,
            &mut needed,
            &mut count,
            None,
            &mut reboot_reasons,
        );

        let mut dedup: HashMap<u32, LockingProcessInfo> = HashMap::new();
        if first_err == ERROR_MORE_DATA && needed > 0 {
            let mut infos = vec![RM_PROCESS_INFO::default(); needed as usize];
            count = needed;
            let second_err = RmGetList(
                session,
                &mut needed,
                &mut count,
                Some(infos.as_mut_ptr()),
                &mut reboot_reasons,
            );
            if second_err == ERROR_SUCCESS {
                let current_pid = std::process::id();
                for info in infos.into_iter().take(count as usize) {
                    let pid = info.Process.dwProcessId;
                    if pid == 0 || pid == current_pid {
                        continue;
                    }
                    let app_name = utf16_slice_to_string(&info.strAppName);
                    let service_name = utf16_slice_to_string(&info.strServiceShortName);
                    let app_type = format!("{:?}", info.ApplicationType);
                    dedup.entry(pid).or_insert(LockingProcessInfo {
                        pid,
                        name: if app_name.is_empty() {
                            format!("PID {}", pid)
                        } else {
                            app_name
                        },
                        service_short_name: service_name,
                        app_type,
                        restartable: info.bRestartable.as_bool(),
                    });
                }
            }
        }

        let _ = RmEndSession(session);
        let mut result: Vec<LockingProcessInfo> = dedup.into_values().collect();
        result.sort_by_key(|p| p.pid);
        Ok(result)
    }
}

/// Inspect which running macOS processes currently hold open file descriptors on the target
/// paths using bounded `/usr/sbin/lsof -n -P -F pcn --`.
#[cfg(target_os = "macos")]
pub fn find_locking_processes(paths: &[PathBuf]) -> CoreResult<Vec<LockingProcessInfo>> {
    let mut targets: Vec<PathBuf> = Vec::new();
    for p in paths {
        if p.exists() {
            targets.push(p.clone());
            if targets.len() >= 64 {
                break;
            }
        }
    }
    if targets.is_empty() {
        return Ok(Vec::new());
    }

    let output = std::process::Command::new("/usr/sbin/lsof")
        .args(["-n", "-P", "-F", "pcn", "--"])
        .args(&targets)
        .output();

    let Ok(out) = output else {
        return Ok(Vec::new());
    };

    // lsof exits with status 1 when no process holds any of the listed files.
    let stdout = String::from_utf8_lossy(&out.stdout);
    let self_pid = std::process::id();
    let mut dedup: HashMap<u32, LockingProcessInfo> = HashMap::new();
    let mut current_pid: Option<u32> = None;

    for line in stdout.lines() {
        if let Some(pid_str) = line.strip_prefix('p') {
            current_pid = pid_str.trim().parse::<u32>().ok().filter(|&pid| pid > 1 && pid != self_pid);
            if let Some(pid) = current_pid {
                dedup.entry(pid).or_insert_with(|| LockingProcessInfo {
                    pid,
                    name: format!("PID {}", pid),
                    service_short_name: String::new(),
                    app_type: "Process".to_string(),
                    restartable: true,
                });
            }
        } else if let Some(cmd_str) = line.strip_prefix('c') {
            if let Some(pid) = current_pid {
                let clean = cmd_str.trim();
                if !clean.is_empty() {
                    if let Some(entry) = dedup.get_mut(&pid) {
                        entry.name = clean.to_string();
                    }
                }
            }
        }
    }

    let mut result: Vec<LockingProcessInfo> = dedup.into_values().collect();
    result.sort_by_key(|p| p.pid);
    Ok(result)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn find_locking_processes(_paths: &[PathBuf]) -> CoreResult<Vec<LockingProcessInfo>> {
    Ok(Vec::new())
}

/// Terminate specified non-critical user processes by PID to release locked files.
#[cfg(windows)]
pub fn terminate_processes(pids: &[u32]) -> CoreResult<Vec<(u32, bool, Option<String>)>> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };

    let self_pid = std::process::id();
    let mut outcomes = Vec::with_capacity(pids.len());

    for &pid in pids {
        if pid <= 4 || pid == self_pid {
            outcomes.push((
                pid,
                false,
                Some("Refused to terminate protected/current process".to_string()),
            ));
            continue;
        }

        unsafe {
            match OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) {
                Ok(handle) => {
                    let term_res = TerminateProcess(handle, 1);
                    if term_res.is_ok() {
                        let _ = WaitForSingleObject(handle, 3000);
                        let _ = CloseHandle(handle);
                        outcomes.push((pid, true, None));
                    } else {
                        let _ = CloseHandle(handle);
                        outcomes.push((
                            pid,
                            false,
                            Some(format!("TerminateProcess failed for PID {}", pid)),
                        ));
                    }
                }
                Err(e) => {
                    outcomes.push((
                        pid,
                        false,
                        Some(format!("OpenProcess failed for PID {}: {}", pid, e)),
                    ));
                }
            }
        }
    }

    Ok(outcomes)
}

/// Terminate macOS processes by PID: sends `SIGTERM`, waits up to 1.5s for graceful exit,
/// then escalates to `SIGKILL`. Refuses PID <= 1 or self, and reports `EPERM` clearly so
/// the host can retry via the elevated worker.
#[cfg(target_os = "macos")]
pub fn terminate_processes(pids: &[u32]) -> CoreResult<Vec<(u32, bool, Option<String>)>> {
    use std::time::{Duration, Instant};

    let self_pid = std::process::id();
    let mut outcomes = Vec::with_capacity(pids.len());

    for &pid in pids {
        if pid <= 1 || pid == self_pid {
            outcomes.push((
                pid,
                false,
                Some("Refused to terminate protected/current process".to_string()),
            ));
            continue;
        }

        let c_pid = pid as libc::pid_t;
        let rc = unsafe { libc::kill(c_pid, libc::SIGTERM) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::ESRCH) => {
                    outcomes.push((pid, true, None));
                    continue;
                }
                Some(libc::EPERM) => {
                    outcomes.push((
                        pid,
                        false,
                        Some(format!(
                            "Elevation required (EPERM) to terminate PID {}",
                            pid
                        )),
                    ));
                    continue;
                }
                _ => {
                    outcomes.push((
                        pid,
                        false,
                        Some(format!("SIGTERM failed for PID {}: {}", pid, err)),
                    ));
                    continue;
                }
            }
        }

        // Wait up to 1.5s for graceful exit after SIGTERM.
        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut exited = false;
        while Instant::now() < deadline {
            if !is_pid_alive_macos(c_pid) {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        if exited {
            outcomes.push((pid, true, None));
            continue;
        }

        // Escalate to SIGKILL if process did not exit gracefully.
        let kill_rc = unsafe { libc::kill(c_pid, libc::SIGKILL) };
        if kill_rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                outcomes.push((pid, true, None));
            } else if err.raw_os_error() == Some(libc::EPERM) {
                outcomes.push((
                    pid,
                    false,
                    Some(format!("Elevation required (EPERM) to kill PID {}", pid)),
                ));
            } else {
                outcomes.push((
                    pid,
                    false,
                    Some(format!("SIGKILL failed for PID {}: {}", pid, err)),
                ));
            }
            continue;
        }

        let kill_deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < kill_deadline {
            if !is_pid_alive_macos(c_pid) {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        if exited {
            outcomes.push((pid, true, None));
        } else {
            outcomes.push((
                pid,
                false,
                Some(format!("Process PID {} did not exit after SIGKILL", pid)),
            ));
        }
    }

    Ok(outcomes)
}

#[cfg(target_os = "macos")]
fn is_pid_alive_macos(pid: libc::pid_t) -> bool {
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        true
    } else {
        std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn terminate_processes(_pids: &[u32]) -> CoreResult<Vec<(u32, bool, Option<String>)>> {
    Ok(Vec::new())
}

#[cfg(windows)]
fn utf16_slice_to_string(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end]).trim().to_string()
}

/// Resolve a Windows `.lnk` shortcut file to its target executable/folder path via COM `IShellLinkW`.
#[cfg(windows)]
pub fn resolve_shortcut_target(lnk_path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    if !lnk_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("lnk"))
        .unwrap_or(false)
    {
        return None;
    }

    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = init_hr.is_ok();

        let result = (|| -> Option<PathBuf> {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            let wide: Vec<u16> = lnk_path.as_os_str().encode_wide().chain(Some(0)).collect();
            persist.Load(PCWSTR(wide.as_ptr()), STGM(0)).ok()?;

            let mut buf = [0u16; 1024];
            let mut find_data = WIN32_FIND_DATAW::default();
            link.GetPath(&mut buf, &mut find_data, 0).ok()?;
            let target = utf16_slice_to_string(&buf);
            if target.is_empty() {
                None
            } else {
                Some(PathBuf::from(target))
            }
        })();

        if need_uninit {
            CoUninitialize();
        }
        result
    }
}

#[cfg(not(windows))]
pub fn resolve_shortcut_target(_lnk_path: &Path) -> Option<PathBuf> {
    None
}

/// Find running processes whose executable image resides inside `install_dir`.
/// Used in the Uninstall Wizard prepare stage to warn the user before running a vendor uninstaller.
#[cfg(windows)]
pub fn find_running_processes_in_dir(install_dir: &Path) -> CoreResult<Vec<RunningProcessInfo>> {
    use std::mem::size_of;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if is_protected_path(install_dir) || !install_dir.exists() {
        return Ok(Vec::new());
    }

    let dir_norm = normalize_fs_path(install_dir);
    if dir_norm.len() < 4 {
        return Ok(Vec::new());
    }
    let dir_prefix = format!("{}\\", dir_norm);
    let self_pid = std::process::id();

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
            .map_err(|e| CoreError::WinApi(format!("CreateToolhelp32Snapshot failed: {}", e)))?;

        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        let mut matches = Vec::new();
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid > 4 && pid != self_pid {
                    if let Ok(proc_handle) =
                        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                    {
                        let mut buf = [0u16; 1024];
                        let mut len = buf.len() as u32;
                        if QueryFullProcessImageNameW(
                            proc_handle,
                            PROCESS_NAME_FORMAT(0),
                            PWSTR(buf.as_mut_ptr()),
                            &mut len,
                        )
                        .is_ok()
                            && len > 0
                        {
                            let exe_path = String::from_utf16_lossy(&buf[..len as usize]);
                            let exe_norm = normalize_fs_path(Path::new(&exe_path));
                            if exe_norm == dir_norm || exe_norm.starts_with(&dir_prefix) {
                                let name = utf16_slice_to_string(&entry.szExeFile);
                                matches.push(RunningProcessInfo {
                                    pid,
                                    name,
                                    exe_path,
                                });
                            }
                        }
                        let _ = CloseHandle(proc_handle);
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        matches.sort_by_key(|p| p.pid);
        Ok(matches)
    }
}

/// Find running macOS processes whose executable path resides inside `install_dir` (e.g. a `.app`
/// bundle) via `libproc` (`proc_listallpids` + `proc_pidpath`) with zero subprocess spawning.
#[cfg(target_os = "macos")]
pub fn find_running_processes_in_dir(install_dir: &Path) -> CoreResult<Vec<RunningProcessInfo>> {
    extern "C" {
        fn proc_listallpids(buffer: *mut libc::c_void, buffersize: libc::c_int) -> libc::c_int;
        fn proc_pidpath(
            pid: libc::c_int,
            buffer: *mut libc::c_void,
            buffersize: u32,
        ) -> libc::c_int;
    }

    const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;

    if is_protected_path(install_dir) || !install_dir.exists() {
        return Ok(Vec::new());
    }

    let dir_norm = normalize_fs_path(install_dir).to_ascii_lowercase();
    if dir_norm.len() < 4 {
        return Ok(Vec::new());
    }
    let dir_prefix = format!("{}/", dir_norm);
    let self_pid = std::process::id();

    let count_hint = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
    if count_hint <= 0 {
        return Ok(Vec::new());
    }

    let cap = (count_hint as usize) + 128;
    let mut pids = vec![0i32; cap];
    let buf_bytes = (pids.len() * std::mem::size_of::<i32>()) as libc::c_int;
    let actual_count =
        unsafe { proc_listallpids(pids.as_mut_ptr() as *mut libc::c_void, buf_bytes) };
    if actual_count <= 0 {
        return Ok(Vec::new());
    }

    let mut path_buf = vec![0u8; PROC_PIDPATHINFO_MAXSIZE];
    let mut matches = Vec::new();
    let mut seen_pids = std::collections::HashSet::new();

    for &pid_raw in pids.iter().take((actual_count as usize).min(pids.len())) {
        if pid_raw <= 1 {
            continue;
        }
        let pid = pid_raw as u32;
        if pid == self_pid || !seen_pids.insert(pid) {
            continue;
        }

        let len = unsafe {
            proc_pidpath(
                pid_raw,
                path_buf.as_mut_ptr() as *mut libc::c_void,
                path_buf.len() as u32,
            )
        };
        if len <= 0 {
            continue;
        }
        let exe_path = String::from_utf8_lossy(&path_buf[..len as usize]).to_string();
        let exe_norm = normalize_fs_path(Path::new(&exe_path)).to_ascii_lowercase();
        if exe_norm == dir_norm || exe_norm.starts_with(&dir_prefix) {
            let name = Path::new(&exe_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("process")
                .to_string();
            matches.push(RunningProcessInfo {
                pid,
                name,
                exe_path,
            });
        }
    }

    matches.sort_by_key(|p| p.pid);
    Ok(matches)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn find_running_processes_in_dir(_install_dir: &Path) -> CoreResult<Vec<RunningProcessInfo>> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use tempfile::tempdir;

    #[test]
    fn test_find_locking_processes_on_temp_file() {
        let dir = tempdir().unwrap();
        let file_path = dir.path().join("locked_test.dat");
        let _handle = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&file_path)
            .unwrap();

        // Current process holds the lock and is excluded from the returned list,
        // so lock check must succeed without error.
        let locks = find_locking_processes(&[file_path]).unwrap();
        assert!(locks.iter().all(|p| p.pid != std::process::id()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_terminate_refuses_protected_and_self() {
        let self_pid = std::process::id();
        let outcomes = terminate_processes(&[0, 1, self_pid]).unwrap();
        assert_eq!(outcomes.len(), 3);
        for (_, ok, err) in outcomes {
            assert!(!ok);
            assert!(err.unwrap_or_default().contains("Refused"));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_find_running_processes_in_dir_runs_safely() {
        let dir = tempdir().unwrap();
        let procs = find_running_processes_in_dir(dir.path()).unwrap();
        assert!(procs.is_empty());
    }
}
