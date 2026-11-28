import type { PlatformCapabilities, PlatformKind, SystemStatus } from "../types";

export const WINDOWS_DEFAULT_CAPABILITIES: PlatformCapabilities = {
  hasRegistry: true,
  hasRestorePoints: true,
  hasEtwTracker: true,
  hasShellIntegration: true,
  hasPortableMode: true,
  hasSeparateStoreTab: true,
  packageManagerName: "winget",
};

export const MACOS_DEFAULT_CAPABILITIES: PlatformCapabilities = {
  hasRegistry: false,
  hasRestorePoints: false,
  hasEtwTracker: false,
  hasShellIntegration: false,
  hasPortableMode: false,
  hasSeparateStoreTab: false,
  packageManagerName: "homebrew",
};

export function detectFallbackPlatform(): PlatformKind {
  if (typeof window !== "undefined") {
    const param = new URLSearchParams(window.location.search)
      .get("previewPlatform")
      ?.toLowerCase();
    if (param === "macos" || param === "mac") return "macos";
    if (param === "windows" || param === "win") return "windows";
    if (param === "linux") return "linux";
  }
  if (typeof navigator !== "undefined") {
    const hint = `${navigator.platform ?? ""} ${navigator.userAgent ?? ""}`;
    if (/Mac|Darwin/i.test(hint)) return "macos";
  }
  return "windows";
}

export function resolvePlatform(status: SystemStatus | null): PlatformKind {
  if (status?.platform) return status.platform;
  return detectFallbackPlatform();
}

export function resolveCapabilities(status: SystemStatus | null): PlatformCapabilities {
  if (status?.capabilities) return status.capabilities;
  return resolvePlatform(status) === "macos"
    ? MACOS_DEFAULT_CAPABILITIES
    : WINDOWS_DEFAULT_CAPABILITIES;
}

export function isMacPlatform(status: SystemStatus | null): boolean {
  return resolvePlatform(status) === "macos";
}
