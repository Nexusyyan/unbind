import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Download,
  FolderOpen,
  GitCompareArrows,
  Layers,
  Loader2,
  Minus,
  Plus,
  RefreshCw,
  Save,
  Search,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import { api, isTauriRuntime } from "../api/client";
import type { Dict } from "../i18n";
import type {
  BaselineDiffReport,
  BaselineFileInspection,
  BaselineScanScope,
  BaselineSummary,
} from "../types";
import {
  FULL_BASELINE_SCOPE,
  flattenDiffRows,
  formatArchTag,
  formatKindTag,
  hasAnyScopeSource,
  type DiffDisplayRow,
  type DiffFilterTab,
} from "../utils/baselineDiff";
import { formatDateTime } from "../utils/format";
import { ConfirmDialog } from "./ConfirmDialog";

interface BaselineDiffModalProps {
  dict: Dict;
  hasActiveListFilter: boolean;
  onClose: () => void;
  onNotify: (kind: "info" | "success" | "warning" | "error", title: string, detail?: string) => void;
}

type LegacyPromptState = Extract<BaselineFileInspection, { status: "legacyScopeRequired" }>;

export function BaselineDiffModal({
  dict,
  hasActiveListFilter,
  onClose,
  onNotify,
}: BaselineDiffModalProps) {
  const [baselines, setBaselines] = useState<BaselineSummary[]>([]);
  const [loadingList, setLoadingList] = useState(true);

  const [newLabel, setNewLabel] = useState("");
  const [showCustomScope, setShowCustomScope] = useState(false);
  const [saveScope, setSaveScope] = useState<BaselineScanScope>(() => ({
    ...FULL_BASELINE_SCOPE,
  }));
  const [saving, setSaving] = useState(false);

  const [selectedSource, setSelectedSource] = useState<
    | { kind: "saved"; id: string }
    | { kind: "file"; path: string; legacyScope?: BaselineScanScope | null }
    | null
  >(null);
  const [diffReport, setDiffReport] = useState<BaselineDiffReport | null>(null);
  const [comparing, setComparing] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const [pendingLegacy, setPendingLegacy] = useState<LegacyPromptState | null>(null);
  const [legacyScope, setLegacyScope] = useState<BaselineScanScope>(() => ({
    ...FULL_BASELINE_SCOPE,
  }));

  const [activeTab, setActiveTab] = useState<DiffFilterTab>("allChanges");
  const [diffQuery, setDiffQuery] = useState("");
  const [pendingDelete, setPendingDelete] = useState<BaselineSummary | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !pendingDelete) {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, pendingDelete]);

  const runSavedBaselineDiff = useCallback(
    async (baselineId: string, refreshScan: boolean) => {
      setSelectedSource({ kind: "saved", id: baselineId });
      setPendingLegacy(null);
      setComparing(true);
      setErrorMsg(null);
      try {
        const report = await api.diffInventoryBaseline(baselineId, refreshScan);
        setDiffReport(report);
        setActiveTab("allChanges");
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        setComparing(false);
      }
    },
    [],
  );

  const loadBaselines = useCallback(
    async (autoSelectFirst = false) => {
      setLoadingList(true);
      try {
        const list = await api.listInventoryBaselines();
        setBaselines(list);
        if (autoSelectFirst && list.length > 0) {
          void runSavedBaselineDiff(list[0].id, false);
        }
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        setLoadingList(false);
      }
    },
    [runSavedBaselineDiff],
  );

  useEffect(() => {
    void loadBaselines(true);
  }, [loadBaselines]);

  const handleSaveBaseline = async () => {
    if (!hasAnyScopeSource(saveScope)) {
      setErrorMsg(dict.baseline.legacyNeedSource);
      return;
    }
    setSaving(true);
    setErrorMsg(null);
    try {
      const created = await api.saveInventoryBaseline(
        newLabel.trim() || undefined,
        saveScope,
        false,
      );
      setNewLabel("");
      onNotify("success", dict.baseline.savedToast, created.label);
      const list = await api.listInventoryBaselines();
      setBaselines(list);
      await runSavedBaselineDiff(created.id, false);
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setSaving(false);
    }
  };

  const inspectAndCompareFile = async (path: string) => {
    setErrorMsg(null);
    setComparing(true);
    try {
      const inspection = await api.inspectBaselineFile(path);
      if (inspection.status === "legacyScopeRequired") {
        setPendingLegacy(inspection);
        setLegacyScope({ ...inspection.suggestedScope });
        setDiffReport(null);
        setSelectedSource({ kind: "file", path: inspection.sourcePath, legacyScope: null });
        return;
      }
      setPendingLegacy(null);
      setSelectedSource({ kind: "file", path: inspection.sourcePath, legacyScope: null });
      const report = await api.diffBaselineFile(inspection.sourcePath, null, true);
      setDiffReport(report);
      setActiveTab("allChanges");
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setComparing(false);
    }
  };

  const handlePickExternalFile = async () => {
    const picked = await api.pickFile([{ name: "Baseline / JSON Export", extensions: ["json"] }]);
    if (!picked) return;
    await inspectAndCompareFile(picked);
  };

  const handleCompareLegacyWithScope = async () => {
    if (!pendingLegacy || !hasAnyScopeSource(legacyScope)) return;
    setComparing(true);
    setErrorMsg(null);
    try {
      const report = await api.diffBaselineFile(pendingLegacy.sourcePath, legacyScope, true);
      setSelectedSource({
        kind: "file",
        path: pendingLegacy.sourcePath,
        legacyScope: { ...legacyScope },
      });
      setPendingLegacy(null);
      setDiffReport(report);
      setActiveTab("allChanges");
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setComparing(false);
    }
  };

  const handleRescanCompare = async () => {
    if (!selectedSource) return;
    if (selectedSource.kind === "saved") {
      await runSavedBaselineDiff(selectedSource.id, true);
    } else {
      setComparing(true);
      setErrorMsg(null);
      try {
        const report = await api.diffBaselineFile(
          selectedSource.path,
          selectedSource.legacyScope ?? null,
          true,
        );
        setDiffReport(report);
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        setComparing(false);
      }
    }
  };

  const handleExportSaved = async (summary: BaselineSummary) => {
    const safeName = summary.label.replace(/[^a-zA-Z0-9_-]+/g, "_").slice(0, 40) || "baseline";
    const dest = await api.pickSavePath(`${safeName}.ubbaseline.json`, "json");
    if (!dest) return;
    try {
      await api.exportInventoryBaseline(summary.id, dest);
      onNotify("success", dict.baseline.exportedToast, dest);
    } catch (err) {
      onNotify("error", dict.baseline.title, String(err));
    }
  };

  const confirmDeleteBaseline = async () => {
    if (!pendingDelete) return;
    const target = pendingDelete;
    setPendingDelete(null);
    try {
      await api.deleteInventoryBaseline(target.id);
      onNotify("success", dict.baseline.deletedToast, target.label);
      const list = await api.listInventoryBaselines();
      setBaselines(list);
      if (selectedSource?.kind === "saved" && selectedSource.id === target.id) {
        setDiffReport(null);
        setSelectedSource(null);
        if (list.length > 0) {
          void runSavedBaselineDiff(list[0].id, false);
        }
      }
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const diffRows = useMemo(() => {
    if (!diffReport) return [];
    return flattenDiffRows(diffReport, activeTab, diffQuery);
  }, [diffReport, activeTab, diffQuery]);

  const totalChanges = diffReport
    ? diffReport.added.length + diffReport.removed.length + diffReport.versionChanged.length
    : 0;

  const formatScopeTags = (scope: BaselineScanScope): string[] => {
    const tags: string[] = [];
    if (scope.includeWin32) tags.push(dict.baseline.scopeShortWin32);
    if (scope.includeMsi) tags.push(dict.baseline.scopeShortMsi);
    if (scope.includeStoreApps) tags.push(dict.baseline.scopeShortStore);
    if (scope.includeSystemComponents) tags.push(dict.baseline.scopeShortSystem);
    if (scope.includeWindowsUpdates) tags.push(dict.baseline.scopeShortUpdates);
    return tags;
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-[var(--backdrop-scrim)] p-4 backdrop-blur-[2px]">
      <div className="ui-modal flex h-[86vh] max-h-[820px] w-full max-w-[980px] flex-col overflow-hidden">
        {/* Header */}
        <div className="flex items-start justify-between border-b border-[var(--border-hairline)] px-6 py-4">
          <div className="flex items-start gap-2.5">
            <GitCompareArrows
              className="mt-0.5 h-[18px] w-[18px] shrink-0 text-[var(--text-tertiary)]"
              strokeWidth={1.5}
            />
            <div>
              <h2 className="text-[15px] font-medium text-[var(--text-primary)]">
                {dict.baseline.title}
              </h2>
              <p className="mt-0.5 text-[12px] text-[var(--text-secondary)]">
                {dict.baseline.subtitle}
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={dict.common.close}
            className="ui-btn-ghost h-7 w-7 rounded-full p-0"
          >
            <X className="h-4 w-4 text-[var(--text-tertiary)]" strokeWidth={1.5} />
          </button>
        </div>

        {/* Two-pane Body */}
        <div className="flex min-h-0 flex-1 overflow-hidden">
          {/* Left Pane: Save Baseline + Saved Baselines List + External File Loader */}
          <aside className="flex w-[286px] shrink-0 flex-col border-r border-[var(--border-hairline)] bg-[var(--bg-subtle)]">
            {/* Save New Baseline */}
            <div className="space-y-2.5 border-b border-[var(--border-hairline)] p-4">
              <div className="flex items-center justify-between">
                <span className="text-[12px] font-medium text-[var(--text-primary)]">
                  {dict.baseline.saveSectionTitle}
                </span>
                <span className="rounded-full border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2 py-0.5 text-[10px] text-[var(--text-secondary)]">
                  {dict.baseline.fullScopeBadge}
                </span>
              </div>

              <input
                type="text"
                value={newLabel}
                onChange={(e) => setNewLabel(e.target.value)}
                placeholder={dict.baseline.labelPlaceholder}
                className="ui-input h-8 w-full px-2.5 text-[12px]"
              />

              <button
                type="button"
                onClick={() => setShowCustomScope((v) => !v)}
                className="text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
              >
                {showCustomScope ? dict.baseline.hideScope : dict.baseline.customizeScope}
              </button>

              {showCustomScope && (
                <ScopeChecklist
                  dict={dict}
                  scope={saveScope}
                  onChange={setSaveScope}
                  compact
                />
              )}

              <button
                type="button"
                disabled={saving || !hasAnyScopeSource(saveScope)}
                onClick={() => void handleSaveBaseline()}
                className="ui-btn-primary h-8 w-full justify-center text-[12px]"
              >
                {saving ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" strokeWidth={1.5} />
                ) : (
                  <Save className="h-3.5 w-3.5" strokeWidth={1.5} />
                )}
                <span>{saving ? dict.baseline.saving : dict.baseline.saveAction}</span>
              </button>
            </div>

            {/* Saved Baselines List */}
            <div className="flex min-h-0 flex-1 flex-col">
              <div className="flex items-center justify-between px-4 pt-3 pb-2">
                <span className="text-[11.5px] font-medium text-[var(--text-tertiary)]">
                  {dict.baseline.savedListTitle}
                </span>
                <span className="num-tabular text-[11px] text-[var(--text-tertiary)]">
                  {baselines.length}
                </span>
              </div>

              <div className="min-h-0 flex-1 space-y-1 overflow-y-auto px-2.5 pb-3">
                {loadingList ? (
                  <div className="flex items-center justify-center py-8">
                    <Loader2
                      className="h-4 w-4 animate-spin text-[var(--text-tertiary)]"
                      strokeWidth={1.5}
                    />
                  </div>
                ) : baselines.length === 0 ? (
                  <div className="rounded-[10px] border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-3.5 text-center text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                    {dict.baseline.emptyBaselines}
                  </div>
                ) : (
                  baselines.map((b) => {
                    const active =
                      selectedSource?.kind === "saved" && selectedSource.id === b.id;
                    return (
                      <div
                        key={b.id}
                        onClick={() => void runSavedBaselineDiff(b.id, false)}
                        className={`group rounded-[10px] border px-3 py-2.5 transition-colors cursor-pointer ${
                          active
                            ? "border-[var(--border-strong)] bg-[var(--bg-selected)]"
                            : "border-transparent bg-transparent hover:bg-[var(--bg-hover)]"
                        }`}
                      >
                        <div className="flex items-start justify-between gap-1.5">
                          <div className="min-w-0 flex-1">
                            <div className="truncate text-[12.5px] font-medium text-[var(--text-primary)]">
                              {b.label}
                            </div>
                            <div className="num-tabular mt-0.5 text-[11px] text-[var(--text-tertiary)]">
                              {formatDateTime(b.createdAt)}
                            </div>
                          </div>
                          <div
                            className="flex shrink-0 items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100"
                            onClick={(e) => e.stopPropagation()}
                          >
                            {isTauriRuntime() && (
                              <button
                                type="button"
                                title={dict.common.export}
                                aria-label={dict.common.export}
                                onClick={() => void handleExportSaved(b)}
                                className="ui-btn-ghost h-6 w-6 p-0"
                              >
                                <Download
                                  className="h-3 w-3 text-[var(--text-tertiary)]"
                                  strokeWidth={1.5}
                                />
                              </button>
                            )}
                            <button
                              type="button"
                              title={dict.common.delete}
                              aria-label={dict.common.delete}
                              onClick={() => setPendingDelete(b)}
                              className="ui-btn-danger-ghost h-6 w-6 p-0"
                            >
                              <Trash2 className="h-3 w-3" strokeWidth={1.5} />
                            </button>
                          </div>
                        </div>

                        <div className="mt-1.5 flex flex-wrap items-center gap-1">
                          <span className="num-tabular rounded-[6px] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[10.5px] font-medium text-[var(--text-secondary)]">
                            {b.appCount} {dict.baseline.appsUnit}
                          </span>
                          <span className="num-tabular rounded-[6px] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[10px] text-[var(--text-tertiary)]">
                            v{b.formatVersion}
                          </span>
                        </div>
                      </div>
                    );
                  })
                )}
              </div>
            </div>

            {/* External File Loader */}
            <div className="space-y-1.5 border-t border-[var(--border-hairline)] p-3">
              {isTauriRuntime() ? (
                <button
                  type="button"
                  onClick={() => void handlePickExternalFile()}
                  className="ui-btn-secondary h-8 w-full justify-center text-[12px]"
                >
                  <FolderOpen
                    className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                    strokeWidth={1.5}
                  />
                  <span>{dict.baseline.loadFile}</span>
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => void inspectAndCompareFile("__preview_legacy__")}
                  className="ui-btn-secondary h-8 w-full justify-center text-[12px]"
                >
                  <FolderOpen
                    className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                    strokeWidth={1.5}
                  />
                  <span>{dict.baseline.loadLegacyPreview}</span>
                </button>
              )}
            </div>
          </aside>

          {/* Right Pane: Guardrails, Legacy Scope Prompt, or Diff Report */}
          <div className="flex min-h-0 min-w-0 flex-1 flex-col bg-[var(--bg-surface)]">
            <div className="flex-1 space-y-4 overflow-y-auto px-6 py-5">
              {errorMsg && (
                <div className="flex items-start gap-2.5 rounded-[12px] border border-[var(--danger-border)] bg-[var(--danger-bg-hover)] p-3.5 text-[12.5px] text-[var(--danger-text)]">
                  <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" strokeWidth={1.5} />
                  <div className="break-words">{errorMsg}</div>
                </div>
              )}

              {hasActiveListFilter && (
                <div className="flex items-start gap-2 rounded-[10px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-3.5 py-2.5 text-[12px] text-[var(--text-secondary)]">
                  <ShieldCheck
                    className="mt-0.5 h-4 w-4 shrink-0 text-[var(--text-tertiary)]"
                    strokeWidth={1.5}
                  />
                  <span>{dict.baseline.filterGuardNotice}</span>
                </div>
              )}

              {comparing && (
                <div className="flex flex-col items-center justify-center py-16 text-center">
                  <Loader2
                    className="h-6 w-6 animate-spin text-[var(--text-tertiary)]"
                    strokeWidth={1.5}
                  />
                  <div className="mt-3 text-[13px] text-[var(--text-secondary)]">
                    {dict.baseline.comparing}
                  </div>
                </div>
              )}

              {!comparing && pendingLegacy && (
                <div className="space-y-4 rounded-[14px] border border-[var(--warning-border)] bg-[var(--warning-bg)] p-5">
                  <div className="flex items-start gap-3">
                    <AlertTriangle
                      className="mt-0.5 h-5 w-5 shrink-0 text-[var(--warning-text)]"
                      strokeWidth={1.5}
                    />
                    <div className="min-w-0 flex-1">
                      <h3 className="text-[14px] font-medium text-[var(--warning-text)]">
                        {dict.baseline.legacyTitle}
                      </h3>
                      <p className="mt-1 text-[12.5px] leading-relaxed text-[var(--text-primary)]">
                        {dict.baseline.legacyDesc}
                      </p>
                      <div className="mt-2 truncate font-mono text-[11px] text-[var(--text-secondary)]">
                        {pendingLegacy.sourcePath}
                      </div>
                      <div className="num-tabular mt-1 text-[11.5px] font-medium text-[var(--text-secondary)]">
                        {dict.baseline.legacyDetected.replace(
                          "{count}",
                          String(pendingLegacy.appCount),
                        )}
                      </div>
                    </div>
                  </div>

                  <div className="rounded-[12px] border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-4">
                    <ScopeChecklist
                      dict={dict}
                      scope={legacyScope}
                      onChange={setLegacyScope}
                    />
                    {!hasAnyScopeSource(legacyScope) && (
                      <div className="mt-2.5 text-[11.5px] text-[var(--danger-text)]">
                        {dict.baseline.legacyNeedSource}
                      </div>
                    )}
                  </div>

                  <div className="flex items-center justify-end gap-2">
                    <button
                      type="button"
                      onClick={() => setPendingLegacy(null)}
                      className="ui-btn-ghost h-8 text-[12px]"
                    >
                      {dict.common.cancel}
                    </button>
                    <button
                      type="button"
                      disabled={!hasAnyScopeSource(legacyScope)}
                      onClick={() => void handleCompareLegacyWithScope()}
                      className="ui-btn-primary h-8 text-[12px]"
                    >
                      <GitCompareArrows className="h-3.5 w-3.5" strokeWidth={1.5} />
                      <span>{dict.baseline.legacyCompareAction}</span>
                    </button>
                  </div>
                </div>
              )}

              {!comparing && !pendingLegacy && diffReport && (
                <div className="space-y-4">
                  {/* Report Meta Header */}
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div>
                      <div className="flex flex-wrap items-center gap-2">
                        <h3 className="text-[14.5px] font-medium text-[var(--text-primary)]">
                          {diffReport.baselineLabel}
                        </h3>
                        {diffReport.baselineFormatVersion > 0 && (
                          <span className="num-tabular rounded-full bg-[var(--bg-subtle)] px-2 py-0.5 text-[10.5px] text-[var(--text-secondary)]">
                            {dict.baseline.metaFormat.replace(
                              "{version}",
                              String(diffReport.baselineFormatVersion),
                            )}
                          </span>
                        )}
                      </div>
                      <div className="num-tabular mt-1 flex flex-wrap items-center gap-2.5 text-[11.5px] text-[var(--text-secondary)]">
                        {diffReport.baselineCreatedAt && (
                          <span>{formatDateTime(diffReport.baselineCreatedAt)}</span>
                        )}
                        <span>
                          {dict.baseline.metaCounts
                            .replace("{before}", String(diffReport.baselineScopedCount))
                            .replace("{after}", String(diffReport.currentScopedCount))}
                        </span>
                      </div>
                      <div className="mt-2 flex flex-wrap items-center gap-1">
                        {formatScopeTags(diffReport.effectiveScope).map((tag) => (
                          <span
                            key={tag}
                            className="rounded-[6px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[10.5px] text-[var(--text-secondary)]"
                          >
                            {tag}
                          </span>
                        ))}
                      </div>
                    </div>

                    <button
                      type="button"
                      disabled={comparing}
                      onClick={() => void handleRescanCompare()}
                      className="ui-btn-secondary h-8 text-[12px]"
                    >
                      <RefreshCw
                        className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                        strokeWidth={1.5}
                      />
                      <span>{dict.baseline.rescanDiff}</span>
                    </button>
                  </div>

                  {diffReport.usedLegacyScopeOverride && diffReport.warning && (
                    <div className="flex items-start gap-2 rounded-[10px] border border-[var(--warning-border)] bg-[var(--warning-bg)] px-3.5 py-2.5 text-[12px] text-[var(--warning-text)]">
                      <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" strokeWidth={1.5} />
                      <span>{diffReport.warning}</span>
                    </div>
                  )}

                  {/* Summary Cards / Clickable Filter Tabs */}
                  <div className="grid grid-cols-4 gap-2">
                    <SummaryTabCard
                      active={activeTab === "allChanges"}
                      label={dict.baseline.tabAllChanges}
                      count={totalChanges}
                      tone="neutral"
                      onClick={() => setActiveTab("allChanges")}
                    />
                    <SummaryTabCard
                      active={activeTab === "added"}
                      label={dict.baseline.tabAdded}
                      count={diffReport.added.length}
                      tone={diffReport.added.length > 0 ? "success" : "neutral"}
                      onClick={() => setActiveTab("added")}
                    />
                    <SummaryTabCard
                      active={activeTab === "removed"}
                      label={dict.baseline.tabRemoved}
                      count={diffReport.removed.length}
                      tone={diffReport.removed.length > 0 ? "danger" : "neutral"}
                      onClick={() => setActiveTab("removed")}
                    />
                    <SummaryTabCard
                      active={activeTab === "versionChanged"}
                      label={dict.baseline.tabVersionChanged}
                      count={diffReport.versionChanged.length}
                      tone={diffReport.versionChanged.length > 0 ? "warning" : "neutral"}
                      onClick={() => setActiveTab("versionChanged")}
                    />
                  </div>

                  {/* Secondary Bar: Unchanged Toggle + Diff Search */}
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <button
                      type="button"
                      onClick={() =>
                        setActiveTab(activeTab === "unchanged" ? "allChanges" : "unchanged")
                      }
                      className={`inline-flex items-center gap-1.5 rounded-[8px] px-2.5 py-1 text-[12px] transition-colors cursor-pointer ${
                        activeTab === "unchanged"
                          ? "bg-[var(--bg-selected)] font-medium text-[var(--text-primary)]"
                          : "text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <Layers className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />
                      <span>{dict.baseline.tabUnchanged}</span>
                      <span className="num-tabular text-[11px] text-[var(--text-tertiary)]">
                        {diffReport.unchangedCount}
                      </span>
                    </button>

                    <div className="relative flex h-8 min-w-[240px] flex-1 max-w-[360px] items-center">
                      <Search
                        className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-[var(--text-tertiary)]"
                        strokeWidth={1.5}
                      />
                      <input
                        type="text"
                        value={diffQuery}
                        onChange={(e) => setDiffQuery(e.target.value)}
                        placeholder={dict.baseline.searchPlaceholder}
                        className="ui-input h-8 w-full pr-7 pl-8 text-[12px]"
                      />
                      {diffQuery && (
                        <button
                          type="button"
                          onClick={() => setDiffQuery("")}
                          aria-label="Clear diff filter"
                          className="absolute right-2 flex h-4.5 w-4.5 items-center justify-center rounded-full text-[var(--text-tertiary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                        >
                          <X className="h-3 w-3" strokeWidth={1.5} />
                        </button>
                      )}
                    </div>
                  </div>

                  {/* Diff Rows */}
                  {totalChanges === 0 && activeTab !== "unchanged" ? (
                    <div className="flex flex-col items-center justify-center rounded-[12px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] py-12 text-center">
                      <CheckCircle2
                        className="h-8 w-8 text-[var(--success-text)]"
                        strokeWidth={1.5}
                      />
                      <div className="mt-2.5 text-[14px] font-medium text-[var(--text-primary)]">
                        {dict.baseline.noChangesTitle}
                      </div>
                      <p className="mt-1 max-w-md text-[12px] text-[var(--text-secondary)]">
                        {dict.baseline.noChangesDesc}
                      </p>
                      {diffReport.unchangedCount > 0 && (
                        <button
                          type="button"
                          onClick={() => setActiveTab("unchanged")}
                          className="ui-btn-secondary mt-3.5 h-8 text-[12px]"
                        >
                          <span className="num-tabular">
                            {dict.baseline.viewUnchanged} ({diffReport.unchangedCount})
                          </span>
                        </button>
                      )}
                    </div>
                  ) : diffRows.length === 0 ? (
                    <div className="rounded-[12px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] py-10 text-center text-[12.5px] text-[var(--text-secondary)]">
                      {dict.baseline.noFilterMatches}
                    </div>
                  ) : (
                    <div className="divide-y divide-[var(--border-hairline)] overflow-hidden rounded-[12px] border border-[var(--border-hairline)]">
                      {diffRows.map((row) => (
                        <DiffRowItem key={row.id} row={row} dict={dict} />
                      ))}
                    </div>
                  )}
                </div>
              )}

              {!comparing && !pendingLegacy && !diffReport && (
                <div className="flex flex-col items-center justify-center py-20 text-center">
                  <GitCompareArrows
                    className="h-9 w-9 text-[var(--text-tertiary)] opacity-60"
                    strokeWidth={1.5}
                  />
                  <div className="mt-3 text-[14px] font-medium text-[var(--text-primary)]">
                    {dict.baseline.emptyRightTitle}
                  </div>
                  <p className="mt-1 max-w-sm text-[12.5px] text-[var(--text-secondary)]">
                    {dict.baseline.emptyRightDesc}
                  </p>
                </div>
              )}
            </div>

            {/* Footer */}
            <div className="flex items-center justify-between border-t border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-6 py-3">
              <span className="text-[11.5px] text-[var(--text-tertiary)]">
                {dict.baseline.readOnlyHint}
              </span>
              <button type="button" onClick={onClose} className="ui-btn-ghost h-8 text-[12px]">
                {dict.common.close}
              </button>
            </div>
          </div>
        </div>
      </div>

      {pendingDelete && (
        <ConfirmDialog
          title={dict.baseline.deleteConfirmTitle}
          description={dict.baseline.deleteConfirmDesc}
          detail={pendingDelete.label}
          confirmLabel={dict.common.delete}
          cancelLabel={dict.common.cancel}
          danger
          onCancel={() => setPendingDelete(null)}
          onConfirm={() => void confirmDeleteBaseline()}
        />
      )}
    </div>
  );
}

function ScopeChecklist({
  dict,
  scope,
  onChange,
  compact = false,
}: {
  dict: Dict;
  scope: BaselineScanScope;
  onChange: (next: BaselineScanScope) => void;
  compact?: boolean;
}) {
  const entries: Array<{ key: keyof BaselineScanScope; label: string }> = [
    { key: "includeWin32", label: dict.baseline.scopeWin32 },
    { key: "includeMsi", label: dict.baseline.scopeMsi },
    { key: "includeStoreApps", label: dict.baseline.scopeStore },
    { key: "includeSystemComponents", label: dict.baseline.scopeSystem },
    { key: "includeWindowsUpdates", label: dict.baseline.scopeUpdates },
  ];

  return (
    <div className={compact ? "space-y-1.5" : "grid grid-cols-1 gap-2 sm:grid-cols-2"}>
      {entries.map((entry) => (
        <label
          key={entry.key}
          className={`flex items-center gap-2 text-[var(--text-primary)] cursor-pointer ${
            compact ? "text-[11.5px]" : "text-[12.5px]"
          }`}
        >
          <input
            type="checkbox"
            checked={scope[entry.key]}
            onChange={(e) => onChange({ ...scope, [entry.key]: e.target.checked })}
            className="ui-checkbox"
          />
          <span>{entry.label}</span>
        </label>
      ))}
    </div>
  );
}

function SummaryTabCard({
  active,
  label,
  count,
  tone,
  onClick,
}: {
  active: boolean;
  label: string;
  count: number;
  tone: "neutral" | "success" | "danger" | "warning";
  onClick: () => void;
}) {
  const countTone =
    tone === "success"
      ? "text-[var(--success-text)]"
      : tone === "danger"
        ? "text-[var(--danger-text)]"
        : tone === "warning"
          ? "text-[var(--warning-text)]"
          : "text-[var(--text-primary)]";

  return (
    <button
      type="button"
      onClick={onClick}
      className={`rounded-[12px] border p-3 text-left transition-colors cursor-pointer ${
        active
          ? "border-[var(--border-strong)] bg-[var(--bg-selected)]"
          : "border-[var(--border-hairline)] bg-[var(--bg-subtle)] hover:bg-[var(--bg-hover)]"
      }`}
    >
      <div className="text-[11px] text-[var(--text-secondary)]">{label}</div>
      <div className={`num-tabular mt-1 text-[17px] font-medium ${countTone}`}>{count}</div>
    </button>
  );
}

function DiffRowItem({ row, dict }: { row: DiffDisplayRow; dict: Dict }) {
  const badge = (() => {
    if (row.category === "added") {
      return {
        label: dict.baseline.badgeAdded,
        className: "bg-[var(--success-bg)] text-[var(--success-text)]",
        icon: <Plus className="h-3 w-3" strokeWidth={1.75} />,
      };
    }
    if (row.category === "removed") {
      return {
        label: dict.baseline.badgeRemoved,
        className: "bg-[var(--danger-bg-hover)] text-[var(--danger-text)]",
        icon: <Minus className="h-3 w-3" strokeWidth={1.75} />,
      };
    }
    if (row.category === "versionChanged") {
      const label =
        row.direction === "upgraded"
          ? dict.baseline.badgeUpgraded
          : row.direction === "downgraded"
            ? dict.baseline.badgeDowngraded
            : dict.baseline.badgeChanged;
      return {
        label,
        className: "bg-[var(--warning-bg)] text-[var(--warning-text)]",
        icon: <ArrowRight className="h-3 w-3" strokeWidth={1.75} />,
      };
    }
    return {
      label: dict.baseline.badgeUnchanged,
      className: "bg-[var(--bg-subtle)] text-[var(--text-secondary)]",
      icon: null,
    };
  })();

  const scopeLabel =
    row.scope === "machine" ? dict.baseline.scopeMachine : dict.baseline.scopeUser;
  const subDetail = row.installLocation || row.packageFamilyName || row.registryKey;

  return (
    <div className="flex items-start justify-between gap-4 px-4 py-3 transition-colors hover:bg-[var(--bg-hover)]">
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-1.5">
          <span
            className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10.5px] font-medium ${badge.className}`}
          >
            {badge.icon}
            <span>{badge.label}</span>
          </span>
          <span className="truncate text-[13px] font-medium text-[var(--text-primary)]">
            {row.name}
          </span>
          <span className="rounded-[6px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--text-secondary)]">
            {formatArchTag(row.arch)}
          </span>
          <span className="rounded-[6px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[10px] text-[var(--text-secondary)]">
            {scopeLabel}
          </span>
          <span className="rounded-[6px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[10px] text-[var(--text-tertiary)]">
            {formatKindTag(row.kind)}
          </span>
        </div>

        <div className="mt-1 flex flex-wrap items-center gap-2 text-[11.5px] text-[var(--text-secondary)]">
          {row.publisher && <span>{row.publisher}</span>}
          {subDetail && (
            <span className="truncate font-mono text-[10.5px] text-[var(--text-tertiary)]">
              {subDetail}
            </span>
          )}
        </div>
      </div>

      <div className="num-tabular shrink-0 text-right font-mono text-[12px]">
        {row.category === "versionChanged" ? (
          <div className="flex items-center gap-1.5">
            <span className="text-[var(--text-tertiary)]">
              {row.previousVersion || "-"}
            </span>
            <ArrowRight className="h-3 w-3 text-[var(--text-tertiary)]" strokeWidth={1.5} />
            <span className="font-medium text-[var(--text-primary)]">
              {row.version || "-"}
            </span>
          </div>
        ) : (
          <span className="text-[var(--text-secondary)]">{row.version || "-"}</span>
        )}
      </div>
    </div>
  );
}
