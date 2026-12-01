import type {
  AppKind,
  Arch,
  BaselineAppRecord,
  BaselineDiffReport,
  BaselineScanScope,
  BaselineVersionChange,
  InstallScope,
  InstalledApp,
  InventoryBaseline,
  VersionChangeDirection,
} from "../types";

export type DiffFilterTab = "allChanges" | "added" | "removed" | "versionChanged" | "unchanged";

export interface DiffDisplayRow {
  id: string;
  category: "added" | "removed" | "versionChanged" | "unchanged";
  name: string;
  publisher: string;
  kind: AppKind;
  scope: InstallScope;
  arch: Arch;
  version: string;
  previousVersion?: string;
  direction?: VersionChangeDirection;
  installLocation: string;
  registryKey: string;
  packageFamilyName: string;
}

export const FULL_BASELINE_SCOPE: BaselineScanScope = {
  includeWin32: true,
  includeMsi: true,
  includeStoreApps: true,
  includeSystemComponents: true,
  includeWindowsUpdates: true,
};

export function hasAnyScopeSource(scope: BaselineScanScope): boolean {
  return scope.includeWin32 || scope.includeMsi || scope.includeStoreApps;
}

export function flattenDiffRows(
  report: BaselineDiffReport,
  tab: DiffFilterTab,
  query: string,
): DiffDisplayRow[] {
  const rows: DiffDisplayRow[] = [];

  if (tab === "allChanges" || tab === "versionChanged") {
    for (const chg of report.versionChanged) {
      rows.push({
        id: `changed:${chg.stableKey}`,
        category: "versionChanged",
        name: chg.after.name,
        publisher: chg.after.publisher,
        kind: chg.after.kind,
        scope: chg.after.scope,
        arch: chg.after.arch,
        version: chg.currentVersion,
        previousVersion: chg.previousVersion,
        direction: chg.direction,
        installLocation: chg.after.installLocation,
        registryKey: chg.after.registryKey,
        packageFamilyName: chg.after.packageFamilyName,
      });
    }
  }

  if (tab === "allChanges" || tab === "added") {
    for (const rec of report.added) {
      rows.push({
        id: `added:${rec.stableKey}`,
        category: "added",
        name: rec.name,
        publisher: rec.publisher,
        kind: rec.kind,
        scope: rec.scope,
        arch: rec.arch,
        version: rec.version,
        installLocation: rec.installLocation,
        registryKey: rec.registryKey,
        packageFamilyName: rec.packageFamilyName,
      });
    }
  }

  if (tab === "allChanges" || tab === "removed") {
    for (const rec of report.removed) {
      rows.push({
        id: `removed:${rec.stableKey}`,
        category: "removed",
        name: rec.name,
        publisher: rec.publisher,
        kind: rec.kind,
        scope: rec.scope,
        arch: rec.arch,
        version: rec.version,
        installLocation: rec.installLocation,
        registryKey: rec.registryKey,
        packageFamilyName: rec.packageFamilyName,
      });
    }
  }

  if (tab === "unchanged") {
    for (const rec of report.unchanged) {
      rows.push({
        id: `unchanged:${rec.stableKey}`,
        category: "unchanged",
        name: rec.name,
        publisher: rec.publisher,
        kind: rec.kind,
        scope: rec.scope,
        arch: rec.arch,
        version: rec.version,
        installLocation: rec.installLocation,
        registryKey: rec.registryKey,
        packageFamilyName: rec.packageFamilyName,
      });
    }
  }

  const tokens = query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);
  if (tokens.length === 0) return rows;

  return rows.filter((r) => {
    const hay =
      `${r.name} ${r.publisher} ${r.version} ${r.previousVersion ?? ""} ${r.arch} ${r.scope} ${r.kind} ${r.installLocation} ${r.packageFamilyName}`.toLowerCase();
    return tokens.every((tok) => hay.includes(tok));
  });
}

export function formatArchTag(arch: Arch): string {
  switch (arch) {
    case "x64":
      return "x64";
    case "x86":
      return "x86";
    case "arm64":
      return "ARM64";
    case "universal":
      return "Universal";
    default:
      return "Neutral";
  }
}

export function formatKindTag(kind: AppKind): string {
  switch (kind) {
    case "storeApp":
      return "AppX";
    case "msi":
      return "MSI";
    case "macApp":
      return "macOS";
    default:
      return "Win32";
  }
}

// Pure TS helper mirroring Rust baseline identity & diff rules for browser preview mode.
export function computePreviewStableKey(app: {
  kind: AppKind;
  scope: InstallScope;
  arch: Arch;
  name: string;
  publisher: string;
  installLocation: string;
  registryKey: string;
  productCode: string;
  packageFamilyName: string;
  packageFullName: string;
  bundleId?: string;
}): string {
  const kindTag =
    app.kind === "storeApp" ? "store" : app.kind === "macApp" ? "macapp" : app.kind;
  const scopeTag = app.scope;
  const archTag = app.arch;
  if (app.kind === "storeApp") {
    const pfn = app.packageFamilyName.trim().toLowerCase();
    if (pfn) return `${kindTag}|${scopeTag}|${archTag}|pfn:${pfn}`;
    const bid = (app.bundleId ?? "").trim().toLowerCase();
    if (bid) return `${kindTag}|${scopeTag}|${archTag}|bundle:${bid}`;
    return `${kindTag}|${scopeTag}|${archTag}|name:${app.name.trim().toLowerCase()}`;
  }
  if (app.kind === "macApp") {
    const bid = (app.bundleId ?? "").trim().toLowerCase();
    if (bid) return `${kindTag}|${scopeTag}|${archTag}|bundle:${bid}`;
    return `${kindTag}|${scopeTag}|${archTag}|name:${app.name.trim().toLowerCase()}|pub:${app.publisher.trim().toLowerCase()}|loc:${app.installLocation.trim().toLowerCase()}`;
  }
  const reg = app.registryKey.trim().replace(/^\\+|\\+$/g, "").toLowerCase();
  if (reg) return `${kindTag}|${scopeTag}|${archTag}|reg:${reg}`;
  const code = app.productCode.trim().toLowerCase();
  if (code) return `${kindTag}|${scopeTag}|${archTag}|msi:${code}`;
  return `${kindTag}|${scopeTag}|${archTag}|name:${app.name.trim().toLowerCase()}|pub:${app.publisher.trim().toLowerCase()}|loc:${app.installLocation.trim().toLowerCase()}`;
}

export function appToPreviewRecord(app: InstalledApp): BaselineAppRecord {
  return {
    stableKey: computePreviewStableKey(app),
    name: app.name,
    publisher: app.publisher,
    version: app.version,
    kind: app.kind,
    scope: app.scope,
    arch: app.arch,
    installDate: app.installDate,
    estimatedSizeKb: app.estimatedSizeKb,
    installLocation: app.installLocation,
    registryKey: app.registryKey,
    registryHive: app.registryHive,
    registryView: app.registryView,
    productCode: app.productCode,
    packageFamilyName: app.packageFamilyName,
    packageFullName: app.packageFullName,
    bundleId: app.bundleId ?? "",
    isSystemComponent: app.isSystemComponent,
    isWindowsUpdate: app.isWindowsUpdate,
    packageManager: app.packageManager,
  };
}

function matchesScope(
  rec: Pick<BaselineAppRecord, "kind" | "isSystemComponent" | "isWindowsUpdate">,
  scope: BaselineScanScope,
): boolean {
  const kindOk =
    rec.kind === "win32"
      ? scope.includeWin32
      : rec.kind === "msi"
        ? scope.includeMsi
        : rec.kind === "macApp"
          ? (scope.includeMacApps ?? true)
          : scope.includeStoreApps;
  if (!kindOk) return false;
  if (rec.isSystemComponent && !scope.includeSystemComponents) return false;
  if (rec.isWindowsUpdate && !scope.includeWindowsUpdates) return false;
  return true;
}

function compareVersions(prev: string, next: string): VersionChangeDirection {
  const parse = (v: string) => {
    const clean = v.trim().replace(/^v/i, "").split(/[-+ ]/)[0];
    if (!clean) return null;
    const parts = clean.split(".");
    if (!parts.every((p) => /^\d+$/.test(p))) return null;
    return parts.map(Number);
  };
  const a = parse(prev);
  const b = parse(next);
  if (a && b) {
    const len = Math.max(a.length, b.length);
    for (let i = 0; i < len; i++) {
      const av = a[i] ?? 0;
      const bv = b[i] ?? 0;
      if (av < bv) return "upgraded";
      if (av > bv) return "downgraded";
    }
  }
  return "changed";
}

export function computePreviewBaselineDiff(
  baseline: InventoryBaseline,
  currentFullApps: InstalledApp[],
  usedLegacyScopeOverride = false,
  warning: string | null = null,
): BaselineDiffReport {
  const scope = baseline.scanScope;
  const beforeRecs = baseline.apps.filter((r) => matchesScope(r, scope));
  const afterRecs = currentFullApps
    .filter((a) => matchesScope(a, scope))
    .map(appToPreviewRecord);

  const afterMap = new Map<string, BaselineAppRecord>();
  for (const r of afterRecs) {
    afterMap.set(r.stableKey, r);
  }

  const removed: BaselineAppRecord[] = [];
  const versionChanged: BaselineVersionChange[] = [];
  const unchanged: BaselineAppRecord[] = [];

  for (const before of beforeRecs) {
    const after = afterMap.get(before.stableKey);
    if (after) {
      afterMap.delete(before.stableKey);
      if (before.version.trim() !== after.version.trim()) {
        versionChanged.push({
          stableKey: before.stableKey,
          previousVersion: before.version,
          currentVersion: after.version,
          direction: compareVersions(before.version, after.version),
          before,
          after,
        });
      } else {
        unchanged.push(after);
      }
    } else {
      removed.push(before);
    }
  }

  const added = Array.from(afterMap.values());
  return {
    baselineId: baseline.id,
    baselineLabel: baseline.label,
    baselineCreatedAt: baseline.createdAt,
    baselineFormatVersion: baseline.formatVersion,
    comparedAt: new Date().toISOString(),
    effectiveScope: scope,
    baselineScopedCount: beforeRecs.length,
    currentScopedCount: afterRecs.length,
    added,
    removed,
    versionChanged,
    unchanged,
    unchangedCount: unchanged.length,
    usedLegacyScopeOverride,
    warning,
  };
}
