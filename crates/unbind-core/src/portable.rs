#[cfg(windows)]
use crate::models::CoreError;
use crate::models::{AppSettings, CoreResult, OperationLogEntry};
use chrono::Utc;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PROFILE_ENV_VAR: &str = "UNBIND_PROFILE";

#[cfg(windows)]
const PORTABLE_MARKER: &str = "portable.json";
const SETTINGS_FILE: &str = "settings.json";
const MAX_OPERATION_LOG_BYTES: u64 = 5 * 1024 * 1024;
const MAX_OPERATION_LOG_TAIL_BYTES: u64 = 2 * 1024 * 1024;

#[cfg(windows)]
fn default_standard_data_dir() -> PathBuf {
    let local_app_data = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    local_app_data.join("Unbind")
}

#[cfg(target_os = "macos")]
fn default_standard_data_dir() -> PathBuf {
    let home = std::env::var("HOME")
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);
    match home {
        Some(h) => h.join("Library").join("Application Support").join("Unbind"),
        None => std::env::temp_dir().join("unbind-fallback"),
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn default_standard_data_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("unbind");
        }
    }
    let home = std::env::var("HOME")
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join(".local").join("share").join("unbind")
}

#[derive(Debug, Clone)]
pub struct AppStorage {
    pub portable_mode: bool,
    pub data_dir: PathBuf,
    pub custom_profile: bool,
}

impl AppStorage {
    /// Detect storage directory for the current platform:
    /// - If `UNBIND_PROFILE` is set and non-empty, isolate all state into that directory.
    /// - Windows: if `portable.json` sits next to the running executable, use `<exe_dir>/unbind-data`;
    ///   otherwise use `%LOCALAPPDATA%\Unbind`.
    /// - macOS: always use `$HOME/Library/Application Support/Unbind` with `portable_mode = false`
    ///   so the signed `.app` bundle is never mutated.
    pub fn detect() -> Self {
        if let Some(profile_dir) = std::env::var_os(PROFILE_ENV_VAR)
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
        {
            return Self::for_profile(profile_dir);
        }

        #[cfg(windows)]
        {
            if let Ok(exe_path) = std::env::current_exe() {
                if let Some(exe_dir) = exe_path.parent() {
                    let marker = exe_dir.join(PORTABLE_MARKER);
                    if marker.exists() {
                        let data_dir = exe_dir.join("unbind-data");
                        if let Err(err) = Self::ensure_dirs(&data_dir) {
                            tracing::warn!(
                                dir = %data_dir.display(),
                                error = %err,
                                "failed creating portable storage directories"
                            );
                        }
                        return Self {
                            portable_mode: true,
                            data_dir,
                            custom_profile: false,
                        };
                    }
                }
            }
        }

        let data_dir = default_standard_data_dir();
        if let Err(err) = Self::ensure_dirs(&data_dir) {
            tracing::warn!(
                dir = %data_dir.display(),
                error = %err,
                "failed creating standard storage directories"
            );
        }
        Self {
            portable_mode: false,
            data_dir,
            custom_profile: false,
        }
    }

    /// Open an explicit isolated `--profile` directory, returning any filesystem error.
    pub fn open_profile(profile_dir: &Path) -> CoreResult<Self> {
        Self::ensure_dirs(profile_dir)?;
        Ok(Self {
            portable_mode: false,
            data_dir: profile_dir.to_path_buf(),
            custom_profile: true,
        })
    }

    pub fn for_profile(profile_dir: PathBuf) -> Self {
        if let Err(err) = Self::ensure_dirs(&profile_dir) {
            tracing::warn!(
                dir = %profile_dir.display(),
                error = %err,
                "failed creating profile storage directories"
            );
        }
        Self {
            portable_mode: false,
            data_dir: profile_dir,
            custom_profile: true,
        }
    }

    pub fn for_dir(data_dir: PathBuf, portable_mode: bool) -> Self {
        #[cfg(target_os = "macos")]
        let effective_portable = {
            let _ = portable_mode;
            false
        };
        #[cfg(not(target_os = "macos"))]
        let effective_portable = portable_mode;
        if let Err(err) = Self::ensure_dirs(&data_dir) {
            tracing::warn!(
                dir = %data_dir.display(),
                error = %err,
                "failed creating storage directories"
            );
        }
        Self {
            portable_mode: effective_portable,
            data_dir,
            custom_profile: false,
        }
    }

    pub fn ensure_dirs(base: &Path) -> CoreResult<()> {
        fs::create_dir_all(base.join("backups"))?;
        fs::create_dir_all(base.join("baselines"))?;
        fs::create_dir_all(base.join("traces"))?;
        fs::create_dir_all(base.join("logs"))?;
        let run_dir = base.join("run");
        fs::create_dir_all(&run_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.data_dir.join("backups")
    }

    pub fn baselines_dir(&self) -> PathBuf {
        self.data_dir.join("baselines")
    }

    pub fn traces_dir(&self) -> PathBuf {
        self.data_dir.join("traces")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn run_dir(&self) -> PathBuf {
        self.data_dir.join("run")
    }

    pub fn logs_file(&self) -> PathBuf {
        self.logs_dir().join("operations.jsonl")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.data_dir.join(SETTINGS_FILE)
    }

    pub fn size_cache_file(&self) -> PathBuf {
        self.data_dir.join("size-cache.json")
    }

    pub fn clear_logs(&self) -> CoreResult<()> {
        let path = self.logs_file();
        if path.exists() {
            fs::write(&path, "")?;
        }
        Ok(())
    }

    /// Load settings strictly without swallowing I/O or JSON parse errors.
    /// Returns defaults only when `settings.json` does not exist yet.
    pub fn load_settings_checked(&self) -> CoreResult<AppSettings> {
        let path = self.settings_file();
        if !path.exists() {
            return Ok(AppSettings {
                portable_mode: self.portable_mode,
                data_dir: self.data_dir.to_string_lossy().to_string(),
                ..Default::default()
            });
        }
        let raw = fs::read_to_string(&path)?;
        let mut settings: AppSettings = serde_json::from_str(&raw)?;
        settings.portable_mode = self.portable_mode;
        settings.data_dir = self.data_dir.to_string_lossy().to_string();
        Ok(settings)
    }

    /// Load settings for UI startup; if `settings.json` is corrupt or unreadable, preserve the
    /// damaged file as `settings.json.corrupt.<ts>` and emit a structured warning before falling
    /// back to defaults so user configuration is never silently overwritten.
    pub fn load_settings(&self) -> AppSettings {
        match self.load_settings_checked() {
            Ok(settings) => settings,
            Err(err) => {
                let path = self.settings_file();
                let ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = self
                    .data_dir
                    .join(format!("{}.corrupt.{}", SETTINGS_FILE, ts));
                if path.exists() {
                    if let Err(copy_err) = fs::copy(&path, &backup) {
                        tracing::warn!(
                            path = %path.display(),
                            backup = %backup.display(),
                            error = %copy_err,
                            "failed backing up corrupt settings.json"
                        );
                    } else {
                        tracing::warn!(
                            path = %path.display(),
                            backup = %backup.display(),
                            error = %err,
                            "settings.json is corrupt; backed up before using defaults"
                        );
                    }
                } else {
                    tracing::warn!(
                        path = %path.display(),
                        error = %err,
                        "failed loading settings.json; using defaults"
                    );
                }
                AppSettings {
                    portable_mode: self.portable_mode,
                    data_dir: self.data_dir.to_string_lossy().to_string(),
                    ..Default::default()
                }
            }
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> CoreResult<AppSettings> {
        let target_storage = if self.custom_profile {
            // Isolated `--profile` runs always persist inside the profile dir without touching
            // `portable.json` next to the executable or the default OS profile.
            Self::open_profile(&self.data_dir)?
        } else {
            #[cfg(windows)]
            {
                // Toggle portable.json marker next to executable when requested, surfacing any I/O
                // errors instead of silently ignoring permission failures.
                let exe_dir = std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(Path::to_path_buf));

                if let Some(ref dir) = exe_dir {
                    let marker = dir.join(PORTABLE_MARKER);
                    if settings.portable_mode && !marker.exists() {
                        fs::write(&marker, "{\"portable\":true}\n")?;
                    } else if !settings.portable_mode && marker.exists() {
                        fs::remove_file(&marker)?;
                    }
                } else if settings.portable_mode {
                    return Err(CoreError::InvalidInput(
                        "Cannot determine executable directory for portable mode".to_string(),
                    ));
                }

                if settings.portable_mode {
                    if let Some(dir) = exe_dir {
                        Self::for_dir(dir.join("unbind-data"), true)
                    } else {
                        self.clone()
                    }
                } else {
                    Self::for_dir(default_standard_data_dir(), false)
                }
            }

            #[cfg(not(windows))]
            {
                // Never write portable.json inside a macOS .app bundle; always persist inside
                // this storage directory with portable_mode forced off.
                Self::for_dir(self.data_dir.clone(), false)
            }
        };

        Self::ensure_dirs(&target_storage.data_dir)?;

        let mut normalized = settings.clone();
        normalized.portable_mode = target_storage.portable_mode;
        normalized.data_dir = target_storage.data_dir.to_string_lossy().to_string();

        let json = serde_json::to_string_pretty(&normalized)?;
        fs::write(target_storage.settings_file(), json)?;
        Ok(normalized)
    }

    pub fn append_log(
        &self,
        action: &str,
        target: &str,
        summary: &str,
        success: bool,
    ) -> CoreResult<()> {
        Self::ensure_dirs(&self.data_dir)?;
        let log_path = self.logs_file();
        if let Ok(meta) = fs::metadata(&log_path) {
            if meta.len() >= MAX_OPERATION_LOG_BYTES {
                let rotated = self.logs_dir().join("operations.jsonl.1");
                let _ = fs::remove_file(&rotated);
                if let Err(err) = fs::rename(&log_path, &rotated) {
                    tracing::warn!(
                        path = %log_path.display(),
                        error = %err,
                        "failed rotating operations.jsonl"
                    );
                }
            }
        }

        let entry = OperationLogEntry {
            timestamp: Utc::now().to_rfc3339(),
            action: action.to_string(),
            target: target.to_string(),
            summary: summary.to_string(),
            success,
        };
        let mut line = serde_json::to_string(&entry)?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)?;
        file.write_all(line.as_bytes())?;
        Ok(())
    }

    pub fn read_logs(&self, limit: usize) -> Vec<OperationLogEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let Ok(mut file) = File::open(self.logs_file()) else {
            return Vec::new();
        };
        let Ok(meta) = file.metadata() else {
            return Vec::new();
        };
        let len = meta.len();
        let skip_first_partial = len > MAX_OPERATION_LOG_TAIL_BYTES;
        if skip_first_partial && file.seek(SeekFrom::End(-(MAX_OPERATION_LOG_TAIL_BYTES as i64))).is_err() {
            return Vec::new();
        }
        let mut buf = String::new();
        if file.read_to_string(&mut buf).is_err() {
            return Vec::new();
        }
        let slice = if skip_first_partial {
            buf.find('\n').map(|idx| &buf[idx + 1..]).unwrap_or("")
        } else {
            buf.as_str()
        };

        let mut items: Vec<OperationLogEntry> = slice
            .lines()
            .rev()
            .filter_map(|l| serde_json::from_str::<OperationLogEntry>(l).ok())
            .take(limit)
            .collect();
        items.shrink_to_fit();
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_storage_settings_and_logs() {
        let dir = tempdir().unwrap();
        let storage = AppStorage::for_dir(dir.path().to_path_buf(), true);
        let default_settings = storage.load_settings();
        #[cfg(windows)]
        assert!(default_settings.portable_mode);
        #[cfg(target_os = "macos")]
        assert!(!default_settings.portable_mode);
        assert!(default_settings.use_recycle_bin);

        storage
            .append_log("uninstall", "TestApp", "Removed 3 items", true)
            .unwrap();
        let logs = storage.read_logs(10);
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].target, "TestApp");
        assert!(logs[0].success);
    }

    #[test]
    fn test_corrupt_settings_backed_up_instead_of_silent_drop() {
        let dir = tempdir().unwrap();
        let storage = AppStorage::open_profile(dir.path()).unwrap();
        fs::write(storage.settings_file(), "{not-valid-json").unwrap();

        assert!(storage.load_settings_checked().is_err());

        let fallback = storage.load_settings();
        assert!(fallback.use_recycle_bin);

        let has_corrupt_backup = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.corrupt.")
            });
        assert!(
            has_corrupt_backup,
            "corrupt settings.json should be backed up to settings.json.corrupt.<ts>"
        );
    }

    #[test]
    fn test_open_profile_creates_private_run_dir_and_stays_isolated() {
        let dir = tempdir().unwrap();
        let storage = AppStorage::open_profile(dir.path()).unwrap();
        assert!(storage.custom_profile);
        assert!(!storage.portable_mode);
        assert!(storage.run_dir().is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(storage.run_dir()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }

        let mut settings = storage.load_settings();
        settings.theme = "dark".to_string();
        settings.portable_mode = true;
        let saved = storage.save_settings(&settings).unwrap();
        assert!(!saved.portable_mode);
        assert_eq!(PathBuf::from(&saved.data_dir), dir.path());
        assert_eq!(storage.load_settings_checked().unwrap().theme, "dark");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_storage_forces_non_portable_and_persists_workspace_roots() {
        let dir = tempdir().unwrap();
        let storage = AppStorage::for_dir(dir.path().to_path_buf(), true);
        assert!(!storage.portable_mode);

        let mut settings = storage.load_settings();
        settings.portable_mode = true;
        settings.dev_workspace_roots = vec!["/Users/test/Projects".to_string()];
        let saved = storage.save_settings(&settings).unwrap();
        assert!(!saved.portable_mode);
        assert_eq!(saved.dev_workspace_roots, vec!["/Users/test/Projects"]);

        let reloaded = storage.load_settings();
        assert!(!reloaded.portable_mode);
        assert_eq!(reloaded.dev_workspace_roots, vec!["/Users/test/Projects"]);

        let detected = default_standard_data_dir();
        assert!(detected
            .to_string_lossy()
            .ends_with("Library/Application Support/Unbind"));
    }
}
