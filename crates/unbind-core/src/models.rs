use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("Windows API error: {0}")]
    WinApi(String),
    #[error("Safety guardrail blocked operation: {0}")]
    SafetyBlocked(String),
    #[error("Recycle Bin deletion failed (original preserved): {0}")]
    RecycleBinFailed(String),
    #[error("Elevation required for operation: {0}")]
    ElevationRequired(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("IPC error: {0}")]
    Ipc(String),
}

pub type CoreResult<T> = Result<T, CoreError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlatformKind {
    #[default]
    Windows,
    Macos,
    Linux,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapabilities {
    pub has_registry: bool,
    pub has_restore_points: bool,
    pub has_etw_tracker: bool,
    pub has_shell_integration: bool,
    pub has_portable_mode: bool,
    pub has_separate_store_tab: bool,
    pub package_manager_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppKind {
    Win32,
    Msi,
    StoreApp,
    MacApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallScope {
    Machine,
    User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Arch {
    X64,
    X86,
    Arm64,
    Universal,
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PackageManagerKind {
    #[default]
    None,
    Winget,
    Scoop,
    Chocolatey,
    Homebrew,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    /// Normalized YYYY-MM-DD when parseable, otherwise raw or empty.
    pub install_date: String,
    /// Estimated or measured size in kilobytes (0 if unknown).
    pub estimated_size_kb: u64,
    pub install_location: String,
    pub uninstall_string: String,
    pub quiet_uninstall_string: String,
    pub display_icon: String,
    pub url_info_about: String,
    pub registry_key: String,
    pub registry_hive: String,
    pub registry_view: String,
    pub product_code: String,
    pub package_full_name: String,
    pub package_family_name: String,
    pub kind: AppKind,
    pub scope: InstallScope,
    pub arch: Arch,
    pub is_system_component: bool,
    pub is_windows_update: bool,
    pub is_valid_entry: bool,
    pub has_uninstaller: bool,
    pub tracked_trace_id: Option<String>,
    #[serde(default)]
    pub package_manager: PackageManagerKind,
    #[serde(default)]
    pub size_measured: bool,
    #[serde(default)]
    pub bundle_id: String,
    #[serde(default)]
    pub cask_token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeftoverKind {
    RegistryKey,
    RegistryValue,
    Directory,
    File,
    Shortcut,
    ScheduledTask,
    Service,
    LaunchAgent,
    LaunchDaemon,
    PreferencePlist,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConfidenceLevel {
    High,
    Medium,
    Protected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegistryCleanupAction {
    #[default]
    Delete,
    RestorePreviousValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedRegValueData {
    /// Win32 REG_* numeric value type (e.g. 1=REG_SZ, 4=REG_DWORD, 11=REG_QWORD).
    pub value_type: u32,
    /// Lossless base64-encoded raw registry value bytes.
    pub data_base64: String,
    /// Short human-readable preview of the previous value for review UI.
    #[serde(default)]
    pub display_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverItem {
    pub id: String,
    pub kind: LeftoverKind,
    /// Full filesystem path or full registry key path (e.g. HKCU\Software\App).
    pub path: String,
    /// Present when kind == RegistryValue.
    pub value_name: Option<String>,
    pub size_bytes: u64,
    pub confidence: ConfidenceLevel,
    pub reason: String,
    #[serde(default)]
    pub reason_code: String,
    #[serde(default)]
    pub reason_param: Option<String>,
    pub selected_by_default: bool,
    pub requires_elevation: bool,
    #[serde(default)]
    pub provenance: Option<TrackProvenance>,
    #[serde(default)]
    pub reg_action: Option<RegistryCleanupAction>,
    #[serde(default)]
    pub previous_reg_value: Option<CapturedRegValueData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupOptions {
    pub use_recycle_bin: bool,
    pub backup_registry: bool,
    pub create_restore_point: bool,
    pub schedule_reboot_on_lock: bool,
    pub terminate_locking_processes: bool,
}

impl Default for CleanupOptions {
    fn default() -> Self {
        Self {
            use_recycle_bin: true,
            backup_registry: true,
            create_restore_point: false,
            schedule_reboot_on_lock: true,
            terminate_locking_processes: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegistryBackupIssueKind {
    InvalidPath,
    KeyOpenFailed,
    DepthLimitExceeded,
    SubkeyEnumFailed,
    ValueEnumFailed,
    ValueReadFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryBackupIssue {
    pub key_path: String,
    pub kind: RegistryBackupIssueKind,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryBackupItemStatus {
    pub item_id: String,
    pub path: String,
    pub value_name: Option<String>,
    pub complete: bool,
    pub not_found: bool,
    pub issues: Vec<RegistryBackupIssue>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryBackupExportResult {
    pub backup_path: Option<std::path::PathBuf>,
    pub complete: bool,
    pub items: Vec<RegistryBackupItemStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupItemResult {
    pub item_id: String,
    pub path: String,
    pub success: bool,
    pub scheduled_for_reboot: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub recycle_bin_failed: bool,
    #[serde(default)]
    pub backup_incomplete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupReport {
    pub succeeded: usize,
    pub failed: usize,
    pub scheduled_for_reboot: usize,
    pub freed_bytes: u64,
    pub reg_backup_path: Option<String>,
    pub restore_point_created: bool,
    pub details: Vec<CleanupItemResult>,
    #[serde(default)]
    pub incomplete_registry_backups: Vec<RegistryBackupItemStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UninstallOutcome {
    Succeeded,
    RebootRequired,
    Cancelled,
    Failed,
    StillRunning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallExecutionResult {
    pub launched: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub outcome: UninstallOutcome,
    pub can_scan_leftovers: bool,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UninstallWaitPhase {
    RunningRoot,
    WaitingChildren,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedJobProcess {
    pub pid: u32,
    pub name: String,
    pub is_bystander: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallSessionSnapshot {
    pub session_id: String,
    pub phase: UninstallWaitPhase,
    pub elapsed_secs: u64,
    pub root_pid: Option<u32>,
    pub root_exited: bool,
    pub root_exit_code: Option<i32>,
    #[serde(default)]
    pub active_processes: Vec<TrackedJobProcess>,
    #[serde(default)]
    pub ignored_bystanders: Vec<TrackedJobProcess>,
    pub detached: bool,
    pub result: Option<UninstallExecutionResult>,
    #[serde(default)]
    pub error: Option<String>,
}

impl UninstallExecutionResult {
    pub fn is_success(&self) -> bool {
        matches!(
            self.outcome,
            UninstallOutcome::Succeeded | UninstallOutcome::RebootRequired
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockingProcessInfo {
    pub pid: u32,
    pub name: String,
    pub service_short_name: String,
    pub app_type: String,
    pub restartable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningProcessInfo {
    pub pid: u32,
    pub name: String,
    pub exe_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StartupSource {
    RegistryCurrentUserRun,
    RegistryCurrentUserRunOnce,
    RegistryLocalMachineRun,
    RegistryLocalMachineWow64Run,
    StartupFolderUser,
    StartupFolderCommon,
    ScheduledTask,
    MacLaunchAgentUser,
    MacLaunchAgentGlobal,
    MacLaunchDaemon,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupItem {
    pub id: String,
    pub name: String,
    pub command: String,
    pub executable_path: String,
    pub publisher: String,
    pub source: StartupSource,
    pub location: String,
    pub enabled: bool,
    pub is_valid_target: bool,
    pub requires_elevation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackMode {
    #[default]
    HybridSnapshot,
    EtwRealtime,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EtwSessionStats {
    pub session_id: String,
    pub etw_active: bool,
    pub tracked_pid_count: usize,
    pub captured_file_count: usize,
    pub captured_reg_count: usize,
    pub total_events: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EtwCaptureResult {
    pub added_files: Vec<String>,
    pub added_dirs: Vec<String>,
    pub added_registry_keys: Vec<String>,
    pub added_registry_values: Vec<TrackedRegValue>,
    pub tracked_pids: Vec<u32>,
    pub total_events: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackProvenance {
    /// Confirmed written/created by the monitored installer PID tree (ETW).
    EtwProcessTree,
    /// Detected only via before/after snapshot diff (unconfirmed process attribution).
    #[default]
    SnapshotDiff,
    /// Confirmed by both ETW installer process tree and before/after snapshot diff.
    Both,
}

impl TrackProvenance {
    pub fn is_confirmed_installer_attributed(self) -> bool {
        matches!(self, Self::EtwProcessTree | Self::Both)
    }

    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Both, _) | (_, Self::Both) => Self::Both,
            (Self::EtwProcessTree, Self::SnapshotDiff)
            | (Self::SnapshotDiff, Self::EtwProcessTree) => Self::Both,
            (a, _) => a,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedPathEntry {
    pub path: String,
    #[serde(default)]
    pub provenance: TrackProvenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegValueChangeKind {
    /// Confirmed newly created during installation.
    Created,
    /// Pre-existing registry value updated during installation (previous value preserved).
    Modified,
    /// Written during installation inside a pre-existing key without a pre-install value baseline.
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallTrace {
    pub id: String,
    pub app_name: String,
    pub installer_path: String,
    pub started_at: String,
    pub completed_at: String,
    pub added_dirs: Vec<String>,
    pub added_files: Vec<String>,
    pub added_registry_keys: Vec<String>,
    pub added_registry_values: Vec<TrackedRegValue>,
    #[serde(default)]
    pub added_services: Vec<String>,
    #[serde(default)]
    pub added_scheduled_tasks: Vec<String>,
    #[serde(default)]
    pub dir_entries: Vec<TrackedPathEntry>,
    #[serde(default)]
    pub file_entries: Vec<TrackedPathEntry>,
    #[serde(default)]
    pub registry_key_entries: Vec<TrackedPathEntry>,
    #[serde(default)]
    pub service_entries: Vec<TrackedPathEntry>,
    #[serde(default)]
    pub scheduled_task_entries: Vec<TrackedPathEntry>,
    #[serde(default)]
    pub watched_roots: Vec<String>,
    pub total_size_bytes: u64,
    #[serde(default)]
    pub track_mode: TrackMode,
    #[serde(default)]
    pub etw_event_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedRegValue {
    pub key_path: String,
    pub value_name: String,
    #[serde(default)]
    pub provenance: TrackProvenance,
    #[serde(default)]
    pub change_kind: RegValueChangeKind,
    #[serde(default)]
    pub previous_value: Option<CapturedRegValueData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveTrackSession {
    pub session_id: String,
    pub app_name: String,
    pub installer_path: String,
    pub started_at: String,
    pub baseline_dir_count: usize,
    pub baseline_file_count: usize,
    pub baseline_reg_count: usize,
    #[serde(default)]
    pub watched_roots: Vec<String>,
    #[serde(default)]
    pub installer_pid: Option<u32>,
    #[serde(default)]
    pub installer_exited: bool,
    #[serde(default)]
    pub track_mode: TrackMode,
    #[serde(default)]
    pub etw_active: bool,
    #[serde(default)]
    pub tracked_pid_count: usize,
    #[serde(default)]
    pub captured_file_count: usize,
    #[serde(default)]
    pub captured_reg_count: usize,
    #[serde(default)]
    pub pending_save: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableApp {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub exe_path: String,
    pub install_dir: String,
    pub root_dir: String,
    pub size_bytes: u64,
    pub last_modified: String,
    pub is_single_file: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShortcutLocation {
    Desktop,
    StartMenu,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WingetUpdateInfo {
    pub name: String,
    pub package_id: String,
    pub current_version: String,
    pub available_version: String,
    pub source: String,
    pub matched_app_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WingetCheckResult {
    pub available: bool,
    pub winget_version: String,
    pub updates: Vec<WingetUpdateInfo>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WingetUpgradeResult {
    pub package_id: String,
    pub app_name: String,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupEntry {
    pub id: String,
    pub filename: String,
    pub path: String,
    pub created_at: String,
    pub size_bytes: u64,
    pub app_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationLogEntry {
    pub timestamp: String,
    pub action: String,
    pub target: String,
    pub summary: String,
    pub success: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBounds {
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub maximized: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub portable_mode: bool,
    pub data_dir: String,
    pub use_recycle_bin: bool,
    pub auto_backup_registry: bool,
    pub create_restore_point: bool,
    pub show_system_components: bool,
    pub show_windows_updates: bool,
    pub language: String,
    pub theme: String,
    #[serde(default)]
    pub custom_track_roots: Vec<String>,
    #[serde(default)]
    pub portable_app_roots: Vec<String>,
    #[serde(default)]
    pub default_track_mode: TrackMode,
    #[serde(default)]
    pub close_to_tray: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub window_bounds: Option<WindowBounds>,
    #[serde(default)]
    pub dev_workspace_roots: Vec<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            portable_mode: false,
            data_dir: String::new(),
            use_recycle_bin: true,
            auto_backup_registry: true,
            create_restore_point: false,
            show_system_components: false,
            show_windows_updates: false,
            language: "auto".to_string(),
            theme: "system".to_string(),
            custom_track_roots: Vec::new(),
            portable_app_roots: Vec::new(),
            default_track_mode: TrackMode::HybridSnapshot,
            close_to_tray: false,
            auto_check_updates: true,
            window_bounds: None,
            dev_workspace_roots: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemStatus {
    pub is_elevated: bool,
    pub worker_connected: bool,
    pub portable_mode: bool,
    pub data_dir: String,
    pub windows_version: String,
    pub app_version: String,
    #[serde(default)]
    pub platform: PlatformKind,
    #[serde(default)]
    pub os_version: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub capabilities: PlatformCapabilities,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    #[serde(default)]
    pub latest_tag: String,
    pub has_update: bool,
    #[serde(default)]
    pub no_release_yet: bool,
    #[serde(default = "default_true")]
    pub in_app_update_supported: bool,
    #[serde(default)]
    pub in_app_update_blocked_reason: Option<String>,
    pub release_url: String,
    pub published_at: String,
    pub notes_preview: String,
    #[serde(default)]
    pub exe_asset_name: Option<String>,
    #[serde(default)]
    pub exe_asset_url: Option<String>,
    #[serde(default)]
    pub exe_asset_size: Option<u64>,
    #[serde(default)]
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateStage {
    #[default]
    Idle,
    Downloading,
    Verifying,
    Ready,
    Installing,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedUpdateInfo {
    pub version: String,
    pub tag: String,
    pub asset_name: String,
    pub sha256: String,
    pub file_size: u64,
    pub staged_exe_path: String,
    pub staging_dir: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    pub stage: UpdateStage,
    pub version: String,
    pub tag: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: f32,
    pub error: Option<String>,
    pub staged: Option<StagedUpdateInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStateSnapshot {
    pub latest_check: Option<UpdateCheckResult>,
    pub progress: UpdateProgressEvent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingUpdateOutcome {
    pub success: bool,
    pub from_version: String,
    pub to_version: String,
    pub error: Option<String>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellIntegrationStatus {
    pub force_remove_enabled: bool,
    pub track_install_enabled: bool,
    pub registered_exe: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportFormat {
    Html,
    Csv,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DevCacheCategory {
    AppleXcode,
    PackageManagers,
    IdeAndEditors,
    ContainersAndAi,
    WorkspaceArtifacts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DevCacheSource {
    Global,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DevCacheSafety {
    Safe,
    Review,
    Advisory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCacheChild {
    pub id: String,
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub last_modified_days: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCacheItem {
    pub id: String,
    pub name: String,
    pub ecosystem: String,
    pub category: DevCacheCategory,
    pub source: DevCacheSource,
    pub safety: DevCacheSafety,
    pub path: String,
    pub project_root: Option<String>,
    pub project_name: Option<String>,
    pub artifact_kind: Option<String>,
    pub size_bytes: u64,
    pub item_count: u64,
    pub last_modified_days: Option<u32>,
    pub is_active_project: bool,
    pub description_code: String,
    pub advisory_command: Option<String>,
    #[serde(default)]
    pub children: Vec<DevCacheChild>,
    pub selected_by_default: bool,
    pub requires_elevation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCacheScanProgress {
    pub phase: String,
    pub scanned_count: usize,
    pub total_reclaimable_bytes: u64,
    pub current_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCacheScanResult {
    pub items: Vec<DevCacheItem>,
    pub total_bytes: u64,
    pub safe_bytes: u64,
    pub review_bytes: u64,
    pub workspace_bytes: u64,
    pub scanned_at: String,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCacheCleanTarget {
    pub id: String,
    pub path: String,
    pub size_bytes: u64,
    pub requires_elevation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCacheCleanOptions {
    pub use_recycle_bin: bool,
}

impl Default for DevCacheCleanOptions {
    fn default() -> Self {
        Self {
            use_recycle_bin: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCacheCleanItemResult {
    pub item_id: String,
    pub path: String,
    pub success: bool,
    pub freed_bytes: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCacheCleanReport {
    pub succeeded: usize,
    pub failed: usize,
    pub freed_bytes: u64,
    pub details: Vec<DevCacheCleanItemResult>,
}

pub const BASELINE_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineScanScope {
    pub include_win32: bool,
    pub include_msi: bool,
    pub include_store_apps: bool,
    #[serde(default = "default_true")]
    pub include_mac_apps: bool,
    pub include_system_components: bool,
    pub include_windows_updates: bool,
}

impl BaselineScanScope {
    pub fn full() -> Self {
        Self {
            include_win32: true,
            include_msi: true,
            include_store_apps: true,
            include_mac_apps: true,
            include_system_components: true,
            include_windows_updates: true,
        }
    }

    pub fn matches_app(&self, app: &InstalledApp) -> bool {
        let kind_ok = match app.kind {
            AppKind::Win32 => self.include_win32,
            AppKind::Msi => self.include_msi,
            AppKind::StoreApp => self.include_store_apps,
            AppKind::MacApp => self.include_mac_apps,
        };
        if !kind_ok {
            return false;
        }
        if app.is_system_component && !self.include_system_components {
            return false;
        }
        if app.is_windows_update && !self.include_windows_updates {
            return false;
        }
        true
    }

    pub fn matches_record(&self, rec: &BaselineAppRecord) -> bool {
        let kind_ok = match rec.kind {
            AppKind::Win32 => self.include_win32,
            AppKind::Msi => self.include_msi,
            AppKind::StoreApp => self.include_store_apps,
            AppKind::MacApp => self.include_mac_apps,
        };
        if !kind_ok {
            return false;
        }
        if rec.is_system_component && !self.include_system_components {
            return false;
        }
        if rec.is_windows_update && !self.include_windows_updates {
            return false;
        }
        true
    }
}

impl Default for BaselineScanScope {
    fn default() -> Self {
        Self::full()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineAppRecord {
    pub stable_key: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub kind: AppKind,
    pub scope: InstallScope,
    pub arch: Arch,
    #[serde(default)]
    pub install_date: String,
    #[serde(default)]
    pub estimated_size_kb: u64,
    #[serde(default)]
    pub install_location: String,
    #[serde(default)]
    pub registry_key: String,
    #[serde(default)]
    pub registry_hive: String,
    #[serde(default)]
    pub registry_view: String,
    #[serde(default)]
    pub product_code: String,
    #[serde(default)]
    pub package_family_name: String,
    #[serde(default)]
    pub package_full_name: String,
    #[serde(default)]
    pub bundle_id: String,
    #[serde(default)]
    pub is_system_component: bool,
    #[serde(default)]
    pub is_windows_update: bool,
    #[serde(default)]
    pub package_manager: PackageManagerKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryBaseline {
    pub format_version: u32,
    pub id: String,
    pub label: String,
    pub created_at: String,
    pub scan_scope: BaselineScanScope,
    pub app_count: usize,
    pub apps: Vec<BaselineAppRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineSummary {
    pub id: String,
    pub label: String,
    pub created_at: String,
    pub format_version: u32,
    pub scan_scope: BaselineScanScope,
    pub app_count: usize,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VersionChangeDirection {
    Upgraded,
    Downgraded,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineVersionChange {
    pub stable_key: String,
    pub previous_version: String,
    pub current_version: String,
    pub direction: VersionChangeDirection,
    pub before: BaselineAppRecord,
    pub after: BaselineAppRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineDiffReport {
    pub baseline_id: String,
    pub baseline_label: String,
    pub baseline_created_at: String,
    pub baseline_format_version: u32,
    pub compared_at: String,
    pub effective_scope: BaselineScanScope,
    pub baseline_scoped_count: usize,
    pub current_scoped_count: usize,
    pub added: Vec<BaselineAppRecord>,
    pub removed: Vec<BaselineAppRecord>,
    pub version_changed: Vec<BaselineVersionChange>,
    pub unchanged: Vec<BaselineAppRecord>,
    pub unchanged_count: usize,
    #[serde(default)]
    pub used_legacy_scope_override: bool,
    #[serde(default)]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum BaselineFileInspection {
    Ready {
        source_path: String,
        baseline: InventoryBaseline,
    },
    LegacyScopeRequired {
        source_path: String,
        app_count: usize,
        has_win32: bool,
        has_msi: bool,
        has_store_apps: bool,
        has_system_components: bool,
        has_windows_updates: bool,
        suggested_scope: BaselineScanScope,
        warning: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_platform_and_dev_cache_serde_camel_case() {
        let caps = PlatformCapabilities {
            has_registry: false,
            has_restore_points: false,
            has_etw_tracker: false,
            has_shell_integration: false,
            has_portable_mode: false,
            has_separate_store_tab: false,
            package_manager_name: "homebrew".to_string(),
        };
        let status = SystemStatus {
            is_elevated: false,
            worker_connected: false,
            portable_mode: false,
            data_dir: "/tmp/unbind".to_string(),
            windows_version: "macOS 15.0 (Apple Silicon)".to_string(),
            app_version: "0.6.0".to_string(),
            platform: PlatformKind::Macos,
            os_version: "macOS 15.0 (Apple Silicon)".to_string(),
            arch: "aarch64".to_string(),
            capabilities: caps,
        };
        let val = serde_json::to_value(&status).unwrap();
        assert_eq!(val["platform"], "macos");
        assert_eq!(val["osVersion"], "macOS 15.0 (Apple Silicon)");
        assert_eq!(val["arch"], "aarch64");
        assert_eq!(val["capabilities"]["hasRegistry"], false);
        assert_eq!(val["capabilities"]["hasRestorePoints"], false);
        assert_eq!(val["capabilities"]["hasEtwTracker"], false);
        assert_eq!(val["capabilities"]["hasShellIntegration"], false);
        assert_eq!(val["capabilities"]["hasPortableMode"], false);
        assert_eq!(val["capabilities"]["hasSeparateStoreTab"], false);
        assert_eq!(val["capabilities"]["packageManagerName"], "homebrew");

        assert_eq!(serde_json::to_value(AppKind::MacApp).unwrap(), "macApp");
        assert_eq!(serde_json::to_value(Arch::Universal).unwrap(), "universal");
        assert_eq!(
            serde_json::to_value(PackageManagerKind::Homebrew).unwrap(),
            "homebrew"
        );
        assert_eq!(
            serde_json::to_value(LeftoverKind::LaunchAgent).unwrap(),
            "launchAgent"
        );
        assert_eq!(
            serde_json::to_value(LeftoverKind::LaunchDaemon).unwrap(),
            "launchDaemon"
        );
        assert_eq!(
            serde_json::to_value(LeftoverKind::PreferencePlist).unwrap(),
            "preferencePlist"
        );
        assert_eq!(
            serde_json::to_value(StartupSource::MacLaunchAgentUser).unwrap(),
            "macLaunchAgentUser"
        );
        assert_eq!(
            serde_json::to_value(StartupSource::MacLaunchAgentGlobal).unwrap(),
            "macLaunchAgentGlobal"
        );
        assert_eq!(
            serde_json::to_value(StartupSource::MacLaunchDaemon).unwrap(),
            "macLaunchDaemon"
        );

        let item = DevCacheItem {
            id: "xcode-derived".to_string(),
            name: "Xcode DerivedData".to_string(),
            ecosystem: "xcode".to_string(),
            category: DevCacheCategory::AppleXcode,
            source: DevCacheSource::Global,
            safety: DevCacheSafety::Safe,
            path: "/Users/test/Library/Developer/Xcode/DerivedData".to_string(),
            project_root: None,
            project_name: None,
            artifact_kind: None,
            size_bytes: 1024,
            item_count: 10,
            last_modified_days: Some(3),
            is_active_project: false,
            description_code: "xcode_derived_data".to_string(),
            advisory_command: None,
            children: vec![DevCacheChild {
                id: "child-1".to_string(),
                name: "Demo-abc".to_string(),
                path: "/Users/test/Library/Developer/Xcode/DerivedData/Demo-abc".to_string(),
                size_bytes: 1024,
                last_modified_days: Some(3),
            }],
            selected_by_default: true,
            requires_elevation: false,
        };
        let item_val = serde_json::to_value(&item).unwrap();
        assert_eq!(item_val["category"], "appleXcode");
        assert_eq!(item_val["source"], "global");
        assert_eq!(item_val["safety"], "safe");
        assert_eq!(item_val["sizeBytes"], 1024);
        assert_eq!(item_val["itemCount"], 10);
        assert_eq!(item_val["lastModifiedDays"], 3);
        assert_eq!(item_val["isActiveProject"], false);
        assert_eq!(item_val["descriptionCode"], "xcode_derived_data");
        assert_eq!(item_val["selectedByDefault"], true);
        assert_eq!(item_val["requiresElevation"], false);
        assert_eq!(item_val["children"][0]["sizeBytes"], 1024);
    }
}
