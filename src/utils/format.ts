import type {
  AppFilterMode,
  AppSortField,
  AppSourceFilter,
  Arch,
  DevCacheFilterMode,
  DevCacheItem,
  DevCacheViewMode,
  InstalledApp,
} from "../types";

export function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return "-";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx++;
  }
  return idx === 0
    ? `${Math.round(value)} B`
    : `${value.toFixed(value >= 100 ? 0 : 1)} ${units[idx]}`;
}

export function formatSizeKb(kb: number): string {
  if (!kb || kb <= 0) return "-";
  return formatBytes(kb * 1024);
}

export function formatArchLabel(arch: Arch): string {
  switch (arch) {
    case "universal":
      return "Universal";
    case "arm64":
      return "ARM64";
    case "x64":
      return "x64";
    case "x86":
      return "x86";
    case "neutral":
    default:
      return "Neutral";
  }
}

export function isRecentDate(isoDate: string, days = 30, nowMs = Date.now()): boolean {
  if (!isoDate || isoDate.length < 10) return false;
  const parsed = Date.parse(isoDate.slice(0, 10));
  if (Number.isNaN(parsed)) return false;
  const diffDays = (nowMs - parsed) / (1000 * 60 * 60 * 24);
  return diffDays >= -1 && diffDays <= days;
}

export function formatDateTime(iso: string): string {
  if (!iso) return "-";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(undefined, {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function matchesMultiTokenQuery(app: InstalledApp, tokens: string[]): boolean {
  if (tokens.length === 0) return true;
  const pkgTag = app.packageManager && app.packageManager !== "none" ? app.packageManager : "";
  const hay = `${app.name} ${app.publisher} ${app.version} ${app.installLocation} ${app.packageFamilyName} ${app.bundleId ?? ""} ${app.caskToken ?? ""} ${pkgTag}`.toLowerCase();
  return tokens.every((tok) => hay.includes(tok));
}

export interface AppSourceCounts {
  all: number;
  direct: number;
  appStore: number;
  homebrew: number;
  packageManager: number;
}

export function matchesAppSource(app: InstalledApp, sourceFilter: AppSourceFilter): boolean {
  switch (sourceFilter) {
    case "all":
      return true;
    case "appStore":
      return app.kind === "storeApp";
    case "homebrew":
      return app.kind !== "storeApp" && app.packageManager === "homebrew";
    case "packageManager":
      return (
        app.kind !== "storeApp" &&
        Boolean(app.packageManager && app.packageManager !== "none")
      );
    case "direct":
      return (
        app.kind !== "storeApp" &&
        (!app.packageManager || app.packageManager === "none")
      );
  }
}

export function computeAppSourceCounts(
  apps: InstalledApp[],
  options: {
    showSystemComponents: boolean;
    showWindowsUpdates: boolean;
  },
): AppSourceCounts {
  const counts: AppSourceCounts = {
    all: 0,
    direct: 0,
    appStore: 0,
    homebrew: 0,
    packageManager: 0,
  };

  for (const app of apps) {
    if (!options.showSystemComponents && app.isSystemComponent) continue;
    if (!options.showWindowsUpdates && app.isWindowsUpdate) continue;

    counts.all++;
    if (app.kind === "storeApp") {
      counts.appStore++;
    } else if (app.packageManager && app.packageManager !== "none") {
      counts.packageManager++;
      if (app.packageManager === "homebrew") {
        counts.homebrew++;
      }
    } else {
      counts.direct++;
    }
  }

  return counts;
}

export function computeFilterCounts(
  apps: InstalledApp[],
  options: {
    sourceFilter?: AppSourceFilter;
    query: string;
    showSystemComponents: boolean;
    showWindowsUpdates: boolean;
    updatableAppIds?: Set<string>;
  },
): Record<AppFilterMode, number> {
  const sourceFilter = options.sourceFilter ?? "all";
  const tokens = options.query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);

  const counts: Record<AppFilterMode, number> = {
    all: 0,
    updatable: 0,
    recent: 0,
    large: 0,
    broken: 0,
    system: 0,
  };

  for (const app of apps) {
    if (!matchesAppSource(app, sourceFilter)) {
      continue;
    }
    if (!matchesMultiTokenQuery(app, tokens)) {
      continue;
    }

    if (app.isSystemComponent || app.isWindowsUpdate) {
      counts.system++;
    }

    const visibleInStandard =
      (options.showSystemComponents || !app.isSystemComponent) &&
      (options.showWindowsUpdates || !app.isWindowsUpdate);

    if (visibleInStandard) {
      counts.all++;
      if (options.updatableAppIds?.has(app.id)) counts.updatable++;
      if (isRecentDate(app.installDate, 30)) counts.recent++;
      if (app.estimatedSizeKb >= 100 * 1024) counts.large++;
      if (!app.isValidEntry) counts.broken++;
    }
  }

  return counts;
}

export function filterAndSortApps(
  apps: InstalledApp[],
  options: {
    sourceFilter?: AppSourceFilter;
    query: string;
    filterMode: AppFilterMode;
    sortField: AppSortField;
    sortDesc: boolean;
    showSystemComponents: boolean;
    showWindowsUpdates: boolean;
    updatableAppIds?: Set<string>;
  },
): InstalledApp[] {
  const sourceFilter = options.sourceFilter ?? "all";
  const tokens = options.query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);

  const filtered = apps.filter((app) => {
    if (!matchesAppSource(app, sourceFilter)) {
      return false;
    }

    if (options.filterMode === "system") {
      if (!app.isSystemComponent && !app.isWindowsUpdate) return false;
    } else {
      if (!options.showSystemComponents && app.isSystemComponent) return false;
      if (!options.showWindowsUpdates && app.isWindowsUpdate) return false;
    }

    if (options.filterMode === "updatable" && !options.updatableAppIds?.has(app.id)) {
      return false;
    }
    if (options.filterMode === "recent" && !isRecentDate(app.installDate, 30)) {
      return false;
    }
    if (options.filterMode === "large" && app.estimatedSizeKb < 100 * 1024) {
      return false;
    }
    if (options.filterMode === "broken" && app.isValidEntry) {
      return false;
    }

    return matchesMultiTokenQuery(app, tokens);
  });

  const dir = options.sortDesc ? -1 : 1;
  return [...filtered].sort((a, b) => {
    switch (options.sortField) {
      case "size":
        return (a.estimatedSizeKb - b.estimatedSizeKb) * dir || a.name.localeCompare(b.name);
      case "date":
        return a.installDate.localeCompare(b.installDate) * dir || a.name.localeCompare(b.name);
      case "publisher":
        return (
          (a.publisher || "zzz").toLowerCase().localeCompare((b.publisher || "zzz").toLowerCase()) *
            dir || a.name.localeCompare(b.name)
        );
      case "name":
      default:
        return a.name.toLowerCase().localeCompare(b.name.toLowerCase()) * dir;
    }
  });
}

const LARGE_CACHE_BYTES = 500 * 1024 * 1024;

export function filterDevCacheItems(
  items: DevCacheItem[],
  options: {
    mode: DevCacheViewMode;
    filter: DevCacheFilterMode;
    query: string;
  },
): DevCacheItem[] {
  const tokens = options.query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);

  return items
    .filter((item) => {
      if (options.mode === "global" && item.source !== "global") return false;
      if (options.mode === "workspace" && item.source !== "workspace") return false;

      if (options.filter === "stale30") {
        if (item.lastModifiedDays === null || item.lastModifiedDays < 30) return false;
      } else if (options.filter === "stale90") {
        if (item.lastModifiedDays === null || item.lastModifiedDays < 90) return false;
      } else if (options.filter === "large") {
        if (item.sizeBytes < LARGE_CACHE_BYTES) return false;
      } else if (options.filter === "safe") {
        if (item.safety !== "safe" || item.isActiveProject) return false;
      }

      if (tokens.length > 0) {
        const childHay = item.children.map((c) => `${c.name} ${c.path}`).join(" ");
        const hay = `${item.name} ${item.ecosystem} ${item.path} ${item.projectName ?? ""} ${item.artifactKind ?? ""} ${childHay}`.toLowerCase();
        return tokens.every((tok) => hay.includes(tok));
      }
      return true;
    })
    .sort((a, b) => b.sizeBytes - a.sizeBytes || a.name.localeCompare(b.name));
}

export function formatInactiveDays(
  days: number | null,
  labels: { today: string; daysAgo: string; monthsAgo: string },
): string {
  if (days === null || days < 0) return "-";
  if (days === 0) return labels.today;
  if (days >= 60) {
    const months = Math.floor(days / 30);
    return labels.monthsAgo.replace("{months}", String(months));
  }
  return labels.daysAgo.replace("{days}", String(days));
}
