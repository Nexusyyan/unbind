export type PlatformKind = "windows" | "macos" | "linux";

export interface PlatformCapabilities {
  hasRegistry: boolean;
  hasRestorePoints: boolean;
  hasEtwTracker: boolean;
  hasShellIntegration: boolean;
  hasPortableMode: boolean;
  hasSeparateStoreTab: boolean;
  packageManagerName: "winget" | "homebrew" | "";
}

export type AppKind = "win32" | "msi" | "storeApp" | "macApp";
export type InstallScope = "machine" | "user";
export type Arch = "x64" | "x86" | "arm64" | "universal" | "neutral";
export type PackageManagerKind = "none" | "winget" | "scoop" | "chocolatey" | "homebrew";

export interface InstalledApp {
  id: string;
  name: string;
  publisher: string;
  version: string;
  installDate: string;
  estimatedSizeKb: number;
  installLocation: string;
  uninstallString: string;
  quietUninstallString: string;
  displayIcon: string;
  urlInfoAbout: string;
  registryKey: string;
  registryHive: string;
  registryView: string;
  productCode: string;
  packageFullName: string;
  packageFamilyName: string;
  bundleId?: string;
  caskToken?: string;
  kind: AppKind;
  scope: InstallScope;
  arch: Arch;
  isSystemComponent: boolean;
  isWindowsUpdate: boolean;
  isValidEntry: boolean;
  hasUninstaller: boolean;
  trackedTraceId: string | null;
  packageManager?: PackageManagerKind;
  sizeMeasured?: boolean;
}

export type LeftoverKind =
  | "registryKey"
  | "registryValue"
  | "directory"
  | "file"
  | "shortcut"
  | "scheduledTask"
  | "service"
  | "launchAgent"
  | "launchDaemon"
  | "preferencePlist";

export type ConfidenceLevel = "high" | "medium" | "protected";

export type RegistryCleanupAction = "delete" | "restorePreviousValue";

export interface CapturedRegValueData {
  valueType: number;
  dataBase64: string;
  displayPreview?: string;
}

export interface LeftoverItem {
  id: string;
  kind: LeftoverKind;
  path: string;
  valueName: string | null;
  sizeBytes: number;
  confidence: ConfidenceLevel;
  reason: string;
  reasonCode?: string;
  reasonParam?: string | null;
  selectedByDefault: boolean;
  requiresElevation: boolean;
  provenance?: TrackProvenance | null;
  regAction?: RegistryCleanupAction | null;
  previousRegValue?: CapturedRegValueData | null;
}

export interface CleanupOptions {
  useRecycleBin: boolean;
  backupRegistry: boolean;
  createRestorePoint: boolean;
  scheduleRebootOnLock: boolean;
  terminateLockingProcesses: boolean;
}

export type RegistryBackupIssueKind =
  | "invalidPath"
  | "keyOpenFailed"
  | "depthLimitExceeded"
  | "subkeyEnumFailed"
  | "valueEnumFailed"
  | "valueReadFailed";

export interface RegistryBackupIssue {
  keyPath: string;
  kind: RegistryBackupIssueKind;
  detail: string;
}

export interface RegistryBackupItemStatus {
  itemId: string;
  path: string;
  valueName: string | null;
  complete: boolean;
  notFound: boolean;
  issues: RegistryBackupIssue[];
}

export interface CleanupItemResult {
  itemId: string;
  path: string;
  success: boolean;
  scheduledForReboot: boolean;
  error: string | null;
  recycleBinFailed?: boolean;
  backupIncomplete?: boolean;
}

export interface CleanupReport {
  succeeded: number;
  failed: number;
  scheduledForReboot: number;
  freedBytes: number;
  regBackupPath: string | null;
  restorePointCreated: boolean;
  details: CleanupItemResult[];
  incompleteRegistryBackups?: RegistryBackupItemStatus[];
}

export type UninstallOutcome =
  | "succeeded"
  | "rebootRequired"
  | "cancelled"
  | "failed"
  | "stillRunning";

export interface UninstallExecutionResult {
  launched: boolean;
  exitCode: number | null;
  timedOut: boolean;
  outcome: UninstallOutcome;
  canScanLeftovers: boolean;
  message: string;
}

export type UninstallWaitPhase = "runningRoot" | "waitingChildren" | "finished";

export interface TrackedJobProcess {
  pid: number;
  name: string;
  isBystander: boolean;
}

export interface UninstallSessionSnapshot {
  sessionId: string;
  phase: UninstallWaitPhase;
  elapsedSecs: number;
  rootPid: number | null;
  rootExited: boolean;
  rootExitCode: number | null;
  activeProcesses: TrackedJobProcess[];
  ignoredBystanders: TrackedJobProcess[];
  detached: boolean;
  result: UninstallExecutionResult | null;
  error?: string | null;
}

export interface LockingProcessInfo {
  pid: number;
  name: string;
  serviceShortName: string;
  appType: string;
  restartable: boolean;
}

export interface RunningProcessInfo {
  pid: number;
  name: string;
  exePath: string;
}

export type StartupSource =
  | "registryCurrentUserRun"
  | "registryCurrentUserRunOnce"
  | "registryLocalMachineRun"
  | "registryLocalMachineWow64Run"
  | "startupFolderUser"
  | "startupFolderCommon"
  | "scheduledTask"
  | "macLaunchAgentUser"
  | "macLaunchAgentGlobal"
  | "macLaunchDaemon";

export interface StartupItem {
  id: string;
  name: string;
  command: string;
  executablePath: string;
  publisher: string;
  source: StartupSource;
  location: string;
  enabled: boolean;
  isValidTarget: boolean;
  requiresElevation: boolean;
}

export type TrackMode = "hybridSnapshot" | "etwRealtime";
export type TrackProvenance = "etwProcessTree" | "snapshotDiff" | "both";
export type RegValueChangeKind = "created" | "modified" | "unknown";

export interface TrackedPathEntry {
  path: string;
  provenance: TrackProvenance;
}

export interface EtwSessionStats {
  sessionId: string;
  etwActive: boolean;
  trackedPidCount: number;
  capturedFileCount: number;
  capturedRegCount: number;
  totalEvents: number;
}

export interface TrackedRegValue {
  keyPath: string;
  valueName: string;
  provenance?: TrackProvenance;
  changeKind?: RegValueChangeKind;
  previousValue?: CapturedRegValueData | null;
}

export interface InstallTrace {
  id: string;
  appName: string;
  installerPath: string;
  startedAt: string;
  completedAt: string;
  addedDirs: string[];
  addedFiles: string[];
  addedRegistryKeys: string[];
  addedRegistryValues: TrackedRegValue[];
  addedServices?: string[];
  addedScheduledTasks?: string[];
  dirEntries?: TrackedPathEntry[];
  fileEntries?: TrackedPathEntry[];
  registryKeyEntries?: TrackedPathEntry[];
  serviceEntries?: TrackedPathEntry[];
  scheduledTaskEntries?: TrackedPathEntry[];
  watchedRoots?: string[];
  totalSizeBytes: number;
  trackMode?: TrackMode;
  etwEventCount?: number;
}

export interface ActiveTrackSession {
  sessionId: string;
  appName: string;
  installerPath: string;
  startedAt: string;
  baselineDirCount: number;
  baselineFileCount: number;
  baselineRegCount: number;
  watchedRoots?: string[];
  installerPid?: number | null;
  installerExited?: boolean;
  trackMode?: TrackMode;
  etwActive?: boolean;
  trackedPidCount?: number;
  capturedFileCount?: number;
  capturedRegCount?: number;
  pendingSave?: boolean;
}

export interface PortableApp {
  id: string;
  name: string;
  publisher: string;
  version: string;
  exePath: string;
  installDir: string;
  rootDir: string;
  sizeBytes: number;
  lastModified: string;
  isSingleFile: boolean;
}

export type ShortcutLocation = "desktop" | "startMenu";

export interface WingetUpdateInfo {
  name: string;
  packageId: string;
  currentVersion: string;
  availableVersion: string;
  source: string;
  matchedAppId: string | null;
}

export interface WingetCheckResult {
  available: boolean;
  wingetVersion: string;
  updates: WingetUpdateInfo[];
  error: string | null;
}

export interface WingetUpgradeResult {
  packageId: string;
  appName: string;
  success: boolean;
  exitCode: number | null;
  message: string;
}

export interface BackupEntry {
  id: string;
  filename: string;
  path: string;
  createdAt: string;
  sizeBytes: number;
  appName: string;
}

export interface OperationLogEntry {
  timestamp: string;
  action: string;
  target: string;
  summary: string;
  success: boolean;
}

export interface WindowBounds {
  width: number;
  height: number;
  x: number;
  y: number;
  maximized: boolean;
}

export interface AppSettings {
  portableMode: boolean;
  dataDir: string;
  useRecycleBin: boolean;
  autoBackupRegistry: boolean;
  createRestorePoint: boolean;
  showSystemComponents: boolean;
  showWindowsUpdates: boolean;
  language: string;
  theme: string;
  customTrackRoots?: string[];
  portableAppRoots?: string[];
  devWorkspaceRoots?: string[];
  defaultTrackMode?: TrackMode;
  closeToTray?: boolean;
  autoCheckUpdates?: boolean;
  windowBounds?: WindowBounds | null;
}

export interface TraySnapshot {
  appVersion: string;
  isElevated: boolean;
  workerConnected: boolean;
  portableMode: boolean;
  mainWindowVisible: boolean;
  installedCount: number;
  activeTrackCount: number;
  language: string;
  resolvedLocale: string;
  theme: string;
  closeToTray: boolean;
  platform?: PlatformKind;
}

export interface TrayNavigatePayload {
  target: "apps" | "devcache" | "tools" | "tracker" | "settings" | "forceRemove";
}

export interface SystemStatus {
  isElevated: boolean;
  workerConnected: boolean;
  portableMode: boolean;
  dataDir: string;
  windowsVersion: string;
  appVersion: string;
  platform?: PlatformKind;
  osVersion?: string;
  arch?: string;
  capabilities?: PlatformCapabilities;
}

export interface UpdateCheckResult {
  currentVersion: string;
  latestVersion: string;
  latestTag?: string;
  hasUpdate: boolean;
  noReleaseYet?: boolean;
  inAppUpdateSupported?: boolean;
  inAppUpdateBlockedReason?: string | null;
  releaseUrl: string;
  publishedAt: string;
  notesPreview: string;
  exeAssetName?: string | null;
  exeAssetUrl?: string | null;
  exeAssetSize?: number | null;
  checksumsUrl?: string | null;
}

export type UpdateStage =
  | "idle"
  | "downloading"
  | "verifying"
  | "ready"
  | "installing"
  | "failed";

export interface StagedUpdateInfo {
  version: string;
  tag: string;
  assetName: string;
  sha256: string;
  fileSize: number;
  stagedExePath: string;
  stagingDir: string;
}

export interface UpdateProgressEvent {
  stage: UpdateStage;
  version: string;
  tag: string;
  downloadedBytes: number;
  totalBytes: number;
  percent: number;
  error: string | null;
  staged: StagedUpdateInfo | null;
}

export interface UpdateStateSnapshot {
  latestCheck: UpdateCheckResult | null;
  progress: UpdateProgressEvent;
}

export interface PendingUpdateOutcome {
  success: boolean;
  fromVersion: string;
  toVersion: string;
  error: string | null;
  timestampMs: number;
}

export interface ShellIntegrationStatus {
  forceRemoveEnabled: boolean;
  trackInstallEnabled: boolean;
  registeredExe: string;
}

export interface CliAction {
  action: "forceRemove" | "trackInstall";
  path: string;
}

export interface InstallerExitedPayload {
  sessionId: string;
  exitCode: number | null;
}

export type ExportFormat = "html" | "csv" | "json";

export interface BaselineScanScope {
  includeWin32: boolean;
  includeMsi: boolean;
  includeStoreApps: boolean;
  includeMacApps?: boolean;
  includeSystemComponents: boolean;
  includeWindowsUpdates: boolean;
}

export interface BaselineAppRecord {
  stableKey: string;
  name: string;
  publisher: string;
  version: string;
  kind: AppKind;
  scope: InstallScope;
  arch: Arch;
  installDate: string;
  estimatedSizeKb: number;
  installLocation: string;
  registryKey: string;
  registryHive: string;
  registryView: string;
  productCode: string;
  packageFamilyName: string;
  packageFullName: string;
  bundleId?: string;
  isSystemComponent: boolean;
  isWindowsUpdate: boolean;
  packageManager?: PackageManagerKind;
}

export interface InventoryBaseline {
  formatVersion: number;
  id: string;
  label: string;
  createdAt: string;
  scanScope: BaselineScanScope;
  appCount: number;
  apps: BaselineAppRecord[];
}

export interface BaselineSummary {
  id: string;
  label: string;
  createdAt: string;
  formatVersion: number;
  scanScope: BaselineScanScope;
  appCount: number;
  path: string;
}

export type VersionChangeDirection = "upgraded" | "downgraded" | "changed";

export interface BaselineVersionChange {
  stableKey: string;
  previousVersion: string;
  currentVersion: string;
  direction: VersionChangeDirection;
  before: BaselineAppRecord;
  after: BaselineAppRecord;
}

export interface BaselineDiffReport {
  baselineId: string;
  baselineLabel: string;
  baselineCreatedAt: string;
  baselineFormatVersion: number;
  comparedAt: string;
  effectiveScope: BaselineScanScope;
  baselineScopedCount: number;
  currentScopedCount: number;
  added: BaselineAppRecord[];
  removed: BaselineAppRecord[];
  versionChanged: BaselineVersionChange[];
  unchanged: BaselineAppRecord[];
  unchangedCount: number;
  usedLegacyScopeOverride?: boolean;
  warning?: string | null;
}

export type BaselineFileInspection =
  | {
      status: "ready";
      sourcePath: string;
      baseline: InventoryBaseline;
    }
  | {
      status: "legacyScopeRequired";
      sourcePath: string;
      appCount: number;
      hasWin32: boolean;
      hasMsi: boolean;
      hasStoreApps: boolean;
      hasSystemComponents: boolean;
      hasWindowsUpdates: boolean;
      suggestedScope: BaselineScanScope;
      warning: string;
    };

export type NavTab =
  | "apps"
  | "devcache"
  | "tools"
  | "tracker"
  | "backups"
  | "settings";

export type AppSourceFilter =
  | "all"
  | "direct"
  | "appStore"
  | "homebrew"
  | "packageManager";

export type ToolsSubTab = "startup" | "portable";

export type AppFilterMode =
  | "all"
  | "updatable"
  | "recent"
  | "large"
  | "broken"
  | "system";

export type AppSortField = "name" | "size" | "date" | "publisher";

export interface AppListViewState {
  query: string;
  filterMode: AppFilterMode;
  sortField: AppSortField;
  sortDesc: boolean;
}

export type DevCacheCategory =
  | "appleXcode"
  | "packageManagers"
  | "ideAndEditors"
  | "containersAndAi"
  | "workspaceArtifacts";

export type DevCacheSource = "global" | "workspace";

export type DevCacheSafety = "safe" | "review" | "advisory";

export interface DevCacheChild {
  id: string;
  name: string;
  path: string;
  sizeBytes: number;
  lastModifiedDays: number | null;
}

export interface DevCacheItem {
  id: string;
  name: string;
  ecosystem: string;
  category: DevCacheCategory;
  source: DevCacheSource;
  safety: DevCacheSafety;
  path: string;
  projectRoot: string | null;
  projectName: string | null;
  artifactKind: string | null;
  sizeBytes: number;
  itemCount: number;
  lastModifiedDays: number | null;
  isActiveProject: boolean;
  descriptionCode: string;
  advisoryCommand: string | null;
  children: DevCacheChild[];
  selectedByDefault: boolean;
  requiresElevation: boolean;
}

export interface DevCacheScanProgress {
  phase: string;
  scannedCount: number;
  totalReclaimableBytes: number;
  currentLabel: string;
}

export interface DevCacheScanResult {
  items: DevCacheItem[];
  totalBytes: number;
  safeBytes: number;
  reviewBytes: number;
  workspaceBytes: number;
  scannedAt: string;
  cancelled: boolean;
}

export interface DevCacheCleanTarget {
  id: string;
  path: string;
  sizeBytes: number;
  requiresElevation: boolean;
}

export interface DevCacheCleanOptions {
  useRecycleBin: boolean;
}

export interface DevCacheCleanItemResult {
  itemId: string;
  path: string;
  success: boolean;
  freedBytes: number;
  error: string | null;
}

export interface DevCacheCleanReport {
  succeeded: number;
  failed: number;
  freedBytes: number;
  details: DevCacheCleanItemResult[];
}

export type DevCacheViewMode = "all" | "global" | "workspace";

export type DevCacheFilterMode = "all" | "stale30" | "stale90" | "large" | "safe";

export interface ToastMessage {
  id: string;
  kind: "info" | "success" | "warning" | "error";
  title: string;
  detail?: string;
}
