import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Box,
  Check,
  ChevronDown,
  ChevronRight,
  Code2,
  Copy,
  Cpu,
  FolderGit2,
  FolderOpen,
  FolderPlus,
  HardDrive,
  Loader2,
  Package,
  RefreshCw,
  Search,
  Sparkles,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { api } from "../api/client";
import type { Dict } from "../i18n";
import type {
  DevCacheCategory,
  DevCacheCleanTarget,
  DevCacheFilterMode,
  DevCacheItem,
  DevCacheScanProgress,
  DevCacheScanResult,
  DevCacheViewMode,
  SystemStatus,
} from "../types";
import { filterDevCacheItems, formatBytes, formatInactiveDays } from "../utils/format";
import { isMacPlatform } from "../utils/platform";
import { ConfirmDialog } from "./ConfirmDialog";

interface DevCacheViewProps {
  dict: Dict;
  status: SystemStatus | null;
  workspaceRoots: string[];
  defaultUseRecycleBin: boolean;
  scanResult: DevCacheScanResult | null;
  scanning: boolean;
  progress: DevCacheScanProgress | null;
  onScan: () => Promise<void>;
  onCancelScan: () => Promise<void>;
  onAddWorkspaceRoot: () => Promise<void>;
  onRemoveWorkspaceRoot: (root: string) => Promise<void>;
  onCleanCompleted: () => Promise<void>;
  onNotify: (kind: "info" | "success" | "warning" | "error", title: string, detail?: string) => void;
}

const CATEGORY_ORDER: DevCacheCategory[] = [
  "appleXcode",
  "packageManagers",
  "ideAndEditors",
  "containersAndAi",
  "workspaceArtifacts",
];

function categoryLabel(category: DevCacheCategory, dict: Dict): string {
  switch (category) {
    case "appleXcode":
      return dict.devCache.categoryAppleXcode;
    case "packageManagers":
      return dict.devCache.categoryPackageManagers;
    case "ideAndEditors":
      return dict.devCache.categoryIdeAndEditors;
    case "containersAndAi":
      return dict.devCache.categoryContainersAndAi;
    case "workspaceArtifacts":
      return dict.devCache.categoryWorkspaceArtifacts;
  }
}

function CategoryIcon({ category }: { category: DevCacheCategory }) {
  switch (category) {
    case "appleXcode":
      return <Cpu className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />;
    case "packageManagers":
      return <Package className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />;
    case "ideAndEditors":
      return <Code2 className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />;
    case "containersAndAi":
      return <Box className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />;
    case "workspaceArtifacts":
      return <FolderGit2 className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />;
  }
}

function resolveDescription(item: DevCacheItem, dict: Dict): string {
  const map = dict.devCache.desc as Record<string, string>;
  return map[item.descriptionCode] ?? "";
}

export function DevCacheView({
  dict,
  status,
  workspaceRoots,
  defaultUseRecycleBin,
  scanResult,
  scanning,
  progress,
  onScan,
  onCancelScan,
  onAddWorkspaceRoot,
  onRemoveWorkspaceRoot,
  onCleanCompleted,
  onNotify,
}: DevCacheViewProps) {
  const isMac = isMacPlatform(status);
  const [mode, setMode] = useState<DevCacheViewMode>("all");
  const [filter, setFilter] = useState<DevCacheFilterMode>("all");
  const [query, setQuery] = useState("");
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [expandedItems, setExpandedItems] = useState<Set<string>>(new Set());
  const [collapsedCategories, setCollapsedCategories] = useState<Set<string>>(new Set());
  const [useRecycleBin, setUseRecycleBin] = useState(defaultUseRecycleBin);
  const [confirmClean, setConfirmClean] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [copyStatusAnnouncement, setCopyStatusAnnouncement] = useState("");
  const copyTimerRef = useRef<number | null>(null);
  const autoScannedRef = useRef(false);
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    setUseRecycleBin(defaultUseRecycleBin);
  }, [defaultUseRecycleBin]);

  // Trigger one automatic read-only scan when user opens Dev Caches for the first time
  useEffect(() => {
    if (!autoScannedRef.current && scanResult === null && !scanning) {
      autoScannedRef.current = true;
      void onScan();
    }
  }, [scanResult, scanning, onScan]);

  // Prune stale selections whenever scan results refresh
  useEffect(() => {
    if (!scanResult) {
      setSelectedIds(new Set());
      return;
    }
    const validIds = new Set<string>();
    for (const item of scanResult.items) {
      if (item.safety === "advisory") continue;
      if (item.children.length > 0) {
        for (const child of item.children) {
          validIds.add(child.id);
        }
      } else {
        validIds.add(item.id);
      }
    }
    setSelectedIds((prev) => {
      const next = new Set<string>();
      prev.forEach((id) => {
        if (validIds.has(id)) next.add(id);
      });
      return next;
    });
  }, [scanResult]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
      } else if (e.key === "F5" && !scanning) {
        e.preventDefault();
        void onScan();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [scanning, onScan]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const items = useMemo(() => scanResult?.items ?? [], [scanResult]);

  const modeCounts = useMemo(() => {
    let globalCount = 0;
    let workspaceCount = 0;
    for (const item of items) {
      if (item.source === "workspace") workspaceCount++;
      else globalCount++;
    }
    return {
      all: items.length,
      global: globalCount,
      workspace: workspaceCount,
    };
  }, [items]);

  const visibleItems = useMemo(
    () => filterDevCacheItems(items, { mode, filter, query }),
    [items, mode, filter, query],
  );

  const groupedByCategory = useMemo(() => {
    const map = new Map<DevCacheCategory, DevCacheItem[]>();
    for (const cat of CATEGORY_ORDER) {
      map.set(cat, []);
    }
    for (const item of visibleItems) {
      const bucket = map.get(item.category);
      if (bucket) bucket.push(item);
      else map.set(item.category, [item]);
    }
    return CATEGORY_ORDER.map((cat) => ({
      category: cat,
      items: map.get(cat) ?? [],
    })).filter((g) => g.items.length > 0);
  }, [visibleItems]);

  const maxSizeBytes = useMemo(
    () => Math.max(1, ...visibleItems.map((i) => i.sizeBytes)),
    [visibleItems],
  );

  // Build selected DevCacheCleanTarget[] (resolves leaf children individually when parent has children)
  const selectedTargets = useMemo<DevCacheCleanTarget[]>(() => {
    const out: DevCacheCleanTarget[] = [];
    for (const item of items) {
      if (item.safety === "advisory") continue;
      if (item.children.length > 0) {
        for (const child of item.children) {
          if (selectedIds.has(child.id)) {
            out.push({
              id: child.id,
              path: child.path,
              sizeBytes: child.sizeBytes,
              requiresElevation: item.requiresElevation,
            });
          }
        }
      } else if (selectedIds.has(item.id)) {
        out.push({
          id: item.id,
          path: item.path,
          sizeBytes: item.sizeBytes,
          requiresElevation: item.requiresElevation,
        });
      }
    }
    return out;
  }, [items, selectedIds]);

  const selectedTotalBytes = useMemo(
    () => selectedTargets.reduce((acc, t) => acc + t.sizeBytes, 0),
    [selectedTargets],
  );

  const handleSelectSafe = useCallback(() => {
    const next = new Set<string>();
    for (const item of visibleItems) {
      if (item.safety !== "safe" || item.isActiveProject) continue;
      if (item.children.length > 0) {
        for (const child of item.children) {
          next.add(child.id);
        }
      } else {
        next.add(item.id);
      }
    }
    setSelectedIds(next);
  }, [visibleItems]);

  const toggleItemSelection = (item: DevCacheItem) => {
    if (item.safety === "advisory") return;
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (item.children.length > 0) {
        const allChecked = item.children.every((c) => next.has(c.id));
        if (allChecked) {
          item.children.forEach((c) => next.delete(c.id));
        } else {
          item.children.forEach((c) => next.add(c.id));
        }
      } else {
        if (next.has(item.id)) next.delete(item.id);
        else next.add(item.id);
      }
      return next;
    });
  };

  const toggleChildSelection = (childId: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(childId)) next.delete(childId);
      else next.add(childId);
      return next;
    });
  };

  const toggleExpandItem = (itemId: string) => {
    setExpandedItems((prev) => {
      const next = new Set(prev);
      if (next.has(itemId)) next.delete(itemId);
      else next.add(itemId);
      return next;
    });
  };

  const toggleCategory = (cat: string) => {
    setCollapsedCategories((prev) => {
      const next = new Set(prev);
      if (next.has(cat)) next.delete(cat);
      else next.add(cat);
      return next;
    });
  };

  const handleCopyCommand = async (itemId: string, command: string) => {
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    try {
      await navigator.clipboard.writeText(command);
      setCopiedId(itemId);
      setCopyStatusAnnouncement(`${dict.devCache.copiedCommand}: ${command}`);
      onNotify("success", dict.common.copied, command);
    } catch {
      setCopiedId(null);
      setCopyStatusAnnouncement(dict.common.copyFailed);
      onNotify("error", dict.common.copyFailed, command);
    }
    copyTimerRef.current = window.setTimeout(() => {
      setCopiedId(null);
      setCopyStatusAnnouncement("");
      copyTimerRef.current = null;
    }, 2000);
  };

  const handleRevealPath = async (targetPath: string) => {
    try {
      await api.openPathInExplorer(targetPath);
    } catch (err) {
      onNotify(
        "error",
        isMac ? dict.common.revealInFinder : dict.common.openDir,
        String(err),
      );
    }
  };

  const handleConfirmClean = async () => {
    if (selectedTargets.length === 0) return;
    setCleaning(true);
    try {
      const report = await api.cleanDevCaches(selectedTargets, { useRecycleBin });
      setConfirmClean(false);
      setSelectedIds(new Set());
      if (report.failed === 0) {
        onNotify(
          "success",
          dict.devCache.cleanDoneToast.replace("{size}", formatBytes(report.freedBytes)),
          `${report.succeeded} ${dict.devCache.kpiItems}`,
        );
      } else {
        onNotify(
          "warning",
          dict.devCache.title,
          dict.devCache.cleanPartialToast
            .replace("{succeeded}", String(report.succeeded))
            .replace("{failed}", String(report.failed))
            .replace("{size}", formatBytes(report.freedBytes)),
        );
      }
      await onCleanCompleted();
    } catch (err) {
      onNotify("error", dict.devCache.title, String(err));
    } finally {
      setCleaning(false);
    }
  };

  const revealLabel = isMac ? dict.common.revealInFinder : dict.common.openDir;
  const ageLabels = useMemo(
    () => ({
      today: dict.devCache.today,
      daysAgo: dict.devCache.daysAgo,
      monthsAgo: dict.devCache.monthsAgo,
    }),
    [dict],
  );

  const modeTabs: Array<{ id: DevCacheViewMode; label: string; count: number }> = [
    { id: "all", label: dict.devCache.tabAll, count: modeCounts.all },
    { id: "global", label: dict.devCache.tabGlobal, count: modeCounts.global },
    { id: "workspace", label: dict.devCache.tabWorkspace, count: modeCounts.workspace },
  ];

  const filterPills: Array<{ id: DevCacheFilterMode; label: string }> = [
    { id: "all", label: dict.devCache.filterAll },
    { id: "stale30", label: dict.devCache.filterStale30 },
    { id: "stale90", label: dict.devCache.filterStale90 },
    { id: "large", label: dict.devCache.filterLarge },
    { id: "safe", label: dict.devCache.filterSafe },
  ];

  const confirmDescTemplate = useRecycleBin
    ? isMac
      ? dict.devCache.confirmDescTrash
      : dict.devCache.confirmDescRecycleBin
    : dict.devCache.confirmDescPermanent;

  const confirmDesc = confirmDescTemplate
    .replace("{count}", String(selectedTargets.length))
    .replace("{size}", formatBytes(selectedTotalBytes));

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col bg-[var(--bg-canvas)]">
      {/* Screen-reader live region for copy status announcements */}
      <span role="status" aria-live="polite" className="sr-only">
        {copyStatusAnnouncement}
      </span>

      {/* Top Header, KPIs, Mode Tabs, and Search/Filters */}
      <div className="space-y-3 border-b border-[var(--border-hairline)] px-6 pt-5 pb-3">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h1 className="text-[17px] font-medium tracking-[-0.015em] text-[var(--text-primary)]">
              {dict.devCache.title}
            </h1>
            <p className="mt-0.5 text-[12.5px] text-[var(--text-secondary)]">
              {dict.devCache.subtitle}
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            {items.length > 0 && !scanning && (
              <>
                <button
                  type="button"
                  onClick={handleSelectSafe}
                  className="ui-btn-ghost h-8 px-2.5"
                >
                  <Sparkles className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />
                  <span>{dict.devCache.selectSafe}</span>
                </button>
                {selectedTargets.length > 0 && (
                  <button
                    type="button"
                    onClick={() => setSelectedIds(new Set())}
                    className="ui-btn-ghost h-8 px-2.5"
                  >
                    <span>{dict.devCache.clearSelection}</span>
                  </button>
                )}
              </>
            )}

            {scanning ? (
              <button
                type="button"
                onClick={() => void onCancelScan()}
                className="ui-btn-secondary h-8 px-3"
              >
                <X className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />
                <span>{dict.devCache.cancelScan}</span>
              </button>
            ) : (
              <button
                type="button"
                onClick={() => void onScan()}
                className={scanResult ? "ui-btn-secondary h-8 px-3" : "ui-btn-primary h-8 px-3.5"}
              >
                <RefreshCw
                  className={`h-3.5 w-3.5 ${scanResult ? "text-[var(--text-tertiary)]" : ""}`}
                  strokeWidth={1.5}
                />
                <span>{scanResult ? dict.devCache.rescan : dict.devCache.scan}</span>
              </button>
            )}
          </div>
        </div>

        {/* Summary KPI Strip */}
        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-3">
          <div className="rounded-[12px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-3.5 py-2.5">
            <div className="text-[11px] font-medium text-[var(--text-tertiary)]">
              {dict.devCache.kpiTotal}
            </div>
            <div className="mt-1 flex items-baseline justify-between gap-2">
              <span className="num-tabular text-[17px] font-medium tracking-[-0.015em] text-[var(--text-primary)]">
                {scanning && progress
                  ? formatBytes(progress.totalReclaimableBytes)
                  : scanResult
                    ? formatBytes(scanResult.totalBytes)
                    : "-"}
              </span>
              <span className="num-tabular text-[11.5px] text-[var(--text-tertiary)]">
                {scanning && progress
                  ? `${progress.scannedCount} ${dict.devCache.kpiItems}`
                  : scanResult
                    ? `${scanResult.items.length} ${dict.devCache.kpiItems}`
                    : ""}
              </span>
            </div>
          </div>

          <div className="rounded-[12px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-3.5 py-2.5">
            <div className="text-[11px] font-medium text-[var(--text-tertiary)]">
              {dict.devCache.kpiSafe}
            </div>
            <div className="mt-1 flex items-baseline justify-between gap-2">
              <span className="num-tabular text-[17px] font-medium tracking-[-0.015em] text-[var(--text-primary)]">
                {scanResult ? formatBytes(scanResult.safeBytes) : "-"}
              </span>
              <span className="text-[11px] text-[var(--success-text)]">
                {dict.devCache.safetySafe}
              </span>
            </div>
          </div>

          <div className="rounded-[12px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-3.5 py-2.5">
            <div className="text-[11px] font-medium text-[var(--text-tertiary)]">
              {dict.devCache.kpiWorkspace}
            </div>
            <div className="mt-1 flex items-baseline justify-between gap-2">
              <span className="num-tabular text-[17px] font-medium tracking-[-0.015em] text-[var(--text-primary)]">
                {scanResult ? formatBytes(scanResult.workspaceBytes) : "-"}
              </span>
              <span className="num-tabular text-[11.5px] text-[var(--text-tertiary)]">
                {workspaceRoots.length > 0
                  ? dict.devCache.kpiRoots.replace("{count}", String(workspaceRoots.length))
                  : ""}
              </span>
            </div>
          </div>
        </div>

        {/* Streaming Scan Progress Bar */}
        {scanning && (
          <div className="space-y-1.5 rounded-[10px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-3.5 py-2.5">
            <div className="flex items-center justify-between gap-3 text-[12px]">
              <div className="flex min-w-0 items-center gap-2 text-[var(--text-primary)]">
                <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-[var(--text-tertiary)]" strokeWidth={1.5} />
                <span className="truncate">
                  {progress?.currentLabel
                    ? dict.devCache.progressScanning.replace("{label}", progress.currentLabel)
                    : dict.devCache.scanning}
                </span>
              </div>
              {progress && (
                <span className="num-tabular shrink-0 text-[11.5px] text-[var(--text-secondary)]">
                  {progress.scannedCount} {dict.devCache.kpiItems} |{" "}
                  {formatBytes(progress.totalReclaimableBytes)}
                </span>
              )}
            </div>
            <div className="h-1 w-full overflow-hidden rounded-full bg-[var(--bg-track)]">
              <div className="h-full w-1/3 animate-pulse rounded-full bg-[var(--accent-primary)]" />
            </div>
          </div>
        )}

        {/* Secondary Mode Tabs + Floating Search Bar */}
        <div className="flex flex-wrap items-center justify-between gap-2.5">
          <div className="flex items-center gap-1">
            {modeTabs.map((tab) => {
              const active = mode === tab.id;
              return (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => setMode(tab.id)}
                  className={`inline-flex items-center gap-1.5 rounded-[8px] px-3 py-1.5 text-[12.5px] transition-colors duration-150 cursor-pointer ${
                    active
                      ? "bg-[var(--bg-selected)] font-medium text-[var(--text-primary)]"
                      : "text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  <span>{tab.label}</span>
                  {tab.count > 0 && (
                    <span
                      className={`num-tabular text-[11px] ${
                        active ? "text-[var(--text-secondary)]" : "text-[var(--text-tertiary)]"
                      }`}
                    >
                      {tab.count}
                    </span>
                  )}
                </button>
              );
            })}
          </div>

          <div className="ui-search-float relative flex h-8.5 min-w-[220px] max-w-sm flex-1 items-center">
            <Search
              className="pointer-events-none absolute left-3 h-[14px] w-[14px] text-[var(--text-tertiary)]"
              strokeWidth={1.5}
            />
            <input
              ref={searchRef}
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={
                isMac ? dict.devCache.searchPlaceholderMac : dict.devCache.searchPlaceholder
              }
              className="h-full w-full bg-transparent pr-8 pl-8.5 text-[12.5px] text-[var(--text-primary)] placeholder:text-[var(--text-tertiary)] outline-none"
            />
            {query && (
              <button
                type="button"
                onClick={() => setQuery("")}
                aria-label="Clear search"
                className="absolute right-2 flex h-5 w-5 items-center justify-center rounded-full text-[var(--text-tertiary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
              >
                <X className="h-3.5 w-3.5" strokeWidth={1.5} />
              </button>
            )}
          </div>
        </div>

        {/* Staleness & Safety Filter Pills + Workspace Roots Strip */}
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-1">
            {filterPills.map((pill) => {
              const active = filter === pill.id;
              return (
                <button
                  key={pill.id}
                  type="button"
                  onClick={() => setFilter(pill.id)}
                  className={`rounded-[8px] px-2.5 py-1 text-[12px] transition-colors duration-150 cursor-pointer ${
                    active
                      ? "bg-[var(--bg-selected)] font-medium text-[var(--text-primary)]"
                      : "font-normal text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  {pill.label}
                </button>
              );
            })}
          </div>

          {(mode === "workspace" || mode === "all") && (
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-[11px] font-medium text-[var(--text-tertiary)]">
                {dict.devCache.workspaceRootsLabel}:
              </span>
              {workspaceRoots.map((root) => (
                <span
                  key={root}
                  className="inline-flex items-center gap-1.5 rounded-[7px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-2 py-0.5 font-mono text-[11px] text-[var(--text-secondary)]"
                >
                  <span className="max-w-[180px] truncate" title={root}>
                    {root}
                  </span>
                  <button
                    type="button"
                    onClick={() => void onRemoveWorkspaceRoot(root)}
                    aria-label="Remove folder"
                    className="text-[var(--text-tertiary)] hover:text-[var(--text-primary)] cursor-pointer"
                  >
                    <X className="h-3 w-3" strokeWidth={1.5} />
                  </button>
                </span>
              ))}
              <button
                type="button"
                onClick={() => void onAddWorkspaceRoot()}
                className="ui-btn-ghost h-6.5 px-2 text-[11.5px]"
              >
                <FolderPlus className="h-3.5 w-3.5 text-[var(--text-tertiary)]" strokeWidth={1.5} />
                <span>{dict.devCache.addWorkspaceRoot}</span>
              </button>
            </div>
          )}
        </div>
      </div>

      {/* Main Scrollable Grouped Cache List */}
      <div className="min-h-0 flex-1 overflow-y-auto px-6 py-4 [scrollbar-gutter:stable]">
        {!scanResult && !scanning ? (
          <div className="flex flex-col items-center justify-center py-16 text-center">
            <div className="flex h-12 w-12 items-center justify-center rounded-[14px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)]">
              <HardDrive className="h-5 w-5 text-[var(--text-tertiary)]" strokeWidth={1.5} />
            </div>
            <h2 className="mt-4 text-[14.5px] font-medium text-[var(--text-primary)]">
              {dict.devCache.emptyPromptTitle}
            </h2>
            <p className="mt-1.5 max-w-md text-[12.5px] leading-relaxed text-[var(--text-secondary)]">
              {dict.devCache.emptyPromptDesc}
            </p>
            <button
              type="button"
              onClick={() => void onScan()}
              className="ui-btn-primary mt-5 h-8.5 px-4"
            >
              <RefreshCw className="h-3.5 w-3.5" strokeWidth={1.5} />
              <span>{dict.devCache.scan}</span>
            </button>
          </div>
        ) : visibleItems.length === 0 && !scanning ? (
          <div className="flex flex-col items-center justify-center py-16 text-center">
            <HardDrive
              className="h-8 w-8 text-[var(--text-tertiary)] opacity-50"
              strokeWidth={1.5}
            />
            <div className="mt-3 text-[14px] font-medium text-[var(--text-primary)]">
              {mode === "workspace" && workspaceRoots.length === 0
                ? dict.devCache.emptyWorkspaceTitle
                : dict.devCache.emptyFilterTitle}
            </div>
            <div className="mt-1 max-w-md text-[12.5px] text-[var(--text-secondary)]">
              {mode === "workspace" && workspaceRoots.length === 0
                ? dict.devCache.emptyWorkspaceDesc
                : dict.devCache.emptyFilterDesc}
            </div>
            {mode === "workspace" && workspaceRoots.length === 0 && (
              <button
                type="button"
                onClick={() => void onAddWorkspaceRoot()}
                className="ui-btn-primary mt-4 h-8 px-3.5"
              >
                <FolderPlus className="h-3.5 w-3.5" strokeWidth={1.5} />
                <span>{dict.devCache.addWorkspaceRoot}</span>
              </button>
            )}
          </div>
        ) : (
          <div className="space-y-3.5">
            {groupedByCategory.map(({ category, items: catItems }) => {
              const catCollapsed = collapsedCategories.has(category);
              const catBytes = catItems.reduce((acc, i) => acc + i.sizeBytes, 0);

              return (
                <section
                  key={category}
                  className="overflow-hidden rounded-[12px] border border-[var(--border-hairline)] bg-[var(--bg-surface)]"
                >
                  <button
                    type="button"
                    onClick={() => toggleCategory(category)}
                    className="flex w-full items-center justify-between bg-[var(--bg-subtle)] px-4 py-2.5 text-left transition-colors hover:bg-[var(--bg-hover)] cursor-pointer"
                  >
                    <span className="flex items-center gap-2 text-[12.5px] font-medium text-[var(--text-primary)]">
                      {catCollapsed ? (
                        <ChevronRight
                          className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                          strokeWidth={1.5}
                        />
                      ) : (
                        <ChevronDown
                          className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                          strokeWidth={1.5}
                        />
                      )}
                      <CategoryIcon category={category} />
                      <span>{categoryLabel(category, dict)}</span>
                      <span className="num-tabular text-[11.5px] font-normal text-[var(--text-tertiary)]">
                        {catItems.length}
                      </span>
                    </span>
                    <span className="num-tabular text-[12px] font-medium text-[var(--text-secondary)]">
                      {formatBytes(catBytes)}
                    </span>
                  </button>

                  {!catCollapsed && (
                    <div className="divide-y divide-[var(--border-hairline)]">
                      {catItems.map((item) => {
                        const hasChildren = item.children.length > 0;
                        const isExpanded = expandedItems.has(item.id);
                        const isAdvisory = item.safety === "advisory";
                        const selectedChildrenCount = hasChildren
                          ? item.children.filter((c) => selectedIds.has(c.id)).length
                          : 0;
                        const isChecked = hasChildren
                          ? selectedChildrenCount === item.children.length
                          : selectedIds.has(item.id);
                        const isPartial =
                          hasChildren &&
                          selectedChildrenCount > 0 &&
                          selectedChildrenCount < item.children.length;

                        const sizePct =
                          item.sizeBytes > 0
                            ? Math.min(
                                100,
                                Math.round(
                                  (Math.log10(item.sizeBytes + 1024) /
                                    Math.log10(maxSizeBytes + 1024)) *
                                    100,
                                ),
                              )
                            : 0;
                        const description = resolveDescription(item, dict);
                        const ageText = formatInactiveDays(item.lastModifiedDays, ageLabels);
                        const isCopied = copiedId === item.id;

                        return (
                          <div key={item.id}>
                            <div
                              onClick={() => {
                                if (hasChildren) toggleExpandItem(item.id);
                                else if (!isAdvisory) toggleItemSelection(item);
                              }}
                              className={`group flex items-center gap-3 px-4 py-3 transition-colors duration-150 ${
                                isChecked
                                  ? "bg-[var(--bg-selected)]"
                                  : "hover:bg-[var(--bg-hover)]"
                              } ${hasChildren || !isAdvisory ? "cursor-pointer" : ""}`}
                            >
                              <div
                                className="flex shrink-0 items-center gap-2"
                                onClick={(e) => e.stopPropagation()}
                              >
                                <TriStateCheckbox
                                  checked={isChecked}
                                  indeterminate={isPartial}
                                  disabled={isAdvisory}
                                  ariaLabel={item.name}
                                  onChange={() => toggleItemSelection(item)}
                                />
                                {hasChildren ? (
                                  <button
                                    type="button"
                                    onClick={() => toggleExpandItem(item.id)}
                                    aria-label={
                                      isExpanded
                                        ? dict.devCache.collapseChildren
                                        : dict.devCache.expandChildren
                                    }
                                    className="ui-btn-ghost h-6 w-6 p-0"
                                  >
                                    {isExpanded ? (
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
                                ) : (
                                  <span className="inline-block w-6 shrink-0" />
                                )}
                              </div>

                              <div className="min-w-0 flex-1">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <span className="truncate text-[13px] font-medium text-[var(--text-primary)]">
                                    {item.name}
                                  </span>
                                  <span className="shrink-0 rounded-[6px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[10.5px] font-medium text-[var(--text-secondary)]">
                                    {item.ecosystem}
                                  </span>
                                  <SafetyBadge item={item} dict={dict} />
                                  {hasChildren && (
                                    <span className="num-tabular text-[11px] text-[var(--text-tertiary)]">
                                      {selectedChildrenCount > 0
                                        ? dict.devCache.childrenSelected
                                            .replace("{selected}", String(selectedChildrenCount))
                                            .replace("{total}", String(item.children.length))
                                        : `${item.children.length} ${dict.devCache.kpiItems}`}
                                    </span>
                                  )}
                                </div>
                                <div
                                  title={item.path}
                                  className="mt-0.5 truncate font-mono text-[11px] text-[var(--text-secondary)]"
                                >
                                  {item.path}
                                </div>
                                {description && (
                                  <div className="mt-0.5 truncate text-[11.5px] text-[var(--text-tertiary)]">
                                    {description}
                                  </div>
                                )}
                                {isAdvisory && item.advisoryCommand && (
                                  <div
                                    className="mt-2 flex flex-wrap items-center gap-2"
                                    onClick={(e) => e.stopPropagation()}
                                  >
                                    <code className="inline-flex items-center gap-1.5 rounded-[7px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-2.5 py-1 font-mono text-[11px] text-[var(--text-primary)]">
                                      <Terminal
                                        className="h-3 w-3 text-[var(--text-tertiary)]"
                                        strokeWidth={1.5}
                                      />
                                      <span>{item.advisoryCommand}</span>
                                    </code>
                                    <button
                                      type="button"
                                      onClick={() =>
                                        void handleCopyCommand(item.id, item.advisoryCommand!)
                                      }
                                      className="ui-btn-secondary h-7 px-2.5 text-[11.5px]"
                                    >
                                      {isCopied ? (
                                        <Check
                                          className="h-3 w-3 text-[var(--success-text)]"
                                          strokeWidth={1.5}
                                        />
                                      ) : (
                                        <Copy
                                          className="h-3 w-3 text-[var(--text-tertiary)]"
                                          strokeWidth={1.5}
                                        />
                                      )}
                                      <span>
                                        {isCopied
                                          ? dict.devCache.copiedCommand
                                          : dict.devCache.copyCommand}
                                      </span>
                                    </button>
                                  </div>
                                )}
                              </div>

                              {/* Inactive Age */}
                              <div className="num-tabular hidden w-[74px] shrink-0 text-right text-[11.5px] text-[var(--text-tertiary)] sm:block">
                                {ageText}
                              </div>

                              {/* Proportional Size Bar + Tabular Size */}
                              <div className="flex w-[96px] shrink-0 flex-col items-end justify-center">
                                <span className="num-tabular text-[12.5px] font-medium text-[var(--text-primary)]">
                                  {formatBytes(item.sizeBytes)}
                                </span>
                                {item.sizeBytes > 0 && (
                                  <div className="mt-1.5 h-[3px] w-16 overflow-hidden rounded-full bg-[var(--bg-track)]">
                                    <div
                                      className="h-full rounded-full bg-[var(--bar-fill)]"
                                      style={{ width: `${Math.max(6, sizePct)}%` }}
                                    />
                                  </div>
                                )}
                              </div>

                              {/* Hover / Focus-Within Actions */}
                              <div
                                className="flex w-8 shrink-0 items-center justify-end opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-within:opacity-100"
                                onClick={(e) => e.stopPropagation()}
                              >
                                <button
                                  type="button"
                                  onClick={() => void handleRevealPath(item.path)}
                                  title={revealLabel}
                                  aria-label={revealLabel}
                                  className="ui-btn-ghost h-7 w-7 p-0"
                                >
                                  <FolderOpen
                                    className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                                    strokeWidth={1.5}
                                  />
                                </button>
                              </div>
                            </div>

                            {/* Expandable Child Rows (individually selectable) */}
                            {hasChildren && isExpanded && (
                              <div className="divide-y divide-[var(--border-hairline)] border-t border-[var(--border-hairline)] bg-[var(--bg-subtle)]">
                                {item.children.map((child) => {
                                  const childChecked = selectedIds.has(child.id);
                                  const childPct =
                                    item.sizeBytes > 0
                                      ? Math.min(
                                          100,
                                          Math.round((child.sizeBytes / item.sizeBytes) * 100),
                                        )
                                      : 0;
                                  const childAge = formatInactiveDays(
                                    child.lastModifiedDays,
                                    ageLabels,
                                  );

                                  return (
                                    <div
                                      key={child.id}
                                      onClick={() => toggleChildSelection(child.id)}
                                      className={`group flex items-center gap-3 py-2.5 pr-4 pl-12 transition-colors duration-150 cursor-pointer ${
                                        childChecked
                                          ? "bg-[var(--bg-selected)]"
                                          : "hover:bg-[var(--bg-hover)]"
                                      }`}
                                    >
                                      <input
                                        type="checkbox"
                                        checked={childChecked}
                                        aria-label={child.name}
                                        onChange={() => {}}
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          toggleChildSelection(child.id);
                                        }}
                                        className="ui-checkbox"
                                      />
                                      <div className="min-w-0 flex-1">
                                        <div className="truncate text-[12.5px] font-medium text-[var(--text-primary)]">
                                          {child.name}
                                        </div>
                                        <div
                                          title={child.path}
                                          className="truncate font-mono text-[10.5px] text-[var(--text-tertiary)]"
                                        >
                                          {child.path}
                                        </div>
                                      </div>
                                      <div className="num-tabular hidden w-[74px] shrink-0 text-right text-[11px] text-[var(--text-tertiary)] sm:block">
                                        {childAge}
                                      </div>
                                      <div className="flex w-[96px] shrink-0 flex-col items-end justify-center">
                                        <span className="num-tabular text-[12px] font-medium text-[var(--text-secondary)]">
                                          {formatBytes(child.sizeBytes)}
                                        </span>
                                        <div className="mt-1 h-[3px] w-14 overflow-hidden rounded-full bg-[var(--bg-track)]">
                                          <div
                                            className="h-full rounded-full bg-[var(--bar-fill)]"
                                            style={{ width: `${Math.max(6, childPct)}%` }}
                                          />
                                        </div>
                                      </div>
                                      <div
                                        className="flex w-8 shrink-0 items-center justify-end opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-within:opacity-100"
                                        onClick={(e) => e.stopPropagation()}
                                      >
                                        <button
                                          type="button"
                                          onClick={() => void handleRevealPath(child.path)}
                                          title={revealLabel}
                                          aria-label={revealLabel}
                                          className="ui-btn-ghost h-6.5 w-6.5 p-0"
                                        >
                                          <FolderOpen
                                            className="h-3.5 w-3.5 text-[var(--text-tertiary)]"
                                            strokeWidth={1.5}
                                          />
                                        </button>
                                      </div>
                                    </div>
                                  );
                                })}
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </section>
              );
            })}
          </div>
        )}
      </div>

      {/* Sticky Bottom Selection Action Bar */}
      {selectedTargets.length > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-6 py-3">
          <div className="flex flex-wrap items-center gap-3">
            <span className="num-tabular text-[13px] font-medium text-[var(--text-primary)]">
              {dict.devCache.selectedSummary.replace("{count}", String(selectedTargets.length))}
            </span>
            <span className="num-tabular rounded-full bg-[var(--bg-selected)] px-2.5 py-0.5 text-[12px] font-medium text-[var(--text-primary)]">
              {formatBytes(selectedTotalBytes)}
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-3">
            <div className="inline-flex items-center gap-1 rounded-[9px] border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-0.5 text-[11.5px]">
              <button
                type="button"
                onClick={() => setUseRecycleBin(true)}
                className={`rounded-[7px] px-2.5 py-1 transition-colors cursor-pointer ${
                  useRecycleBin
                    ? "bg-[var(--bg-selected)] font-medium text-[var(--text-primary)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                }`}
              >
                {isMac ? dict.devCache.moveToTrash : dict.devCache.moveToRecycleBin}
              </button>
              <button
                type="button"
                onClick={() => setUseRecycleBin(false)}
                className={`inline-flex items-center gap-1 rounded-[7px] px-2.5 py-1 transition-colors cursor-pointer ${
                  !useRecycleBin
                    ? "bg-[var(--danger-bg-hover)] font-medium text-[var(--danger-text)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                }`}
              >
                {!useRecycleBin && <AlertTriangle className="h-3 w-3" strokeWidth={1.5} />}
                <span>{dict.devCache.permanentDelete}</span>
              </button>
            </div>

            <button
              type="button"
              onClick={() => setSelectedIds(new Set())}
              className="ui-btn-ghost h-8 px-2.5 text-[12px]"
            >
              {dict.devCache.clearSelection}
            </button>

            <button
              type="button"
              disabled={cleaning}
              onClick={() => setConfirmClean(true)}
              className="ui-btn-danger-subtle h-8 px-3 text-[12.5px]"
            >
              {cleaning ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" strokeWidth={1.5} />
              ) : (
                <Trash2 className="h-3.5 w-3.5" strokeWidth={1.5} />
              )}
              <span>{cleaning ? dict.devCache.cleaning : dict.devCache.cleanSelected}</span>
            </button>
          </div>
        </div>
      )}

      {confirmClean && (
        <ConfirmDialog
          title={dict.devCache.confirmTitle}
          description={confirmDesc}
          detail={
            selectedTargets
              .slice(0, 5)
              .map((t) => `${t.path} (${formatBytes(t.sizeBytes)})`)
              .join("\n") +
            (selectedTargets.length > 5
              ? `\n${dict.devCache.moreItems.replace("{count}", String(selectedTargets.length - 5))}`
              : "")
          }
          confirmLabel={dict.devCache.cleanSelected}
          cancelLabel={dict.common.cancel}
          danger
          busy={cleaning}
          onCancel={() => setConfirmClean(false)}
          onConfirm={() => void handleConfirmClean()}
        />
      )}
    </div>
  );
}

function SafetyBadge({ item, dict }: { item: DevCacheItem; dict: Dict }) {
  if (item.isActiveProject) {
    return (
      <span className="shrink-0 rounded-full bg-[var(--warning-bg)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--warning-text)]">
        {dict.devCache.safetyActive}
      </span>
    );
  }
  if (item.safety === "safe") {
    return (
      <span className="shrink-0 rounded-full bg-[var(--success-bg)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--success-text)]">
        {dict.devCache.safetySafe}
      </span>
    );
  }
  if (item.safety === "review") {
    return (
      <span className="shrink-0 rounded-full bg-[var(--warning-bg)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--warning-text)]">
        {dict.devCache.safetyReview}
      </span>
    );
  }
  return (
    <span className="shrink-0 rounded-full border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--text-secondary)]">
      {dict.devCache.safetyAdvisory}
    </span>
  );
}

function TriStateCheckbox({
  checked,
  indeterminate,
  disabled,
  ariaLabel,
  onChange,
}: {
  checked: boolean;
  indeterminate: boolean;
  disabled?: boolean;
  ariaLabel: string;
  onChange: () => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) {
      ref.current.indeterminate = indeterminate;
    }
  }, [indeterminate]);

  return (
    <input
      ref={ref}
      type="checkbox"
      checked={checked}
      disabled={disabled}
      aria-label={ariaLabel}
      onChange={onChange}
      className="ui-checkbox"
    />
  );
}
