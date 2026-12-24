// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../api/client";
import { BatchUninstallModal } from "../components/BatchUninstallModal";
import { UninstallWizardModal } from "../components/UninstallWizardModal";
import { getDict } from "../i18n";
import type {
  AppSettings,
  CleanupReport,
  InstalledApp,
  LeftoverItem,
  SystemStatus,
  UninstallExecutionResult,
} from "../types";
import { WINDOWS_DEFAULT_CAPABILITIES } from "./platform";
import { formatLeftoverReason } from "./leftoverReason";
import {
  formatUninstallOutcomeNotice,
  isBatchStatusCompleted,
  mapUninstallOutcomeToBatchStatus,
  shouldScanLeftoversAfterUninstall,
} from "./uninstallOutcome";

function makeApp(id: string, name: string): InstalledApp {
  return {
    id,
    name,
    publisher: "Acme Corp",
    version: "1.0.0",
    installDate: "2026-12-01",
    estimatedSizeKb: 1024,
    installLocation: `C:\\Program Files\\${name}`,
    uninstallString: `"C:\\Program Files\\${name}\\uninstall.exe"`,
    quietUninstallString: "",
    displayIcon: "",
    urlInfoAbout: "",
    registryKey: `HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${name}`,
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
  };
}

const defaultSettings: AppSettings = {
  portableMode: false,
  dataDir: "C:\\Temp\\unbind-data",
  useRecycleBin: true,
  autoBackupRegistry: true,
  createRestorePoint: false,
  showSystemComponents: false,
  showWindowsUpdates: false,
  language: "en",
  theme: "light",
};

const windowsStatus: SystemStatus = {
  isElevated: false,
  workerConnected: false,
  portableMode: false,
  dataDir: "C:\\Temp\\unbind-data",
  windowsVersion: "Windows 11 24H2 (x64)",
  appVersion: "0.7.0",
  platform: "windows",
  osVersion: "Windows 11 24H2 (x64)",
  arch: "x64",
  capabilities: WINDOWS_DEFAULT_CAPABILITIES,
};

describe("uninstallOutcome shared classification", () => {
  it("allows leftover scan only for succeeded and rebootRequired outcomes", () => {
    const cases: Array<[UninstallExecutionResult, boolean, string, boolean]> = [
      [
        {
          launched: true,
          exitCode: 0,
          timedOut: false,
          outcome: "succeeded",
          canScanLeftovers: true,
          message: "Uninstaller completed successfully (exit code 0)",
        },
        true,
        "done",
        true,
      ],
      [
        {
          launched: true,
          exitCode: 3010,
          timedOut: false,
          outcome: "rebootRequired",
          canScanLeftovers: true,
          message: "Uninstaller completed and requires a system reboot (exit code 3010)",
        },
        true,
        "rebootRequired",
        true,
      ],
      [
        {
          launched: true,
          exitCode: 1602,
          timedOut: false,
          outcome: "cancelled",
          canScanLeftovers: false,
          message: "Uninstaller was cancelled by the user (exit code 1602)",
        },
        false,
        "cancelled",
        false,
      ],
      [
        {
          launched: true,
          exitCode: 1223,
          timedOut: false,
          outcome: "cancelled",
          canScanLeftovers: false,
          message: "Uninstaller was cancelled by the user (exit code 1223)",
        },
        false,
        "cancelled",
        false,
      ],
      [
        {
          launched: true,
          exitCode: null,
          timedOut: true,
          outcome: "stillRunning",
          canScanLeftovers: false,
          message: "Uninstaller timed out and may still be running",
        },
        false,
        "stillRunning",
        false,
      ],
      [
        {
          launched: true,
          exitCode: 1603,
          timedOut: false,
          outcome: "failed",
          canScanLeftovers: false,
          message: "Uninstaller failed with exit code 1603",
        },
        false,
        "error",
        false,
      ],
    ];

    const en = getDict("en");
    const zh = getDict("zh-CN");
    for (const [res, expectScan, expectBatch, expectCompleted] of cases) {
      expect(shouldScanLeftoversAfterUninstall(res)).toBe(expectScan);
      const batchStatus = mapUninstallOutcomeToBatchStatus(res);
      expect(batchStatus).toBe(expectBatch);
      expect(isBatchStatusCompleted(batchStatus)).toBe(expectCompleted);
      const noticeEn = formatUninstallOutcomeNotice(res, en);
      const noticeZh = formatUninstallOutcomeNotice(res, zh);
      if (res.outcome === "succeeded") {
        expect(noticeEn).toBeNull();
        expect(noticeZh).toBeNull();
      } else {
        expect(noticeEn?.title.length).toBeGreaterThan(0);
        expect(noticeZh?.title.length).toBeGreaterThan(0);
      }
    }
  });

  it("localizes new tracker provenance and registry modification leftover reasons", () => {
    const en = getDict("en");
    const zh = getDict("zh-CN");
    const items: LeftoverItem[] = [
      {
        id: "1",
        kind: "file",
        path: "C:\\Apps\\Demo\\app.exe",
        valueName: null,
        sizeBytes: 100,
        confidence: "high",
        reason: "fallback",
        reasonCode: "tracked_install_etw",
        reasonParam: null,
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "2",
        kind: "file",
        path: "C:\\Users\\Me\\Desktop\\notes.docx",
        valueName: null,
        sizeBytes: 100,
        confidence: "medium",
        reason: "fallback",
        reasonCode: "tracked_snapshot_diff",
        reasonParam: null,
        selectedByDefault: false,
        requiresElevation: false,
      },
      {
        id: "3",
        kind: "registryValue",
        path: "HKCU\\Software\\Demo",
        valueName: "Theme",
        sizeBytes: 0,
        confidence: "medium",
        reason: "fallback",
        reasonCode: "tracked_reg_value_modified",
        reasonParam: "OriginalLight",
        selectedByDefault: false,
        requiresElevation: false,
      },
      {
        id: "4",
        kind: "registryValue",
        path: "HKCU\\Software\\Other",
        valueName: "Pref",
        sizeBytes: 0,
        confidence: "medium",
        reason: "fallback",
        reasonCode: "tracked_reg_value_unknown",
        reasonParam: null,
        selectedByDefault: false,
        requiresElevation: false,
      },
    ];

    for (const item of items) {
      expect(formatLeftoverReason(item, en)).not.toBe("fallback");
      expect(formatLeftoverReason(item, zh)).not.toBe("fallback");
    }
    expect(formatLeftoverReason(items[2], en)).toContain("OriginalLight");
    expect(formatLeftoverReason(items[2], zh)).toContain("OriginalLight");
  });
});

describe("UninstallWizardModal & BatchUninstallModal safety flows", () => {
  let container: HTMLDivElement;

  beforeEach(() => {
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    container = document.createElement("div");
    document.body.appendChild(container);
    vi.spyOn(api, "findRunningAppProcesses").mockResolvedValue([]);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    container.remove();
  });

  it("does not scan leftovers in single wizard when uninstall is cancelled or timed out", async () => {
    const dict = getDict("en");
    const app = makeApp("app-1", "LiveApp");

    for (const badResult of [
      {
        launched: true,
        exitCode: 1602,
        timedOut: false,
        outcome: "cancelled" as const,
        canScanLeftovers: false,
        message: "Uninstaller was cancelled by the user (exit code 1602)",
      },
      {
        launched: true,
        exitCode: null,
        timedOut: true,
        outcome: "stillRunning" as const,
        canScanLeftovers: false,
        message: "Uninstaller timed out and may still be running",
      },
      {
        launched: true,
        exitCode: 1603,
        timedOut: false,
        outcome: "failed" as const,
        canScanLeftovers: false,
        message: "Uninstaller failed with exit code 1603",
      },
    ]) {
      const startSpy = vi.spyOn(api, "startUninstallSession").mockResolvedValue({
        sessionId: "sess-bad",
        phase: "finished",
        elapsedSecs: 1,
        rootPid: 4321,
        rootExited: true,
        rootExitCode: badResult.exitCode,
        activeProcesses: [],
        ignoredBystanders: [],
        detached: false,
        result: badResult,
        error: null,
      });
      const scanSpy = vi.spyOn(api, "scanAppLeftovers").mockResolvedValue([]);
      const onClose = vi.fn();

      const root = createRoot(container);
      await act(async () => {
        root.render(
          <UninstallWizardModal
            dict={dict}
            status={windowsStatus}
            app={app}
            initialQuiet={false}
            settings={defaultSettings}
            onClose={onClose}
            onStatusRefresh={() => {}}
          />,
        );
      });

      const startBtn = Array.from(container.querySelectorAll("button")).find((b) =>
        b.textContent?.includes(dict.wizard.startUninstall),
      );
      expect(startBtn).toBeTruthy();

      await act(async () => {
        startBtn!.click();
      });

      expect(startSpy).toHaveBeenCalledTimes(1);
      expect(scanSpy).not.toHaveBeenCalled();

      // Still on prepare stage with Start Uninstall button and notice visible
      expect(container.textContent).toContain(dict.wizard.startUninstall);
      expect(container.textContent).toContain(badResult.message);

      await act(async () => {
        root.unmount();
      });
      startSpy.mockRestore();
      scanSpy.mockRestore();
    }
  });

  it("scans leftovers in single wizard when uninstall returns rebootRequired (3010)", async () => {
    const dict = getDict("en");
    const app = makeApp("app-reboot", "RebootApp");
    vi.spyOn(api, "startUninstallSession").mockResolvedValue({
      sessionId: "sess-reboot",
      phase: "finished",
      elapsedSecs: 2,
      rootPid: 5120,
      rootExited: true,
      rootExitCode: 3010,
      activeProcesses: [],
      ignoredBystanders: [],
      detached: false,
      result: {
        launched: true,
        exitCode: 3010,
        timedOut: false,
        outcome: "rebootRequired",
        canScanLeftovers: true,
        message: "Uninstaller completed and requires a system reboot (exit code 3010)",
      },
      error: null,
    });
    const scanSpy = vi.spyOn(api, "scanAppLeftovers").mockResolvedValue([]);

    const root = createRoot(container);
    await act(async () => {
      root.render(
        <UninstallWizardModal
          dict={dict}
          status={windowsStatus}
          app={app}
          initialQuiet={false}
          settings={defaultSettings}
          onClose={() => {}}
          onStatusRefresh={() => {}}
        />,
      );
    });

    const startBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.wizard.startUninstall),
    );
    await act(async () => {
      startBtn!.click();
    });

    expect(scanSpy).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain(dict.wizard.outcomeRebootTitle);

    await act(async () => {
      root.unmount();
    });
  });

  it("shows live child process wait controls and lets user stop waiting without scanning leftovers", async () => {
    const dict = getDict("en");
    const app = makeApp("app-hung", "SecuritySuite");
    vi.spyOn(api, "startUninstallSession").mockResolvedValue({
      sessionId: "sess-hung-stop",
      phase: "waitingChildren",
      elapsedSecs: 16,
      rootPid: 10748,
      rootExited: true,
      rootExitCode: 0,
      activeProcesses: [{ pid: 14820, name: "HRUninstHelper.exe", isBystander: false }],
      ignoredBystanders: [{ pid: 9412, name: "dllhost.exe", isBystander: true }],
      detached: false,
      result: null,
      error: null,
    });
    const detachSpy = vi.spyOn(api, "detachUninstallSession").mockResolvedValue({
      sessionId: "sess-hung-stop",
      phase: "finished",
      elapsedSecs: 16,
      rootPid: 10748,
      rootExited: true,
      rootExitCode: 0,
      activeProcesses: [],
      ignoredBystanders: [],
      detached: true,
      result: {
        launched: true,
        exitCode: 0,
        timedOut: false,
        outcome: "stillRunning",
        canScanLeftovers: false,
        message: "Stopped waiting for uninstaller process tree at user request",
      },
      error: null,
    });
    const scanSpy = vi.spyOn(api, "scanAppLeftovers").mockResolvedValue([]);

    const root = createRoot(container);
    await act(async () => {
      root.render(
        <UninstallWizardModal
          dict={dict}
          status={windowsStatus}
          app={app}
          initialQuiet={false}
          settings={defaultSettings}
          onClose={() => {}}
          onStatusRefresh={() => {}}
        />,
      );
    });

    const startBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.wizard.startUninstall),
    );
    await act(async () => {
      startBtn!.click();
    });

    expect(container.textContent).toContain(dict.wizard.waitingChildren);
    expect(container.textContent).toContain("HRUninstHelper.exe (PID 14820)");
    expect(container.textContent).toContain("00:16");
    expect(container.textContent).toContain(dict.wizard.waitingStuckHint);

    const stopBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.wizard.stopWaiting),
    );
    expect(stopBtn).toBeTruthy();

    await act(async () => {
      stopBtn!.click();
    });

    expect(detachSpy).toHaveBeenCalledWith("sess-hung-stop");
    expect(scanSpy).not.toHaveBeenCalled();
    expect(container.textContent).toContain(dict.wizard.outcomeDetachedTitle);
    expect(container.textContent).toContain(dict.wizard.startUninstall);

    await act(async () => {
      root.unmount();
    });
  });

  it("lets user detach from lingering child wait and proceed directly to leftover scan", async () => {
    const dict = getDict("en");
    const app = makeApp("app-hung-proceed", "SecuritySuite");
    vi.spyOn(api, "startUninstallSession").mockResolvedValue({
      sessionId: "sess-hung-proceed",
      phase: "waitingChildren",
      elapsedSecs: 18,
      rootPid: 10748,
      rootExited: true,
      rootExitCode: 0,
      activeProcesses: [{ pid: 14820, name: "HRUninstHelper.exe", isBystander: false }],
      ignoredBystanders: [],
      detached: false,
      result: null,
      error: null,
    });
    const detachSpy = vi.spyOn(api, "detachUninstallSession").mockResolvedValue({
      sessionId: "sess-hung-proceed",
      phase: "finished",
      elapsedSecs: 18,
      rootPid: 10748,
      rootExited: true,
      rootExitCode: 0,
      activeProcesses: [],
      ignoredBystanders: [],
      detached: true,
      result: {
        launched: true,
        exitCode: 0,
        timedOut: false,
        outcome: "stillRunning",
        canScanLeftovers: false,
        message: "Stopped waiting for uninstaller process tree at user request",
      },
      error: null,
    });
    const scanSpy = vi.spyOn(api, "scanAppLeftovers").mockResolvedValue([]);
    const onStatusRefresh = vi.fn();

    const root = createRoot(container);
    await act(async () => {
      root.render(
        <UninstallWizardModal
          dict={dict}
          status={windowsStatus}
          app={app}
          initialQuiet={false}
          settings={defaultSettings}
          onClose={() => {}}
          onStatusRefresh={onStatusRefresh}
        />,
      );
    });

    const startBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.wizard.startUninstall),
    );
    await act(async () => {
      startBtn!.click();
    });

    const proceedBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.wizard.proceedToScan),
    );
    expect(proceedBtn).toBeTruthy();

    await act(async () => {
      proceedBtn!.click();
    });

    expect(detachSpy).toHaveBeenCalledWith("sess-hung-proceed");
    expect(onStatusRefresh).toHaveBeenCalledTimes(1);
    expect(scanSpy).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain(dict.wizard.noLeftoversTitle);

    await act(async () => {
      root.unmount();
    });
  });

  it("displays bystander auto-detach hint and advances automatically when poll completes", async () => {
    vi.useFakeTimers();
    try {
      const dict = getDict("en");
      const app = makeApp("app-bystander", "HuorongSecurity");
      vi.spyOn(api, "startUninstallSession").mockResolvedValue({
        sessionId: "sess-bystander",
        phase: "waitingChildren",
        elapsedSecs: 6,
        rootPid: 10748,
        rootExited: true,
        rootExitCode: 0,
        activeProcesses: [],
        ignoredBystanders: [{ pid: 9412, name: "dllhost.exe", isBystander: true }],
        detached: false,
        result: null,
        error: null,
      });
      const pollSpy = vi.spyOn(api, "pollUninstallSession").mockResolvedValue({
        sessionId: "sess-bystander",
        phase: "finished",
        elapsedSecs: 8,
        rootPid: 10748,
        rootExited: true,
        rootExitCode: 0,
        activeProcesses: [],
        ignoredBystanders: [{ pid: 9412, name: "dllhost.exe", isBystander: true }],
        detached: false,
        result: {
          launched: true,
          exitCode: 0,
          timedOut: false,
          outcome: "succeeded",
          canScanLeftovers: true,
          message:
            "Uninstaller completed successfully (exit code 0); detached lingering bystander process(es): dllhost.exe",
        },
        error: null,
      });
      const scanSpy = vi.spyOn(api, "scanAppLeftovers").mockResolvedValue([]);

      const root = createRoot(container);
      await act(async () => {
        root.render(
          <UninstallWizardModal
            dict={dict}
            status={windowsStatus}
            app={app}
            initialQuiet={false}
            settings={defaultSettings}
            onClose={() => {}}
            onStatusRefresh={() => {}}
          />,
        );
      });

      const startBtn = Array.from(container.querySelectorAll("button")).find((b) =>
        b.textContent?.includes(dict.wizard.startUninstall),
      );
      await act(async () => {
        startBtn!.click();
      });

      expect(container.textContent).toContain("dllhost.exe");

      await act(async () => {
        await vi.advanceTimersByTimeAsync(600);
      });

      expect(pollSpy).toHaveBeenCalledWith("sess-bystander");
      expect(scanSpy).toHaveBeenCalledTimes(1);
      expect(container.textContent).toContain(dict.wizard.noLeftoversTitle);

      await act(async () => {
        root.unmount();
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("requires explicit user confirmation before permanently deleting recycle-failed items and displays incomplete backups", async () => {
    const dict = getDict("en");
    const app = makeApp("app-recycle", "RecycleApp");
    const preloaded: LeftoverItem[] = [
      {
        id: "fs-item",
        kind: "file",
        path: "C:\\Apps\\RecycleApp\\data.bin",
        valueName: null,
        sizeBytes: 256,
        confidence: "high",
        reason: "Remaining file",
        reasonCode: "tracked_install_etw",
        reasonParam: null,
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "reg-item",
        kind: "registryKey",
        path: "HKCU\\Software\\RecycleApp",
        valueName: null,
        sizeBytes: 0,
        confidence: "high",
        reason: "Remaining key",
        reasonCode: "tracked_install_etw",
        reasonParam: null,
        selectedByDefault: true,
        requiresElevation: false,
      },
    ];

    const firstReport: CleanupReport = {
      succeeded: 0,
      failed: 2,
      scheduledForReboot: 0,
      freedBytes: 0,
      regBackupPath: null,
      restorePointCreated: false,
      details: [
        {
          itemId: "fs-item",
          path: "C:\\Apps\\RecycleApp\\data.bin",
          success: false,
          scheduledForReboot: false,
          error: "Recycle Bin deletion failed (original preserved)",
          recycleBinFailed: true,
          backupIncomplete: false,
        },
        {
          itemId: "reg-item",
          path: "HKCU\\Software\\RecycleApp",
          success: false,
          scheduledForReboot: false,
          error: "Registry backup incomplete; deletion blocked",
          recycleBinFailed: false,
          backupIncomplete: true,
        },
      ],
      incompleteRegistryBackups: [
        {
          itemId: "reg-item",
          path: "HKCU\\Software\\RecycleApp",
          valueName: null,
          complete: false,
          notFound: false,
          issues: [
            {
              keyPath: "HKEY_CURRENT_USER\\Software\\RecycleApp\\Deep\\L25",
              kind: "depthLimitExceeded",
              detail: "Subkey exceeded maximum backup depth (24)",
            },
          ],
        },
      ],
    };

    const secondReport: CleanupReport = {
      succeeded: 1,
      failed: 0,
      scheduledForReboot: 0,
      freedBytes: 256,
      regBackupPath: null,
      restorePointCreated: false,
      details: [
        {
          itemId: "fs-item",
          path: "C:\\Apps\\RecycleApp\\data.bin",
          success: true,
          scheduledForReboot: false,
          error: null,
          recycleBinFailed: false,
          backupIncomplete: false,
        },
      ],
      incompleteRegistryBackups: [],
    };

    const cleanSpy = vi
      .spyOn(api, "cleanLeftovers")
      .mockResolvedValueOnce(firstReport)
      .mockResolvedValueOnce(secondReport);

    const root = createRoot(container);
    await act(async () => {
      root.render(
        <UninstallWizardModal
          dict={dict}
          status={windowsStatus}
          app={app}
          initialQuiet={false}
          skipNative
          preloadedLeftovers={preloaded}
          settings={defaultSettings}
          onClose={() => {}}
          onStatusRefresh={() => {}}
        />,
      );
    });

    const cleanBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.wizard.cleanSelected),
    );
    await act(async () => {
      cleanBtn!.click();
    });

    expect(cleanSpy).toHaveBeenCalledTimes(1);
    expect(cleanSpy.mock.calls[0][2].useRecycleBin).toBe(true);
    expect(container.textContent).toContain(dict.wizard.recycleFailedNotice);
    expect(container.textContent).toContain(dict.wizard.incompleteBackupTitle);
    expect(container.textContent).toContain("HKEY_CURRENT_USER\\Software\\RecycleApp\\Deep\\L25");

    // Clicking permanent delete opens confirmation dialog first (still not called permanently yet).
    const permBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.wizard.permanentDeleteFailed),
    );
    expect(permBtn).toBeTruthy();
    await act(async () => {
      permBtn!.click();
    });
    expect(cleanSpy).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain(dict.wizard.permanentDeleteConfirmTitle);

    // Confirming triggers permanent deletion ONLY for the recycle-failed item with useRecycleBin: false.
    const confirmBtns = Array.from(container.querySelectorAll("button")).filter((b) =>
      b.textContent?.includes(dict.wizard.permanentDeleteFailed),
    );
    await act(async () => {
      confirmBtns[confirmBtns.length - 1]!.click();
    });

    expect(cleanSpy).toHaveBeenCalledTimes(2);
    expect(cleanSpy.mock.calls[1][1]).toHaveLength(1);
    expect(cleanSpy.mock.calls[1][1][0].id).toBe("fs-item");
    expect(cleanSpy.mock.calls[1][2].useRecycleBin).toBe(false);

    await act(async () => {
      root.unmount();
    });
  });

  it("skips leftover scans and does not mark cancelled or timed-out batch items as done", async () => {
    const dict = getDict("en");
    const appOk = makeApp("b1", "AppOk");
    const appReboot = makeApp("b2", "AppReboot");
    const appCancelled = makeApp("b3", "AppCancelled");
    const appTimedOut = makeApp("b4", "AppTimedOut");

    vi.spyOn(api, "runUninstall").mockImplementation(async (app) => {
      if (app.id === "b1") {
        return {
          launched: true,
          exitCode: 0,
          timedOut: false,
          outcome: "succeeded",
          canScanLeftovers: true,
          message: "Exit 0",
        };
      }
      if (app.id === "b2") {
        return {
          launched: true,
          exitCode: 1641,
          timedOut: false,
          outcome: "rebootRequired",
          canScanLeftovers: true,
          message: "Exit 1641",
        };
      }
      if (app.id === "b3") {
        return {
          launched: true,
          exitCode: 1602,
          timedOut: false,
          outcome: "cancelled",
          canScanLeftovers: false,
          message: "User cancelled (1602)",
        };
      }
      return {
        launched: true,
        exitCode: null,
        timedOut: true,
        outcome: "stillRunning",
        canScanLeftovers: false,
        message: "Timed out",
      };
    });

    const scannedIds: string[] = [];
    vi.spyOn(api, "scanAppLeftovers").mockImplementation(async (app) => {
      scannedIds.push(app.id);
      return [
        {
          id: `left-${app.id}`,
          kind: "directory",
          path: app.installLocation,
          valueName: null,
          sizeBytes: 128,
          confidence: "high",
          reason: "Remaining install dir",
          reasonCode: "remaining_install_dir",
          reasonParam: null,
          selectedByDefault: true,
          requiresElevation: false,
        },
      ];
    });

    const onClose = vi.fn();
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <BatchUninstallModal
          dict={dict}
          apps={[appOk, appReboot, appCancelled, appTimedOut]}
          initialQuiet={false}
          onClose={onClose}
          onReviewCombinedLeftovers={() => {}}
        />,
      );
    });

    const startBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(dict.batch.startQueue),
    );
    await act(async () => {
      startBtn!.click();
    });

    expect(scannedIds).toEqual(["b1", "b2"]);
    expect(container.textContent).toContain(dict.batch.statusDone);
    expect(container.textContent).toContain(dict.batch.statusRebootRequired);
    expect(container.textContent).toContain(dict.batch.statusCancelled);
    expect(container.textContent).toContain(dict.batch.statusStillRunning);

    await act(async () => {
      root.unmount();
    });
  });

  it("localizes file association leftover reasons and renders (Default) registry values in dedicated group", async () => {
    const en = getDict("en");
    const zh = getDict("zh-CN");
    const assocItems: LeftoverItem[] = [
      {
        id: "fa-1",
        kind: "registryKey",
        path: "HKCU\\Software\\Classes\\ImageGlass.AssocFile.PNG",
        valueName: null,
        sizeBytes: 0,
        confidence: "high",
        reason: "fallback",
        reasonCode: "file_assoc_progid",
        reasonParam: "ImageGlass.AssocFile.PNG",
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "fa-2",
        kind: "registryValue",
        path: "HKCU\\Software\\Classes\\.png",
        valueName: "",
        sizeBytes: 0,
        confidence: "high",
        reason: "fallback",
        reasonCode: "file_ext_default_progid",
        reasonParam: "ImageGlass.AssocFile.PNG",
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "fa-3",
        kind: "registryValue",
        path: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png\\OpenWithProgids",
        valueName: "ImageGlass.AssocFile.PNG",
        sizeBytes: 0,
        confidence: "high",
        reason: "fallback",
        reasonCode: "open_with_progid",
        reasonParam: ".png",
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "fa-4",
        kind: "registryValue",
        path: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png\\OpenWithList",
        valueName: "c",
        sizeBytes: 0,
        confidence: "high",
        reason: "fallback",
        reasonCode: "open_with_list_ref",
        reasonParam: "ImageGlass.exe",
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "fa-5",
        kind: "registryKey",
        path: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png\\UserChoice",
        valueName: null,
        sizeBytes: 0,
        confidence: "high",
        reason: "fallback",
        reasonCode: "file_ext_user_choice",
        reasonParam: ".png",
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "fa-6",
        kind: "registryValue",
        path: "HKCU\\Software\\RegisteredApplications",
        valueName: "ImageGlass",
        sizeBytes: 0,
        confidence: "high",
        reason: "fallback",
        reasonCode: "registered_app_ref",
        reasonParam: "ImageGlass",
        selectedByDefault: true,
        requiresElevation: false,
      },
      {
        id: "fa-7",
        kind: "registryValue",
        path: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\ApplicationAssociationToasts",
        valueName: "ImageGlass.AssocFile.PNG_.png",
        sizeBytes: 0,
        confidence: "high",
        reason: "fallback",
        reasonCode: "assoc_toast_ref",
        reasonParam: null,
        selectedByDefault: true,
        requiresElevation: false,
      },
    ];

    for (const item of assocItems) {
      expect(formatLeftoverReason(item, en)).not.toBe("fallback");
      expect(formatLeftoverReason(item, zh)).not.toBe("fallback");
    }

    const app = makeApp("ig-1", "ImageGlass");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <UninstallWizardModal
          dict={en}
          status={windowsStatus}
          app={app}
          initialQuiet={false}
          skipNative
          preloadedLeftovers={assocItems}
          settings={defaultSettings}
          onClose={() => {}}
          onStatusRefresh={() => {}}
        />,
      );
    });

    expect(container.textContent).toContain(en.wizard.groupFileAssociations);
    expect(container.textContent).toContain("HKCU\\Software\\Classes\\.png  ->  [(Default)]");
    expect(container.textContent).toContain("7/7");

    await act(async () => {
      root.unmount();
    });
  });
});
