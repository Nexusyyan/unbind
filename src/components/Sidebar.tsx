import { useState } from "react";
import {
  Activity,
  AppWindow,
  ArchiveRestore,
  ChevronDown,
  HardDrive,
  Layers,
  Package,
  Settings,
  ShoppingBag,
  Wrench,
} from "lucide-react";
import type { Dict } from "../i18n";
import type { AppSourceFilter, NavTab, SystemStatus } from "../types";
import { formatBytes, formatSizeKb, type AppSourceCounts } from "../utils/format";
import { isMacPlatform } from "../utils/platform";

interface SidebarProps {
  dict: Dict;
  status: SystemStatus | null;
  activeTab: NavTab;
  appSourceFilter: AppSourceFilter;
  onSelectTab: (tab: NavTab) => void;
  onSelectAppSource: (source: AppSourceFilter) => void;
  counts: {
    apps: AppSourceCounts;
    tools: number;
    traces: number;
    activeTracks: number;
    backups: number;
  };
  devCacheBytes: number;
  devCacheScanning?: boolean;
  totalSizeKb: number;
  resolvingSizes?: boolean;
}

export function Sidebar({
  dict,
  status,
  activeTab,
  appSourceFilter,
  onSelectTab,
  onSelectAppSource,
  counts,
  devCacheBytes,
  devCacheScanning = false,
  totalSizeKb,
  resolvingSizes = false,
}: SidebarProps) {
  const isMac = isMacPlatform(status);
  const [appsExpanded, setAppsExpanded] = useState(true);

  const sourceSubItems: Array<{
    id: AppSourceFilter;
    label: string;
    icon: typeof AppWindow;
    count: number;
  }> = isMac
    ? [
        {
          id: "direct",
          label: dict.nav.sourceDirectMac,
          icon: AppWindow,
          count: counts.apps.direct,
        },
        {
          id: "appStore",
          label: dict.nav.sourceAppStore,
          icon: ShoppingBag,
          count: counts.apps.appStore,
        },
        {
          id: "homebrew",
          label: dict.nav.sourceHomebrew,
          icon: Package,
          count: counts.apps.homebrew,
        },
      ]
    : [
        {
          id: "direct",
          label: dict.nav.sourceDirectWin,
          icon: AppWindow,
          count: counts.apps.direct,
        },
        {
          id: "appStore",
          label: dict.nav.sourceStoreWin,
          icon: ShoppingBag,
          count: counts.apps.appStore,
        },
        {
          id: "packageManager",
          label: dict.nav.sourcePackageManagers,
          icon: Package,
          count: counts.apps.packageManager,
        },
      ];

  const secondaryMainItems: Array<{
    id: NavTab;
    label: string;
    icon: typeof Layers;
    badgeText?: string;
    pulse?: boolean;
  }> = [
    {
      id: "devcache",
      label: dict.nav.devcache,
      icon: HardDrive,
      badgeText: devCacheBytes > 0 ? formatBytes(devCacheBytes) : undefined,
      pulse: devCacheScanning,
    },
    {
      id: "tools",
      label: dict.nav.tools,
      icon: Wrench,
      badgeText: counts.tools > 0 ? String(counts.tools) : undefined,
    },
    {
      id: "tracker",
      label: dict.nav.tracker,
      icon: Activity,
      badgeText:
        (counts.activeTracks > 0 ? counts.activeTracks : counts.traces) > 0
          ? String(counts.activeTracks > 0 ? counts.activeTracks : counts.traces)
          : undefined,
      pulse: counts.activeTracks > 0,
    },
    {
      id: "backups",
      label: dict.nav.backups,
      icon: ArchiveRestore,
      badgeText: counts.backups > 0 ? String(counts.backups) : undefined,
    },
  ];

  const appsAllActive = activeTab === "apps" && appSourceFilter === "all";
  const appsChildActive = activeTab === "apps" && appSourceFilter !== "all";

  const renderNavButton = (item: {
    id: NavTab;
    label: string;
    icon: typeof Layers;
    badgeText?: string;
    pulse?: boolean;
  }) => {
    const Icon = item.icon;
    const active = activeTab === item.id;
    return (
      <button
        key={item.id}
        type="button"
        onClick={() => onSelectTab(item.id)}
        className={`group flex w-full items-center justify-between rounded-[9px] px-2.5 py-[7px] text-left text-[13px] transition-colors duration-150 cursor-pointer ${
          active
            ? "bg-[var(--bg-selected)] font-medium text-[var(--text-primary)]"
            : "font-normal text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
        }`}
      >
        <span className="flex min-w-0 items-center gap-2.5">
          <Icon
            className={`h-[15px] w-[15px] shrink-0 transition-colors duration-150 ${
              active
                ? "text-[var(--text-primary)]"
                : "text-[var(--text-tertiary)] group-hover:text-[var(--text-secondary)]"
            }`}
            strokeWidth={1.5}
          />
          <span className="truncate">{item.label}</span>
        </span>
        {(item.badgeText || item.pulse) && (
          <span className="ml-2 flex shrink-0 items-center gap-1.5">
            {item.pulse && (
              <span className="h-1.5 w-1.5 rounded-full bg-[var(--success-text)] animate-pulse" />
            )}
            {item.badgeText && (
              <span
                className={`num-tabular text-[11.5px] ${
                  active ? "text-[var(--text-secondary)]" : "text-[var(--text-tertiary)]"
                }`}
              >
                {item.badgeText}
              </span>
            )}
          </span>
        )}
      </button>
    );
  };

  return (
    <aside className="flex w-[222px] shrink-0 flex-col justify-between bg-[var(--bg-sidebar)] px-2.5 pt-2 pb-3 select-none">
      <nav className="flex flex-col gap-0.5">
        {/* Primary Installed Apps item + indented source sub-menu */}
        <div className="flex flex-col">
          <div
            className={`group flex w-full items-center rounded-[9px] pr-2.5 transition-colors duration-150 ${
              appsAllActive
                ? "bg-[var(--bg-selected)] text-[var(--text-primary)]"
                : "text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
            }`}
          >
            <button
              type="button"
              onClick={() => onSelectAppSource("all")}
              className={`flex min-w-0 flex-1 items-center gap-2.5 py-[7px] pl-2.5 pr-1 text-left text-[13px] cursor-pointer ${
                appsAllActive || appsChildActive
                  ? "font-medium text-[var(--text-primary)]"
                  : "font-normal"
              }`}
            >
              <Layers
                className={`h-[15px] w-[15px] shrink-0 transition-colors duration-150 ${
                  appsAllActive || appsChildActive
                    ? "text-[var(--text-primary)]"
                    : "text-[var(--text-tertiary)] group-hover:text-[var(--text-secondary)]"
                }`}
                strokeWidth={1.5}
              />
              <span className="truncate">{dict.nav.apps}</span>
            </button>

            <button
              type="button"
              onClick={() => setAppsExpanded((v) => !v)}
              aria-expanded={appsExpanded}
              aria-label={dict.nav.toggleSources}
              className="flex h-5 w-5 shrink-0 items-center justify-center rounded-[5px] text-[var(--text-tertiary)] transition-colors duration-150 hover:text-[var(--text-primary)] cursor-pointer"
            >
              <ChevronDown
                className={`h-3 w-3 transition-transform duration-150 ${
                  appsExpanded ? "rotate-0" : "-rotate-90"
                }`}
                strokeWidth={1.5}
              />
            </button>

            {counts.apps.all > 0 && (
              <span
                className={`num-tabular ml-1 shrink-0 text-[11.5px] ${
                  appsAllActive ? "text-[var(--text-secondary)]" : "text-[var(--text-tertiary)]"
                }`}
              >
                {counts.apps.all}
              </span>
            )}
          </div>

          {appsExpanded && (
            <div className="mt-0.5 mb-1 ml-3.5 flex flex-col gap-0.5 border-l border-[var(--border-hairline)] pl-2">
              {sourceSubItems.map((sub) => {
                const SubIcon = sub.icon;
                const subActive = activeTab === "apps" && appSourceFilter === sub.id;
                return (
                  <button
                    key={sub.id}
                    type="button"
                    onClick={() => onSelectAppSource(sub.id)}
                    className={`group flex w-full items-center justify-between rounded-[8px] px-2.5 py-[5px] text-left text-[12px] transition-colors duration-150 cursor-pointer ${
                      subActive
                        ? "bg-[var(--bg-selected)] font-medium text-[var(--text-primary)]"
                        : "font-normal text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                    }`}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <SubIcon
                        className={`h-[13.5px] w-[13.5px] shrink-0 transition-colors duration-150 ${
                          subActive
                            ? "text-[var(--text-primary)]"
                            : "text-[var(--text-tertiary)] group-hover:text-[var(--text-secondary)]"
                        }`}
                        strokeWidth={1.5}
                      />
                      <span className="truncate">{sub.label}</span>
                    </span>
                    {sub.count > 0 && (
                      <span
                        className={`num-tabular ml-2 shrink-0 text-[11px] ${
                          subActive ? "text-[var(--text-secondary)]" : "text-[var(--text-tertiary)]"
                        }`}
                      >
                        {sub.count}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          )}
        </div>

        {secondaryMainItems.map(renderNavButton)}
      </nav>

      <div className="pt-2">
        {renderNavButton({ id: "settings", label: dict.nav.settings, icon: Settings })}

        <div className="mx-1.5 my-2.5 h-px bg-[var(--border-hairline)]" />

        {/* Integrated minimal text-only storage summary */}
        <div className="px-2.5">
          <div className="flex items-baseline justify-between gap-2">
            <span className="text-[11px] text-[var(--text-tertiary)]">
              {dict.status.totalSize}
            </span>
            <span className="num-tabular text-[12px] font-medium text-[var(--text-primary)]">
              {formatSizeKb(totalSizeKb)}
            </span>
          </div>
          <div className="mt-0.5 flex items-center justify-between gap-2 text-[11px] text-[var(--text-tertiary)]">
            <span className="num-tabular">
              {counts.apps.all} {dict.status.programs}
            </span>
            {resolvingSizes && (
              <span className="inline-flex items-center gap-1 text-[10.5px] text-[var(--text-tertiary)]">
                <span className="h-1.5 w-1.5 rounded-full bg-[var(--text-tertiary)] animate-pulse" />
                {dict.status.calculatingSizes}
              </span>
            )}
          </div>

          <p className="mt-2.5 text-[10.5px] leading-[1.45] text-[var(--text-tertiary)]">
            {isMac ? dict.appList.dropHintMac : dict.appList.dropHint}
          </p>
        </div>
      </div>
    </aside>
  );
}
