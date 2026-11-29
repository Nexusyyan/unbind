import { describe, expect, it } from "vitest";
import { getDict } from "../i18n";
import {
  computeAppSourceCounts,
  computeFilterCounts,
  filterAndSortApps,
  filterDevCacheItems,
  formatArchLabel,
  formatBytes,
  formatInactiveDays,
  formatSizeKb,
  isRecentDate,
  matchesAppSource,
} from "./format";
import { formatLeftoverReason } from "./leftoverReason";
import type { DevCacheItem, InstalledApp, LeftoverItem } from "../types";

const sampleApps: InstalledApp[] = [
  {
    id: "1",
    name: "7-Zip 24.08",
    publisher: "Igor Pavlov",
    version: "24.08",
    installDate: "2026-11-20",
    estimatedSizeKb: 5120,
    installLocation: "C:\\Program Files\\7-Zip",
    uninstallString: "C:\\Program Files\\7-Zip\\Uninstall.exe",
    quietUninstallString: "\"C:\\Program Files\\7-Zip\\Uninstall.exe\" /S",
    displayIcon: "",
    urlInfoAbout: "",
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
    sizeMeasured: false,
  },
  {
    id: "2",
    name: "Heavy Game Engine",
    publisher: "Studio X",
    version: "5.4",
    installDate: "2025-01-10",
    estimatedSizeKb: 250 * 1024,
    installLocation: "C:\\Program Files\\Heavy",
    uninstallString: "",
    quietUninstallString: "",
    displayIcon: "",
    urlInfoAbout: "",
    registryKey: "",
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
    sizeMeasured: true,
  },
  {
    id: "3",
    name: "Xcode",
    publisher: "Apple Inc.",
    version: "16.2",
    installDate: "2026-11-01",
    estimatedSizeKb: 10_000_000,
    installLocation: "/Applications/Xcode.app",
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
    id: "4",
    name: "Raycast",
    publisher: "Raycast Technologies",
    version: "1.87.0",
    installDate: "2026-11-22",
    estimatedSizeKb: 140_000,
    installLocation: "/Applications/Raycast.app",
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
];

const sampleDevCaches: DevCacheItem[] = [
  {
    id: "global:cargo",
    name: "Cargo Registry Cache",
    ecosystem: "Rust",
    category: "packageManagers",
    source: "global",
    safety: "safe",
    path: "/Users/dev/.cargo/registry",
    projectRoot: null,
    projectName: null,
    artifactKind: null,
    sizeBytes: 1_500_000_000,
    itemCount: 300,
    lastModifiedDays: 3,
    isActiveProject: false,
    descriptionCode: "cargo_registry_cache",
    advisoryCommand: null,
    children: [],
    selectedByDefault: true,
    requiresElevation: false,
  },
  {
    id: "ws:old:target",
    name: "old-cli / target",
    ecosystem: "Rust",
    category: "workspaceArtifacts",
    source: "workspace",
    safety: "safe",
    path: "/Users/dev/Workspace/old-cli/target",
    projectRoot: "/Users/dev/Workspace/old-cli",
    projectName: "old-cli",
    artifactKind: "target",
    sizeBytes: 800_000_000,
    itemCount: 900,
    lastModifiedDays: 95,
    isActiveProject: false,
    descriptionCode: "workspace_artifact",
    advisoryCommand: null,
    children: [],
    selectedByDefault: true,
    requiresElevation: false,
  },
  {
    id: "ws:active:target",
    name: "unbind / target",
    ecosystem: "Rust",
    category: "workspaceArtifacts",
    source: "workspace",
    safety: "review",
    path: "/Users/dev/Workspace/unbind/target",
    projectRoot: "/Users/dev/Workspace/unbind",
    projectName: "unbind",
    artifactKind: "target",
    sizeBytes: 300_000_000,
    itemCount: 400,
    lastModifiedDays: 1,
    isActiveProject: true,
    descriptionCode: "workspace_active_artifact",
    advisoryCommand: null,
    children: [],
    selectedByDefault: false,
    requiresElevation: false,
  },
];

describe("format utilities", () => {
  it("formats bytes, kilobytes, and architecture labels accurately", () => {
    expect(formatBytes(0)).toBe("-");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatSizeKb(1024)).toBe("1.0 MB");
    expect(formatSizeKb(1024 * 1024 * 2)).toBe("2.0 GB");
    expect(formatArchLabel("universal")).toBe("Universal");
    expect(formatArchLabel("arm64")).toBe("ARM64");
    expect(formatArchLabel("x64")).toBe("x64");
  });

  it("detects recent dates within window", () => {
    const ref = Date.parse("2026-11-24");
    expect(isRecentDate("2026-11-20", 30, ref)).toBe(true);
    expect(isRecentDate("2025-01-10", 30, ref)).toBe(false);
  });

  it("filters and sorts apps with multi-token query, source sub-menus, and counts", () => {
    const sourceCounts = computeAppSourceCounts(sampleApps, {
      showSystemComponents: false,
      showWindowsUpdates: false,
    });
    expect(sourceCounts.all).toBe(4);
    expect(sourceCounts.direct).toBe(1);
    expect(sourceCounts.appStore).toBe(1);
    expect(sourceCounts.homebrew).toBe(1);
    expect(sourceCounts.packageManager).toBe(2);

    expect(matchesAppSource(sampleApps[0], "packageManager")).toBe(true);
    expect(matchesAppSource(sampleApps[0], "direct")).toBe(false);
    expect(matchesAppSource(sampleApps[1], "direct")).toBe(true);
    expect(matchesAppSource(sampleApps[2], "appStore")).toBe(true);
    expect(matchesAppSource(sampleApps[3], "homebrew")).toBe(true);
    expect(matchesAppSource(sampleApps[3], "direct")).toBe(false);

    const large = filterAndSortApps(sampleApps, {
      sourceFilter: "all",
      query: "",
      filterMode: "large",
      sortField: "size",
      sortDesc: true,
      showSystemComponents: false,
      showWindowsUpdates: false,
    });
    expect(large).toHaveLength(3);
    expect(large[0].id).toBe("3");

    const broken = filterAndSortApps(sampleApps, {
      sourceFilter: "direct",
      query: "",
      filterMode: "broken",
      sortField: "name",
      sortDesc: false,
      showSystemComponents: false,
      showWindowsUpdates: false,
    });
    expect(broken).toHaveLength(1);
    expect(broken[0].name).toBe("Heavy Game Engine");

    const multiToken = filterAndSortApps(sampleApps, {
      sourceFilter: "packageManager",
      query: "igor scoop",
      filterMode: "all",
      sortField: "name",
      sortDesc: false,
      showSystemComponents: false,
      showWindowsUpdates: false,
    });
    expect(multiToken).toHaveLength(1);
    expect(multiToken[0].id).toBe("1");

    const bundleQuery = filterAndSortApps(sampleApps, {
      sourceFilter: "all",
      query: "com.apple.dt.xcode",
      filterMode: "all",
      sortField: "name",
      sortDesc: false,
      showSystemComponents: false,
      showWindowsUpdates: false,
    });
    expect(bundleQuery).toHaveLength(1);
    expect(bundleQuery[0].id).toBe("3");

    const allCounts = computeFilterCounts(sampleApps, {
      sourceFilter: "all",
      query: "",
      showSystemComponents: false,
      showWindowsUpdates: false,
      updatableAppIds: new Set(["1", "4"]),
    });
    expect(allCounts.all).toBe(4);
    expect(allCounts.updatable).toBe(2);

    const brewCounts = computeFilterCounts(sampleApps, {
      sourceFilter: "homebrew",
      query: "",
      showSystemComponents: false,
      showWindowsUpdates: false,
      updatableAppIds: new Set(["1", "4"]),
    });
    expect(brewCounts.all).toBe(1);
    expect(brewCounts.updatable).toBe(1);

    const appStoreOnly = filterAndSortApps(sampleApps, {
      sourceFilter: "appStore",
      query: "",
      filterMode: "all",
      sortField: "name",
      sortDesc: false,
      showSystemComponents: false,
      showWindowsUpdates: false,
    });
    expect(appStoreOnly).toHaveLength(1);
    expect(appStoreOnly[0].id).toBe("3");

    const homebrewOnly = filterAndSortApps(sampleApps, {
      sourceFilter: "homebrew",
      query: "",
      filterMode: "all",
      sortField: "name",
      sortDesc: false,
      showSystemComponents: false,
      showWindowsUpdates: false,
    });
    expect(homebrewOnly).toHaveLength(1);
    expect(homebrewOnly[0].id).toBe("4");
  });

  it("filters developer caches by mode, staleness, size, safety, and query", () => {
    const stale90 = filterDevCacheItems(sampleDevCaches, {
      mode: "workspace",
      filter: "stale90",
      query: "",
    });
    expect(stale90).toHaveLength(1);
    expect(stale90[0].id).toBe("ws:old:target");

    const safeOnly = filterDevCacheItems(sampleDevCaches, {
      mode: "all",
      filter: "safe",
      query: "",
    });
    expect(safeOnly.map((i) => i.id)).toEqual(["global:cargo", "ws:old:target"]);

    const large = filterDevCacheItems(sampleDevCaches, {
      mode: "all",
      filter: "large",
      query: "rust",
    });
    expect(large.map((i) => i.id)).toEqual(["global:cargo", "ws:old:target"]);

    const labels = { today: "Today", daysAgo: "{days}d ago", monthsAgo: "{months}mo ago" };
    expect(formatInactiveDays(null, labels)).toBe("-");
    expect(formatInactiveDays(0, labels)).toBe("Today");
    expect(formatInactiveDays(12, labels)).toBe("12d ago");
    expect(formatInactiveDays(95, labels)).toBe("3mo ago");
  });

  it("localizes structured leftover reason codes in both locales", () => {
    const en = getDict("en");
    const zh = getDict("zh-CN");
    const sample: LeftoverItem = {
      id: "l1",
      kind: "service",
      path: "HKLM\\SYSTEM\\CurrentControlSet\\Services\\DemoSvc",
      valueName: null,
      sizeBytes: 0,
      confidence: "medium",
      reason: "Fallback reason",
      reasonCode: "service_ref",
      reasonParam: "DemoSvc",
      selectedByDefault: false,
      requiresElevation: true,
    };
    expect(formatLeftoverReason(sample, en)).toContain("DemoSvc");
    expect(formatLeftoverReason(sample, zh)).toContain("DemoSvc");
    expect(formatLeftoverReason(sample, zh)).not.toBe("Fallback reason");

    const macSample: LeftoverItem = {
      id: "l2",
      kind: "launchAgent",
      path: "/Users/dev/Library/LaunchAgents/com.example.helper.plist",
      valueName: null,
      sizeBytes: 1024,
      confidence: "high",
      reason: "Fallback",
      reasonCode: "macos_launch_agent",
      reasonParam: "com.example.helper.plist",
      selectedByDefault: true,
      requiresElevation: false,
    };
    expect(formatLeftoverReason(macSample, en)).toContain("com.example.helper.plist");
    expect(formatLeftoverReason(macSample, zh)).toContain("com.example.helper.plist");
  });
});
