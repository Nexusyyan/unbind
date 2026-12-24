//! Shared AI-first core surface: parameter types derive `clap::Args` + `serde::Deserialize`
//! + `schemars::JsonSchema` so CLI `--json` and MCP tools stay in strict lockstep.

use crate::baseline::list_baselines;
use crate::dev_cache::{scan_dev_caches, scan_workspace_artifacts};
use crate::discovery::discover_all_apps_with_cache;
use crate::models::{
    AppSettings, CleanupOptions, ConfidenceLevel, CoreError, InstalledApp, LeftoverItem,
    LeftoverKind, PackageManagerKind,
};
use crate::portable::AppStorage;
use crate::safety::{is_process_elevated, is_protected_path, list_backups};
use crate::tracker::{load_all_traces, load_trace_by_id};
use crate::uninstaller::execute_cleanup;
use crate::uninstaller::leftover::{build_force_target_from_path, scan_leftovers};
use crate::updater::detect_current_in_app_update_preflight;
use chrono::Utc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};
use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

pub const APP_LOG_PREFIX: &str = "app.jsonl";
pub const LOG_RETENTION_DAYS: usize = 14;
const GUI_STATE_FILE: &str = "gui-state.json";

/// Machine-readable error envelope shared by CLI `--json` and MCP tool results.
#[derive(Debug, Clone, Serialize)]
pub struct AppError {
    pub code: &'static str,
    pub message: String,
    /// Next concrete action an agent or human should take to recover.
    pub hint: String,
}

impl AppError {
    pub fn new(
        code: &'static str,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            hint: hint.into(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({ "ok": false, "error": self })
    }
}

pub type AppResult = Result<Value, AppError>;

/// Which surface triggered a mutation (written to the structured audit log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationSource {
    Cli,
    Mcp,
    Gui,
}

impl MutationSource {
    pub fn as_str(self) -> &'static str {
        match self {
            MutationSource::Cli => "cli",
            MutationSource::Mcp => "mcp",
            MutationSource::Gui => "gui",
        }
    }
}

/// Live GUI runtime state persisted under `<profile>/run/gui-state.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiRuntimeState {
    pub pid: u32,
    pub main_window_visible: bool,
    pub tray_active: bool,
    pub close_to_tray: bool,
    pub updated_at: String,
}

fn default_tail_lines() -> usize {
    50
}

fn default_bundle_lines() -> usize {
    200
}

fn default_list_limit() -> usize {
    200
}

/// Parameters for tailing daily JSONL structured logs.
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct TailLogsArgs {
    /// Number of most recent log lines to return (1-500).
    #[arg(long, default_value_t = 50)]
    #[serde(default = "default_tail_lines")]
    pub lines: usize,
}

/// Parameters for generating a redacted offline diagnostic zip archive.
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct DebugBundleArgs {
    /// Output path for the generated diagnostic `.zip` file.
    #[arg(long)]
    pub out: PathBuf,
    /// Number of recent JSONL log lines to include (1-500).
    #[arg(long, default_value_t = 200)]
    #[serde(default = "default_bundle_lines")]
    pub lines: usize,
}

/// Parameters for listing discovered installed applications.
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct ListAppsArgs {
    /// Optional case-insensitive substring filter over name, publisher, or bundle/package ID.
    #[arg(long)]
    pub query: Option<String>,
    /// Optional source filter: all, direct, appStore, homebrew, packageManager.
    #[arg(long)]
    pub source: Option<String>,
    /// Include hidden OS/system components in results.
    #[arg(long)]
    #[serde(default)]
    pub include_system: bool,
    /// Maximum number of apps to return (1-1000).
    #[arg(long, default_value_t = 200)]
    #[serde(default = "default_list_limit")]
    pub limit: usize,
}

/// Parameters for read-only leftover scanning against an app ID/name or filesystem path.
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct ScanLeftoversArgs {
    /// Application ID, exact application name, or existing filesystem path to inspect.
    #[arg(long)]
    pub target: String,
}

/// Parameters for reading Unbind's operation history (`operations.jsonl`).
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct HistoryArgs {
    /// Number of most recent operation history entries to return (1-500).
    #[arg(long, default_value_t = 50)]
    #[serde(default = "default_tail_lines")]
    pub lines: usize,
}

/// Parameters for read-only developer cache scanning.
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct ScanDevCacheArgs {
    /// Optional workspace root directories to scan for stale build artifacts.
    #[arg(long = "workspace-root")]
    #[serde(default)]
    pub workspace_roots: Vec<String>,
    /// Skip global toolchain/IDE caches and scan only the supplied workspace roots.
    #[arg(long)]
    #[serde(default)]
    pub skip_global: bool,
}

/// Parameters for non-destructive settings updates inside the active profile.
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct UpdateSettingsArgs {
    /// Theme mode: system, light, or dark.
    #[arg(long)]
    pub theme: Option<String>,
    /// UI language: auto, en, or zh-CN.
    #[arg(long)]
    pub language: Option<String>,
    /// Enable or disable background startup update checks.
    #[arg(long)]
    pub auto_check_updates: Option<bool>,
    /// Keep running in tray / menu bar when closing the main window.
    #[arg(long)]
    pub close_to_tray: Option<bool>,
    /// Move removed items to Recycle Bin / Trash instead of permanent deletion.
    #[arg(long)]
    pub use_recycle_bin: Option<bool>,
    /// Preview the settings update without writing `settings.json`.
    #[arg(long)]
    #[serde(default)]
    pub dry_run: bool,
}

/// Parameters for destructive target uninstallation / force removal.
/// Always supports `dry_run` preview and REQUIRES explicit `confirm = true` before deletion.
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct UninstallTargetArgs {
    /// Existing filesystem path, installed app ID, or exact app name to remove.
    #[arg(long)]
    pub target: String,
    /// Preview items that would be removed without deleting anything.
    #[arg(long)]
    #[serde(default)]
    pub dry_run: bool,
    /// Explicit destructive confirmation flag; must be true when `dry_run` is false.
    #[arg(long)]
    #[serde(default)]
    pub confirm: bool,
    /// Permanently delete files instead of moving them to Recycle Bin / Trash.
    #[arg(long)]
    #[serde(default)]
    pub permanent: bool,
}

/// Parameters for destructive removal of explicit leftover filesystem paths.
/// Always supports `dry_run` preview and REQUIRES explicit `confirm = true` before deletion.
#[derive(Debug, Clone, clap::Args, Deserialize, JsonSchema)]
pub struct CleanPathsArgs {
    /// Explicit filesystem paths to remove (must not be protected OS paths or symlinks).
    #[arg(long = "path", required = true)]
    pub paths: Vec<String>,
    /// Preview paths that would be removed without deleting anything.
    #[arg(long)]
    #[serde(default)]
    pub dry_run: bool,
    /// Explicit destructive confirmation flag; must be true when `dry_run` is false.
    #[arg(long)]
    #[serde(default)]
    pub confirm: bool,
    /// Permanently delete files instead of moving them to Recycle Bin / Trash.
    #[arg(long)]
    #[serde(default)]
    pub permanent: bool,
}

/// Redact secret tokens, credentials, and optionally home directory prefixes from text.
pub fn redact_sensitive_text(input: &str, mask_home: bool) -> String {
    let mut out = input.to_string();

    if mask_home {
        for key in ["HOME", "USERPROFILE"] {
            if let Ok(home) = std::env::var(key) {
                let trimmed = home.trim();
                if trimmed.len() >= 3 {
                    out = out.replace(trimmed, "<HOME>");
                }
            }
        }
    }

    // Mask inline bearer/token/password assignments and known API key prefixes.
    for prefix in ["ghp_", "github_pat_", "gho_", "ghs_", "sk-", "AIza", "AKIA"] {
        out = mask_token_prefix(&out, prefix);
    }

    for marker in ["Bearer ", "bearer ", "token=", "password=", "secret="] {
        out = mask_key_value_secret(&out, marker);
    }

    if out.contains("BEGIN ") && out.contains("PRIVATE KEY-----") {
        return "[REDACTED_PRIVATE_KEY]".to_string();
    }

    out
}

fn mask_token_prefix(input: &str, prefix: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        result.push_str(&rest[..idx]);
        let after = &rest[idx..];
        let token_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            .count();
        if token_len >= prefix.len() + 8 {
            result.push_str("[REDACTED]");
            rest = &after[token_len..];
        } else {
            result.push_str(prefix);
            rest = &after[prefix.len()..];
        }
    }
    result.push_str(rest);
    result
}

fn mask_key_value_secret(input: &str, marker: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(marker) {
        result.push_str(&rest[..idx + marker.len()]);
        let after = &rest[idx + marker.len()..];
        let val_len = after
            .bytes()
            .take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'"' | b'\'' | b',' | b'}' | b'&'))
            .count();
        if val_len > 0 {
            result.push_str("[REDACTED]");
            rest = &after[val_len..];
        } else {
            rest = after;
        }
    }
    result.push_str(rest);
    result
}

fn redact_json_value(value: Value, mask_home: bool) -> Value {
    match value {
        Value::String(s) => Value::String(redact_sensitive_text(&s, mask_home)),
        Value::Array(arr) => Value::Array(
            arr.into_iter()
                .map(|v| redact_json_value(v, mask_home))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if lower.contains("token") || lower.contains("password") || lower.contains("secret")
                {
                    out.insert(k, Value::String("[REDACTED]".to_string()));
                } else {
                    out.insert(k, redact_json_value(v, mask_home));
                }
            }
            Value::Object(out)
        }
        other => other,
    }
}

pub fn redacted_settings_summary(settings: &AppSettings, mask_home: bool) -> Value {
    json!({
        "portableMode": settings.portable_mode,
        "dataDir": redact_sensitive_text(&settings.data_dir, mask_home),
        "useRecycleBin": settings.use_recycle_bin,
        "autoBackupRegistry": settings.auto_backup_registry,
        "createRestorePoint": settings.create_restore_point,
        "showSystemComponents": settings.show_system_components,
        "showWindowsUpdates": settings.show_windows_updates,
        "language": settings.language,
        "theme": settings.theme,
        "defaultTrackMode": settings.default_track_mode,
        "closeToTray": settings.close_to_tray,
        "autoCheckUpdates": settings.auto_check_updates,
        "customTrackRootsCount": settings.custom_track_roots.len(),
        "portableAppRootsCount": settings.portable_app_roots.len(),
        "devWorkspaceRootsCount": settings.dev_workspace_roots.len(),
        "windowBoundsSaved": settings.window_bounds.is_some(),
    })
}

/// Remove daily `app.jsonl.*` files older than `keep_days`.
pub fn prune_old_app_logs(log_dir: &Path, keep_days: usize) {
    let Ok(entries) = fs::read_dir(log_dir) else {
        return;
    };
    let max_age = Duration::from_secs((keep_days as u64).saturating_mul(86_400));
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with(APP_LOG_PREFIX) {
            continue;
        }
        let is_old = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|mt| now.duration_since(mt).ok())
            .map(|age| age > max_age)
            .unwrap_or(false);
        if is_old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Persist live GUI runtime state under `<profile>/run/gui-state.json`.
pub fn write_gui_runtime_state(storage: &AppStorage, state: &GuiRuntimeState) {
    let run_dir = storage.run_dir();
    let _ = AppStorage::ensure_dirs(&storage.data_dir);
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = fs::write(run_dir.join(GUI_STATE_FILE), json);
    }
}

/// Remove `<profile>/run/gui-state.json` on clean GUI exit.
pub fn clear_gui_runtime_state(storage: &AppStorage) {
    let _ = fs::remove_file(storage.run_dir().join(GUI_STATE_FILE));
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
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
            let mut exit_code: u32 = 0;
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

pub fn read_live_gui_runtime_state(storage: &AppStorage) -> Option<GuiRuntimeState> {
    let path = storage.run_dir().join(GUI_STATE_FILE);
    let raw = fs::read_to_string(&path).ok()?;
    let state: GuiRuntimeState = serde_json::from_str(&raw).ok()?;
    if is_pid_alive(state.pid) {
        Some(state)
    } else {
        None
    }
}

fn list_app_log_files(log_dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(log_dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.starts_with(APP_LOG_PREFIX))
                            .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

fn read_recent_app_log_lines(log_dir: &Path, limit: usize, mask_home: bool) -> Vec<Value> {
    let files = list_app_log_files(log_dir);
    let mut lines = Vec::new();
    for file in files.iter().rev() {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        for raw_line in text.lines().rev() {
            if lines.len() >= limit {
                break;
            }
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parsed = serde_json::from_str::<Value>(trimmed)
                .unwrap_or_else(|_| json!({ "raw": trimmed }));
            lines.push(redact_json_value(parsed, mask_home));
        }
        if lines.len() >= limit {
            break;
        }
    }
    lines.reverse();
    lines
}

fn find_last_error(log_dir: &Path, mask_home: bool) -> Option<Value> {
    let recent = read_recent_app_log_lines(log_dir, 200, mask_home);
    recent.into_iter().rev().find(|entry| {
        let lvl = entry
            .get("level")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        lvl.eq_ignore_ascii_case("ERROR") || lvl.eq_ignore_ascii_case("WARN")
    })
}

fn map_core_error(err: CoreError) -> AppError {
    match err {
        CoreError::InvalidInput(msg) => AppError::new(
            "INVALID_ARGUMENT",
            msg,
            "Check command arguments or run with --help.",
        ),
        CoreError::NotFound(msg) => AppError::new(
            "NOT_FOUND",
            msg,
            "Run `unbind apps list --json` or verify the target path exists.",
        ),
        CoreError::SafetyBlocked(msg) => AppError::new(
            "SAFETY_BLOCKED",
            msg,
            "Protected OS paths and symlinks cannot be modified by Unbind.",
        ),
        CoreError::ElevationRequired(msg) => AppError::new(
            "PERMISSION_DENIED",
            msg,
            "Run with elevated privileges or perform privileged operations via the desktop app.",
        ),
        CoreError::RecycleBinFailed(msg) => AppError::new(
            "STORAGE_WRITE_FAILED",
            msg,
            "Original file was preserved; retry with --permanent if you intend permanent removal.",
        ),
        CoreError::Serde(e) => AppError::new(
            "STORAGE_CORRUPT",
            e.to_string(),
            "Run `unbind doctor --json` to inspect corrupted storage files.",
        ),
        CoreError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => AppError::new(
            "PERMISSION_DENIED",
            e.to_string(),
            "Fix filesystem permissions or select a writable --profile directory.",
        ),
        CoreError::Io(e) => AppError::new(
            "STORAGE_WRITE_FAILED",
            e.to_string(),
            "Run `unbind doctor --json` to verify storage health.",
        ),
        CoreError::WinApi(msg) | CoreError::Ipc(msg) => AppError::new(
            "INTERNAL",
            msg,
            "Run `unbind doctor --json` or collect diagnostics with `unbind debug-bundle`.",
        ),
    }
}

/// Shared AI-first core controller backing CLI `--json` and MCP tools.
pub struct AgentCore {
    storage: AppStorage,
}

impl AgentCore {
    pub fn open(profile: Option<&Path>) -> Result<Self, AppError> {
        let storage = match profile {
            Some(dir) => AppStorage::open_profile(dir).map_err(|e| {
                AppError::new(
                    "PROFILE_UNAVAILABLE",
                    format!("cannot create profile directory {}: {}", dir.display(), e),
                    "Pass a writable directory via --profile <DIR> or UNBIND_PROFILE.",
                )
            })?,
            None => {
                let detected = AppStorage::detect();
                AppStorage::ensure_dirs(&detected.data_dir).map_err(|e| {
                    AppError::new(
                        "PROFILE_UNAVAILABLE",
                        format!(
                            "cannot initialize data directory {}: {}",
                            detected.data_dir.display(),
                            e
                        ),
                        "Pass a writable directory via --profile <DIR>.",
                    )
                })?;
                detected
            }
        };
        prune_old_app_logs(&storage.logs_dir(), LOG_RETENTION_DAYS);
        Ok(Self { storage })
    }

    pub fn storage(&self) -> &AppStorage {
        &self.storage
    }

    pub fn log_dir(&self) -> PathBuf {
        self.storage.logs_dir()
    }

    /// Read-only self-diagnostics covering profile, storage, settings, package manager,
    /// privileges, and updater channel (< 3s).
    pub fn doctor(&self) -> AppResult {
        let mut checks = Vec::new();

        // 1. Profile directory writability probe.
        let probe = self
            .storage
            .data_dir
            .join(format!(".doctor-probe-{}", std::process::id()));
        let writable = fs::write(&probe, b"ok").and_then(|_| fs::remove_file(&probe));
        checks.push(json!({
            "id": "profile_writable",
            "ok": writable.is_ok(),
            "detail": self.storage.data_dir.display().to_string(),
            "hint": "Fix directory permissions or choose another --profile directory.",
        }));

        // 2. Required profile subdirectories.
        let dirs_ok = self.storage.backups_dir().is_dir()
            && self.storage.baselines_dir().is_dir()
            && self.storage.traces_dir().is_dir()
            && self.storage.logs_dir().is_dir()
            && self.storage.run_dir().is_dir();
        checks.push(json!({
            "id": "storage_dirs",
            "ok": dirs_ok,
            "detail": if dirs_ok { "backups, baselines, traces, logs, run ready" } else { "one or more profile directories missing" },
            "hint": "Verify profile directory permissions and re-run with --profile <DIR>.",
        }));

        // 3. Settings file validity.
        let settings_check = self.storage.load_settings_checked();
        checks.push(json!({
            "id": "settings_valid",
            "ok": settings_check.is_ok(),
            "detail": settings_check.as_ref().err().map(|e| e.to_string()).unwrap_or_else(|| "ok".to_string()),
            "hint": "Inspect or remove corrupt settings.json (a .corrupt backup is kept on load).",
        }));

        // 4. Package manager presence (fast non-network check; optional capability).
        #[cfg(target_os = "macos")]
        let pkg_detail = match crate::homebrew::find_brew_executable() {
            Some(p) => format!("homebrew available at {}", p.display()),
            None => "homebrew not installed (optional)".to_string(),
        };
        #[cfg(windows)]
        let pkg_detail = {
            let mut cmd = std::process::Command::new("where.exe");
            cmd.arg("winget");
            match crate::process_util::run_command_with_timeout(&mut cmd, Duration::from_secs(2)) {
                Ok(out) if out.status.success() => "winget available on PATH".to_string(),
                _ => "winget not found on PATH (optional)".to_string(),
            }
        };
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let pkg_detail = "no platform package manager integration on this OS".to_string();

        checks.push(json!({
            "id": "package_manager",
            "ok": true,
            "detail": pkg_detail,
            "hint": "Install Homebrew (macOS) or Winget (Windows) to enable package update checks.",
        }));

        // 5. Privilege separation status.
        let elevated = is_process_elevated();
        checks.push(json!({
            "id": "privileges",
            "ok": true,
            "detail": if elevated {
                "running elevated"
            } else {
                "standard-user (on-demand elevation worker available)"
            },
            "hint": "Keep desktop GUI non-elevated; Unbind elevates privileged operations on demand.",
        }));

        // 6. Self-update channel preflight.
        let (update_supported, blocked_reason) = detect_current_in_app_update_preflight();
        checks.push(json!({
            "id": "updater_channel",
            "ok": update_supported,
            "detail": match blocked_reason.as_deref() {
                None => format!("github releases ready ({})", crate::updater::GITHUB_REPO),
                Some("app_translocated") => "macOS App Translocation detected; in-app swap disabled".to_string(),
                Some("readonly_volume") => "running from read-only volume; in-app swap disabled".to_string(),
                Some(other) => format!("in-app update blocked: {}", other),
            },
            "hint": "Move Unbind.app to /Applications on macOS or download from GitHub Releases.",
        }));

        let all_ok = checks.iter().all(|c| c["ok"] == true);
        Ok(json!({
            "healthy": all_ok,
            "version": env!("CARGO_PKG_VERSION"),
            "platform": crate::get_platform_kind(),
            "arch": crate::get_host_arch(),
            "osVersion": crate::get_os_version_string(),
            "profile": self.storage.data_dir.display().to_string(),
            "checks": checks,
        }))
    }

    /// Read-only runtime state snapshot (redacted config, window/tray state, counts, last error).
    pub fn status(&self) -> AppResult {
        let settings = self.storage.load_settings_checked().map_err(map_core_error)?;
        let gui = read_live_gui_runtime_state(&self.storage);
        let backups_count = list_backups(&self.storage.backups_dir()).len();
        let baselines_count = list_baselines(&self.storage.baselines_dir()).len();
        let traces_count = load_all_traces(&self.storage.traces_dir()).len();
        let op_logs_count = self.storage.read_logs(500).len();
        let last_error = find_last_error(&self.storage.logs_dir(), false);

        Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "platform": crate::get_platform_kind(),
            "arch": crate::get_host_arch(),
            "osVersion": crate::get_os_version_string(),
            "profile": self.storage.data_dir.display().to_string(),
            "customProfile": self.storage.custom_profile,
            "portableMode": self.storage.portable_mode,
            "logDir": self.storage.logs_dir().display().to_string(),
            "runDir": self.storage.run_dir().display().to_string(),
            "config": redacted_settings_summary(&settings, false),
            "runtime": {
                "isElevated": is_process_elevated(),
                "guiRunning": gui.is_some(),
                "guiPid": gui.as_ref().map(|g| g.pid),
                "mainWindowVisible": gui.as_ref().map(|g| g.main_window_visible).unwrap_or(false),
                "trayActive": gui.as_ref().map(|g| g.tray_active).unwrap_or(false),
                "closeToTray": settings.close_to_tray,
                "windowBoundsSaved": settings.window_bounds.is_some(),
            },
            "counts": {
                "backups": backups_count,
                "baselines": baselines_count,
                "traces": traces_count,
                "operationLogs": op_logs_count,
            },
            "lastError": last_error,
        }))
    }

    /// Return the most recent parsed daily JSONL log lines (redacted).
    pub fn tail_logs(&self, req: &TailLogsArgs) -> AppResult {
        let limit = req.lines.clamp(1, 500);
        let lines = read_recent_app_log_lines(&self.storage.logs_dir(), limit, false);
        Ok(json!({
            "logDir": self.storage.logs_dir().display().to_string(),
            "count": lines.len(),
            "lines": lines,
        }))
    }

    /// Package redacted logs, config, doctor, status, and version metadata into a `.zip` archive.
    pub fn debug_bundle(&self, req: &DebugBundleArgs, source: MutationSource) -> AppResult {
        let out_path = &req.out;
        if out_path.as_os_str().is_empty() {
            return Err(AppError::new(
                "INVALID_ARGUMENT",
                "output path must not be empty",
                "Pass a writable file path via --out <PATH.zip>.",
            ));
        }
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| {
                    AppError::new(
                        "STORAGE_WRITE_FAILED",
                        format!("cannot create parent dir {}: {}", parent.display(), e),
                        "Pass a writable path via --out <PATH.zip>.",
                    )
                })?;
            }
        }

        let doctor_val = redact_json_value(self.doctor()?, true);
        let status_val = redact_json_value(self.status()?, true);
        let settings = self.storage.load_settings();
        let config_val = redacted_settings_summary(&settings, true);
        let version_val = json!({
            "name": "unbind",
            "version": env!("CARGO_PKG_VERSION"),
            "platform": crate::get_platform_kind(),
            "arch": crate::get_host_arch(),
            "osVersion": crate::get_os_version_string(),
            "generatedAt": Utc::now().to_rfc3339(),
        });

        let log_lines =
            read_recent_app_log_lines(&self.storage.logs_dir(), req.lines.clamp(1, 500), true);
        let mut logs_jsonl = String::new();
        for line in &log_lines {
            if let Ok(s) = serde_json::to_string(line) {
                logs_jsonl.push_str(&s);
                logs_jsonl.push('\n');
            }
        }

        let op_entries = self.storage.read_logs(req.lines.clamp(1, 500));
        let mut ops_jsonl = String::new();
        for entry in &op_entries {
            if let Ok(val) = serde_json::to_value(entry) {
                let redacted = redact_json_value(val, true);
                if let Ok(s) = serde_json::to_string(&redacted) {
                    ops_jsonl.push_str(&s);
                    ops_jsonl.push('\n');
                }
            }
        }

        let file = File::create(out_path).map_err(|e| {
            AppError::new(
                "STORAGE_WRITE_FAILED",
                format!("cannot create debug bundle {}: {}", out_path.display(), e),
                "Pass a writable output path via --out <PATH.zip>.",
            )
        })?;
        let mut zip = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let entries = [
            (
                "version.json",
                serde_json::to_string_pretty(&version_val).unwrap_or_default(),
            ),
            (
                "doctor.json",
                serde_json::to_string_pretty(&doctor_val).unwrap_or_default(),
            ),
            (
                "status.json",
                serde_json::to_string_pretty(&status_val).unwrap_or_default(),
            ),
            (
                "config-redacted.json",
                serde_json::to_string_pretty(&config_val).unwrap_or_default(),
            ),
            ("logs.jsonl", logs_jsonl),
            ("operations.jsonl", ops_jsonl),
        ];

        for (name, content) in &entries {
            zip.start_file(*name, options).map_err(|e| {
                AppError::new("INTERNAL", e.to_string(), "Retry with a different output path.")
            })?;
            zip.write_all(content.as_bytes()).map_err(|e| {
                AppError::new("STORAGE_WRITE_FAILED", e.to_string(), "Check available disk space.")
            })?;
        }
        zip.finish().map_err(|e| {
            AppError::new("STORAGE_WRITE_FAILED", e.to_string(), "Check available disk space.")
        })?;

        let size_bytes = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
        let file_names: Vec<&str> = entries.iter().map(|(n, _)| *n).collect();

        tracing::info!(
            target: "audit",
            source = source.as_str(),
            action = "debug_bundle",
            object_id = %out_path.display(),
            bytes = size_bytes,
            "generated redacted debug bundle"
        );

        Ok(json!({
            "out": out_path.display().to_string(),
            "bytes": size_bytes,
            "files": file_names,
        }))
    }

    /// List discovered installed applications with optional query/source filtering.
    pub fn list_apps(&self, req: &ListAppsArgs) -> AppResult {
        let mut apps = discover_all_apps_with_cache(
            &self.storage.traces_dir(),
            Some(&self.storage.size_cache_file()),
        );
        if !req.include_system {
            apps.retain(|a| !a.is_system_component && !a.is_windows_update);
        }
        if let Some(ref src) = req.source {
            let norm = src.trim().to_ascii_lowercase();
            match norm.as_str() {
                "" | "all" => {}
                "direct" => apps.retain(|a| {
                    a.kind != crate::models::AppKind::StoreApp
                        && a.package_manager == PackageManagerKind::None
                }),
                "appstore" | "store" => {
                    apps.retain(|a| a.kind == crate::models::AppKind::StoreApp)
                }
                "homebrew" => {
                    apps.retain(|a| a.package_manager == PackageManagerKind::Homebrew)
                }
                "packagemanager" | "pkg" => {
                    apps.retain(|a| a.package_manager != PackageManagerKind::None)
                }
                other => {
                    return Err(AppError::new(
                        "INVALID_ARGUMENT",
                        format!("unknown source filter '{}'", other),
                        "Use one of: all, direct, appStore, homebrew, packageManager.",
                    ));
                }
            }
        }
        if let Some(ref q) = req.query {
            let needle = q.trim().to_ascii_lowercase();
            if !needle.is_empty() {
                apps.retain(|a| {
                    a.name.to_ascii_lowercase().contains(&needle)
                        || a.publisher.to_ascii_lowercase().contains(&needle)
                        || a.bundle_id.to_ascii_lowercase().contains(&needle)
                        || a.id.to_ascii_lowercase().contains(&needle)
                });
            }
        }
        let total = apps.len();
        let limit = req.limit.clamp(1, 1000);
        apps.truncate(limit);

        Ok(json!({
            "total": total,
            "returned": apps.len(),
            "apps": apps,
        }))
    }

    fn resolve_target_app(&self, target: &str) -> Result<InstalledApp, AppError> {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return Err(AppError::new(
                "INVALID_ARGUMENT",
                "target must not be empty",
                "Pass an installed app ID, exact app name, or an existing filesystem path.",
            ));
        }

        let candidate_path = Path::new(trimmed);
        if candidate_path.exists() || fs::symlink_metadata(candidate_path).is_ok() {
            return Ok(build_force_target_from_path(candidate_path));
        }

        let apps = discover_all_apps_with_cache(
            &self.storage.traces_dir(),
            Some(&self.storage.size_cache_file()),
        );
        if let Some(found) = apps
            .iter()
            .find(|a| a.id.eq_ignore_ascii_case(trimmed) || a.name.eq_ignore_ascii_case(trimmed))
        {
            return Ok(found.clone());
        }

        Err(AppError::new(
            "NOT_FOUND",
            format!("target '{}' was not found as a path or installed app", trimmed),
            "Run `unbind apps list --json` to inspect valid app IDs or pass an existing path.",
        ))
    }

    /// Scan leftovers for a target path or discovered application (read-only).
    pub fn scan_leftovers(&self, req: &ScanLeftoversArgs) -> AppResult {
        let app = self.resolve_target_app(&req.target)?;
        let trace = app
            .tracked_trace_id
            .as_deref()
            .and_then(|tid| load_trace_by_id(&self.storage.traces_dir(), tid));
        let items = scan_leftovers(&app, trace.as_ref());
        let total_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();
        Ok(json!({
            "targetId": app.id,
            "targetName": app.name,
            "targetPath": app.install_location,
            "count": items.len(),
            "totalBytes": total_bytes,
            "items": items,
        }))
    }

    /// Read Unbind's persistent operation history (`operations.jsonl`).
    pub fn list_history(&self, req: &HistoryArgs) -> AppResult {
        let limit = req.lines.clamp(1, 500);
        let entries = self.storage.read_logs(limit);
        Ok(json!({
            "count": entries.len(),
            "entries": entries,
        }))
    }

    /// List registry / plist backup files stored inside the active profile.
    pub fn list_backups(&self) -> AppResult {
        let backups = list_backups(&self.storage.backups_dir());
        Ok(json!({
            "count": backups.len(),
            "backups": backups,
        }))
    }

    /// Scan developer caches (read-only).
    pub fn scan_dev_caches(&self, req: &ScanDevCacheArgs) -> AppResult {
        let cancel = AtomicBool::new(false);
        let roots = if !req.workspace_roots.is_empty() {
            req.workspace_roots.clone()
        } else {
            self.storage.load_settings().dev_workspace_roots
        };

        if req.skip_global {
            let items = scan_workspace_artifacts(&roots, &cancel, |_| {});
            let total_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();
            return Ok(json!({
                "items": items,
                "totalBytes": total_bytes,
                "workspaceBytes": total_bytes,
                "scannedAt": Utc::now().to_rfc3339(),
                "cancelled": false,
            }));
        }

        let res = scan_dev_caches(!roots.is_empty(), &roots, &cancel, |_| {});
        serde_json::to_value(res).map_err(|e| {
            AppError::new(
                "INTERNAL",
                e.to_string(),
                "Collect diagnostics with `unbind debug-bundle`.",
            )
        })
    }

    /// Update profile settings (supports `dry_run` preview and writes audit log on real write).
    pub fn update_settings(&self, req: &UpdateSettingsArgs, source: MutationSource) -> AppResult {
        let mut settings = self
            .storage
            .load_settings_checked()
            .map_err(map_core_error)?;
        let mut changes = Vec::new();

        if let Some(ref theme) = req.theme {
            let t = theme.trim();
            if !matches!(t, "system" | "light" | "dark") {
                return Err(AppError::new(
                    "INVALID_ARGUMENT",
                    format!("invalid theme '{}'", t),
                    "Use one of: system, light, dark.",
                ));
            }
            settings.theme = t.to_string();
            changes.push("theme");
        }

        if let Some(ref lang) = req.language {
            let l = lang.trim();
            if !matches!(l, "auto" | "en" | "zh-CN") {
                return Err(AppError::new(
                    "INVALID_ARGUMENT",
                    format!("invalid language '{}'", l),
                    "Use one of: auto, en, zh-CN.",
                ));
            }
            settings.language = l.to_string();
            changes.push("language");
        }

        if let Some(v) = req.auto_check_updates {
            settings.auto_check_updates = v;
            changes.push("autoCheckUpdates");
        }
        if let Some(v) = req.close_to_tray {
            settings.close_to_tray = v;
            changes.push("closeToTray");
        }
        if let Some(v) = req.use_recycle_bin {
            settings.use_recycle_bin = v;
            changes.push("useRecycleBin");
        }

        if changes.is_empty() {
            return Err(AppError::new(
                "INVALID_ARGUMENT",
                "no setting fields were specified to update",
                "Specify at least one option such as --theme, --language, --close-to-tray, or --use-recycle-bin.",
            ));
        }

        if req.dry_run {
            return Ok(json!({
                "dryRun": true,
                "changes": changes,
                "preview": redacted_settings_summary(&settings, false),
            }));
        }

        let saved = self
            .storage
            .save_settings(&settings)
            .map_err(map_core_error)?;
        let _ = self.storage.append_log(
            "update_settings",
            "settings.json",
            &format!("Updated {}", changes.join(", ")),
            true,
        );
        tracing::info!(
            target: "audit",
            source = source.as_str(),
            action = "update_settings",
            object_id = "settings.json",
            changes = %changes.join(","),
            "settings updated"
        );

        Ok(json!({
            "updated": true,
            "changes": changes,
            "config": redacted_settings_summary(&saved, false),
        }))
    }

    /// Destructive uninstall/removal of a target path or app leftover set.
    /// Supports `dry_run` preview and REQUIRES explicit `confirm = true` when not in `dry_run`.
    pub fn uninstall_target(
        &self,
        req: &UninstallTargetArgs,
        source: MutationSource,
    ) -> AppResult {
        let app = self.resolve_target_app(&req.target)?;
        let loc_path = Path::new(&app.install_location);
        if !app.install_location.is_empty() && is_protected_path(loc_path) {
            return Err(AppError::new(
                "SAFETY_BLOCKED",
                format!("protected OS path cannot be removed: {}", app.install_location),
                "Only non-system application targets may be removed.",
            ));
        }
        if let Ok(meta) = fs::symlink_metadata(loc_path) {
            if meta.file_type().is_symlink() {
                return Err(AppError::new(
                    "SAFETY_BLOCKED",
                    format!("refusing to remove symlink target: {}", app.install_location),
                    "Resolve or inspect the symlink target manually before removal.",
                ));
            }
        }

        let explicit_path = Path::new(req.target.trim());
        let is_explicit_non_exec_file = explicit_path.is_file()
            && !matches!(
                explicit_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .as_deref(),
                Some("exe" | "msi" | "lnk" | "app")
            );

        // Do not expand a plain non-executable file target into its enclosing parent directory
        // (which on Windows would mark the entire parent folder for removal).
        let mut items: Vec<LeftoverItem> = if is_explicit_non_exec_file {
            Vec::new()
        } else {
            let trace = app
                .tracked_trace_id
                .as_deref()
                .and_then(|tid| load_trace_by_id(&self.storage.traces_dir(), tid));
            scan_leftovers(&app, trace.as_ref())
                .into_iter()
                .filter(|i| i.confidence != ConfidenceLevel::Protected)
                .collect()
        };

        // Ensure an explicit existing filesystem fixture target is included in removal preview/plan.
        if explicit_path.exists() && !is_protected_path(explicit_path) {
            let target_str = explicit_path.to_string_lossy().to_string();
            let canon_target = fs::canonicalize(explicit_path).ok();
            let already_present = items.iter().any(|i| {
                if i.path.eq_ignore_ascii_case(&target_str) {
                    return true;
                }
                if let (Some(ct), Ok(ci)) = (&canon_target, fs::canonicalize(&i.path)) {
                    return ct == &ci || ct.starts_with(&ci);
                }
                false
            });
            if !already_present {
                let is_dir = explicit_path.is_dir();
                let size_bytes = if is_dir {
                    0
                } else {
                    fs::metadata(explicit_path).map(|m| m.len()).unwrap_or(0)
                };
                items.push(LeftoverItem {
                    id: format!("target:{}", target_str),
                    kind: if is_dir {
                        LeftoverKind::Directory
                    } else {
                        LeftoverKind::File
                    },
                    path: target_str,
                    value_name: None,
                    size_bytes,
                    confidence: ConfidenceLevel::High,
                    reason: "Explicit uninstall target".to_string(),
                    reason_code: "forceTarget".to_string(),
                    reason_param: None,
                    selected_by_default: true,
                    requires_elevation: false,
                    provenance: None,
                    reg_action: None,
                    previous_reg_value: None,
                });
            }
        }

        let would_free_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();

        if req.dry_run {
            return Ok(json!({
                "dryRun": true,
                "targetId": app.id,
                "targetName": app.name,
                "targetPath": app.install_location,
                "permanent": req.permanent,
                "wouldRemoveCount": items.len(),
                "wouldFreeBytes": would_free_bytes,
                "items": items,
            }));
        }

        if !req.confirm {
            return Err(AppError::new(
                "CONFIRMATION_REQUIRED",
                format!(
                    "destructive uninstall of '{}' ({} item(s)) requires explicit confirmation",
                    app.name,
                    items.len()
                ),
                "Preview with dry_run=true first, then re-run with --confirm (CLI) or confirm: true (MCP).",
            ));
        }

        let options = CleanupOptions {
            use_recycle_bin: !req.permanent,
            backup_registry: true,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };
        let report = execute_cleanup(&app.name, &items, &options, &self.storage.backups_dir())
            .map_err(map_core_error)?;

        let summary = format!(
            "Removed {} item(s) ({} failed, freed {} bytes)",
            report.succeeded, report.failed, report.freed_bytes
        );
        let _ = self.storage.append_log(
            "uninstall_target",
            &app.name,
            &summary,
            report.failed == 0,
        );
        tracing::info!(
            target: "audit",
            source = source.as_str(),
            action = "uninstall_target",
            object_id = %app.id,
            succeeded = report.succeeded,
            failed = report.failed,
            freed_bytes = report.freed_bytes,
            permanent = req.permanent,
            "executed target removal"
        );

        Ok(json!({
            "dryRun": false,
            "targetId": app.id,
            "targetName": app.name,
            "permanent": req.permanent,
            "report": report,
        }))
    }

    /// Destructive removal of explicit leftover filesystem paths.
    /// Supports `dry_run` preview and REQUIRES explicit `confirm = true` when not in `dry_run`.
    pub fn clean_paths(&self, req: &CleanPathsArgs, source: MutationSource) -> AppResult {
        if req.paths.is_empty() {
            return Err(AppError::new(
                "INVALID_ARGUMENT",
                "at least one path is required",
                "Pass one or more filesystem paths via --path <PATH> (CLI) or paths: [...] (MCP).",
            ));
        }

        let mut seen = HashSet::new();
        let mut items = Vec::with_capacity(req.paths.len());
        for raw in &req.paths {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(AppError::new(
                    "INVALID_ARGUMENT",
                    "empty path supplied",
                    "Provide valid non-empty filesystem paths.",
                ));
            }
            let p = Path::new(trimmed);
            if is_protected_path(p) {
                return Err(AppError::new(
                    "SAFETY_BLOCKED",
                    format!("protected OS path blocked: {}", trimmed),
                    "Remove only application leftover paths outside protected OS directories.",
                ));
            }
            let meta = fs::symlink_metadata(p).map_err(|_| {
                AppError::new(
                    "NOT_FOUND",
                    format!("path does not exist: {}", trimmed),
                    "Verify the path exists before calling clean_paths.",
                )
            })?;
            if meta.file_type().is_symlink() {
                return Err(AppError::new(
                    "SAFETY_BLOCKED",
                    format!("symlink path blocked: {}", trimmed),
                    "Symlinks are never followed or deleted by clean_paths.",
                ));
            }
            let key = trimmed.to_ascii_lowercase();
            if !seen.insert(key) {
                continue;
            }
            let is_dir = meta.is_dir();
            items.push(LeftoverItem {
                id: format!("path:{}", trimmed),
                kind: if is_dir {
                    LeftoverKind::Directory
                } else {
                    LeftoverKind::File
                },
                path: trimmed.to_string(),
                value_name: None,
                size_bytes: if is_dir { 0 } else { meta.len() },
                confidence: ConfidenceLevel::High,
                reason: "Explicit cleanup path".to_string(),
                reason_code: "explicitPath".to_string(),
                reason_param: None,
                selected_by_default: true,
                requires_elevation: false,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            });
        }

        let would_free_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();
        if req.dry_run {
            return Ok(json!({
                "dryRun": true,
                "permanent": req.permanent,
                "wouldRemoveCount": items.len(),
                "wouldFreeBytes": would_free_bytes,
                "items": items,
            }));
        }

        if !req.confirm {
            return Err(AppError::new(
                "CONFIRMATION_REQUIRED",
                format!(
                    "destructive removal of {} path(s) requires explicit confirmation",
                    items.len()
                ),
                "Preview with dry_run=true first, then re-run with --confirm (CLI) or confirm: true (MCP).",
            ));
        }

        let options = CleanupOptions {
            use_recycle_bin: !req.permanent,
            backup_registry: false,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };
        let report = execute_cleanup("explicit-paths", &items, &options, &self.storage.backups_dir())
            .map_err(map_core_error)?;

        let summary = format!(
            "Cleaned {} path(s) ({} failed, freed {} bytes)",
            report.succeeded, report.failed, report.freed_bytes
        );
        let _ = self.storage.append_log(
            "clean_paths",
            "explicit-paths",
            &summary,
            report.failed == 0,
        );
        tracing::info!(
            target: "audit",
            source = source.as_str(),
            action = "clean_paths",
            object_id = "explicit-paths",
            succeeded = report.succeeded,
            failed = report.failed,
            freed_bytes = report.freed_bytes,
            permanent = req.permanent,
            "cleaned explicit paths"
        );

        Ok(json!({
            "dryRun": false,
            "permanent": req.permanent,
            "report": report,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_redaction_masks_tokens_and_private_keys() {
        let fake_gh = format!("{}{}", "ghp_", "1234567890abcdefghij");
        let s = format!("Bearer secret123 token=abc999 {}", fake_gh);
        let redacted = redact_sensitive_text(&s, false);
        assert!(!redacted.contains("secret123"));
        assert!(!redacted.contains("abc999"));
        assert!(!redacted.contains("1234567890"));
        assert!(redacted.contains("[REDACTED]"));

        let pem = format!(
            "-----{} {}-----\nabc\n-----{} {}-----",
            "BEGIN", "PRIVATE KEY", "END", "PRIVATE KEY"
        );
        assert_eq!(redact_sensitive_text(&pem, false), "[REDACTED_PRIVATE_KEY]");
    }

    #[test]
    fn test_agent_core_doctor_status_and_destructive_guards() {
        let profile = tempdir().unwrap();
        let fixture_dir = tempdir().unwrap();
        let target_file = fixture_dir.path().join("mock-leftover.tmp");
        fs::write(&target_file, b"fixture-data").unwrap();

        let core = AgentCore::open(Some(profile.path())).unwrap();
        let doc = core.doctor().unwrap();
        assert_eq!(doc["healthy"], true);

        let st = core.status().unwrap();
        assert_eq!(st["customProfile"], true);
        assert_eq!(st["runtime"]["guiRunning"], false);

        // dry_run previews without deleting.
        let dry = core
            .uninstall_target(
                &UninstallTargetArgs {
                    target: target_file.to_string_lossy().to_string(),
                    dry_run: true,
                    confirm: false,
                    permanent: true,
                },
                MutationSource::Cli,
            )
            .unwrap();
        assert_eq!(dry["dryRun"], true);
        assert!(target_file.exists());

        // Without confirm, destructive call MUST return CONFIRMATION_REQUIRED and keep file intact.
        let err = core
            .uninstall_target(
                &UninstallTargetArgs {
                    target: target_file.to_string_lossy().to_string(),
                    dry_run: false,
                    confirm: false,
                    permanent: true,
                },
                MutationSource::Cli,
            )
            .unwrap_err();
        assert_eq!(err.code, "CONFIRMATION_REQUIRED");
        assert!(target_file.exists());

        // With confirm: true, isolated fixture file is removed cleanly.
        let removed = core
            .uninstall_target(
                &UninstallTargetArgs {
                    target: target_file.to_string_lossy().to_string(),
                    dry_run: false,
                    confirm: true,
                    permanent: true,
                },
                MutationSource::Cli,
            )
            .unwrap();
        assert_eq!(removed["report"]["succeeded"], 1);
        assert!(!target_file.exists());
    }
}
