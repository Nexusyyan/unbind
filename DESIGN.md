---
version: alpha
name: Unbind
description: Pure neutral minimalist desktop utility design system for cross-platform software decoupling and developer cache cleanup (Light and Dark dual-theme).
colors:
  primary: "#18181b"
  on-primary: "#ffffff"
  secondary: "#6e6e77"
  neutral: "#f9f9fa"
  danger: "#c81e1e"
  success: "#15803d"
  warning: "#a16207"
  light:
    chrome: "#f9f9fa"
    sidebar: "#f9f9fa"
    canvas: "#ffffff"
    surface: "#ffffff"
    subtle: "#f9f9fa"
    hover: "#f2f2f4"
    selected: "#eaeaef"
    track: "#efeff2"
    border-hairline: "rgba(0, 0, 0, 0.06)"
    border-strong: "rgba(0, 0, 0, 0.12)"
    border-focus: "rgba(24, 24, 27, 0.28)"
    text-primary: "#1a1a1d"
    text-secondary: "#6e6e77"
    text-tertiary: "#9a9aa3"
    accent-primary: "#18181b"
    accent-primary-hover: "#27272a"
    accent-primary-fg: "#ffffff"
    bar-fill: "#71717a"
    danger-text: "#c81e1e"
    danger-bg-hover: "#fef2f2"
    danger-border: "rgba(220, 38, 38, 0.18)"
    success-text: "#15803d"
    success-bg: "#f0fdf4"
    warning-text: "#a16207"
    warning-bg: "#fefce8"
  dark:
    chrome: "#111113"
    sidebar: "#111113"
    canvas: "#161618"
    surface: "#1c1c1f"
    subtle: "#1c1c1f"
    hover: "#232327"
    selected: "#2a2a2f"
    track: "#27272b"
    border-hairline: "rgba(255, 255, 255, 0.07)"
    border-strong: "rgba(255, 255, 255, 0.14)"
    border-focus: "rgba(244, 244, 245, 0.32)"
    text-primary: "#f4f4f5"
    text-secondary: "#a1a1aa"
    text-tertiary: "#71717a"
    accent-primary: "#f4f4f5"
    accent-primary-hover: "#e4e4e7"
    accent-primary-fg: "#18181b"
    bar-fill: "#a1a1aa"
    danger-text: "#f87171"
    danger-bg-hover: "rgba(220, 38, 38, 0.14)"
    danger-border: "rgba(248, 113, 113, 0.24)"
    success-text: "#4ade80"
    success-bg: "rgba(34, 197, 94, 0.12)"
    warning-text: "#fbbf24"
    warning-bg: "rgba(245, 158, 11, 0.12)"
typography:
  page-title:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, Segoe UI Variable Text, Segoe UI, Inter, Microsoft YaHei UI, system-ui, sans-serif"
    fontSize: 17px
    fontWeight: 500
    lineHeight: 1.3
    letterSpacing: -0.015em
  modal-heading:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, Segoe UI Variable Text, Segoe UI, Inter, Microsoft YaHei UI, system-ui, sans-serif"
    fontSize: 15px
    fontWeight: 500
    lineHeight: 1.35
    letterSpacing: -0.01em
  body:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, Segoe UI Variable Text, Segoe UI, Inter, Microsoft YaHei UI, system-ui, sans-serif"
    fontSize: 13px
    fontWeight: 400
    lineHeight: 1.45
    letterSpacing: 0em
  control:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, Segoe UI Variable Text, Segoe UI, Inter, Microsoft YaHei UI, system-ui, sans-serif"
    fontSize: 12.5px
    fontWeight: 500
    lineHeight: 1.3
    letterSpacing: 0em
  meta:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, Segoe UI Variable Text, Segoe UI, Inter, Microsoft YaHei UI, system-ui, sans-serif"
    fontSize: 11.5px
    fontWeight: 400
    lineHeight: 1.35
    letterSpacing: 0em
  mono:
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace"
    fontSize: 11.5px
    fontWeight: 400
    lineHeight: 1.4
    letterSpacing: 0em
rounded:
  control: 8px
  nav: 9px
  input: 10px
  card: 14px
  modal: 16px
  pill: 9999px
spacing:
  base: 4px
  xs: 4px
  sm: 8px
  md: 12px
  lg: 16px
  xl: 20px
  2xl: 24px
  row-height: 62px
  sidebar-width: 222px
  inspector-width: 312px
motion:
  fast:
    duration: 140ms
    delay: 0ms
    timingFunction: "cubic-bezier(0.23, 1, 0.32, 1)"
  base:
    duration: 180ms
    delay: 0ms
    timingFunction: "cubic-bezier(0.23, 1, 0.32, 1)"
  tray-in:
    duration: 140ms
    delay: 0ms
    timingFunction: "cubic-bezier(0.23, 1, 0.32, 1)"
components:
  button-primary:
    backgroundColor: "{colors.light.accent-primary}"
    textColor: "{colors.light.accent-primary-fg}"
    rounded: "{rounded.control}"
    typography: "{typography.control}"
    height: 32px
  button-primary-dark:
    backgroundColor: "{colors.dark.accent-primary}"
    textColor: "{colors.dark.accent-primary-fg}"
    rounded: "{rounded.control}"
    typography: "{typography.control}"
    height: 32px
  button-secondary:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.text-primary}"
    rounded: "{rounded.control}"
    typography: "{typography.control}"
    height: 32px
  button-secondary-dark:
    backgroundColor: "{colors.dark.surface}"
    textColor: "{colors.dark.text-primary}"
    rounded: "{rounded.control}"
    typography: "{typography.control}"
    height: 32px
  button-danger:
    backgroundColor: "{colors.light.danger-bg-hover}"
    textColor: "{colors.light.danger-text}"
    rounded: "{rounded.control}"
    typography: "{typography.control}"
    height: 32px
  card:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.text-primary}"
    rounded: "{rounded.card}"
    padding: "{spacing.xl}"
  card-dark:
    backgroundColor: "{colors.dark.surface}"
    textColor: "{colors.dark.text-primary}"
    rounded: "{rounded.card}"
    padding: "{spacing.xl}"
  input:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.text-primary}"
    rounded: "{rounded.input}"
    typography: "{typography.body}"
  modal:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.text-primary}"
    rounded: "{rounded.modal}"
    padding: "{spacing.2xl}"
  tray-popover:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.text-primary}"
    rounded: "{rounded.card}"
    width: 264px
  sidebar-nav-item:
    backgroundColor: "{colors.light.chrome}"
    textColor: "{colors.light.text-secondary}"
    rounded: "{rounded.nav}"
    typography: "{typography.control}"
  app-list-row:
    backgroundColor: "{colors.light.canvas}"
    textColor: "{colors.light.text-primary}"
    height: "{spacing.row-height}"
    typography: "{typography.body}"
  badge-success:
    backgroundColor: "{colors.light.success-bg}"
    textColor: "{colors.light.success-text}"
    rounded: "{rounded.pill}"
    typography: "{typography.meta}"
  badge-warning:
    backgroundColor: "{colors.light.warning-bg}"
    textColor: "{colors.light.warning-text}"
    rounded: "{rounded.pill}"
    typography: "{typography.meta}"
---

# Unbind Design System

## Overview

**Personality:** Precision & Restraint (minimalist cross-platform desktop utility for Windows and macOS).

**Foundation:** Pure neutral monochrome surfaces with strictly zero cool-blue or cyan cast. Native full-color application icons act as the sole natural color accents on screen.

**Signature Architecture:** Continuous `#F9F9FA` (light) / `#111113` (dark) L-shaped chrome (TitleBar + Sidebar) framing an inset `#FFFFFF` / `#161618` workspace canvas with a `12px` top-left continuous radius and `1px` hairline edge.

### Brand Identity & Logo

- **Brand Name:** `Unbind` (`unbind.exe` / `Unbind.app`, `unbind-core`, `com.unbind.desktop`)
- **Master Asset:** `src-tauri/icons/logo.svg` (1024x1024 Swiss grid)
- **Synced Exports:** `src-tauri/icons/{icon.ico, icon.icns, icon.png, tray-macos-template.png, 32x32.png, 64x64.png, 128x128.png, 128x128@2x.png}` (macOS icons reproducibly generated via `scripts/generate-macos-icons.mjs`), `public/favicon.svg`, `assets/social-preview.{svg,png}` (1280x640 GitHub Social Preview), and `src/components/BrandLogo.tsx` (used in `TitleBar.tsx`, `TrayMenuApp.tsx`, and `SettingsView.tsx`).
- **Tile Geometry (Desktop / Dock / Taskbar):** Continuous luminous white squircle (`#FFFFFF` to `#F5F5F7`, `rx=224` on 1024 grid, 89% optical fill) with a hairline `rgba(24, 24, 27, 0.08)` rim so it sits cleanly on both light and dark taskbars and Docks.
- **Emblem Geometry (Decouple):** Twin point-symmetric architectural U-links rotated `-45deg`, offset along the diagonal release axis (`62px` negative-space channel on 1024 grid) -- deep charcoal primary link (`#27272A` to `#141417`) and graphite secondary link (`#7B7B85` to `#52525B`).
- **In-App Mark (`BrandLogo`) & macOS Menu Bar Template (`tray-macos-template.png`):** Bare `17px x 17px` monochrome SVG (`currentColor`, `strokeWidth="2.35"`, secondary link at `opacity="0.52"`); macOS menu bar uses a `44x44` (`22pt@2x` Retina) pure-black `#000000` + alpha silhouette (`1.0` / `0.62` hierarchical alpha) for native `icon_as_template(true)` tinting.

## Colors

Canonical CSS custom properties live in `src/index.css` and map 1:1 to the `colors.light.*` and `colors.dark.*` YAML frontmatter tokens above.

- **Primary (`#18181B` light / `#F4F4F5` dark):** Deep charcoal (inverted to crisp off-white in dark mode) for primary CTAs, active checkboxes, and progress fills. Never use bright blue accents.
- **Text Hierarchy:** Primary ink `#1A1A1D` (never pure `#000000`) / `#F4F4F5`, secondary `#6E6E77` / `#A1A1AA`, tertiary `#9A9AA3` / `#71717A`.
- **Surfaces:** Chrome `#F9F9FA` / `#111113`, Canvas `#FFFFFF` / `#161618`, Surface `#FFFFFF` / `#1C1C1F`, Hover `#F2F2F4` / `#232327`, Selected `#EAEAEF` / `#2A2A2F`, Track `#EFEFF2` / `#27272B`.
- **Semantic States (Low-Presence by Default):** Destructive actions stay neutral at rest and wash to `--danger-bg-hover` (`#FEF2F2` / `rgba(220,38,38,0.14)`) with `--danger-text` (`#C81E1E` / `#F87171`) on hover or active error alerts. Success (`#15803D` / `#4ADE80`) and warning (`#A16207` / `#FBBF24`) stay restrained.

## Typography

- **Font Stack:** Native system UI stack (`-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI Variable Text", "Segoe UI", "Inter", "Microsoft YaHei UI", system-ui, sans-serif`) plus monospace for paths, versions, hashes, and CLI snippets.
- **Scale & Weights:** `11.5px` headers/meta (`400`), `12.5px` controls/secondary (`500`), `13px` body/rows (`400`), `15px` modal headings (`500`), `17px` page titles (`500`, `-0.015em` tracking). Avoid heavy `700` bold weights.
- **Numeric Discipline:** `.num-tabular` (`font-variant-numeric: tabular-nums`) is mandatory on all versions, dates, byte sizes, percentages, counts, and PIDs.
- **Iconography:** Monochrome `lucide-react` icons strictly at `strokeWidth={1.5}`, default color `--text-tertiary`.

## Layout

- **Spacing Base:** `4px` (`4, 8, 12, 16, 20, 24`).
- **Layout Metrics:** Virtualized application row `62px`, Sidebar `222px`, Inspector drawer `312px`.
- **Navigation Discipline (Unified 6-Item Sidebar + Indented Source Sub-Menu + Flat Secondary Tabs):**
  - Both macOS and Windows share a unified 6-item primary sidebar (`Installed Apps`, `Dev Caches`, `System Tools`, `Install Tracker`, `Backups & Logs`, `Settings`).
  - Beneath `Installed Apps`, a collapsible indented sub-menu (`ml-3.5 border-l border-[var(--border-hairline)] pl-2`) splits applications by source with muted `.num-tabular` counts (`Direct`, `App Store`, `Homebrew` on macOS; `Desktop`, `Microsoft Store`, `Package Managers` on Windows).
  - On macOS, Homebrew update controls (`Check Brew Updates`, `Updatable` filter pill, `Upgrade All`) stay scoped strictly to the `Homebrew` sub-menu.
  - Related utility views group under borderless flat secondary tabs (`Startup Manager` / `Login & Background` | `Portable Apps` / `Custom App Folders` inside `ToolsView`; `Registry Backups` / `Plist Backups` | `Operation History` inside `BackupsView`).
- **Responsive `@container` Application List (`AppListView.tsx`):** Single shared grid track definition inside `container-type: inline-size` showing 5 columns (`Name`, `Version`, `Installed`, `Size`, `Actions`) when `>= 720px` without Inspector, collapsing `Installed` into 4 columns when the `312px` Inspector is open or width `< 720px`, and collapsing `Version` below `540px`.

## Elevation & Depth

- **Default Cards & Rows:** Flat with `none` shadow and `1px` hairline border (`rgba(0, 0, 0, 0.06)` light / `rgba(255, 255, 255, 0.07)` dark).
- **Floating Search, Popovers & Toasts:** Whisper diffuse shadow `0 4px 16px rgba(0, 0, 0, 0.04)` (`rgba(0, 0, 0, 0.28)` dark).
- **System Tray / Menu Bar Popover (`--shadow-tray`):** Layered diffuse shadow `0 10px 26px rgba(24, 24, 27, 0.11), 0 2px 6px rgba(24, 24, 27, 0.05), 0 0 0 1px rgba(0, 0, 0, 0.07)`.
- **Modals (`--shadow-modal`):** `0 12px 36px rgba(0, 0, 0, 0.08), 0 0 0 1px rgba(0, 0, 0, 0.06)` over a soft translucent scrim.

## Shapes

- **Concentric Radii Scale:** Controls & ghost buttons `8px`, nav items `9px`, inputs `10px`, cards/popovers/floating search `14px`, modals & drop overlays `16px`, pills/switches/progress bars `9999px`.
- **Tray Popover Concentric Geometry:** `14px` outer card radius -> `6px` group padding -> `8px` inner menu item radius.

## Motion & Micro-interaction

- **Easing Curve:** `--ease-out: cubic-bezier(0.23, 1, 0.32, 1)`.
- **Timings:** `140ms` fast hover/toggle/tray popover entrance (`tray-popover-in`), `180ms` hover-reveal destructive wash, `100ms` tactile active press (`scale(0.98)`).
- **Reduced Motion:** `@media (prefers-reduced-motion: reduce)` clamps all animations and transitions to `0.01ms`.

## Voice & Content Strategy

- **Bilingual Parity:** Complete English (`src/i18n/locales/en.json`) and Simplified Chinese (`src/i18n/locales/zh-CN.json`) copy with automated key-parity tests and OS-locale auto-detection.
- **Calm Operational Copy:** Short, precise action verbs (`Uninstall`, `Scan Leftovers`, `Restart to Update`), clear safety grading (`Safe`, `Review`, `Active`, `Advisory`), and formatted release notes stripping raw Markdown pipe tables and checksum dumps.
- **Zero Non-ASCII in Code:** All Chinese UI copy lives strictly in `src/i18n/locales/zh-CN.json` and `README.zh-CN.md`.

## Components

- **Platform-Aware Window Chrome & TitleBar (`TitleBar.tsx`):**
  - **Windows:** Frameless transparent window (`decorations: false`, `transparent: true`) with subtle left `BrandLogo` + title + version badge, privilege pill, and custom Win32 `-` / `[]` / `x` controls.
  - **macOS:** Native rounded window (`decorations: true`, `transparent: false`, `titleBarStyle: "Overlay"`, `hiddenTitle: true`, `trafficLightPosition: { x: 14, y: 19 }`) preserving clean opaque `#F9F9FA` / `#111113` chrome with a `pl-[78px]` traffic-light safe zone, omitting left brand/version clutter and Win32 controls.
- **Developer Cache Scanner Surface (`DevCacheView.tsx`):** KPI strip (`.num-tabular`), streaming progress bar + `Cancel`, borderless mode tabs (`All` | `Toolchain & IDE` | `Workspace Artifacts`), staleness/safety pills (`> 30d`, `> 90d`, `> 500 MB`, `Safe Only`), floating search (`.ui-search-float`), expandable project/model rows, and sticky selection action bar with Trash vs Permanent Delete toggle.
- **Buttons & Controls:** `.ui-btn-ghost` (`32px` height), `.ui-btn-secondary` (hairline surface), `.ui-btn-primary` (charcoal accent), hover-reveal destructive `.ui-btn-danger-ghost` / `.ui-btn-danger-subtle`, custom monochrome `.ui-checkbox` (zero OS blue accent), and auto-saving settings switches with quiet `Auto-saved` feedback.
- **Modals (`ConfirmDialog`, `BackupPreviewModal`, `DropActionModal`):** Replace all native `window.confirm` dialogs; `16px` radius, `Esc` dismissible, scrollable multi-line detail list, hover-reveal destructive CTA.
- **Custom System Tray / Menu Bar Popover (`.tray-popover`):** Frameless transparent `tray-menu` window (`264px` logical width including `8px` shadow inset), live bilingual `EN / ZH` and `System / Light / Dark` inline segmented controls synced across windows, `Dev Caches` quick jump, active tracking badge, keyboard navigation, and hover-reveal Quit action.
- **In-App Self-Update Surface (TitleBar Pill + Settings Panel):** Monochrome titlebar pill appears only when an update is available, downloading, or verified ready; Settings shows startup check toggle, inline progress bar (`--bg-track` + `--accent-primary`), cancel/retry, formatted release notes (`ReleaseNotesView`), macOS `/AppTranslocation/` guidance when blocked, and one-click `Restart to Update` backed by `SHA256SUMS.txt` + PE64/Mach-O + `codesign --verify` and atomic rollback swap.

## Do's and Don'ts

- **Do** use pure neutral gray surfaces (`#F9F9FA` / `#FFFFFF` light, `#111113` / `#161618` dark) and keep native app icons as the only saturated color on screen.
- **Do** apply `.num-tabular` to every numeric metric, version, byte count, percentage, timestamp, and PID.
- **Do** keep destructive actions visually neutral at rest and reveal red wash only on hover or active error alerts.
- **Do** validate `DESIGN.md` with `npx -p @google/design.md designmd lint DESIGN.md` whenever tokens change.
- **Don't** introduce cool-blue/cyan accents, native browser `window.confirm` alerts, unstyled OS blue checkboxes, heavy `700` bold typography, or `transition: all`.
- **Don't** render raw Markdown pipe tables or raw `<pre>` checksum dumps inside in-app release notes.
