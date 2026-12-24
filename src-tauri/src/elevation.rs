use std::path::{Path, PathBuf};
use std::sync::Mutex;
#[cfg(target_os = "macos")]
use std::time::Duration;
use unbind_core::ipc::{dispatch_worker_request, WorkerRequest, WorkerResponse};
#[cfg(target_os = "macos")]
use unbind_core::ipc::{read_frame, write_frame};
use unbind_core::models::{CoreError, CoreResult};
use unbind_core::portable::AppStorage;
use unbind_core::safety::is_process_elevated;

#[cfg(target_os = "macos")]
const IPC_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(target_os = "macos")]
const IPC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(target_os = "macos")]
const IPC_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(target_os = "macos")]
const IPC_READ_TIMEOUT: Duration = Duration::from_secs(300);

#[cfg(windows)]
const WIN_IPC_CONNECT_TIMEOUT_MS: u32 = 15_000;
#[cfg(windows)]
const WIN_IPC_HANDSHAKE_TIMEOUT_MS: u32 = 10_000;
#[cfg(windows)]
const WIN_IPC_WRITE_TIMEOUT_MS: u32 = 30_000;
#[cfg(windows)]
const WIN_IPC_READ_TIMEOUT_MS: u32 = 300_000;
#[cfg(windows)]
const MAX_WIN_FRAME_BYTES: usize = 32 * 1024 * 1024;

#[cfg(windows)]
struct WorkerSession {
    pipe_raw: usize,
    pid: u32,
}

#[cfg(windows)]
impl WorkerSession {
    fn handle(&self) -> windows::Win32::Foundation::HANDLE {
        windows::Win32::Foundation::HANDLE(self.pipe_raw as *mut std::ffi::c_void)
    }
}

#[cfg(windows)]
impl Drop for WorkerSession {
    fn drop(&mut self) {
        if self.pipe_raw != 0 {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.handle());
            }
            self.pipe_raw = 0;
        }
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
struct WorkerSession {
    pid: u32,
}

#[cfg(target_os = "macos")]
struct WorkerSession {
    pipe: std::os::unix::net::UnixStream,
    pid: u32,
    socket_path: PathBuf,
    temp_socket_dir: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
impl Drop for WorkerSession {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
        if let Some(ref dir) = self.temp_socket_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Manages an on-demand, reusable elevated worker session over a PID-verified Windows Named Pipe
/// or macOS `0600` Unix Domain Socket stored inside a private `0700` runtime directory.
/// The UI remains a standard-user process, while privileged operations run in an elevated twin instance.
pub struct ElevationBridge {
    session: Mutex<Option<WorkerSession>>,
    run_dir: Mutex<PathBuf>,
}

impl Default for ElevationBridge {
    fn default() -> Self {
        Self::with_run_dir(AppStorage::detect().run_dir())
    }
}

impl ElevationBridge {
    pub fn with_run_dir(run_dir: PathBuf) -> Self {
        Self {
            session: Mutex::new(None),
            run_dir: Mutex::new(run_dir),
        }
    }

    pub fn set_run_dir(&self, run_dir: PathBuf) {
        if let Ok(mut guard) = self.run_dir.lock() {
            *guard = run_dir;
        }
    }

    fn current_run_dir(&self) -> PathBuf {
        self.run_dir
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| AppStorage::detect().run_dir())
    }

    pub fn is_worker_connected(&self) -> bool {
        self.session
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false)
    }

    /// Execute a privileged request:
    /// - If this process is already Administrator/root, execute in-process immediately.
    /// - Otherwise ensure the elevated worker is running (prompting once per session)
    ///   and send the request over the authenticated IPC channel with bounded timeouts.
    pub fn execute(&self, req: WorkerRequest) -> CoreResult<serde_json::Value> {
        if is_process_elevated() {
            return match dispatch_worker_request(req) {
                WorkerResponse::Ok(v) => Ok(v),
                WorkerResponse::Err(e) => Err(CoreError::WinApi(e)),
            };
        }

        self.ensure_connected()?;

        let mut guard = self
            .session
            .lock()
            .map_err(|_| CoreError::Ipc("Elevation lock poisoned".to_string()))?;

        let session = guard
            .as_mut()
            .ok_or_else(|| CoreError::Ipc("Elevated worker is not connected".to_string()))?;

        let payload = serde_json::to_vec(&req)?;
        let resp_raw = match send_and_recv_frame(session, &payload, false) {
            Ok(b) => b,
            Err(e) => {
                *guard = None;
                return Err(e);
            }
        };

        let resp: WorkerResponse = serde_json::from_slice(&resp_raw)?;
        match resp {
            WorkerResponse::Ok(val) => Ok(val),
            WorkerResponse::Err(msg) => Err(CoreError::WinApi(msg)),
        }
    }

    /// Prompt UAC / macOS SecurityAgent (once) to spawn and connect the elevated worker session.
    pub fn ensure_connected(&self) -> CoreResult<()> {
        if is_process_elevated() {
            return Ok(());
        }

        {
            let mut guard = self
                .session
                .lock()
                .map_err(|_| CoreError::Ipc("Elevation lock poisoned".to_string()))?;
            if let Some(sess) = guard.as_mut() {
                let ping = serde_json::to_vec(&WorkerRequest::Ping)?;
                if send_and_recv_frame(sess, &ping, true).is_ok() {
                    return Ok(());
                }
                *guard = None;
            }
        }

        let run_dir = self.current_run_dir();
        let new_session = spawn_elevated_worker_session(&run_dir)?;
        let mut guard = self
            .session
            .lock()
            .map_err(|_| CoreError::Ipc("Elevation lock poisoned".to_string()))?;
        *guard = Some(new_session);
        Ok(())
    }

    pub fn worker_pid(&self) -> Option<u32> {
        let min_pid = if cfg!(windows) { 4 } else { 1 };
        self.session
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.pid))
            .filter(|&pid| pid > min_pid)
    }

    pub fn shutdown(&self) -> Option<u32> {
        let min_pid = if cfg!(windows) { 4 } else { 1 };
        if let Ok(mut guard) = self.session.lock() {
            if let Some(mut sess) = guard.take() {
                let pid = if sess.pid > min_pid {
                    Some(sess.pid)
                } else {
                    None
                };
                if let Ok(bytes) = serde_json::to_vec(&WorkerRequest::Shutdown) {
                    let _ = send_and_recv_frame(&mut sess, &bytes, true);
                }
                return pid;
            }
        }
        None
    }
}

#[cfg(target_os = "macos")]
fn send_and_recv_frame(
    session: &mut WorkerSession,
    payload: &[u8],
    short_timeout: bool,
) -> CoreResult<Vec<u8>> {
    let read_timeout = if short_timeout {
        IPC_HANDSHAKE_TIMEOUT
    } else {
        IPC_READ_TIMEOUT
    };
    let write_timeout = if short_timeout {
        IPC_HANDSHAKE_TIMEOUT
    } else {
        IPC_WRITE_TIMEOUT
    };
    let _ = session.pipe.set_write_timeout(Some(write_timeout));
    let _ = session.pipe.set_read_timeout(Some(read_timeout));
    write_frame(&mut session.pipe, payload)
        .map_err(|e| CoreError::Ipc(format!("Failed sending IPC request: {}", e)))?;
    read_frame(&mut session.pipe)
        .map_err(|e| CoreError::Ipc(format!("Failed reading IPC response: {}", e)))
}

#[cfg(windows)]
fn send_and_recv_frame(
    session: &mut WorkerSession,
    payload: &[u8],
    short_timeout: bool,
) -> CoreResult<Vec<u8>> {
    let write_ms = if short_timeout {
        WIN_IPC_HANDSHAKE_TIMEOUT_MS
    } else {
        WIN_IPC_WRITE_TIMEOUT_MS
    };
    let read_ms = if short_timeout {
        WIN_IPC_HANDSHAKE_TIMEOUT_MS
    } else {
        WIN_IPC_READ_TIMEOUT_MS
    };
    write_pipe_frame_overlapped(session.handle(), payload, write_ms)
        .map_err(|e| CoreError::Ipc(format!("Failed sending IPC request: {}", e)))?;
    read_pipe_frame_overlapped(session.handle(), read_ms)
        .map_err(|e| CoreError::Ipc(format!("Failed reading IPC response: {}", e)))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn send_and_recv_frame(
    _session: &mut WorkerSession,
    _payload: &[u8],
    _short_timeout: bool,
) -> CoreResult<Vec<u8>> {
    Err(CoreError::WinApi(
        "On-demand elevation bridge is not supported on this platform".to_string(),
    ))
}

#[cfg(windows)]
fn fnv1a_profile_tag(run_dir: &Path) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in run_dir.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:08x}", (hash as u32))
}

#[cfg(windows)]
fn write_all_overlapped(
    handle: windows::Win32::Foundation::HANDLE,
    mut buf: &[u8],
    timeout_ms: u32,
) -> CoreResult<()> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_IO_PENDING, WAIT_OBJECT_0};
    use windows::Win32::Storage::FileSystem::WriteFile;
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    while !buf.is_empty() {
        unsafe {
            let event = CreateEventW(None, true, false, PCWSTR::null())
                .map_err(|e| CoreError::Ipc(format!("CreateEventW failed: {}", e)))?;
            let mut ov = OVERLAPPED {
                hEvent: event,
                ..Default::default()
            };
            let res = WriteFile(handle, Some(buf), None, Some(&mut ov));
            if let Err(err) = res {
                if GetLastError() != ERROR_IO_PENDING {
                    let _ = CloseHandle(event);
                    return Err(CoreError::Ipc(format!("Named pipe write failed: {}", err)));
                }
                if WaitForSingleObject(event, timeout_ms) != WAIT_OBJECT_0 {
                    let _ = CancelIoEx(handle, Some(&ov));
                    let mut ignored = 0u32;
                    let _ = GetOverlappedResult(handle, &ov, &mut ignored, true);
                    let _ = CloseHandle(event);
                    return Err(CoreError::Ipc(format!(
                        "Named pipe write timed out after {}ms",
                        timeout_ms
                    )));
                }
            }
            let mut transferred = 0u32;
            let got = GetOverlappedResult(handle, &ov, &mut transferred, false);
            let _ = CloseHandle(event);
            got.map_err(|e| CoreError::Ipc(format!("Named pipe write result failed: {}", e)))?;
            if transferred == 0 {
                return Err(CoreError::Ipc("Named pipe closed during write".to_string()));
            }
            buf = &buf[transferred as usize..];
        }
    }
    Ok(())
}

#[cfg(windows)]
fn read_exact_overlapped(
    handle: windows::Win32::Foundation::HANDLE,
    mut buf: &mut [u8],
    timeout_ms: u32,
) -> CoreResult<()> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_IO_PENDING, WAIT_OBJECT_0};
    use windows::Win32::Storage::FileSystem::ReadFile;
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    while !buf.is_empty() {
        unsafe {
            let event = CreateEventW(None, true, false, PCWSTR::null())
                .map_err(|e| CoreError::Ipc(format!("CreateEventW failed: {}", e)))?;
            let mut ov = OVERLAPPED {
                hEvent: event,
                ..Default::default()
            };
            let res = ReadFile(handle, Some(buf), None, Some(&mut ov));
            if let Err(err) = res {
                if GetLastError() != ERROR_IO_PENDING {
                    let _ = CloseHandle(event);
                    return Err(CoreError::Ipc(format!("Named pipe read failed: {}", err)));
                }
                if WaitForSingleObject(event, timeout_ms) != WAIT_OBJECT_0 {
                    let _ = CancelIoEx(handle, Some(&ov));
                    let mut ignored = 0u32;
                    let _ = GetOverlappedResult(handle, &ov, &mut ignored, true);
                    let _ = CloseHandle(event);
                    return Err(CoreError::Ipc(format!(
                        "Named pipe read timed out after {}ms",
                        timeout_ms
                    )));
                }
            }
            let mut transferred = 0u32;
            let got = GetOverlappedResult(handle, &ov, &mut transferred, false);
            let _ = CloseHandle(event);
            got.map_err(|e| CoreError::Ipc(format!("Named pipe read result failed: {}", e)))?;
            if transferred == 0 {
                return Err(CoreError::Ipc("Named pipe closed unexpectedly".to_string()));
            }
            buf = &mut buf[transferred as usize..];
        }
    }
    Ok(())
}

#[cfg(windows)]
fn write_pipe_frame_overlapped(
    handle: windows::Win32::Foundation::HANDLE,
    payload: &[u8],
    timeout_ms: u32,
) -> CoreResult<()> {
    let len = payload.len() as u32;
    write_all_overlapped(handle, &len.to_le_bytes(), timeout_ms)?;
    write_all_overlapped(handle, payload, timeout_ms)?;
    Ok(())
}

#[cfg(windows)]
fn read_pipe_frame_overlapped(
    handle: windows::Win32::Foundation::HANDLE,
    timeout_ms: u32,
) -> CoreResult<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    read_exact_overlapped(handle, &mut len_buf, timeout_ms)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_WIN_FRAME_BYTES {
        return Err(CoreError::Ipc(format!("IPC frame exceeds limit: {}", len)));
    }
    let mut buf = vec![0u8; len];
    read_exact_overlapped(handle, &mut buf, timeout_ms)?;
    Ok(buf)
}

#[cfg(windows)]
fn spawn_elevated_worker_session(run_dir: &Path) -> CoreResult<WorkerSession> {
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use uuid::Uuid;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0,
    };
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::Win32::System::Threading::{CreateEventW, GetProcessId, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let self_pid = std::process::id();
    let profile_tag = fnv1a_profile_tag(run_dir);
    let pipe_name = format!(
        "\\\\.\\pipe\\Unbind_{}_{}_{}",
        profile_tag,
        self_pid,
        Uuid::new_v4().simple()
    );
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());

    let pipe_wide: Vec<u16> = std::ffi::OsStr::new(&pipe_name)
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        let pipe_handle = CreateNamedPipeW(
            PCWSTR(pipe_wide.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1, // single client instance only
            65536,
            65536,
            5000,
            None,
        );

        if pipe_handle == INVALID_HANDLE_VALUE {
            return Err(CoreError::Ipc(format!(
                "CreateNamedPipeW failed: {:?}",
                GetLastError()
            )));
        }

        let exe_path = std::env::current_exe()
            .map_err(|e| CoreError::Ipc(format!("Failed resolving current_exe: {}", e)))?;
        let exe_wide: Vec<u16> = exe_path.as_os_str().encode_wide().chain(Some(0)).collect();
        let params = format!(
            "--elevated-worker --pipe \"{}\" --token {} --parent-pid {}",
            pipe_name, token, self_pid
        );
        let params_wide: Vec<u16> = std::ffi::OsStr::new(&params)
            .encode_wide()
            .chain(Some(0))
            .collect();

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(exe_wide.as_ptr()),
            lpParameters: PCWSTR(params_wide.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };

        if let Err(e) = ShellExecuteExW(&mut sei) {
            let _ = CloseHandle(pipe_handle);
            return Err(CoreError::ElevationRequired(format!(
                "Administrator elevation was cancelled or denied: {}",
                e
            )));
        }

        let expected_child_pid = if !sei.hProcess.is_invalid() {
            let pid = GetProcessId(sei.hProcess);
            let _ = CloseHandle(sei.hProcess);
            pid
        } else {
            0
        };

        // Wait up to 15 seconds for our spawned elevated worker to connect via overlapped I/O.
        let connect_event = match CreateEventW(None, true, false, PCWSTR::null()) {
            Ok(ev) => ev,
            Err(e) => {
                let _ = CloseHandle(pipe_handle);
                return Err(CoreError::Ipc(format!("CreateEventW failed: {}", e)));
            }
        };
        let mut ov = OVERLAPPED {
            hEvent: connect_event,
            ..Default::default()
        };
        if let Err(err) = ConnectNamedPipe(pipe_handle, Some(&mut ov)) {
            let last = GetLastError();
            if last == ERROR_IO_PENDING {
                if WaitForSingleObject(connect_event, WIN_IPC_CONNECT_TIMEOUT_MS) != WAIT_OBJECT_0 {
                    let _ = CancelIoEx(pipe_handle, Some(&ov));
                    let mut ignored = 0u32;
                    let _ = GetOverlappedResult(pipe_handle, &ov, &mut ignored, true);
                    let _ = CloseHandle(connect_event);
                    let _ = CloseHandle(pipe_handle);
                    return Err(CoreError::Ipc(
                        "Timed out waiting for elevated worker pipe connection".to_string(),
                    ));
                }
                let mut ignored = 0u32;
                if let Err(e) = GetOverlappedResult(pipe_handle, &ov, &mut ignored, false) {
                    let _ = CloseHandle(connect_event);
                    let _ = CloseHandle(pipe_handle);
                    return Err(CoreError::Ipc(format!("ConnectNamedPipe failed: {}", e)));
                }
            } else if last != ERROR_PIPE_CONNECTED {
                let _ = CloseHandle(connect_event);
                let _ = CloseHandle(pipe_handle);
                return Err(CoreError::Ipc(format!("ConnectNamedPipe failed: {}", err)));
            }
        }
        let _ = CloseHandle(connect_event);

        // Verify connected peer PID matches spawned elevated worker PID when available.
        let mut connected_pid = expected_child_pid;
        let mut client_pid = 0u32;
        if GetNamedPipeClientProcessId(pipe_handle, &mut client_pid).is_ok() && client_pid != 0 {
            if expected_child_pid != 0 && client_pid != expected_child_pid {
                let _ = CloseHandle(pipe_handle);
                return Err(CoreError::Ipc(
                    "Rejected unexpected process on elevation pipe".to_string(),
                ));
            }
            connected_pid = client_pid;
        }

        let session = WorkerSession {
            pipe_raw: pipe_handle.0 as usize,
            pid: connected_pid,
        };

        // Verify session auth handshake token with bounded timeout.
        let auth_raw = read_pipe_frame_overlapped(session.handle(), WIN_IPC_HANDSHAKE_TIMEOUT_MS)?;
        let auth_req: WorkerRequest = serde_json::from_slice(&auth_raw)?;
        match auth_req {
            WorkerRequest::Auth { token: got } if got == token => {
                let ack = serde_json::to_vec(&WorkerResponse::Ok(serde_json::json!({"ok": true})))?;
                write_pipe_frame_overlapped(session.handle(), &ack, WIN_IPC_HANDSHAKE_TIMEOUT_MS)?;
                Ok(session)
            }
            _ => {
                let rej = serde_json::to_vec(&WorkerResponse::Err("Invalid token".into()))?;
                let _ = write_pipe_frame_overlapped(
                    session.handle(),
                    &rej,
                    WIN_IPC_HANDSHAKE_TIMEOUT_MS,
                );
                Err(CoreError::Ipc("Worker token handshake failed".to_string()))
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn shell_quote_posix(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

#[cfg(target_os = "macos")]
pub(crate) fn escape_applescript_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn query_unix_peer_pid(stream: &std::os::unix::net::UnixStream) -> CoreResult<u32> {
    use std::os::unix::io::AsRawFd;

    // macOS <sys/un.h>: SOL_LOCAL = 0, LOCAL_PEERPID = 0x002.
    const SOL_LOCAL: libc::c_int = 0;
    const LOCAL_PEERPID: libc::c_int = 0x002;

    let mut peer_pid: libc::pid_t = 0;
    let mut len: libc::socklen_t = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            SOL_LOCAL,
            LOCAL_PEERPID,
            &mut peer_pid as *mut libc::pid_t as *mut libc::c_void,
            &mut len,
        )
    };
    if rc != 0 || peer_pid <= 1 {
        return Err(CoreError::Ipc(
            "Failed to verify elevated worker peer PID via LOCAL_PEERPID".to_string(),
        ));
    }
    Ok(peer_pid as u32)
}

/// Allocate a private `0700`-enclosed Unix socket path inside `run_dir` (or a private `0700`
/// subdirectory under `std::env::temp_dir()` when `run_dir` exceeds macOS's 104-byte `sun_path` limit).
/// Never hardcodes world-writable `/tmp`.
#[cfg(target_os = "macos")]
pub(crate) fn prepare_private_socket_path(run_dir: &Path) -> CoreResult<(PathBuf, Option<PathBuf>)> {
    use std::os::unix::fs::PermissionsExt;
    use uuid::Uuid;

    const MAX_UNIX_SOCKET_PATH_BYTES: usize = 96;

    std::fs::create_dir_all(run_dir)?;
    std::fs::set_permissions(run_dir, std::fs::Permissions::from_mode(0o700))?;

    let self_pid = std::process::id();
    let short_id = &Uuid::new_v4().simple().to_string()[..12];
    let preferred = run_dir.join(format!("e-{}-{}.sock", self_pid, short_id));
    if preferred.as_os_str().len() <= MAX_UNIX_SOCKET_PATH_BYTES {
        return Ok((preferred, None));
    }

    let fallback_dir = std::env::temp_dir().join(format!("ub-{}-{}", self_pid, &short_id[..8]));
    std::fs::create_dir_all(&fallback_dir)?;
    std::fs::set_permissions(&fallback_dir, std::fs::Permissions::from_mode(0o700))?;
    Ok((fallback_dir.join("w.sock"), Some(fallback_dir)))
}

#[cfg(target_os = "macos")]
fn spawn_elevated_worker_session(run_dir: &Path) -> CoreResult<WorkerSession> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::time::Instant;
    use uuid::Uuid;

    let self_pid = std::process::id();
    let (socket_path, temp_socket_dir) = prepare_private_socket_path(run_dir)?;
    let cleanup_paths = |sock: &Path, dir: &Option<PathBuf>| {
        let _ = std::fs::remove_file(sock);
        if let Some(ref d) = dir {
            let _ = std::fs::remove_dir_all(d);
        }
    };

    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());

    let _ = std::fs::remove_file(&socket_path);
    let listener = UnixListener::bind(&socket_path).map_err(|e| {
        cleanup_paths(&socket_path, &temp_socket_dir);
        CoreError::Ipc(format!(
            "Failed binding Unix socket {}: {}",
            socket_path.display(),
            e
        ))
    })?;
    if let Err(e) = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600)) {
        cleanup_paths(&socket_path, &temp_socket_dir);
        return Err(CoreError::Ipc(format!(
            "Failed setting 0600 permissions on Unix socket: {}",
            e
        )));
    }
    listener.set_nonblocking(true).map_err(|e| {
        cleanup_paths(&socket_path, &temp_socket_dir);
        CoreError::Ipc(format!("Failed configuring Unix listener: {}", e))
    })?;

    let exe_path = std::env::current_exe().map_err(|e| {
        cleanup_paths(&socket_path, &temp_socket_dir);
        CoreError::Ipc(format!("Failed resolving current_exe: {}", e))
    })?;

    let shell_cmd = format!(
        "{} --elevated-worker --socket {} --token {} --parent-pid {} >/dev/null 2>&1 &",
        shell_quote_posix(&exe_path.to_string_lossy()),
        shell_quote_posix(&socket_path.to_string_lossy()),
        shell_quote_posix(&token),
        self_pid
    );
    let script = format!(
        "do shell script \"{}\" with administrator privileges",
        escape_applescript_string(&shell_cmd)
    );

    let out = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| {
            cleanup_paths(&socket_path, &temp_socket_dir);
            CoreError::Ipc(format!("Failed invoking macOS authentication dialog: {}", e))
        })?;

    if !out.status.success() {
        cleanup_paths(&socket_path, &temp_socket_dir);
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(CoreError::ElevationRequired(format!(
            "Administrator elevation was cancelled or denied: {}",
            stderr
        )));
    }

    // Wait up to 15 seconds for our elevated worker to connect.
    let deadline = Instant::now() + IPC_CONNECT_TIMEOUT;
    let mut accepted = None;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((stream, _)) => {
                accepted = Some(stream);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                cleanup_paths(&socket_path, &temp_socket_dir);
                return Err(CoreError::Ipc(format!("UnixListener accept failed: {}", e)));
            }
        }
    }

    let mut stream = match accepted {
        Some(s) => s,
        None => {
            cleanup_paths(&socket_path, &temp_socket_dir);
            return Err(CoreError::Ipc(
                "Timed out waiting for elevated worker connection".to_string(),
            ));
        }
    };

    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(IPC_HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IPC_HANDSHAKE_TIMEOUT));

    // Verify peer PID via LOCAL_PEERPID and reject self/invalid processes.
    let peer_pid = match query_unix_peer_pid(&stream) {
        Ok(pid) if pid != self_pid => pid,
        Ok(_) => {
            cleanup_paths(&socket_path, &temp_socket_dir);
            return Err(CoreError::Ipc(
                "Rejected unexpected peer process on elevation socket".to_string(),
            ));
        }
        Err(e) => {
            cleanup_paths(&socket_path, &temp_socket_dir);
            return Err(e);
        }
    };

    // Perform 256-bit session token handshake.
    let auth_raw = match read_frame(&mut stream) {
        Ok(b) => b,
        Err(e) => {
            cleanup_paths(&socket_path, &temp_socket_dir);
            return Err(e);
        }
    };
    let auth_req: WorkerRequest = match serde_json::from_slice(&auth_raw) {
        Ok(r) => r,
        Err(e) => {
            cleanup_paths(&socket_path, &temp_socket_dir);
            return Err(CoreError::Serde(e));
        }
    };

    match auth_req {
        WorkerRequest::Auth { token: got } if got == token => {
            let ack = serde_json::to_vec(&WorkerResponse::Ok(serde_json::json!({"ok": true})))?;
            if let Err(e) = write_frame(&mut stream, &ack) {
                cleanup_paths(&socket_path, &temp_socket_dir);
                return Err(e);
            }
            // Keep bounded IPC timeouts instead of clearing to None so a hung worker can never
            // deadlock the UI ElevationBridge mutex indefinitely.
            let _ = stream.set_read_timeout(Some(IPC_READ_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IPC_WRITE_TIMEOUT));
            Ok(WorkerSession {
                pipe: stream,
                pid: peer_pid,
                socket_path,
                temp_socket_dir,
            })
        }
        _ => {
            let rej = serde_json::to_vec(&WorkerResponse::Err("Invalid token".into()))?;
            let _ = write_frame(&mut stream, &rej);
            cleanup_paths(&socket_path, &temp_socket_dir);
            Err(CoreError::Ipc("Worker token handshake failed".to_string()))
        }
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn spawn_elevated_worker_session(_run_dir: &Path) -> CoreResult<WorkerSession> {
    Err(CoreError::WinApi(
        "On-demand elevation bridge is not supported on this platform".to_string(),
    ))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn test_macos_osascript_escaping() {
        assert_eq!(shell_quote_posix("/Applications/Unbind.app"), "'/Applications/Unbind.app'");
        assert_eq!(shell_quote_posix("a'b"), "'a'\\''b'");
        assert_eq!(escape_applescript_string("echo \"hi\" \\"), "echo \\\"hi\\\" \\\\");
    }

    #[test]
    fn test_prepare_private_socket_path_uses_0700_dir_not_hardcoded_tmp() {
        let base = std::env::temp_dir().join(format!("ub-sock-test-{}", std::process::id()));
        let run_dir = base.join("run");
        let (sock_path, fallback_dir) = prepare_private_socket_path(&run_dir).unwrap();
        let sock_str = sock_path.to_string_lossy();
        assert!(!sock_str.starts_with("/tmp/unbind-"));
        let parent = sock_path.parent().unwrap();
        let mode = std::fs::metadata(parent).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        if let Some(d) = fallback_dir {
            let _ = std::fs::remove_dir_all(d);
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
