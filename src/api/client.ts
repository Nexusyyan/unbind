import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  ActiveTrackSession,
  AppSettings,
  BackupEntry,
  BaselineDiffReport,
  BaselineFileInspection,
  BaselineScanScope,
  BaselineSummary,
  CleanupOptions,
  CleanupReport,
  CliAction,
  DevCacheCleanItemResult,
  DevCacheCleanOptions,
  DevCacheCleanReport,
  DevCacheCleanTarget,
  DevCacheItem,
  DevCacheScanProgress,
  DevCacheScanResult,
  EtwSessionStats,
  ExportFormat,
  InstallTrace,
  InstalledApp,
  InventoryBaseline,
  LeftoverItem,
  LockingProcessInfo,
  OperationLogEntry,
  PendingUpdateOutcome,
  PlatformKind,
  PortableApp,
  RunningProcessInfo,
  ShellIntegrationStatus,
  ShortcutLocation,
  StartupItem,
  SystemStatus,
  TrackMode,
  TraySnapshot,
  UninstallExecutionResult,
  UninstallSessionSnapshot,
  UpdateCheckResult,
  UpdateProgressEvent,
  UpdateStateSnapshot,
  WingetCheckResult,
  WingetUpgradeResult,
} from "../types";
import {
  FULL_BASELINE_SCOPE,
  appToPreviewRecord,
  computePreviewBaselineDiff,
} from "../utils/baselineDiff";
import {
  detectFallbackPlatform,
  MACOS_DEFAULT_CAPABILITIES,
  WINDOWS_DEFAULT_CAPABILITIES,
} from "../utils/platform";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function getPreviewPlatform(): PlatformKind {
  return detectFallbackPlatform();
}

function getPreviewQueryParam(key: string): string | null {
  if (typeof window === "undefined") return null;
  return new URLSearchParams(window.location.search).get(key);
}

function getPreviewUpdateMode(): string | null {
  return getPreviewQueryParam("previewUpdate");
}

function buildPreviewMockUpdate(platform: PlatformKind): UpdateCheckResult {
  const isMac = platform === "macos";
  return {
    currentVersion: "0.6.2",
    latestVersion: "0.6.3",
    latestTag: "v0.6.3",
    hasUpdate: true,
    releaseUrl: "https://github.com/Nexusyyan/unbind/releases/tag/v0.6.3",
    publishedAt: "2026-12-08T08:00:00Z",
    notesPreview: isMac
      ? "### Highlights\n- Non-blocking native uninstall tracking with live elapsed timer, tracked process chips, and manual Stop Waiting / Scan Leftovers controls\n- Smart Job Object bystander detection auto-detaches lingering non-uninstaller helpers without blocking cleanup"
      : "### Highlights\n- Non-blocking Windows Job Object uninstall tracking with automatic bystander process detach (dllhost.exe, survey browsers, Explorer)\n- Live elapsed timer, tracked process chips, and manual Stop Waiting / Finished? Scan Leftovers controls in the Uninstall Wizard\n- Zero elevated-IPC deadlocks when detaching from lingering vendor uninstallers",
    exeAssetName: isMac
      ? "unbind-v0.6.3-aarch64-macos.app.tar.gz"
      : "unbind-v0.6.3-x86_64-windows.exe",
    exeAssetUrl: isMac
      ? "https://github.com/Nexusyyan/unbind/releases/download/v0.6.3/unbind-v0.6.3-aarch64-macos.app.tar.gz"
      : "https://github.com/Nexusyyan/unbind/releases/download/v0.6.3/unbind-v0.6.3-x86_64-windows.exe",
    exeAssetSize: isMac ? 9_840_640 : 7_340_032,
    checksumsUrl:
      "https://github.com/Nexusyyan/unbind/releases/download/v0.6.3/SHA256SUMS.txt",
  };
}

const EMPTY_UPDATE_PROGRESS: UpdateProgressEvent = {
  stage: "idle",
  version: "",
  tag: "",
  downloadedBytes: 0,
  totalBytes: 0,
  percent: 0,
  error: null,
  staged: null,
};

function buildInitialPreviewBaselines(
  platform: PlatformKind,
  currentApps: InstalledApp[],
): InventoryBaseline[] {
  const isMac = platform === "macos";
  const removedApp: InstalledApp = isMac
    ? {
        id: "mac:com.oldtools.LegacyArchive",
        name: "Legacy Archive Utility",
        publisher: "OldTools Ltd.",
        version: "3.1.0",
        installDate: "2025-06-15",
        estimatedSizeKb: 12_288,
        installLocation: "/Applications/Legacy Archive Utility.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "com.oldtools.LegacyArchive",
        caskToken: "",
        kind: "macApp",
        scope: "machine",
        arch: "universal",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "none",
        sizeMeasured: true,
      }
    : {
        id: "hklm64:oldarchive",
        name: "Legacy Archive Utility",
        publisher: "OldTools Ltd.",
        version: "3.1.0",
        installDate: "2025-06-15",
        estimatedSizeKb: 12_288,
        installLocation: "C:\\Program Files\\LegacyArchive",
        uninstallString: "\"C:\\Program Files\\LegacyArchive\\uninstall.exe\"",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "",
        registryKey:
          "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\LegacyArchive",
        registryHive: "HKLM",
        registryView: "64",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "",
        caskToken: "",
        kind: "win32",
        scope: "machine",
        arch: "x64",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "none",
        sizeMeasured: true,
      };

  const beforeApps = currentApps.slice(1).map((a, idx) => {
    if (idx === 0) {
      return { ...a, version: "1.0.0" };
    }
    return a;
  });
  beforeApps.push(removedApp);
  const records = beforeApps.map(appToPreviewRecord);
  return [
    {
      formatVersion: 1,
      id: "preview-baseline-1",
      label: "Pre-Upgrade Baseline",
      createdAt: "2026-11-30T10:15:00Z",
      scanScope: { ...FULL_BASELINE_SCOPE },
      appCount: records.length,
      apps: records,
    },
  ];
}

let previewUpdateCheck: UpdateCheckResult | null = null;
let previewUpdateProgress: UpdateProgressEvent = { ...EMPTY_UPDATE_PROGRESS };
let previewDownloadTimer: number | null = null;
const previewProgressListeners = new Set<(event: UpdateProgressEvent) => void>();
const previewDevCacheProgressListeners = new Set<(event: DevCacheScanProgress) => void>();
let previewDevCacheCancelled = false;
const previewUninstallSessions = new Map<
  string,
  { appName: string; mode: string; polls: number; snapshot: UninstallSessionSnapshot }
>();

function emitPreviewProgress(next: UpdateProgressEvent) {
  previewUpdateProgress = next;
  previewProgressListeners.forEach((fn) => fn(next));
}

function emitPreviewDevCacheProgress(next: DevCacheScanProgress) {
  previewDevCacheProgressListeners.forEach((fn) => fn(next));
}

function createInitialPreviewApps(platform: PlatformKind): InstalledApp[] {
  if (platform === "macos") {
    return [
      {
        id: "mac:com.microsoft.VSCode",
        name: "Visual Studio Code",
        publisher: "Microsoft Corporation",
        version: "1.96.2",
        installDate: "2026-11-22",
        estimatedSizeKb: 428_000,
        installLocation: "/Applications/Visual Studio Code.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "/Applications/Visual Studio Code.app/Contents/Resources/Code.icns",
        urlInfoAbout: "https://code.visualstudio.com",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "com.microsoft.VSCode",
        caskToken: "visual-studio-code",
        kind: "macApp",
        scope: "machine",
        arch: "universal",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "homebrew",
        sizeMeasured: true,
      },
      {
        id: "mac:dev.kdrag0n.MacVirt",
        name: "OrbStack",
        publisher: "OrbStack Labs",
        version: "1.9.1",
        installDate: "2026-11-18",
        estimatedSizeKb: 264_000,
        installLocation: "/Applications/OrbStack.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://orbstack.dev",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "dev.kdrag0n.MacVirt",
        caskToken: "orbstack",
        kind: "macApp",
        scope: "machine",
        arch: "arm64",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: "trace-mac-1",
        packageManager: "homebrew",
        sizeMeasured: true,
      },
      {
        id: "mac:com.raycast.macos",
        name: "Raycast",
        publisher: "Raycast Technologies",
        version: "1.87.0",
        installDate: "2026-11-25",
        estimatedSizeKb: 148_500,
        installLocation: "/Applications/Raycast.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://raycast.com",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "com.raycast.macos",
        caskToken: "raycast",
        kind: "macApp",
        scope: "machine",
        arch: "universal",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "homebrew",
        sizeMeasured: true,
      },
      {
        id: "mac:com.apple.dt.Xcode",
        name: "Xcode",
        publisher: "Apple Inc.",
        version: "16.2",
        installDate: "2026-10-14",
        estimatedSizeKb: 11_480_000,
        installLocation: "/Applications/Xcode.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://developer.apple.com/xcode/",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "com.apple.dt.Xcode",
        caskToken: "",
        kind: "storeApp",
        scope: "machine",
        arch: "universal",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "none",
        sizeMeasured: true,
      },
      {
        id: "mac:com.figma.Desktop",
        name: "Figma",
        publisher: "Figma, Inc.",
        version: "124.5.2",
        installDate: "2026-11-05",
        estimatedSizeKb: 312_000,
        installLocation: "/Applications/Figma.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://figma.com",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "com.figma.Desktop",
        caskToken: "",
        kind: "macApp",
        scope: "machine",
        arch: "universal",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "none",
        sizeMeasured: true,
      },
      {
        id: "mac:com.linear",
        name: "Linear",
        publisher: "Linear Orbit, Inc.",
        version: "1.26.4",
        installDate: "2026-11-24",
        estimatedSizeKb: 218_000,
        installLocation: "/Applications/Linear.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://linear.app",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "com.linear",
        caskToken: "",
        kind: "macApp",
        scope: "machine",
        arch: "universal",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "none",
        sizeMeasured: true,
      },
      {
        id: "mac:notion.id",
        name: "Notion",
        publisher: "Notion Labs, Inc.",
        version: "3.17.1",
        installDate: "2026-10-28",
        estimatedSizeKb: 345_000,
        installLocation: "/Applications/Notion.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://notion.so",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "notion.id",
        caskToken: "",
        kind: "macApp",
        scope: "machine",
        arch: "arm64",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "none",
        sizeMeasured: true,
      },
      {
        id: "mac:com.tinyspeck.slackmacgap",
        name: "Slack",
        publisher: "Slack Technologies",
        version: "4.41.97",
        installDate: "2026-09-12",
        estimatedSizeKb: 289_000,
        installLocation: "/Applications/Slack.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://slack.com",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "com.tinyspeck.slackmacgap",
        caskToken: "",
        kind: "storeApp",
        scope: "machine",
        arch: "universal",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "none",
        sizeMeasured: true,
      },
      {
        id: "mac:dev.warp.Warp-Stable",
        name: "Warp",
        publisher: "Warp.dev",
        version: "0.2026.11.19",
        installDate: "2026-11-26",
        estimatedSizeKb: 168_000,
        installLocation: "/Applications/Warp.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://warp.dev",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "dev.warp.Warp-Stable",
        caskToken: "warp",
        kind: "macApp",
        scope: "user",
        arch: "arm64",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: true,
        trackedTraceId: null,
        packageManager: "homebrew",
        sizeMeasured: true,
      },
      {
        id: "mac:com.apple.Safari",
        name: "Safari",
        publisher: "Apple Inc.",
        version: "18.2",
        installDate: "2026-09-20",
        estimatedSizeKb: 42_000,
        installLocation: "/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app",
        uninstallString: "",
        quietUninstallString: "",
        displayIcon: "",
        urlInfoAbout: "https://apple.com/safari",
        registryKey: "",
        registryHive: "",
        registryView: "",
        productCode: "",
        packageFullName: "",
        packageFamilyName: "",
        bundleId: "com.apple.Safari",
        caskToken: "",
        kind: "macApp",
        scope: "machine",
        arch: "universal",
        isSystemComponent: true,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: false,
        trackedTraceId: null,
        packageManager: "none",
        sizeMeasured: true,
      },
    ];
  }

  return [
    {
      id: "win:vscode",
      name: "Visual Studio Code",
      publisher: "Microsoft Corporation",
      version: "1.96.2",
      installDate: "2026-11-21",
      estimatedSizeKb: 412_000,
      installLocation: "C:\\Users\\dev\\AppData\\Local\\Programs\\Microsoft VS Code",
      uninstallString: "C:\\Users\\dev\\AppData\\Local\\Programs\\Microsoft VS Code\\unins000.exe",
      quietUninstallString:
        "\"C:\\Users\\dev\\AppData\\Local\\Programs\\Microsoft VS Code\\unins000.exe\" /VERYSILENT",
      displayIcon: "",
      urlInfoAbout: "https://code.visualstudio.com",
      registryKey:
        "HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{771FD6B0-FA20-440A-A002-3B3BAC16DC50}_is1",
      registryHive: "HKCU",
      registryView: "64",
      productCode: "",
      packageFullName: "",
      packageFamilyName: "",
      kind: "win32",
      scope: "user",
      arch: "x64",
      isSystemComponent: false,
      isWindowsUpdate: false,
      isValidEntry: true,
      hasUninstaller: true,
      trackedTraceId: null,
      packageManager: "winget",
      sizeMeasured: true,
    },
    {
      id: "win:7zip",
      name: "7-Zip 24.08 (x64)",
      publisher: "Igor Pavlov",
      version: "24.08",
      installDate: "2026-11-15",
      estimatedSizeKb: 5_840,
      installLocation: "C:\\Program Files\\7-Zip",
      uninstallString: "C:\\Program Files\\7-Zip\\Uninstall.exe",
      quietUninstallString: "\"C:\\Program Files\\7-Zip\\Uninstall.exe\" /S",
      displayIcon: "",
      urlInfoAbout: "https://www.7-zip.org/",
      registryKey: "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\7-Zip",
      registryHive: "HKLM",
      registryView: "64",
      productCode: "",
      packageFullName: "",
      packageFamilyName: "",
      kind: "win32",
      scope: "machine",
      arch: "x64",
      isSystemComponent: false,
      isWindowsUpdate: false,
      isValidEntry: true,
      hasUninstaller: true,
      trackedTraceId: null,
      packageManager: "scoop",
      sizeMeasured: true,
    },
    {
      id: "win:docker",
      name: "Docker Desktop",
      publisher: "Docker Inc.",
      version: "4.36.0",
      installDate: "2026-10-08",
      estimatedSizeKb: 1_920_000,
      installLocation: "C:\\Program Files\\Docker\\Docker",
      uninstallString: "C:\\Program Files\\Docker\\Docker\\Docker Desktop Installer.exe uninstall",
      quietUninstallString: "",
      displayIcon: "",
      urlInfoAbout: "https://docker.com",
      registryKey: "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Docker Desktop",
      registryHive: "HKLM",
      registryView: "64",
      productCode: "{A1B2C3D4-5566-7788-9900-AABBCCDDEEFF}",
      packageFullName: "",
      packageFamilyName: "",
      kind: "msi",
      scope: "machine",
      arch: "x64",
      isSystemComponent: false,
      isWindowsUpdate: false,
      isValidEntry: true,
      hasUninstaller: true,
      trackedTraceId: "trace-win-1",
      packageManager: "winget",
      sizeMeasured: true,
    },
    {
      id: "win:obs-studio",
      name: "OBS Studio",
      publisher: "OBS Project",
      version: "31.0.1",
      installDate: "2026-11-19",
      estimatedSizeKb: 368_000,
      installLocation: "C:\\Program Files\\obs-studio",
      uninstallString: "C:\\Program Files\\obs-studio\\uninstall.exe",
      quietUninstallString: "\"C:\\Program Files\\obs-studio\\uninstall.exe\" /S",
      displayIcon: "",
      urlInfoAbout: "https://obsproject.com",
      registryKey: "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OBS Studio",
      registryHive: "HKLM",
      registryView: "64",
      productCode: "",
      packageFullName: "",
      packageFamilyName: "",
      kind: "win32",
      scope: "machine",
      arch: "x64",
      isSystemComponent: false,
      isWindowsUpdate: false,
      isValidEntry: true,
      hasUninstaller: true,
      trackedTraceId: null,
      packageManager: "none",
      sizeMeasured: true,
    },
    {
      id: "win:legacy-broken",
      name: "Legacy Driver Utility",
      publisher: "OldVendor Inc.",
      version: "2.1.0",
      installDate: "2024-05-11",
      estimatedSizeKb: 0,
      installLocation: "C:\\Program Files\\OldVendor\\Utility",
      uninstallString: "C:\\Program Files\\OldVendor\\Utility\\uninst.exe",
      quietUninstallString: "",
      displayIcon: "",
      urlInfoAbout: "",
      registryKey: "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OldVendorUtility",
      registryHive: "HKLM",
      registryView: "64",
      productCode: "",
      packageFullName: "",
      packageFamilyName: "",
      kind: "win32",
      scope: "machine",
      arch: "x64",
      isSystemComponent: false,
      isWindowsUpdate: false,
      isValidEntry: false,
      hasUninstaller: false,
      trackedTraceId: null,
      packageManager: "none",
      sizeMeasured: false,
    },
    {
      id: "win:store-terminal",
      name: "Windows Terminal",
      publisher: "Microsoft Corporation",
      version: "1.21.2911.0",
      installDate: "2026-11-12",
      estimatedSizeKb: 38_400,
      installLocation: "C:\\Program Files\\WindowsApps\\Microsoft.WindowsTerminal",
      uninstallString: "",
      quietUninstallString: "",
      displayIcon: "",
      urlInfoAbout: "",
      registryKey: "",
      registryHive: "",
      registryView: "",
      productCode: "",
      packageFullName: "Microsoft.WindowsTerminal_1.21.2911.0_x64__8wekyb3d8bbwe",
      packageFamilyName: "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
      kind: "storeApp",
      scope: "user",
      arch: "x64",
      isSystemComponent: false,
      isWindowsUpdate: false,
      isValidEntry: true,
      hasUninstaller: true,
      trackedTraceId: null,
      packageManager: "none",
      sizeMeasured: true,
    },
  ];
}

function createInitialPreviewStartup(platform: PlatformKind): StartupItem[] {
  if (platform === "macos") {
    return [
      {
        id: "mac-la-raycast",
        name: "com.raycast.macos.launcher",
        command: "/Applications/Raycast.app/Contents/MacOS/Raycast --background",
        executablePath: "/Applications/Raycast.app",
        publisher: "Raycast Technologies",
        source: "macLaunchAgentUser",
        location: "/Users/dev/Library/LaunchAgents/com.raycast.macos.launcher.plist",
        enabled: true,
        isValidTarget: true,
        requiresElevation: false,
      },
      {
        id: "mac-la-orbstack",
        name: "dev.kdrag0n.MacVirt.helper",
        command: "/Applications/OrbStack.app/Contents/MacOS/OrbStack --headless",
        executablePath: "/Applications/OrbStack.app",
        publisher: "OrbStack Labs",
        source: "macLaunchAgentUser",
        location: "/Users/dev/Library/LaunchAgents/dev.kdrag0n.MacVirt.helper.plist",
        enabled: true,
        isValidTarget: true,
        requiresElevation: false,
      },
      {
        id: "mac-la-logi",
        name: "com.logi.optionsplus.agent",
        command: "/Library/Application Support/Logitech.localized/LogiOptionsPlus/logioptionsplus_agent",
        executablePath: "/Library/Application Support/Logitech.localized/LogiOptionsPlus",
        publisher: "Logitech",
        source: "macLaunchAgentGlobal",
        location: "/Library/LaunchAgents/com.logi.optionsplus.agent.plist",
        enabled: false,
        isValidTarget: true,
        requiresElevation: true,
      },
      {
        id: "mac-ld-docker",
        name: "com.docker.vmnetd",
        command: "/Library/PrivilegedHelperTools/com.docker.vmnetd",
        executablePath: "/Library/PrivilegedHelperTools/com.docker.vmnetd",
        publisher: "Docker Inc.",
        source: "macLaunchDaemon",
        location: "/Library/LaunchDaemons/com.docker.vmnetd.plist",
        enabled: true,
        isValidTarget: true,
        requiresElevation: true,
      },
      {
        id: "mac-la-broken",
        name: "com.legacy.updater.agent",
        command: "/Applications/RemovedApp.app/Contents/MacOS/Updater",
        executablePath: "/Applications/RemovedApp.app/Contents/MacOS/Updater",
        publisher: "Legacy Corp",
        source: "macLaunchAgentUser",
        location: "/Users/dev/Library/LaunchAgents/com.legacy.updater.agent.plist",
        enabled: false,
        isValidTarget: false,
        requiresElevation: false,
      },
    ];
  }

  return [
    {
      id: "win-run-discord",
      name: "Discord",
      command: "\"C:\\Users\\dev\\AppData\\Local\\Discord\\Update.exe\" --processStart Discord.exe",
      executablePath: "C:\\Users\\dev\\AppData\\Local\\Discord\\Update.exe",
      publisher: "Discord Inc.",
      source: "registryCurrentUserRun",
      location: "HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run",
      enabled: true,
      isValidTarget: true,
      requiresElevation: false,
    },
    {
      id: "win-run-docker",
      name: "Docker Desktop",
      command: "\"C:\\Program Files\\Docker\\Docker\\Docker Desktop.exe\" -Autostart",
      executablePath: "C:\\Program Files\\Docker\\Docker\\Docker Desktop.exe",
      publisher: "Docker Inc.",
      source: "registryLocalMachineRun",
      location: "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run",
      enabled: true,
      isValidTarget: true,
      requiresElevation: true,
    },
    {
      id: "win-task-updater",
      name: "LegacyUpdaterTask",
      command: "C:\\Program Files\\OldVendor\\Updater.exe /silent",
      executablePath: "C:\\Program Files\\OldVendor\\Updater.exe",
      publisher: "OldVendor",
      source: "scheduledTask",
      location: "\\OldVendor\\LegacyUpdaterTask",
      enabled: false,
      isValidTarget: false,
      requiresElevation: true,
    },
  ];
}

function createInitialPreviewBackups(platform: PlatformKind): BackupEntry[] {
  if (platform === "macos") {
    return [
      {
        id: "bkp-mac-1",
        filename: "20261128_101500_Figma.plist.json",
        path: "/Users/dev/Library/Application Support/Unbind/backups/20261128_101500_Figma.plist.json",
        createdAt: "2026-11-28T10:15:00Z",
        sizeBytes: 4_820,
        appName: "Figma",
      },
      {
        id: "bkp-mac-2",
        filename: "20261124_184020_LegacyUpdater.plist.json",
        path: "/Users/dev/Library/Application Support/Unbind/backups/20261124_184020_LegacyUpdater.plist.json",
        createdAt: "2026-11-24T18:40:20Z",
        sizeBytes: 2_310,
        appName: "Legacy Updater",
      },
    ];
  }
  return [
    {
      id: "bkp-win-1",
      filename: "20261128_101500_OldVendorUtility.reg",
      path: "C:\\Portable\\Unbind\\unbind-data\\backups\\20261128_101500_OldVendorUtility.reg",
      createdAt: "2026-11-28T10:15:00Z",
      sizeBytes: 6_140,
      appName: "Legacy Driver Utility",
    },
  ];
}

function createInitialPreviewLogs(platform: PlatformKind): OperationLogEntry[] {
  if (platform === "macos") {
    return [
      {
        timestamp: "2026-11-28T10:15:08Z",
        action: "CLEAN_DEVCACHE",
        target: "Developer Caches",
        summary: "Reclaimed 4.2 GB from 3 targets (Cargo, npm, DerivedData)",
        success: true,
      },
      {
        timestamp: "2026-11-27T16:42:12Z",
        action: "BREW_UPGRADE",
        target: "Raycast",
        summary: "brew upgrade --cask raycast completed (1.86.1 -> 1.87.0)",
        success: true,
      },
      {
        timestamp: "2026-11-24T18:40:25Z",
        action: "CLEANUP",
        target: "Legacy Updater",
        summary: "Removed 5 leftovers and unloaded 1 LaunchAgent (plist backup saved)",
        success: true,
      },
    ];
  }
  return [
    {
      timestamp: "2026-11-28T10:15:08Z",
      action: "CLEAN_DEVCACHE",
      target: "Developer Caches",
      summary: "Reclaimed 3.1 GB from Cargo and npm caches",
      success: true,
    },
    {
      timestamp: "2026-11-25T12:20:00Z",
      action: "CLEANUP",
      target: "Legacy Driver Utility",
      summary: "Cleaned 4 leftovers and backed up HKLM Uninstall key",
      success: true,
    },
  ];
}

function createInitialPreviewTraces(platform: PlatformKind): InstallTrace[] {
  if (platform === "macos") {
    return [
      {
        id: "trace-mac-1",
        appName: "OrbStack",
        installerPath: "/Users/dev/Downloads/OrbStack_v1.9.1_arm64.dmg",
        startedAt: "2026-11-18T09:12:00Z",
        completedAt: "2026-11-18T09:15:20Z",
        addedDirs: [
          "/Applications/OrbStack.app",
          "/Users/dev/Library/Application Support/OrbStack",
          "/Users/dev/Library/Caches/dev.kdrag0n.MacVirt",
        ],
        addedFiles: [
          "/Users/dev/Library/Preferences/dev.kdrag0n.MacVirt.plist",
          "/Users/dev/Library/LaunchAgents/dev.kdrag0n.MacVirt.helper.plist",
        ],
        addedRegistryKeys: [],
        addedRegistryValues: [],
        addedServices: ["dev.kdrag0n.MacVirt.helper"],
        addedScheduledTasks: [],
        watchedRoots: ["/Applications", "/Users/dev/Library"],
        totalSizeBytes: 270_336_000,
        trackMode: "hybridSnapshot",
      },
    ];
  }
  return [
    {
      id: "trace-win-1",
      appName: "Docker Desktop",
      installerPath: "C:\\Users\\dev\\Downloads\\DockerDesktopInstaller.exe",
      startedAt: "2026-10-08T14:00:00Z",
      completedAt: "2026-10-08T14:04:30Z",
      addedDirs: ["C:\\Program Files\\Docker\\Docker"],
      addedFiles: ["C:\\ProgramData\\DockerDesktop\\settings.json"],
      addedRegistryKeys: ["HKLM\\SOFTWARE\\Docker Inc."],
      addedRegistryValues: [],
      addedServices: ["com.docker.service"],
      addedScheduledTasks: [],
      watchedRoots: ["C:\\Program Files"],
      totalSizeBytes: 1_966_080_000,
      trackMode: "etwRealtime",
      etwEventCount: 1482,
    },
  ];
}

function createPreviewDevCacheItems(
  platform: PlatformKind,
  includeWorkspace: boolean,
  workspaceRoots: string[],
): DevCacheItem[] {
  const isMac = platform === "macos";
  const MB = 1024 * 1024;
  const GB = 1024 * MB;

  const globalItems: DevCacheItem[] = [];

  if (isMac) {
    globalItems.push(
      {
        id: "global:xcode-derived-data",
        name: "Xcode DerivedData",
        ecosystem: "Xcode",
        category: "appleXcode",
        source: "global",
        safety: "safe",
        path: "/Users/dev/Library/Developer/Xcode/DerivedData",
        projectRoot: null,
        projectName: null,
        artifactKind: null,
        sizeBytes: Math.round(6.8 * GB),
        itemCount: 3,
        lastModifiedDays: 2,
        isActiveProject: false,
        descriptionCode: "xcode_derived_data",
        advisoryCommand: null,
        children: [
          {
            id: "global:xcode-derived-data:unbind",
            name: "Unbind-ex8k2m0q",
            path: "/Users/dev/Library/Developer/Xcode/DerivedData/Unbind-ex8k2m0q",
            sizeBytes: Math.round(2.9 * GB),
            lastModifiedDays: 2,
          },
          {
            id: "global:xcode-derived-data:legacy",
            name: "LegacySwiftApp-ab91f0",
            path: "/Users/dev/Library/Developer/Xcode/DerivedData/LegacySwiftApp-ab91f0",
            sizeBytes: Math.round(2.4 * GB),
            lastModifiedDays: 68,
          },
          {
            id: "global:xcode-derived-data:proto",
            name: "PrototypeKit-cc401d",
            path: "/Users/dev/Library/Developer/Xcode/DerivedData/PrototypeKit-cc401d",
            sizeBytes: Math.round(1.5 * GB),
            lastModifiedDays: 112,
          },
        ],
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "global:xcode-device-support",
        name: "Xcode iOS DeviceSupport",
        ecosystem: "Xcode",
        category: "appleXcode",
        source: "global",
        safety: "review",
        path: "/Users/dev/Library/Developer/Xcode/iOS DeviceSupport",
        projectRoot: null,
        projectName: null,
        artifactKind: null,
        sizeBytes: Math.round(3.4 * GB),
        itemCount: 2,
        lastModifiedDays: 24,
        isActiveProject: false,
        descriptionCode: "xcode_device_support",
        advisoryCommand: null,
        children: [
          {
            id: "global:xcode-ds:175",
            name: "17.5 (21F79)",
            path: "/Users/dev/Library/Developer/Xcode/iOS DeviceSupport/17.5 (21F79)",
            sizeBytes: Math.round(1.9 * GB),
            lastModifiedDays: 95,
          },
          {
            id: "global:xcode-ds:181",
            name: "18.1 (22B83)",
            path: "/Users/dev/Library/Developer/Xcode/iOS DeviceSupport/18.1 (22B83)",
            sizeBytes: Math.round(1.5 * GB),
            lastModifiedDays: 24,
          },
        ],
        selectedByDefault: false,
        requiresElevation: false,
      },
      {
        id: "global:homebrew-cache",
        name: "Homebrew Downloads Cache",
        ecosystem: "Homebrew",
        category: "packageManagers",
        source: "global",
        safety: "safe",
        path: "/Users/dev/Library/Caches/Homebrew",
        projectRoot: null,
        projectName: null,
        artifactKind: null,
        sizeBytes: Math.round(1.8 * GB),
        itemCount: 48,
        lastModifiedDays: 6,
        isActiveProject: false,
        descriptionCode: "homebrew_cache",
        advisoryCommand: null,
        children: [],
        selectedByDefault: true,
        requiresElevation: false,
      },
    );
  }

  globalItems.push(
    {
      id: "global:cargo-registry",
      name: "Cargo Registry & Crate Sources",
      ecosystem: "Rust",
      category: "packageManagers",
      source: "global",
      safety: "safe",
      path: isMac ? "/Users/dev/.cargo/registry" : "C:\\Users\\dev\\.cargo\\registry",
      projectRoot: null,
      projectName: null,
      artifactKind: null,
      sizeBytes: Math.round(1.6 * GB),
      itemCount: 642,
      lastModifiedDays: 1,
      isActiveProject: false,
      descriptionCode: "cargo_registry_cache",
      advisoryCommand: null,
      children: [],
      selectedByDefault: true,
      requiresElevation: false,
    },
    {
      id: "global:npm-cache",
      name: "npm Package Cache",
      ecosystem: "Node",
      category: "packageManagers",
      source: "global",
      safety: "safe",
      path: isMac ? "/Users/dev/.npm/_cacache" : "C:\\Users\\dev\\AppData\\Local\\npm-cache",
      projectRoot: null,
      projectName: null,
      artifactKind: null,
      sizeBytes: 840 * MB,
      itemCount: 1204,
      lastModifiedDays: 4,
      isActiveProject: false,
      descriptionCode: "npm_cache",
      advisoryCommand: null,
      children: [],
      selectedByDefault: true,
      requiresElevation: false,
    },
    {
      id: "global:uv-cache",
      name: "uv Python Package Cache",
      ecosystem: "Python",
      category: "packageManagers",
      source: "global",
      safety: "safe",
      path: isMac ? "/Users/dev/.cache/uv" : "C:\\Users\\dev\\AppData\\Local\\uv\\cache",
      projectRoot: null,
      projectName: null,
      artifactKind: null,
      sizeBytes: 620 * MB,
      itemCount: 318,
      lastModifiedDays: 11,
      isActiveProject: false,
      descriptionCode: "uv_cache",
      advisoryCommand: null,
      children: [],
      selectedByDefault: true,
      requiresElevation: false,
    },
    {
      id: "global:jetbrains-caches",
      name: "JetBrains IDE Caches",
      ecosystem: "JetBrains",
      category: "ideAndEditors",
      source: "global",
      safety: "safe",
      path: isMac ? "/Users/dev/Library/Caches/JetBrains" : "C:\\Users\\dev\\AppData\\Local\\JetBrains",
      projectRoot: null,
      projectName: null,
      artifactKind: null,
      sizeBytes: Math.round(2.1 * GB),
      itemCount: 2,
      lastModifiedDays: 5,
      isActiveProject: false,
      descriptionCode: "jetbrains_caches",
      advisoryCommand: null,
      children: [
        {
          id: "global:jetbrains:rustrover",
          name: "RustRover2026.2",
          path: isMac
            ? "/Users/dev/Library/Caches/JetBrains/RustRover2026.2"
            : "C:\\Users\\dev\\AppData\\Local\\JetBrains\\RustRover2026.2",
          sizeBytes: Math.round(1.3 * GB),
          lastModifiedDays: 5,
        },
        {
          id: "global:jetbrains:idea",
          name: "IntelliJIdea2025.3",
          path: isMac
            ? "/Users/dev/Library/Caches/JetBrains/IntelliJIdea2025.3"
            : "C:\\Users\\dev\\AppData\\Local\\JetBrains\\IntelliJIdea2025.3",
          sizeBytes: 820 * MB,
          lastModifiedDays: 92,
        },
      ],
      selectedByDefault: true,
      requiresElevation: false,
    },
    {
      id: "global:huggingface-hub",
      name: "HuggingFace Hub Models",
      ecosystem: "AI / ML",
      category: "containersAndAi",
      source: "global",
      safety: "review",
      path: isMac
        ? "/Users/dev/.cache/huggingface/hub"
        : "C:\\Users\\dev\\.cache\\huggingface\\hub",
      projectRoot: null,
      projectName: null,
      artifactKind: null,
      sizeBytes: Math.round(4.7 * GB),
      itemCount: 2,
      lastModifiedDays: 44,
      isActiveProject: false,
      descriptionCode: "huggingface_hub",
      advisoryCommand: null,
      children: [
        {
          id: "global:hf:qwen",
          name: "models--Qwen--Qwen2.5-Coder-7B",
          path: isMac
            ? "/Users/dev/.cache/huggingface/hub/models--Qwen--Qwen2.5-Coder-7B"
            : "C:\\Users\\dev\\.cache\\huggingface\\hub\\models--Qwen--Qwen2.5-Coder-7B",
          sizeBytes: Math.round(3.1 * GB),
          lastModifiedDays: 44,
        },
        {
          id: "global:hf:bge",
          name: "models--BAAI--bge-small-en-v1.5",
          path: isMac
            ? "/Users/dev/.cache/huggingface/hub/models--BAAI--bge-small-en-v1.5"
            : "C:\\Users\\dev\\.cache\\huggingface\\hub\\models--BAAI--bge-small-en-v1.5",
          sizeBytes: Math.round(1.6 * GB),
          lastModifiedDays: 120,
        },
      ],
      selectedByDefault: false,
      requiresElevation: false,
    },
    {
      id: "global:docker-vm",
      name: "Docker Desktop VM Disk",
      ecosystem: "Docker",
      category: "containersAndAi",
      source: "global",
      safety: "advisory",
      path: isMac
        ? "/Users/dev/Library/Containers/com.docker.docker/Data/vms"
        : "C:\\Users\\dev\\AppData\\Local\\Docker\\wsl\\disk",
      projectRoot: null,
      projectName: null,
      artifactKind: null,
      sizeBytes: Math.round(8.2 * GB),
      itemCount: 1,
      lastModifiedDays: 3,
      isActiveProject: false,
      descriptionCode: "docker_vm_disk",
      advisoryCommand: "docker system prune -af",
      children: [],
      selectedByDefault: false,
      requiresElevation: false,
    },
  );

  const workspaceItems: DevCacheItem[] = [];
  if (includeWorkspace && workspaceRoots.length > 0) {
    const root0 = workspaceRoots[0];
    const sep = isMac ? "/" : "\\";
    workspaceItems.push(
      {
        id: "ws:old-cli-tool:target",
        name: "old-cli-tool / target",
        ecosystem: "Rust",
        category: "workspaceArtifacts",
        source: "workspace",
        safety: "safe",
        path: `${root0}${sep}old-cli-tool${sep}target`,
        projectRoot: `${root0}${sep}old-cli-tool`,
        projectName: "old-cli-tool",
        artifactKind: "target",
        sizeBytes: Math.round(2.3 * GB),
        itemCount: 1840,
        lastModifiedDays: 64,
        isActiveProject: false,
        descriptionCode: "workspace_artifact",
        advisoryCommand: null,
        children: [],
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "ws:marketing-site:node_modules",
        name: "marketing-site / node_modules",
        ecosystem: "Node",
        category: "workspaceArtifacts",
        source: "workspace",
        safety: "safe",
        path: `${root0}${sep}marketing-site${sep}node_modules`,
        projectRoot: `${root0}${sep}marketing-site`,
        projectName: "marketing-site",
        artifactKind: "node_modules",
        sizeBytes: 780 * MB,
        itemCount: 14200,
        lastModifiedDays: 108,
        isActiveProject: false,
        descriptionCode: "workspace_artifact",
        advisoryCommand: null,
        children: [],
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "ws:ml-experiments:venv",
        name: "ml-experiments / .venv",
        ecosystem: "Python",
        category: "workspaceArtifacts",
        source: "workspace",
        safety: "safe",
        path: `${root0}${sep}ml-experiments${sep}.venv`,
        projectRoot: `${root0}${sep}ml-experiments`,
        projectName: "ml-experiments",
        artifactKind: ".venv",
        sizeBytes: Math.round(1.1 * GB),
        itemCount: 6420,
        lastModifiedDays: 42,
        isActiveProject: false,
        descriptionCode: "workspace_artifact",
        advisoryCommand: null,
        children: [],
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "ws:unbind:target",
        name: "unbind / target",
        ecosystem: "Rust",
        category: "workspaceArtifacts",
        source: "workspace",
        safety: "review",
        path: `${root0}${sep}unbind${sep}target`,
        projectRoot: `${root0}${sep}unbind`,
        projectName: "unbind",
        artifactKind: "target",
        sizeBytes: Math.round(1.4 * GB),
        itemCount: 2150,
        lastModifiedDays: 1,
        isActiveProject: true,
        descriptionCode: "workspace_active_artifact",
        advisoryCommand: null,
        children: [],
        selectedByDefault: false,
        requiresElevation: false,
      },
    );
  }

  return [...globalItems, ...workspaceItems];
}

function summarizeDevCacheScan(items: DevCacheItem[], cancelled = false): DevCacheScanResult {
  let totalBytes = 0;
  let safeBytes = 0;
  let reviewBytes = 0;
  let workspaceBytes = 0;

  for (const item of items) {
    totalBytes += item.sizeBytes;
    if (item.safety === "safe" && !item.isActiveProject) {
      safeBytes += item.sizeBytes;
    } else if (item.safety === "review" || item.isActiveProject) {
      reviewBytes += item.sizeBytes;
    }
    if (item.source === "workspace") {
      workspaceBytes += item.sizeBytes;
    }
  }

  return {
    items,
    totalBytes,
    safeBytes,
    reviewBytes,
    workspaceBytes,
    scannedAt: new Date().toISOString(),
    cancelled,
  };
}

let previewStateInitializedPlatform: PlatformKind | null = null;
let previewSettingsState: AppSettings | null = null;
let previewAppsState: InstalledApp[] = [];
let previewStartupState: StartupItem[] = [];
let previewBackupsState: BackupEntry[] = [];
let previewLogsState: OperationLogEntry[] = [];
let previewTracesState: InstallTrace[] = [];
let previewBaselinesState: InventoryBaseline[] = [];
let previewCleanedCacheIds = new Set<string>();

function ensurePreviewState() {
  const platform = getPreviewPlatform();
  if (previewStateInitializedPlatform === platform && previewSettingsState) {
    return;
  }
  previewStateInitializedPlatform = platform;
  const isMac = platform === "macos";
  const localeParam = getPreviewQueryParam("previewLocale");
  const themeParam = getPreviewQueryParam("previewTheme");

  previewSettingsState = {
    portableMode: !isMac,
    dataDir: isMac
      ? "/Users/dev/Library/Application Support/Unbind"
      : "C:\\Portable\\Unbind\\unbind-data",
    useRecycleBin: true,
    autoBackupRegistry: true,
    createRestorePoint: false,
    showSystemComponents: false,
    showWindowsUpdates: false,
    language:
      localeParam === "en" || localeParam === "zh-CN" ? localeParam : "auto",
    theme:
      themeParam === "light" || themeParam === "dark" || themeParam === "system"
        ? themeParam
        : "system",
    customTrackRoots: [],
    portableAppRoots: [],
    devWorkspaceRoots: isMac
      ? ["/Users/dev/Workspace", "/Users/dev/Projects"]
      : ["D:\\Workspace", "C:\\Users\\dev\\Projects"],
    defaultTrackMode: "hybridSnapshot",
    closeToTray: false,
    autoCheckUpdates: true,
  };
  previewAppsState = createInitialPreviewApps(platform);
  previewStartupState = createInitialPreviewStartup(platform);
  previewBackupsState = createInitialPreviewBackups(platform);
  previewLogsState = createInitialPreviewLogs(platform);
  previewTracesState = createInitialPreviewTraces(platform);
  previewBaselinesState = buildInitialPreviewBaselines(platform, previewAppsState);
  previewCleanedCacheIds = new Set<string>();
}

export const api = {
  async getSystemStatus(): Promise<SystemStatus> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      const platform = getPreviewPlatform();
      const isMac = platform === "macos";
      return {
        isElevated: false,
        workerConnected: false,
        portableMode: Boolean(previewSettingsState?.portableMode),
        dataDir: previewSettingsState?.dataDir ?? "",
        windowsVersion: isMac
          ? "macOS 15.3 (Apple Silicon)"
          : "Windows 11 24H2 (x64)",
        osVersion: isMac
          ? "macOS 15.3 (Apple Silicon)"
          : "Windows 11 24H2 (x64)",
        arch: isMac ? "arm64" : "x64",
        platform,
        capabilities: isMac
          ? MACOS_DEFAULT_CAPABILITIES
          : WINDOWS_DEFAULT_CAPABILITIES,
        appVersion: "0.6.2",
      };
    }
    return invoke<SystemStatus>("get_system_status");
  },

  async getSettings(): Promise<AppSettings> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      return { ...previewSettingsState! };
    }
    return invoke<AppSettings>("get_settings");
  },

  async saveSettings(settings: AppSettings): Promise<AppSettings> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      previewSettingsState = { ...settings };
      return { ...previewSettingsState };
    }
    return invoke<AppSettings>("save_settings", { settings });
  },

  async getTraySnapshot(): Promise<TraySnapshot> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      const platform = getPreviewPlatform();
      return {
        appVersion: "0.6.2",
        isElevated: false,
        workerConnected: false,
        portableMode: Boolean(previewSettingsState?.portableMode),
        mainWindowVisible: true,
        installedCount: previewAppsState.length,
        activeTrackCount: 0,
        language: previewSettingsState?.language ?? "auto",
        resolvedLocale: previewSettingsState?.language === "zh-CN" ? "zh-CN" : "en",
        theme: previewSettingsState?.theme ?? "system",
        closeToTray: Boolean(previewSettingsState?.closeToTray),
        platform,
      };
    }
    return invoke<TraySnapshot>("get_tray_snapshot");
  },

  async resizeTrayMenu(height: number): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("resize_tray_menu", { height });
  },

  async hideTrayMenu(): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("hide_tray_menu");
  },

  async previewTrayMenu(): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("preview_tray_menu");
  },

  async executeTrayAction(action: string): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("execute_tray_action", { action });
  },

  async listApps(): Promise<InstalledApp[]> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      return [...previewAppsState];
    }
    return invoke<InstalledApp[]>("list_apps");
  },

  async resolveAppSizes(): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("resolve_app_sizes");
  },

  async getAppIcons(appIds: string[]): Promise<Record<string, string>> {
    if (!isTauriRuntime() || appIds.length === 0) return {};
    return invoke<Record<string, string>>("get_app_icons", { appIds });
  },

  async elevateSession(): Promise<boolean> {
    if (!isTauriRuntime()) return true;
    return invoke<boolean>("elevate_session");
  },

  async runUninstall(app: InstalledApp, quiet: boolean): Promise<UninstallExecutionResult> {
    if (!isTauriRuntime()) {
      return {
        launched: true,
        exitCode: 0,
        timedOut: false,
        outcome: "succeeded",
        canScanLeftovers: true,
        message: `Preview uninstall simulated for ${app.name}`,
      };
    }
    return invoke<UninstallExecutionResult>("run_uninstall", { app, quiet });
  },

  async startUninstallSession(
    app: InstalledApp,
    quiet: boolean,
  ): Promise<UninstallSessionSnapshot> {
    if (!isTauriRuntime()) {
      const waitMode = getPreviewQueryParam("previewUninstallWait");
      const sessionId = `preview-uninst-${Date.now()}`;
      if (waitMode === "children" || waitMode === "root" || waitMode === "bystander") {
        const snapshot: UninstallSessionSnapshot =
          waitMode === "root"
            ? {
                sessionId,
                phase: "runningRoot",
                elapsedSecs: 16,
                rootPid: 10748,
                rootExited: false,
                rootExitCode: null,
                activeProcesses: [{ pid: 10748, name: "uninst.exe", isBystander: false }],
                ignoredBystanders: [],
                detached: false,
                result: null,
                error: null,
              }
            : waitMode === "bystander"
              ? {
                  sessionId,
                  phase: "waitingChildren",
                  elapsedSecs: 6,
                  rootPid: 10748,
                  rootExited: true,
                  rootExitCode: 0,
                  activeProcesses: [],
                  ignoredBystanders: [
                    { pid: 9412, name: "dllhost.exe", isBystander: true },
                    { pid: 19864, name: "chrome.exe", isBystander: true },
                  ],
                  detached: false,
                  result: null,
                  error: null,
                }
              : {
                  sessionId,
                  phase: "waitingChildren",
                  elapsedSecs: 16,
                  rootPid: 10748,
                  rootExited: true,
                  rootExitCode: 0,
                  activeProcesses: [
                    { pid: 14820, name: "HRUninstHelper.exe", isBystander: false },
                  ],
                  ignoredBystanders: [{ pid: 9412, name: "dllhost.exe", isBystander: true }],
                  detached: false,
                  result: null,
                  error: null,
                };
        previewUninstallSessions.set(sessionId, {
          appName: app.name,
          mode: waitMode,
          polls: 0,
          snapshot,
        });
        return { ...snapshot };
      }

      const result: UninstallExecutionResult = {
        launched: true,
        exitCode: 0,
        timedOut: false,
        outcome: "succeeded",
        canScanLeftovers: true,
        message: `Preview uninstall simulated for ${app.name}`,
      };
      return {
        sessionId,
        phase: "finished",
        elapsedSecs: 0,
        rootPid: null,
        rootExited: true,
        rootExitCode: 0,
        activeProcesses: [],
        ignoredBystanders: [],
        detached: false,
        result,
        error: null,
      };
    }
    return invoke<UninstallSessionSnapshot>("start_uninstall_session", { app, quiet });
  },

  async pollUninstallSession(sessionId: string): Promise<UninstallSessionSnapshot> {
    if (!isTauriRuntime()) {
      const entry = previewUninstallSessions.get(sessionId);
      if (!entry) {
        throw new Error(`Uninstall session '${sessionId}' not found`);
      }
      entry.polls += 1;
      entry.snapshot = {
        ...entry.snapshot,
        elapsedSecs: entry.snapshot.elapsedSecs + 1,
      };
      if (entry.mode === "bystander" && entry.polls >= 4) {
        entry.snapshot = {
          ...entry.snapshot,
          phase: "finished",
          activeProcesses: [],
          result: {
            launched: true,
            exitCode: 0,
            timedOut: false,
            outcome: "succeeded",
            canScanLeftovers: true,
            message:
              "Uninstaller completed successfully (exit code 0); detached lingering bystander process(es): chrome.exe, dllhost.exe",
          },
        };
      }
      return { ...entry.snapshot };
    }
    return invoke<UninstallSessionSnapshot>("poll_uninstall_session", { sessionId });
  },

  async detachUninstallSession(sessionId: string): Promise<UninstallSessionSnapshot> {
    if (!isTauriRuntime()) {
      const entry = previewUninstallSessions.get(sessionId);
      const next: UninstallSessionSnapshot = {
        ...(entry?.snapshot ?? {
          sessionId,
          phase: "finished" as const,
          elapsedSecs: 0,
          rootPid: null,
          rootExited: false,
          rootExitCode: null,
          activeProcesses: [],
          ignoredBystanders: [],
          detached: true,
          result: null,
          error: null,
        }),
        phase: "finished",
        detached: true,
        result: {
          launched: true,
          exitCode: entry?.snapshot.rootExitCode ?? null,
          timedOut: false,
          outcome: "stillRunning",
          canScanLeftovers: false,
          message: "Stopped waiting for uninstaller process tree at user request",
        },
      };
      previewUninstallSessions.delete(sessionId);
      return next;
    }
    return invoke<UninstallSessionSnapshot>("detach_uninstall_session", { sessionId });
  },

  async scanAppLeftovers(app: InstalledApp): Promise<LeftoverItem[]> {
    if (!isTauriRuntime()) {
      const isMac = getPreviewPlatform() === "macos";
      if (isMac) {
        const bid = app.bundleId || `com.example.${app.name.toLowerCase().replace(/\s+/g, "")}`;
        return [
          {
            id: `lo-app-${app.id}`,
            kind: "directory",
            path: app.installLocation || `/Applications/${app.name}.app`,
            valueName: null,
            sizeBytes: app.estimatedSizeKb * 1024,
            confidence: "high",
            reason: `Application bundle (${app.name}.app)`,
            reasonCode: "macos_app_bundle",
            reasonParam: `${app.name}.app`,
            selectedByDefault: true,
            requiresElevation: false,
          },
          {
            id: `lo-pref-${app.id}`,
            kind: "preferencePlist",
            path: `/Users/dev/Library/Preferences/${bid}.plist`,
            valueName: null,
            sizeBytes: 12_400,
            confidence: "high",
            reason: `Preference plist (${bid}.plist)`,
            reasonCode: "macos_preference_plist",
            reasonParam: `${bid}.plist`,
            selectedByDefault: true,
            requiresElevation: false,
          },
          {
            id: `lo-la-${app.id}`,
            kind: "launchAgent",
            path: `/Users/dev/Library/LaunchAgents/${bid}.helper.plist`,
            valueName: null,
            sizeBytes: 1_840,
            confidence: "high",
            reason: `Background LaunchAgent (${bid}.helper.plist)`,
            reasonCode: "macos_launch_agent",
            reasonParam: `${bid}.helper.plist`,
            selectedByDefault: true,
            requiresElevation: false,
          },
          {
            id: `lo-cache-${app.id}`,
            kind: "directory",
            path: `/Users/dev/Library/Caches/${bid}`,
            valueName: null,
            sizeBytes: 64 * 1024 * 1024,
            confidence: "high",
            reason: `Exact match with Bundle ID (${bid})`,
            reasonCode: "macos_bundle_id_match",
            reasonParam: bid,
            selectedByDefault: true,
            requiresElevation: false,
          },
        ];
      }
      return [
        {
          id: `lo-dir-${app.id}`,
          kind: "directory",
          path: app.installLocation || `C:\\Program Files\\${app.name}`,
          valueName: null,
          sizeBytes: 18 * 1024 * 1024,
          confidence: "high",
          reason: "Remaining installation directory",
          reasonCode: "remaining_install_dir",
          reasonParam: null,
          selectedByDefault: true,
          requiresElevation: false,
        },
        {
          id: `lo-progid-${app.id}`,
          kind: "registryKey",
          path: `HKCU\\Software\\Classes\\${app.name.replace(/\s+/g, "")}.AssocFile.PNG`,
          valueName: null,
          sizeBytes: 0,
          confidence: "high",
          reason: `File association ProgID '${app.name.replace(/\s+/g, "")}.AssocFile.PNG' references application`,
          reasonCode: "file_assoc_progid",
          reasonParam: `${app.name.replace(/\s+/g, "")}.AssocFile.PNG`,
          selectedByDefault: true,
          requiresElevation: false,
        },
        {
          id: `lo-extdef-${app.id}`,
          kind: "registryValue",
          path: "HKCU\\Software\\Classes\\.png",
          valueName: "",
          sizeBytes: 0,
          confidence: "high",
          reason: `Extension '.png' default ProgID points to '${app.name.replace(/\s+/g, "")}.AssocFile.PNG'`,
          reasonCode: "file_ext_default_progid",
          reasonParam: `${app.name.replace(/\s+/g, "")}.AssocFile.PNG`,
          selectedByDefault: true,
          requiresElevation: false,
        },
        {
          id: `lo-uc-${app.id}`,
          kind: "registryKey",
          path: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png\\UserChoice",
          valueName: null,
          sizeBytes: 0,
          confidence: "high",
          reason: `Default app (UserChoice) for '.png' points to '${app.name.replace(/\s+/g, "")}.AssocFile.PNG'`,
          reasonCode: "file_ext_user_choice",
          reasonParam: ".png",
          selectedByDefault: true,
          requiresElevation: false,
        },
      ];
    }
    return invoke<LeftoverItem[]>("scan_app_leftovers", { app });
  },

  async scanForceTarget(path: string): Promise<[InstalledApp, LeftoverItem[]]> {
    return invoke<[InstalledApp, LeftoverItem[]]>("scan_force_target", { path });
  },

  async cleanLeftovers(
    appName: string,
    items: LeftoverItem[],
    options: CleanupOptions,
  ): Promise<CleanupReport> {
    if (!isTauriRuntime()) {
      const freed = items.reduce((acc, i) => acc + i.sizeBytes, 0);
      return {
        succeeded: items.length,
        failed: 0,
        scheduledForReboot: 0,
        freedBytes: freed,
        regBackupPath: null,
        restorePointCreated: false,
        details: items.map((i) => ({
          itemId: i.id,
          path: i.path,
          success: true,
          scheduledForReboot: false,
          error: null,
        })),
      };
    }
    return invoke<CleanupReport>("clean_leftovers", { appName, items, options });
  },

  async findRunningAppProcesses(installLocation: string): Promise<RunningProcessInfo[]> {
    if (!isTauriRuntime() || !installLocation.trim()) return [];
    return invoke<RunningProcessInfo[]>("find_running_app_processes", { installLocation });
  },

  async checkFileLocks(paths: string[]): Promise<LockingProcessInfo[]> {
    if (!isTauriRuntime()) return [];
    return invoke<LockingProcessInfo[]>("check_file_locks", { paths });
  },

  async terminateLockingProcesses(
    pids: number[],
  ): Promise<Array<[number, boolean, string | null]>> {
    if (!isTauriRuntime()) return pids.map((pid) => [pid, true, null]);
    return invoke<Array<[number, boolean, string | null]>>("terminate_locking_processes", { pids });
  },

  async listStartupItems(): Promise<StartupItem[]> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      return [...previewStartupState];
    }
    return invoke<StartupItem[]>("list_startup_items");
  },

  async setStartupEnabled(item: StartupItem, enabled: boolean): Promise<void> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      previewStartupState = previewStartupState.map((s) =>
        s.id === item.id ? { ...s, enabled } : s,
      );
      return;
    }
    return invoke<void>("set_startup_enabled", { item, enabled });
  },

  async deleteStartupItem(item: StartupItem): Promise<void> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      previewStartupState = previewStartupState.filter((s) => s.id !== item.id);
      return;
    }
    return invoke<void>("delete_startup_item", { item });
  },

  async startInstallTrack(
    appName: string,
    installerPath: string,
    launchInstaller: boolean,
    extraRoots?: string[],
    trackMode?: TrackMode,
  ): Promise<ActiveTrackSession> {
    return invoke<ActiveTrackSession>("start_install_track", {
      appName,
      installerPath,
      launchInstaller,
      extraRoots: extraRoots ?? [],
      trackMode: trackMode ?? "hybridSnapshot",
    });
  },

  async pollInstallTrackStats(sessionId: string): Promise<EtwSessionStats | null> {
    if (!isTauriRuntime()) return null;
    return invoke<EtwSessionStats | null>("poll_install_track_stats", { sessionId });
  },

  async finishInstallTrack(sessionId: string): Promise<InstallTrace> {
    return invoke<InstallTrace>("finish_install_track", { sessionId });
  },

  async cancelInstallTrack(sessionId: string): Promise<boolean> {
    return invoke<boolean>("cancel_install_track", { sessionId });
  },

  async listActiveTrackSessions(): Promise<ActiveTrackSession[]> {
    if (!isTauriRuntime()) return [];
    return invoke<ActiveTrackSession[]>("list_active_track_sessions");
  },

  async listInstallTraces(): Promise<InstallTrace[]> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      return [...previewTracesState];
    }
    return invoke<InstallTrace[]>("list_install_traces");
  },

  async getTraceLeftovers(traceId: string): Promise<LeftoverItem[]> {
    return invoke<LeftoverItem[]>("get_trace_leftovers", { traceId });
  },

  async deleteInstallTrace(traceId: string): Promise<void> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      previewTracesState = previewTracesState.filter((t) => t.id !== traceId);
      return;
    }
    return invoke<void>("delete_install_trace", { traceId });
  },

  async exportInstallTrace(traceId: string, outputPath: string): Promise<void> {
    return invoke<void>("export_install_trace", { traceId, outputPath });
  },

  async importInstallTrace(inputPath: string): Promise<InstallTrace> {
    return invoke<InstallTrace>("import_install_trace", { inputPath });
  },

  async listRegistryBackups(): Promise<BackupEntry[]> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      return [...previewBackupsState];
    }
    return invoke<BackupEntry[]>("list_registry_backups");
  },

  async previewRegistryBackup(path: string): Promise<string> {
    if (!isTauriRuntime()) {
      if (getPreviewPlatform() === "macos") {
        return `<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0">\n<dict>\n  <key>Label</key>\n  <string>com.figma.Desktop.helper</string>\n  <key>RunAtLoad</key>\n  <true/>\n</dict>\n</plist>`;
      }
      return `Windows Registry Editor Version 5.00\n\n[HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OldVendorUtility]\n"DisplayName"="Legacy Driver Utility"\n"DisplayVersion"="2.1.0"`;
    }
    return invoke<string>("preview_registry_backup", { path });
  },

  async restoreRegistryBackup(path: string): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("restore_registry_backup", { path });
  },

  async deleteRegistryBackup(path: string): Promise<void> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      previewBackupsState = previewBackupsState.filter((b) => b.path !== path);
      return;
    }
    return invoke<void>("delete_registry_backup", { path });
  },

  async listOperationLogs(limit = 200): Promise<OperationLogEntry[]> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      return previewLogsState.slice(0, limit);
    }
    return invoke<OperationLogEntry[]>("list_operation_logs", { limit });
  },

  async clearOperationLogs(): Promise<void> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      previewLogsState = [];
      return;
    }
    return invoke<void>("clear_operation_logs");
  },

  async createRestorePoint(description: string): Promise<boolean> {
    if (!isTauriRuntime()) return true;
    return invoke<boolean>("create_restore_point", { description });
  },

  async openBackupsFolder(): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("open_backups_folder");
  },

  async openPathInExplorer(path: string): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("open_path_in_explorer", { path });
  },

  async openKeyInRegedit(keyPath: string): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("open_key_in_regedit", { keyPath });
  },

  async openExternalUrl(url: string): Promise<void> {
    if (!isTauriRuntime()) {
      window.open(url, "_blank", "noopener,noreferrer");
      return;
    }
    return invoke<void>("open_external_url", { url });
  },

  async openReleaseUrl(url: string): Promise<void> {
    if (!isTauriRuntime()) {
      window.open(url, "_blank", "noopener,noreferrer");
      return;
    }
    return invoke<void>("open_release_url", { url });
  },

  async exportApps(
    format: ExportFormat,
    outputPath: string,
    apps?: InstalledApp[],
  ): Promise<number> {
    return invoke<number>("export_apps", { format, outputPath, apps });
  },

  async saveInventoryBaseline(
    label?: string,
    scanScope?: BaselineScanScope,
    refreshScan = false,
  ): Promise<BaselineSummary> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      const scope = scanScope ?? { ...FULL_BASELINE_SCOPE };
      const records = previewAppsState
        .filter((a) => {
          const kindOk =
            a.kind === "win32"
              ? scope.includeWin32
              : a.kind === "msi"
                ? scope.includeMsi
                : a.kind === "macApp"
                  ? (scope.includeMacApps ?? true)
                  : scope.includeStoreApps;
          if (!kindOk) return false;
          if (a.isSystemComponent && !scope.includeSystemComponents) return false;
          if (a.isWindowsUpdate && !scope.includeWindowsUpdates) return false;
          return true;
        })
        .map(appToPreviewRecord);
      const id = `preview-${Date.now()}`;
      const baseline: InventoryBaseline = {
        formatVersion: 1,
        id,
        label: label?.trim() || `Baseline ${new Date().toISOString().slice(0, 16).replace("T", " ")}`,
        createdAt: new Date().toISOString(),
        scanScope: scope,
        appCount: records.length,
        apps: records,
      };
      previewBaselinesState = [baseline, ...previewBaselinesState];
      const baseDir =
        getPreviewPlatform() === "macos"
          ? "/Users/dev/Library/Application Support/Unbind/baselines"
          : "C:\\Portable\\Unbind\\unbind-data\\baselines";
      const sep = getPreviewPlatform() === "macos" ? "/" : "\\";
      return {
        id: baseline.id,
        label: baseline.label,
        createdAt: baseline.createdAt,
        formatVersion: baseline.formatVersion,
        scanScope: baseline.scanScope,
        appCount: baseline.appCount,
        path: `${baseDir}${sep}${id}.ubbaseline.json`,
      };
    }
    return invoke<BaselineSummary>("save_inventory_baseline", {
      label: label?.trim() || null,
      scanScope: scanScope ?? null,
      refreshScan,
    });
  },

  async listInventoryBaselines(): Promise<BaselineSummary[]> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      const baseDir =
        getPreviewPlatform() === "macos"
          ? "/Users/dev/Library/Application Support/Unbind/baselines"
          : "C:\\Portable\\Unbind\\unbind-data\\baselines";
      const sep = getPreviewPlatform() === "macos" ? "/" : "\\";
      return previewBaselinesState.map((b) => ({
        id: b.id,
        label: b.label,
        createdAt: b.createdAt,
        formatVersion: b.formatVersion,
        scanScope: b.scanScope,
        appCount: b.appCount,
        path: `${baseDir}${sep}${b.id}.ubbaseline.json`,
      }));
    }
    return invoke<BaselineSummary[]>("list_inventory_baselines");
  },

  async deleteInventoryBaseline(baselineId: string): Promise<void> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      previewBaselinesState = previewBaselinesState.filter((b) => b.id !== baselineId);
      return;
    }
    return invoke<void>("delete_inventory_baseline", { baselineId });
  },

  async exportInventoryBaseline(baselineId: string, outputPath: string): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>("export_inventory_baseline", { baselineId, outputPath });
  },

  async inspectBaselineFile(path: string): Promise<BaselineFileInspection> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      if (
        path === "__preview_legacy__" ||
        path === "C:\\Exports\\installed-apps-2026-11-15.json"
      ) {
        return {
          status: "legacyScopeRequired",
          sourcePath: "C:\\Exports\\installed-apps-2026-11-15.json",
          appCount: 2,
          hasWin32: true,
          hasMsi: false,
          hasStoreApps: false,
          hasSystemComponents: false,
          hasWindowsUpdates: false,
          suggestedScope: {
            includeWin32: true,
            includeMsi: false,
            includeStoreApps: false,
            includeSystemComponents: false,
            includeWindowsUpdates: false,
          },
          warning:
            "This file is a legacy software export without scan-scope metadata and may have been filtered when exported. Specify the matching scan scope before running a diff.",
        };
      }
      const first = previewBaselinesState[0];
      return {
        status: "ready",
        sourcePath: path,
        baseline: first,
      };
    }
    return invoke<BaselineFileInspection>("inspect_baseline_file", { path });
  },

  async diffInventoryBaseline(
    baselineId: string,
    refreshScan = true,
  ): Promise<BaselineDiffReport> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      const target = previewBaselinesState.find((b) => b.id === baselineId);
      if (!target) {
        throw new Error(`Baseline '${baselineId}' not found`);
      }
      return computePreviewBaselineDiff(target, previewAppsState, false, null);
    }
    return invoke<BaselineDiffReport>("diff_inventory_baseline", {
      baselineId,
      refreshScan,
    });
  },

  async diffBaselineFile(
    path: string,
    legacyScopeOverride?: BaselineScanScope | null,
    refreshScan = true,
  ): Promise<BaselineDiffReport> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      if (
        path === "__preview_legacy__" ||
        path === "C:\\Exports\\installed-apps-2026-11-15.json"
      ) {
        if (!legacyScopeOverride) {
          throw new Error("LEGACY_SCOPE_REQUIRED: Specify scan scope before diffing legacy export.");
        }
        const legacyApps = previewAppsState.slice(0, 2).map(appToPreviewRecord);
        const synthetic: InventoryBaseline = {
          formatVersion: 0,
          id: "legacy:preview",
          label: "installed-apps-2026-11-15",
          createdAt: "",
          scanScope: legacyScopeOverride,
          appCount: legacyApps.length,
          apps: legacyApps,
        };
        return computePreviewBaselineDiff(
          synthetic,
          previewAppsState,
          true,
          "Compared against a legacy export using user-specified scope; items excluded when the legacy file was originally filtered may still appear as Added.",
        );
      }
      const first = previewBaselinesState[0];
      return computePreviewBaselineDiff(first, previewAppsState, false, null);
    }
    return invoke<BaselineDiffReport>("diff_baseline_file", {
      path,
      legacyScopeOverride: legacyScopeOverride ?? null,
      refreshScan,
    });
  },

  async getShellIntegrationStatus(): Promise<ShellIntegrationStatus> {
    if (!isTauriRuntime()) {
      return {
        forceRemoveEnabled: false,
        trackInstallEnabled: false,
        registeredExe: "",
      };
    }
    return invoke<ShellIntegrationStatus>("get_shell_integration_status");
  },

  async setShellIntegration(
    forceRemove: boolean,
    trackInstall: boolean,
    locale: string,
  ): Promise<ShellIntegrationStatus> {
    return invoke<ShellIntegrationStatus>("set_shell_integration", {
      forceRemove,
      trackInstall,
      locale,
    });
  },

  async checkForUpdates(): Promise<UpdateCheckResult> {
    if (!isTauriRuntime()) {
      const mockUpdate = buildPreviewMockUpdate(getPreviewPlatform());
      const mode = getPreviewUpdateMode();
      if (mode === "uptodate") {
        previewUpdateCheck = {
          ...mockUpdate,
          latestVersion: mockUpdate.currentVersion,
          latestTag: `v${mockUpdate.currentVersion}`,
          hasUpdate: false,
        };
      } else {
        previewUpdateCheck = { ...mockUpdate };
      }
      return previewUpdateCheck;
    }
    return invoke<UpdateCheckResult>("check_for_updates");
  },

  async getUpdateState(): Promise<UpdateStateSnapshot> {
    if (!isTauriRuntime()) {
      const mockUpdate = buildPreviewMockUpdate(getPreviewPlatform());
      const mode = getPreviewUpdateMode();
      if (mode === "available" && !previewUpdateCheck) {
        previewUpdateCheck = { ...mockUpdate };
      } else if (mode === "ready" && !previewUpdateCheck) {
        previewUpdateCheck = { ...mockUpdate };
        previewUpdateProgress = {
          stage: "ready",
          version: mockUpdate.latestVersion,
          tag: mockUpdate.latestTag ?? "v0.6.3",
          downloadedBytes: mockUpdate.exeAssetSize ?? 7_340_032,
          totalBytes: mockUpdate.exeAssetSize ?? 7_340_032,
          percent: 100,
          error: null,
          staged: {
            version: mockUpdate.latestVersion,
            tag: mockUpdate.latestTag ?? "v0.6.3",
            assetName: mockUpdate.exeAssetName ?? "unbind-v0.6.3-x86_64-windows.exe",
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            fileSize: mockUpdate.exeAssetSize ?? 7_340_032,
            stagedExePath: "/tmp/unbind-updater/stage-0.6.3/Unbind.app",
            stagingDir: "/tmp/unbind-updater/stage-0.6.3",
          },
        };
      }
      return {
        latestCheck: previewUpdateCheck,
        progress: previewUpdateProgress,
      };
    }
    return invoke<UpdateStateSnapshot>("get_update_state");
  },

  async downloadUpdate(): Promise<UpdateProgressEvent> {
    if (!isTauriRuntime()) {
      const mockUpdate = buildPreviewMockUpdate(getPreviewPlatform());
      const target = previewUpdateCheck ?? mockUpdate;
      const total = target.exeAssetSize ?? 7_340_032;
      if (previewDownloadTimer !== null) {
        window.clearInterval(previewDownloadTimer);
      }
      let pct = 12;
      const startEv: UpdateProgressEvent = {
        stage: "downloading",
        version: target.latestVersion,
        tag: target.latestTag ?? `v${target.latestVersion}`,
        downloadedBytes: Math.round((total * pct) / 100),
        totalBytes: total,
        percent: pct,
        error: null,
        staged: null,
      };
      emitPreviewProgress(startEv);
      previewDownloadTimer = window.setInterval(() => {
        pct += 22;
        if (pct < 100) {
          emitPreviewProgress({
            stage: "downloading",
            version: target.latestVersion,
            tag: target.latestTag ?? `v${target.latestVersion}`,
            downloadedBytes: Math.round((total * pct) / 100),
            totalBytes: total,
            percent: pct,
            error: null,
            staged: null,
          });
        } else {
          if (previewDownloadTimer !== null) {
            window.clearInterval(previewDownloadTimer);
            previewDownloadTimer = null;
          }
          emitPreviewProgress({
            stage: "verifying",
            version: target.latestVersion,
            tag: target.latestTag ?? `v${target.latestVersion}`,
            downloadedBytes: total,
            totalBytes: total,
            percent: 100,
            error: null,
            staged: null,
          });
          window.setTimeout(() => {
            emitPreviewProgress({
              stage: "ready",
              version: target.latestVersion,
              tag: target.latestTag ?? `v${target.latestVersion}`,
              downloadedBytes: total,
              totalBytes: total,
              percent: 100,
              error: null,
              staged: {
                version: target.latestVersion,
                tag: target.latestTag ?? `v${target.latestVersion}`,
                assetName: target.exeAssetName ?? "unbind-v0.6.3-x86_64-windows.exe",
                sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                fileSize: total,
                stagedExePath: "/tmp/unbind-updater/stage-0.6.3/Unbind.app",
                stagingDir: "/tmp/unbind-updater/stage-0.6.3",
              },
            });
          }, 420);
        }
      }, 240);
      return startEv;
    }
    return invoke<UpdateProgressEvent>("download_update");
  },

  async cancelUpdateDownload(): Promise<boolean> {
    if (!isTauriRuntime()) {
      if (previewDownloadTimer !== null) {
        window.clearInterval(previewDownloadTimer);
        previewDownloadTimer = null;
      }
      emitPreviewProgress({ ...EMPTY_UPDATE_PROGRESS });
      return true;
    }
    return invoke<boolean>("cancel_update_download");
  },

  async installStagedUpdate(): Promise<void> {
    if (!isTauriRuntime()) {
      emitPreviewProgress({
        ...previewUpdateProgress,
        stage: "installing",
      });
      return;
    }
    return invoke<void>("install_staged_update");
  },

  async consumeUpdateOutcome(): Promise<PendingUpdateOutcome | null> {
    if (!isTauriRuntime()) return null;
    return invoke<PendingUpdateOutcome | null>("consume_update_outcome");
  },

  async subscribeUpdateProgress(
    handler: (event: UpdateProgressEvent) => void,
  ): Promise<UnlistenFn> {
    if (!isTauriRuntime()) {
      previewProgressListeners.add(handler);
      return () => {
        previewProgressListeners.delete(handler);
      };
    }
    return listen<UpdateProgressEvent>("update://progress", (e) => {
      if (e.payload) {
        handler(e.payload);
      }
    });
  },

  async scanDevCaches(
    includeWorkspace: boolean,
    workspaceRoots: string[],
  ): Promise<DevCacheScanResult> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      previewDevCacheCancelled = false;
      const platform = getPreviewPlatform();
      const rawItems = createPreviewDevCacheItems(platform, includeWorkspace, workspaceRoots)
        .map((item) => {
          if (previewCleanedCacheIds.has(item.id)) return null;
          if (item.children.length > 0) {
            const remainingChildren = item.children.filter(
              (c) => !previewCleanedCacheIds.has(c.id),
            );
            if (remainingChildren.length === 0) return null;
            const childBytes = remainingChildren.reduce((acc, c) => acc + c.sizeBytes, 0);
            return {
              ...item,
              children: remainingChildren,
              itemCount: remainingChildren.length,
              sizeBytes: childBytes,
            };
          }
          return item;
        })
        .filter((x): x is DevCacheItem => x !== null);

      let runningBytes = 0;
      for (let i = 0; i < rawItems.length; i++) {
        if (previewDevCacheCancelled) {
          return summarizeDevCacheScan(rawItems.slice(0, i), true);
        }
        runningBytes += rawItems[i].sizeBytes;
        emitPreviewDevCacheProgress({
          phase: rawItems[i].source === "workspace" ? "workspace" : "global",
          scannedCount: i + 1,
          totalReclaimableBytes: runningBytes,
          currentLabel: rawItems[i].name,
        });
        await new Promise((resolve) => window.setTimeout(resolve, 25));
      }
      return summarizeDevCacheScan(rawItems, false);
    }
    return invoke<DevCacheScanResult>("scan_dev_caches", {
      includeWorkspace,
      workspaceRoots,
    });
  },

  async cancelDevCacheScan(): Promise<void> {
    if (!isTauriRuntime()) {
      previewDevCacheCancelled = true;
      return;
    }
    await invoke<unknown>("cancel_dev_cache_scan");
  },

  async cleanDevCaches(
    targets: DevCacheCleanTarget[],
    options: DevCacheCleanOptions,
  ): Promise<DevCacheCleanReport> {
    if (!isTauriRuntime()) {
      ensurePreviewState();
      await new Promise((resolve) => window.setTimeout(resolve, 180));
      const details: DevCacheCleanItemResult[] = targets.map((t) => {
        previewCleanedCacheIds.add(t.id);
        return {
          itemId: t.id,
          path: t.path,
          success: true,
          freedBytes: t.sizeBytes,
          error: null,
        };
      });
      const freedBytes = details.reduce((acc, d) => acc + d.freedBytes, 0);
      previewLogsState = [
        {
          timestamp: new Date().toISOString(),
          action: "CLEAN_DEVCACHE",
          target: "Developer Caches",
          summary: `${options.useRecycleBin ? "Moved to Trash" : "Deleted"} ${targets.length} item(s)`,
          success: true,
        },
        ...previewLogsState,
      ];
      return {
        succeeded: details.length,
        failed: 0,
        freedBytes,
        details,
      };
    }
    return invoke<DevCacheCleanReport>("clean_dev_caches", { targets, options });
  },

  async subscribeDevCacheProgress(
    handler: (event: DevCacheScanProgress) => void,
  ): Promise<UnlistenFn> {
    if (!isTauriRuntime()) {
      previewDevCacheProgressListeners.add(handler);
      return () => {
        previewDevCacheProgressListeners.delete(handler);
      };
    }
    return listen<DevCacheScanProgress>("devcache://progress", (e) => {
      if (e.payload) {
        handler(e.payload);
      }
    });
  },

  async takePendingCliAction(): Promise<CliAction | null> {
    if (!isTauriRuntime()) return null;
    return invoke<CliAction | null>("take_pending_cli_action");
  },

  async listPortableApps(roots: string[]): Promise<PortableApp[]> {
    if (!isTauriRuntime() || roots.length === 0) return [];
    return invoke<PortableApp[]>("list_portable_apps", { roots });
  },

  async getPortableAppIcons(appIds: string[]): Promise<Record<string, string>> {
    if (!isTauriRuntime() || appIds.length === 0) return {};
    return invoke<Record<string, string>>("get_portable_app_icons", { appIds });
  },

  async launchPortableApp(exePath: string, workingDir: string): Promise<void> {
    return invoke<void>("launch_portable_app", { exePath, workingDir });
  },

  async createPortableShortcut(
    exePath: string,
    name: string,
    location: ShortcutLocation,
  ): Promise<string> {
    return invoke<string>("create_portable_shortcut", { exePath, name, location });
  },

  async checkWingetUpdates(): Promise<WingetCheckResult> {
    if (!isTauriRuntime()) {
      const isMac = getPreviewPlatform() === "macos";
      if (isMac) {
        return {
          available: true,
          wingetVersion: "Homebrew 4.4.12",
          updates: [
            {
              name: "Raycast",
              packageId: "raycast",
              currentVersion: "1.87.0",
              availableVersion: "1.88.2",
              source: "homebrew",
              matchedAppId: "mac:com.raycast.macos",
            },
            {
              name: "Visual Studio Code",
              packageId: "visual-studio-code",
              currentVersion: "1.96.2",
              availableVersion: "1.97.0",
              source: "homebrew",
              matchedAppId: "mac:com.microsoft.VSCode",
            },
          ],
          error: null,
        };
      }
      return {
        available: true,
        wingetVersion: "winget v1.9.25200",
        updates: [
          {
            name: "Visual Studio Code",
            packageId: "Microsoft.VisualStudioCode",
            currentVersion: "1.96.2",
            availableVersion: "1.97.0",
            source: "winget",
            matchedAppId: "win:vscode",
          },
        ],
        error: null,
      };
    }
    return invoke<WingetCheckResult>("check_winget_updates");
  },

  async runWingetUpgrade(packageId: string, appName: string): Promise<WingetUpgradeResult> {
    if (!isTauriRuntime()) {
      return {
        packageId,
        appName,
        success: true,
        exitCode: 0,
        message: `Preview upgraded ${appName} (${packageId})`,
      };
    }
    return invoke<WingetUpgradeResult>("run_winget_upgrade", { packageId, appName });
  },

  async pickFile(filters?: Array<{ name: string; extensions: string[] }>): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    const selected = await open({
      multiple: false,
      directory: false,
      filters,
    });
    return typeof selected === "string" ? selected : null;
  },

  async pickFolder(): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    const selected = await open({
      multiple: false,
      directory: true,
    });
    return typeof selected === "string" ? selected : null;
  },

  async pickSavePath(defaultName: string, ext: string): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    const selected = await save({
      defaultPath: defaultName,
      filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
    });
    return selected ?? null;
  },

  windowControls: {
    minimize: () => (isTauriRuntime() ? getCurrentWindow().minimize() : Promise.resolve()),
    toggleMaximize: () =>
      isTauriRuntime() ? getCurrentWindow().toggleMaximize() : Promise.resolve(),
    close: () => (isTauriRuntime() ? getCurrentWindow().close() : Promise.resolve()),
    isMaximized: () =>
      isTauriRuntime() ? getCurrentWindow().isMaximized() : Promise.resolve(false),
    onResized: (handler: () => void) =>
      isTauriRuntime()
        ? getCurrentWindow().onResized(handler)
        : Promise.resolve(() => {}),
  },
};
