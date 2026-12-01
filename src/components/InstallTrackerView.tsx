import { useEffect, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Database,
  Download,
  FileSearch,
  Folder,
  FolderPlus,
  Loader2,
  Play,
  Square,
  Trash2,
  Upload,
  Wrench,
  X,
} from "lucide-react";
import { api } from "../api/client";
import type { Dict } from "../i18n";
import type {
  ActiveTrackSession,
  EtwSessionStats,
  InstallTrace,
  InstalledApp,
  LeftoverItem,
  SystemStatus,
  TrackMode,
} from "../types";
import { formatBytes, formatDateTime } from "../utils/format";
import { isMacPlatform, resolveCapabilities } from "../utils/platform";
import { ConfirmDialog } from "./ConfirmDialog";

interface InstallTrackerViewProps {
  dict: Dict;
  status: SystemStatus | null;
  activeSessions: ActiveTrackSession[];
  traces: InstallTrace[];
  defaultExtraRoots: string[];
  defaultTrackMode: TrackMode;
  prefillInstallerPath?: string | null;
  onConsumePrefill?: () => void;
  onRefresh: () => void;
  onTrackedUninstall: (syntheticApp: InstalledApp, leftovers: LeftoverItem[]) => void;
  onNotify: (kind: "info" | "success" | "warning" | "error", title: string, detail?: string) => void;
}

export function InstallTrackerView({
  dict,
  status,
  activeSessions,
  traces,
  defaultExtraRoots,
  defaultTrackMode,
  prefillInstallerPath,
  onConsumePrefill,
  onRefresh,
  onTrackedUninstall,
  onNotify,
}: InstallTrackerViewProps) {
  const isMac = isMacPlatform(status);
  const capabilities = resolveCapabilities(status);
  const hasEtw = capabilities.hasEtwTracker;

  const [appName, setAppName] = useState("");
  const [installerPath, setInstallerPath] = useState("");
  const [extraRoots, setExtraRoots] = useState<string[]>(defaultExtraRoots);
  const [trackMode, setTrackMode] = useState<TrackMode>(
    hasEtw ? defaultTrackMode : "hybridSnapshot",
  );
  const [launchInstaller, setLaunchInstaller] = useState(true);
  const [starting, setStarting] = useState(false);
  const [finishingId, setFinishingId] = useState<string | null>(null);
  const [expandedTraceId, setExpandedTraceId] = useState<string | null>(null);
  const [pendingDeleteTrace, setPendingDeleteTrace] = useState<InstallTrace | null>(null);
  const [liveStats, setLiveStats] = useState<Record<string, EtwSessionStats>>({});

  useEffect(() => {
    setExtraRoots(defaultExtraRoots);
  }, [defaultExtraRoots]);

  useEffect(() => {
    setTrackMode(hasEtw ? defaultTrackMode : "hybridSnapshot");
  }, [defaultTrackMode, hasEtw]);

  // Periodically poll live ETW PID/file/registry counters for active ETW sessions.
  const activeEtwIds = activeSessions
    .filter((s) => s.etwActive)
    .map((s) => s.sessionId)
    .join(",");

  useEffect(() => {
    if (!activeEtwIds) return;
    const ids = activeEtwIds.split(",").filter(Boolean);
    let cancelled = false;
    const pollAll = async () => {
      for (const sid of ids) {
        try {
          const stats = await api.pollInstallTrackStats(sid);
          if (!cancelled && stats) {
            setLiveStats((prev) => ({ ...prev, [sid]: stats }));
          }
        } catch {
          // Ignore transient poll errors
        }
      }
    };
    void pollAll();
    const timer = window.setInterval(() => void pollAll(), 1500);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [activeEtwIds]);

  useEffect(() => {
    if (prefillInstallerPath) {
      setInstallerPath(prefillInstallerPath);
      const base =
        prefillInstallerPath
          .split(/[\\/]/)
          .pop()
          ?.replace(/\.(exe|msi|msix|bat|dmg|pkg|app)$/i, "") ?? "";
      if (base) setAppName(base);
      onConsumePrefill?.();
    }
  }, [prefillInstallerPath, onConsumePrefill]);

  const handleBrowse = async () => {
    const picked = await api.pickFile(
      isMac
        ? [{ name: "macOS Installers", extensions: ["dmg", "pkg", "app"] }]
        : [{ name: "Installers", extensions: ["exe", "msi", "msix", "bat"] }],
    );
    if (picked) {
      setInstallerPath(picked);
      if (!appName.trim()) {
        const base =
          picked
            .split(/[\\/]/)
            .pop()
            ?.replace(/\.(exe|msi|msix|bat|dmg|pkg|app)$/i, "") ?? "";
        setAppName(base);
      }
    }
  };

  const handleAddExtraRoot = async () => {
    const picked = await api.pickFolder();
    if (picked && !extraRoots.some((r) => r.toLowerCase() === picked.toLowerCase())) {
      setExtraRoots((prev) => [...prev, picked]);
    }
  };

  const effectiveTrackMode: TrackMode = hasEtw ? trackMode : "hybridSnapshot";
  const etwBlocked =
    effectiveTrackMode === "etwRealtime" && (!installerPath.trim() || !launchInstaller);

  const handleStart = async () => {
    if (!appName.trim() || etwBlocked) return;
    setStarting(true);
    try {
      await api.startInstallTrack(
        appName.trim(),
        installerPath.trim(),
        launchInstaller,
        extraRoots,
        effectiveTrackMode,
      );
      onNotify("success", dict.tracker.activeTitle, appName.trim());
      setAppName("");
      setInstallerPath("");
      onRefresh();
    } catch (err) {
      onNotify("error", dict.tracker.title, String(err));
    } finally {
      setStarting(false);
    }
  };

  const handleFinish = async (sessionId: string) => {
    setFinishingId(sessionId);
    try {
      const trace = await api.finishInstallTrack(sessionId);
      onNotify(
        "success",
        trace.appName,
        `${trace.addedDirs.length} ${dict.tracker.dirs}, ${trace.addedFiles.length} ${dict.tracker.files}, ${
          trace.addedRegistryKeys.length + trace.addedRegistryValues.length
        } ${dict.tracker.regItems}`,
      );
      onRefresh();
    } catch (err) {
      onNotify("error", dict.tracker.title, String(err));
      onRefresh();
    } finally {
      setFinishingId(null);
    }
  };

  const handleCancel = async (sessionId: string) => {
    await api.cancelInstallTrack(sessionId);
    onRefresh();
  };

  const handleRollback = async (trace: InstallTrace) => {
    try {
      const leftovers = await api.getTraceLeftovers(trace.id);
      const synthetic: InstalledApp = {
        id: `trace:${trace.id}`,
        name: `${trace.appName} (${dict.appList.trackedBadge})`,
        publisher: "",
        version: "",
        installDate: trace.completedAt.slice(0, 10),
        estimatedSizeKb: Math.round(trace.totalSizeBytes / 1024),
        installLocation: trace.addedDirs[0] ?? "",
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
        kind: isMac ? "macApp" : "win32",
        scope: "machine",
        arch: isMac ? "arm64" : "x64",
        isSystemComponent: false,
        isWindowsUpdate: false,
        isValidEntry: true,
        hasUninstaller: false,
        trackedTraceId: trace.id,
      };
      onTrackedUninstall(synthetic, leftovers);
    } catch (err) {
      onNotify("error", trace.appName, String(err));
    }
  };

  const handleImportTrace = async () => {
    const picked = await api.pickFile([{ name: "Unbind Trace", extensions: ["json"] }]);
    if (!picked) return;
    try {
      const imported = await api.importInstallTrace(picked);
      onNotify("success", dict.tracker.importedToast, imported.appName);
      onRefresh();
    } catch (err) {
      onNotify("error", dict.tracker.importTrace, String(err));
    }
  };

  const handleExportTrace = async (trace: InstallTrace) => {
    const safeName = trace.appName.replace(/[^a-zA-Z0-9_-]+/g, "_").slice(0, 40) || "trace";
    const dest = await api.pickSavePath(`${safeName}.ubtrace.json`, "json");
    if (!dest) return;
    try {
      await api.exportInstallTrace(trace.id, dest);
      onNotify("success", dict.tracker.exportedToast, dest);
    } catch (err) {
      onNotify("error", dict.tracker.exportTrace, String(err));
    }
  };

  const confirmDeleteTrace = async () => {
    if (!pendingDeleteTrace) return;
    try {
      await api.deleteInstallTrace(pendingDeleteTrace.id);
      setPendingDeleteTrace(null);
      onRefresh();
    } catch (err) {
      onNotify("error", dict.tracker.title, String(err));
    }
  };

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto bg-[var(--bg-canvas)] px-6 pt-5 pb-10">
      <div className="w-full max-w-[920px] space-y-6">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h1 className="text-[17px] font-medium tracking-[-0.015em] text-[var(--text-primary)]">
              {dict.tracker.title}
            </h1>
            <p className="mt-0.5 text-[12.5px] text-[var(--text-secondary)]">
              {isMac ? dict.tracker.subtitleMac : dict.tracker.subtitle}
            </p>
          </div>
          <button
            type="button"
            onClick={handleImportTrace}
            className="ui-btn-ghost h-8 px-2.5"
          >
            <Upload className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />
            <span>{dict.tracker.importTrace}</span>
          </button>
        </div>

        {/* Active Sessions Banner */}
        {activeSessions.map((sess) => {
          const stats = liveStats[sess.sessionId];
          const isEtw = hasEtw && (sess.trackMode === "etwRealtime" || Boolean(sess.etwActive));
          const summaryText = isEtw
            ? dict.tracker.etwStats
                .replace("{pids}", String(stats?.trackedPidCount ?? sess.trackedPidCount ?? 1))
                .replace("{files}", String(stats?.capturedFileCount ?? sess.capturedFileCount ?? 0))
                .replace("{regs}", String(stats?.capturedRegCount ?? sess.capturedRegCount ?? 0))
            : (isMac ? dict.tracker.baselineSummaryMac : dict.tracker.baselineSummary)
                .replace("{dirs}", String(sess.baselineDirCount))
                .replace("{regs}", String(sess.baselineRegCount));
          return (
            <div
              key={sess.sessionId}
              className="space-y-3 rounded-[14px] border border-[var(--success-border)] bg-[var(--success-bg)] p-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <span
                    className={`h-2 w-2 rounded-full bg-[var(--success-text)] ${
                      sess.installerExited ? "" : "animate-pulse"
                    }`}
                  />
                  <span className="text-[13.5px] font-medium text-[var(--text-primary)]">
                    {dict.tracker.activeTitle}: {sess.appName}
                  </span>
                  <span className="rounded-full bg-[var(--bg-surface)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--text-secondary)]">
                    {isEtw ? dict.tracker.badgeEtw : dict.tracker.badgeSnapshot}
                  </span>
                </div>
                <span className="num-tabular text-[11.5px] text-[var(--text-secondary)]">
                  {summaryText}
                </span>
              </div>

              {sess.pendingSave ? (
                <div className="flex items-start gap-2 rounded-[10px] border border-[var(--warning-border)] bg-[var(--warning-bg)] px-3 py-2 text-[12px] text-[var(--warning-text)]">
                  <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" strokeWidth={1.5} />
                  <span>{dict.tracker.pendingSaveBanner}</span>
                </div>
              ) : sess.installerExited ? (
                <div className="flex items-center gap-2 rounded-[10px] border border-[var(--success-border)] bg-[var(--bg-surface)] px-3 py-2 text-[12px] font-medium text-[var(--success-text)]">
                  <CheckCircle2 className="h-4 w-4 shrink-0" strokeWidth={1.5} />
                  <span>{dict.tracker.installerExitedBanner}</span>
                </div>
              ) : (
                <p className="text-[12.5px] text-[var(--text-secondary)]">
                  {dict.tracker.activeHint}
                </p>
              )}

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  disabled={finishingId === sess.sessionId}
                  onClick={() => handleFinish(sess.sessionId)}
                  className="ui-btn-primary h-8"
                >
                  {finishingId === sess.sessionId ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" strokeWidth={1.5} />
                  ) : (
                    <Square className="h-3.5 w-3.5" strokeWidth={1.5} />
                  )}
                  {sess.pendingSave ? dict.tracker.retrySave : dict.tracker.finishTracking}
                </button>
                <button
                  type="button"
                  onClick={() => handleCancel(sess.sessionId)}
                  className="ui-btn-ghost h-8"
                >
                  <X className="h-3.5 w-3.5" strokeWidth={1.5} />
                  {dict.tracker.cancelTracking}
                </button>
              </div>
            </div>
          );
        })}

        {/* Start New Tracking Card */}
        <section className="ui-card space-y-4 p-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2 text-[13.5px] font-medium text-[var(--text-primary)]">
              <Activity className="h-4 w-4 text-[var(--text-tertiary)]" strokeWidth={1.5} />
              <span>{dict.tracker.newTitle}</span>
            </div>

            {hasEtw && (
              <div className="inline-flex items-center gap-1 rounded-[10px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] p-1">
                {(
                  [
                    { id: "etwRealtime" as TrackMode, label: dict.tracker.modeEtw },
                    { id: "hybridSnapshot" as TrackMode, label: dict.tracker.modeSnapshot },
                  ] as const
                ).map((opt) => {
                  const active = effectiveTrackMode === opt.id;
                  return (
                    <button
                      key={opt.id}
                      type="button"
                      onClick={() => setTrackMode(opt.id)}
                      className={`rounded-[7px] px-2.5 py-1 text-[11.5px] transition-colors duration-150 cursor-pointer ${
                        active
                          ? "bg-[var(--bg-surface)] font-medium text-[var(--text-primary)] shadow-[0_1px_2px_rgba(0,0,0,0.05)]"
                          : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      {opt.label}
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <p className="text-[12px] leading-relaxed text-[var(--text-secondary)]">
            {effectiveTrackMode === "etwRealtime"
              ? dict.tracker.modeEtwHint
              : isMac
                ? dict.tracker.modeSnapshotHintMac
                : dict.tracker.modeSnapshotHint}
          </p>

          <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
            <input
              type="text"
              value={appName}
              onChange={(e) => setAppName(e.target.value)}
              placeholder={dict.tracker.appNamePlaceholder}
              className="ui-input h-9 px-3 text-[12.5px]"
            />
            <div className="flex gap-2">
              <input
                type="text"
                value={installerPath}
                onChange={(e) => setInstallerPath(e.target.value)}
                placeholder={
                  isMac ? dict.tracker.installerPlaceholderMac : dict.tracker.installerPlaceholder
                }
                className="ui-input h-9 flex-1 px-3 font-mono text-[12px]"
              />
              <button
                type="button"
                onClick={handleBrowse}
                className="ui-btn-secondary h-9 shrink-0"
              >
                <FileSearch
                  className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                  strokeWidth={1.5}
                />
                {dict.tracker.browseInstaller}
              </button>
            </div>
          </div>

          {/* Extra watched roots */}
          <div className="space-y-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11.5px] font-medium text-[var(--text-tertiary)]">
                {isMac ? dict.tracker.extraRootsLabelMac : dict.tracker.extraRootsLabel}
              </span>
              <button
                type="button"
                onClick={handleAddExtraRoot}
                className="ui-btn-ghost h-6.5 px-2 text-[11.5px]"
              >
                <FolderPlus
                  className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                  strokeWidth={1.5}
                />
                <span>{dict.tracker.addExtraRoot}</span>
              </button>
            </div>
            {extraRoots.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {extraRoots.map((root) => (
                  <span
                    key={root}
                    className="inline-flex items-center gap-1.5 rounded-[8px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-2.5 py-1 font-mono text-[11px] text-[var(--text-secondary)]"
                  >
                    <span>{root}</span>
                    <button
                      type="button"
                      onClick={() => setExtraRoots((prev) => prev.filter((r) => r !== root))}
                      className="text-[var(--text-tertiary)] hover:text-[var(--text-primary)] cursor-pointer"
                    >
                      <X className="h-3 w-3" strokeWidth={1.5} />
                    </button>
                  </span>
                ))}
              </div>
            )}
          </div>

          {etwBlocked && (
            <div className="rounded-[10px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-3 py-2 text-[11.5px] text-[var(--text-secondary)]">
              {dict.tracker.etwNeedsInstaller}
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-3 pt-0.5">
            <label className="flex items-center gap-2.5 text-[12.5px] text-[var(--text-secondary)] cursor-pointer">
              <input
                type="checkbox"
                checked={launchInstaller}
                onChange={(e) => setLaunchInstaller(e.target.checked)}
                className="ui-checkbox"
              />
              <span>{dict.tracker.launchOption}</span>
            </label>
            <button
              type="button"
              disabled={!appName.trim() || etwBlocked || starting}
              onClick={handleStart}
              className="ui-btn-primary h-8.5"
            >
              {starting ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" strokeWidth={1.5} />
              ) : (
                <Play className="h-3.5 w-3.5" strokeWidth={1.5} />
              )}
              {dict.tracker.startMonitoring}
            </button>
          </div>
        </section>

        {/* Saved Traces History */}
        <section className="space-y-2.5">
          <div className="flex items-center justify-between">
            <h2 className="text-[13.5px] font-medium text-[var(--text-primary)]">
              {dict.tracker.historyTitle}
            </h2>
            {traces.length > 0 && (
              <span className="num-tabular text-[12px] text-[var(--text-tertiary)]">
                {traces.length}
              </span>
            )}
          </div>

          {traces.length === 0 ? (
            <div className="rounded-[14px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] py-12 text-center text-[12.5px] text-[var(--text-secondary)]">
              {dict.tracker.emptyHistory}
            </div>
          ) : (
            <div className="space-y-2">
              {traces.map((trace) => {
                const expanded = expandedTraceId === trace.id;
                const regCount =
                  trace.addedRegistryKeys.length + trace.addedRegistryValues.length;
                const svcCount = trace.addedServices?.length ?? 0;
                const taskCount = trace.addedScheduledTasks?.length ?? 0;

                return (
                  <div key={trace.id} className="ui-card overflow-hidden">
                    <div className="group flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            onClick={() => setExpandedTraceId(expanded ? null : trace.id)}
                            className="ui-btn-ghost h-6 w-6 p-0"
                          >
                            {expanded ? (
                              <ChevronDown
                                className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                                strokeWidth={1.5}
                              />
                            ) : (
                              <ChevronRight
                                className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                                strokeWidth={1.5}
                              />
                            )}
                          </button>
                          <span className="text-[13.5px] font-medium text-[var(--text-primary)]">
                            {trace.appName}
                          </span>
                          <span className="rounded-full bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--text-secondary)]">
                            {trace.trackMode === "etwRealtime"
                              ? dict.tracker.badgeEtw
                              : dict.tracker.badgeSnapshot}
                          </span>
                          <span className="num-tabular text-[11.5px] text-[var(--text-tertiary)]">
                            {formatDateTime(trace.completedAt)}
                          </span>
                        </div>
                        <div className="num-tabular mt-1 ml-8 flex flex-wrap items-center gap-3.5 text-[12px] text-[var(--text-secondary)]">
                          <span>
                            {trace.addedDirs.length} {dict.tracker.dirs}
                          </span>
                          <span>
                            {trace.addedFiles.length} {dict.tracker.files}
                          </span>
                          {(capabilities.hasRegistry || regCount > 0) && (
                            <span>
                              {regCount} {dict.tracker.regItems}
                            </span>
                          )}
                          {svcCount > 0 && (
                            <span>
                              {svcCount} {dict.tracker.services}
                            </span>
                          )}
                          {taskCount > 0 && (
                            <span>
                              {taskCount} {dict.tracker.tasks}
                            </span>
                          )}
                          {trace.totalSizeBytes > 0 && (
                            <span className="font-medium text-[var(--text-primary)]">
                              {formatBytes(trace.totalSizeBytes)}
                            </span>
                          )}
                        </div>
                      </div>

                      <div className="flex items-center gap-1">
                        <button
                          type="button"
                          onClick={() => handleRollback(trace)}
                          className="ui-btn-danger-ghost h-8 px-2.5 text-[12px]"
                        >
                          <Trash2 className="h-3.5 w-3.5" strokeWidth={1.5} />
                          {dict.tracker.trackedUninstall}
                        </button>
                        <button
                          type="button"
                          onClick={() => handleExportTrace(trace)}
                          title={dict.tracker.exportTrace}
                          aria-label={dict.tracker.exportTrace}
                          className="ui-btn-ghost h-8 w-8 p-0"
                        >
                          <Download
                            className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                            strokeWidth={1.5}
                          />
                        </button>
                        <button
                          type="button"
                          onClick={() => setPendingDeleteTrace(trace)}
                          title={dict.tracker.deleteTrace}
                          aria-label={dict.tracker.deleteTrace}
                          className="ui-btn-ghost h-8 w-8 p-0"
                        >
                          <X
                            className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                            strokeWidth={1.5}
                          />
                        </button>
                      </div>
                    </div>

                    {expanded && (
                      <div className="max-h-60 space-y-1.5 overflow-y-auto border-t border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-4 py-3 font-mono text-[11px]">
                        {trace.addedDirs.map((d) => (
                          <div
                            key={d}
                            className="flex items-center gap-1.5 text-[var(--text-primary)]"
                          >
                            <Folder
                              className="h-3.5 w-3.5 shrink-0 text-[var(--text-tertiary)]"
                              strokeWidth={1.5}
                            />
                            <span className="truncate">{d}</span>
                          </div>
                        ))}
                        {trace.addedFiles.map((f) => (
                          <div key={f} className="truncate pl-5 text-[var(--text-secondary)]">
                            + {f}
                          </div>
                        ))}
                        {trace.addedRegistryKeys.map((k) => (
                          <div
                            key={k}
                            className="flex items-center gap-1.5 text-[var(--text-primary)]"
                          >
                            <Database
                              className="h-3.5 w-3.5 shrink-0 text-[var(--text-tertiary)]"
                              strokeWidth={1.5}
                            />
                            <span className="truncate">{k}</span>
                          </div>
                        ))}
                        {trace.addedRegistryValues.map((rv, idx) => (
                          <div
                            key={`${rv.keyPath}-${rv.valueName}-${idx}`}
                            className="truncate pl-5 text-[var(--text-secondary)]"
                          >
                            {rv.changeKind === "modified"
                              ? "[REG MOD]"
                              : rv.changeKind === "unknown"
                                ? "[REG ?]"
                                : "[REG]"}{" "}
                            {rv.keyPath} -&gt; {rv.valueName}
                          </div>
                        ))}
                        {(trace.addedServices ?? []).map((svc) => (
                          <div
                            key={svc}
                            className="flex items-center gap-1.5 text-[var(--text-primary)]"
                          >
                            <Wrench
                              className="h-3.5 w-3.5 shrink-0 text-[var(--text-tertiary)]"
                              strokeWidth={1.5}
                            />
                            <span className="truncate">[SVC] {svc}</span>
                          </div>
                        ))}
                        {(trace.addedScheduledTasks ?? []).map((task) => (
                          <div
                            key={task}
                            className="flex items-center gap-1.5 text-[var(--text-primary)]"
                          >
                            <Wrench
                              className="h-3.5 w-3.5 shrink-0 text-[var(--text-tertiary)]"
                              strokeWidth={1.5}
                            />
                            <span className="truncate">[TASK] {task}</span>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </section>
      </div>

      {pendingDeleteTrace && (
        <ConfirmDialog
          title={dict.tracker.deleteTraceConfirmTitle}
          description={dict.tracker.deleteTraceConfirm}
          detail={pendingDeleteTrace.appName}
          confirmLabel={dict.common.delete}
          cancelLabel={dict.common.cancel}
          danger
          onCancel={() => setPendingDeleteTrace(null)}
          onConfirm={() => void confirmDeleteTrace()}
        />
      )}
    </div>
  );
}
