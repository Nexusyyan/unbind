// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../api/client";
import { BaselineDiffModal } from "../components/BaselineDiffModal";
import { getDict } from "../i18n";
import type {
  BaselineDiffReport,
  BaselineFileInspection,
  BaselineSummary,
  InstalledApp,
  InventoryBaseline,
} from "../types";
import {
  FULL_BASELINE_SCOPE,
  appToPreviewRecord,
  computePreviewBaselineDiff,
  flattenDiffRows,
} from "./baselineDiff";

function makeApp(overrides: Partial<InstalledApp> & { id: string; name: string }): InstalledApp {
  return {
    publisher: "Acme Corp",
    version: "1.0.0",
    installDate: "2026-12-01",
    estimatedSizeKb: 2048,
    installLocation: `C:\\Program Files\\${overrides.name}`,
    uninstallString: "",
    quietUninstallString: "",
    displayIcon: "",
    urlInfoAbout: "",
    registryKey: `HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${overrides.name}`,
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
    ...overrides,
  };
}

describe("baselineDiff utilities", () => {
  it("distinguishes same-name x86/x64 apps, upgraded AppX, and genuinely removed apps", () => {
    const zip64 = makeApp({
      id: "hklm64:7zip",
      name: "7-Zip",
      version: "24.08",
      arch: "x64",
      registryKey: "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\7-Zip",
    });
    const zip86 = makeApp({
      id: "hklm32:7zip",
      name: "7-Zip",
      version: "24.08",
      arch: "x86",
      registryView: "32",
      registryKey:
        "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\7-Zip",
    });
    const termV1 = makeApp({
      id: "appx:Microsoft.WindowsTerminal_1.21.2911.0_x64__8wekyb3d8bbwe",
      name: "Windows Terminal",
      publisher: "Microsoft Corporation",
      version: "1.21.2911.0",
      kind: "storeApp",
      scope: "user",
      arch: "x64",
      registryKey: "",
      packageFamilyName: "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
      packageFullName: "Microsoft.WindowsTerminal_1.21.2911.0_x64__8wekyb3d8bbwe",
    });
    const oldTool = makeApp({
      id: "hklm64:old",
      name: "Old Utility",
      version: "3.1.0",
    });

    const baseline: InventoryBaseline = {
      formatVersion: 1,
      id: "base-1",
      label: "Initial",
      createdAt: "2026-11-30T10:00:00Z",
      scanScope: { ...FULL_BASELINE_SCOPE },
      appCount: 4,
      apps: [zip64, zip86, termV1, oldTool].map(appToPreviewRecord),
    };

    const zip86v2 = { ...zip86, version: "24.09" };
    const termV2 = {
      ...termV1,
      id: "appx:Microsoft.WindowsTerminal_1.22.10352.0_x64__8wekyb3d8bbwe",
      version: "1.22.10352.0",
      packageFullName: "Microsoft.WindowsTerminal_1.22.10352.0_x64__8wekyb3d8bbwe",
    };

    const report = computePreviewBaselineDiff(baseline, [zip64, zip86v2, termV2]);
    expect(report.added).toHaveLength(0);
    expect(report.removed).toHaveLength(1);
    expect(report.removed[0].name).toBe("Old Utility");
    expect(report.versionChanged).toHaveLength(2);
    expect(report.versionChanged.find((c) => c.after.name === "7-Zip")?.after.arch).toBe("x86");
    expect(report.versionChanged.find((c) => c.after.name === "Windows Terminal")?.direction).toBe(
      "upgraded",
    );
    expect(report.unchangedCount).toBe(1);
    expect(report.unchanged[0].arch).toBe("x64");

    expect(flattenDiffRows(report, "allChanges", "")).toHaveLength(3);
    expect(flattenDiffRows(report, "allChanges", "terminal")).toHaveLength(1);
    expect(flattenDiffRows(report, "versionChanged", "x86")).toHaveLength(1);
    expect(flattenDiffRows(report, "unchanged", "7-zip")).toHaveLength(1);
  });
});

describe("BaselineDiffModal acceptance flows", () => {
  let container: HTMLDivElement;

  beforeEach(() => {
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    container = document.createElement("div");
    document.body.appendChild(container);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    container.remove();
  });

  it("shows filter guardrail and diffs full inventory even when UI search filter is active", async () => {
    const dict = getDict("en");
    const savedSummary: BaselineSummary = {
      id: "b-1",
      label: "Pre-Upgrade Baseline",
      createdAt: "2026-11-30T10:15:00Z",
      formatVersion: 1,
      scanScope: { ...FULL_BASELINE_SCOPE },
      appCount: 6,
      path: "C:\\Data\\baselines\\b-1.ubbaseline.json",
    };
    const report: BaselineDiffReport = {
      baselineId: "b-1",
      baselineLabel: "Pre-Upgrade Baseline",
      baselineCreatedAt: "2026-11-30T10:15:00Z",
      baselineFormatVersion: 1,
      comparedAt: "2026-12-01T12:00:00Z",
      effectiveScope: { ...FULL_BASELINE_SCOPE },
      baselineScopedCount: 6,
      currentScopedCount: 6,
      added: [
        appToPreviewRecord(
          makeApp({ id: "hklm64:node", name: "Node.js", version: "22.11.0", kind: "msi" }),
        ),
      ],
      removed: [
        appToPreviewRecord(
          makeApp({ id: "hklm64:old", name: "Legacy Archive Utility", version: "3.1.0" }),
        ),
      ],
      versionChanged: [
        {
          stableKey: "store|user|x64|pfn:microsoft.windowsterminal_8wekyb3d8bbwe",
          previousVersion: "1.21.2911.0",
          currentVersion: "1.22.10352.0",
          direction: "upgraded",
          before: appToPreviewRecord(
            makeApp({
              id: "t1",
              name: "Windows Terminal",
              version: "1.21.2911.0",
              kind: "storeApp",
              scope: "user",
              registryKey: "",
              packageFamilyName: "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
            }),
          ),
          after: appToPreviewRecord(
            makeApp({
              id: "t2",
              name: "Windows Terminal",
              version: "1.22.10352.0",
              kind: "storeApp",
              scope: "user",
              registryKey: "",
              packageFamilyName: "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
            }),
          ),
        },
      ],
      unchanged: [
        appToPreviewRecord(makeApp({ id: "u1", name: "7-Zip", version: "24.08", arch: "x64" })),
        appToPreviewRecord(
          makeApp({ id: "u2", name: "Visual Studio Code", version: "1.95.3", scope: "user" }),
        ),
      ],
      unchangedCount: 2,
    };

    vi.spyOn(api, "listInventoryBaselines").mockResolvedValue([savedSummary]);
    const diffSpy = vi.spyOn(api, "diffInventoryBaseline").mockResolvedValue(report);

    const root = createRoot(container);
    await act(async () => {
      root.render(
        <BaselineDiffModal
          dict={dict}
          hasActiveListFilter={true}
          onClose={() => {}}
          onNotify={() => {}}
        />,
      );
    });

    expect(diffSpy).toHaveBeenCalledWith("b-1", false);
    // Filter guardrail banner explicitly reassures that hidden apps are not falsely marked Removed
    expect(container.textContent).toContain(dict.baseline.filterGuardNotice);
    expect(container.textContent).toContain("Windows Terminal");
    expect(container.textContent).toContain("1.21.2911.0");
    expect(container.textContent).toContain("1.22.10352.0");
    expect(container.textContent).toContain("Legacy Archive Utility");
    expect(container.textContent).toContain("Node.js");

    // Click Unchanged tab to confirm hidden apps remain unchanged (not removed)
    const unchangedBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.baseline.tabUnchanged),
    );
    await act(async () => {
      unchangedBtn!.click();
    });
    expect(container.textContent).toContain("7-Zip");
    expect(container.textContent).toContain("Visual Studio Code");

    await act(async () => {
      root.unmount();
    });
  });

  it("prompts for explicit scope on legacy export lacking scope metadata before diffing", async () => {
    const dict = getDict("en");
    const legacyInspection: BaselineFileInspection = {
      status: "legacyScopeRequired",
      sourcePath: "C:\\Exports\\legacy-apps.json",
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
      warning: "Missing scan-scope metadata.",
    };

    const legacyDiffReport: BaselineDiffReport = {
      baselineId: "legacy:1",
      baselineLabel: "legacy-apps",
      baselineCreatedAt: "",
      baselineFormatVersion: 0,
      comparedAt: "2026-12-01T12:00:00Z",
      effectiveScope: {
        includeWin32: true,
        includeMsi: false,
        includeStoreApps: false,
        includeSystemComponents: false,
        includeWindowsUpdates: false,
      },
      baselineScopedCount: 2,
      currentScopedCount: 2,
      added: [],
      removed: [],
      versionChanged: [],
      unchanged: [
        appToPreviewRecord(makeApp({ id: "h1", name: "7-Zip", version: "24.08" })),
      ],
      unchangedCount: 1,
      usedLegacyScopeOverride: true,
      warning: "Compared against a legacy export using user-specified scope.",
    };

    vi.spyOn(api, "listInventoryBaselines").mockResolvedValue([]);
    const inspectSpy = vi.spyOn(api, "inspectBaselineFile").mockResolvedValue(legacyInspection);
    const diffFileSpy = vi.spyOn(api, "diffBaselineFile").mockResolvedValue(legacyDiffReport);

    const root = createRoot(container);
    await act(async () => {
      root.render(
        <BaselineDiffModal
          dict={dict}
          hasActiveListFilter={false}
          onClose={() => {}}
          onNotify={() => {}}
        />,
      );
    });

    const loadLegacyBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.baseline.loadLegacyPreview),
    );
    expect(loadLegacyBtn).toBeTruthy();

    await act(async () => {
      loadLegacyBtn!.click();
    });

    // Must NOT diff silently without explicit user scope confirmation!
    expect(inspectSpy).toHaveBeenCalledTimes(1);
    expect(diffFileSpy).not.toHaveBeenCalled();
    expect(container.textContent).toContain(dict.baseline.legacyTitle);
    expect(container.textContent).toContain("C:\\Exports\\legacy-apps.json");

    // User clicks Compare with Specified Scope -> now invokes diffBaselineFile with explicit scope!
    const confirmScopeBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.baseline.legacyCompareAction),
    );
    expect(confirmScopeBtn).toBeTruthy();

    await act(async () => {
      confirmScopeBtn!.click();
    });

    expect(diffFileSpy).toHaveBeenCalledWith(
      "C:\\Exports\\legacy-apps.json",
      legacyInspection.suggestedScope,
      true,
    );
    expect(container.textContent).toContain(
      "Compared against a legacy export using user-specified scope.",
    );

    await act(async () => {
      root.unmount();
    });
  });
});
