---
preset: "custom"
pinned: true
---

# Unbind Design System

## Direction

**Personality:** Precision & Restraint (Antigravity-aligned minimalist desktop utility)

**Foundation:** Pure neutral (strictly zero cool-blue/cyan cast)

**Depth:** Hairline borders (`rgba(0, 0, 0, 0.06)`) with zero default shadows; whisper diffuse shadows reserved exclusively for floating search containers, popovers, and modals.

**Signature Architecture:** Continuous `#F9F9FA` L-shaped chrome (TitleBar + Sidebar) framing an inset pure-white `#FFFFFF` workspace canvas with a `12px` top-left continuous radius and `1px` hairline edge. Native full-color application icons act as the sole natural color accents on screen.

## Brand Identity & Logo

- **Brand Name:** `Unbind` (`unbind.exe` / `Unbind.app`, `unbind-core`, `com.unbind.desktop`)
- **Master Asset:** `src-tauri/icons/logo.svg` (1024x1024 Swiss grid)
- **Synced Exports:** `src-tauri/icons/{icon.ico, icon.icns, icon.png, tray-macos-template.png, 32x32.png, 64x64.png, 128x128.png, 128x128@2x.png}` (macOS icons reproducibly generated via `scripts/generate-macos-icons.mjs`), `public/favicon.svg`, `assets/social-preview.{svg,png}` (1280x640 GitHub Social Preview), and `src/components/BrandLogo.tsx` (used in `TitleBar.tsx`, `TrayMenuApp.tsx`, and `SettingsView.tsx`).
- **Tile Geometry (Desktop/Dock/Taskbar):** Continuous luminous white squircle (`#FFFFFF` to `#F5F5F7`, `rx=224` on 1024 grid, 89% optical fill) with a hairline `rgba(24, 24, 27, 0.08)` rim so it sits cleanly on both light and dark taskbars and Docks.
- **Emblem Geometry (Decouple):** Twin point-symmetric architectural U-links rotated `-45deg`, cleanly offset along the diagonal release axis (`62px` negative-space channel on 1024 grid) -- deep charcoal primary link (`#27272A` -> `#141417`) and refined graphite secondary link (`#7B7B85` -> `#52525B`), expressing zero-trace software decoupling without generic trash-bin tropes.
- **In-App Mark (`BrandLogo`) & macOS Menu Bar Template (`tray-macos-template.png`):** Bare `17px x 17px` monochrome SVG (`currentColor`, `strokeWidth="2.35"`, secondary link at `opacity="0.52"`) adapting seamlessly to Light and Dark themes; macOS menu bar uses a `44x44` (`22pt@2x` Retina) pure-black `#000000` + alpha silhouette (`1.0` / `0.62` hierarchical alpha on transparent canvas) for native `icon_as_template(true)` tinting.

## Color Tokens

Canonical source: `src/index.css`

### Light (`:root`)
```css
--bg-chrome: #f9f9fa;
--bg-sidebar: #f9f9fa;
--bg-canvas: #ffffff;
--bg-surface: #ffffff;
--bg-subtle: #f9f9fa;
--bg-hover: #f2f2f4;
--bg-selected: #eaeaef;
--bg-track: #efeff2;

--border-hairline: rgba(0, 0, 0, 0.06);
--border-strong: rgba(0, 0, 0, 0.12);
--border-focus: rgba(24, 24, 27, 0.28);

--text-primary: #1a1a1d;      /* Never #000000 */
--text-secondary: #6e6e77;
--text-tertiary: #9a9aa3;

--accent-primary: #18181b;
--accent-primary-hover: #27272a;
--accent-primary-fg: #ffffff;
--bar-fill: #71717a;

--danger-text: #dc2626;       /* Revealed on hover or active error alerts */
--danger-bg-hover: #fef2f2;
--danger-border: rgba(220, 38, 38, 0.18);
--success-text: #15803d;
--success-bg: #f0fdf4;
--warning-text: #a16207;
--warning-bg: #fefce8;
```

### Dark (`.dark`)
```css
--bg-chrome: #111113;
--bg-sidebar: #111113;
--bg-canvas: #161618;
--bg-surface: #1c1c1f;
--bg-subtle: #1c1c1f;
--bg-hover: #232327;
--bg-selected: #2a2a2f;
--bg-track: #27272b;
--border-hairline: rgba(255, 255, 255, 0.07);
--text-primary: #f4f4f5;
--text-secondary: #a1a1aa;
--text-tertiary: #71717a;
--accent-primary: #f4f4f5;
--accent-primary-fg: #18181b;
--bar-fill: #a1a1aa;
```

## Geometry, Spacing & Elevation

- **Spacing Base:** `4px` (`4, 6, 8, 12, 16, 20, 24`)
- **Layout Metrics:** Virtualized app row `62px`, Sidebar `222px`, Inspector drawer `312px`
- **Radii:** Controls & ghost buttons `8px`, nav items & inputs `9px-10px`, cards/popovers/floating search `14px`, modals & drop overlay `16px`, pills/switches/bars `9999px`
- **Elevation:** Default cards/rows `none`; floating search/popovers/toasts `0 4px 16px rgba(0,0,0,0.04)`; modals `0 12px 36px rgba(0,0,0,0.08), 0 0 0 1px rgba(0,0,0,0.06)`

## Typography & Iconography

- **Font Stack:** `-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI Variable Text", "Segoe UI", "Inter", "Microsoft YaHei UI", system-ui, sans-serif`
- **Scale:** `11px-11.5px` headers/meta, `12px-12.5px` controls/secondary, `13px` body/rows, `15px` modal headings, `17px` page titles (`-0.015em` tracking)
- **Weights:** `400` body/inactive, `500` titles/names/active states (avoid heavy 700 bold)
- **Numeric Discipline:** `.num-tabular` (`font-variant-numeric: tabular-nums`) mandatory on all versions, dates, sizes, counts, and PIDs
- **Icons:** Monochrome `lucide-react` icons strictly at `strokeWidth={1.5}`, default color `--text-tertiary`

## Core Surface Patterns

- **Platform-Aware Window Chrome & TitleBar (`TitleBar.tsx`):**
  - **Windows:** Frameless transparent window (`decorations: false`, `transparent: true`) with subtle left `BrandLogo` + title + version badge, privilege pill, and custom Win32 `-` / `[]` / `x` controls.
  - **macOS:** Native rounded window (`decorations: true`, `transparent: false`, `titleBarStyle: "Overlay"`, `hiddenTitle: true`, `trafficLightPosition: { x: 14, y: 19 }`) preserving clean opaque `#F9F9FA` / `#111113` chrome. Reserves a `pl-[78px]` left traffic-light safe zone with continuous `data-tauri-drag-region`, strictly omitting left-side brand/version clutter and Win32 min/max/close buttons; surfaces only quiet right-side utility controls (update pill when active, subtle privilege indicator when elevated worker is connected, `EN / ZH`, and Theme toggle).
- **Navigation Discipline (Unified 6-Item Sidebar + Indented Source Sub-Menu + Flat Secondary Tabs):**
  - Both **macOS** and **Windows** share a unified **6-item** primary sidebar (`Installed Apps`, `Dev Caches`, `System Tools`, `Install Tracker`, `Backups & Logs`, `Settings`).
  - Directly beneath `Installed Apps`, a collapsible indented sub-menu (`ml-3.5 border-l border-[var(--border-hairline)] pl-2`, expanded by default with a quiet chevron toggle) splits applications by source with muted `.num-tabular` counts: `Direct`, `App Store`, and `Homebrew` on macOS; `Desktop`, `Microsoft Store`, and `Package Managers` on Windows.
  - On macOS, Homebrew update controls (`Check Brew Updates`, `Updatable` filter pill, `Upgrade All`) are scoped strictly to the `Homebrew` sub-menu rather than crowding the global `Installed Apps` view.
  - `Dev Caches` displays a muted `.num-tabular` reclaimable-size badge (e.g. `14.2 GB`) once scanned.
  - Related utility views stay grouped under borderless flat secondary tabs with muted `.num-tabular` counts (`Startup Manager` / `Login & Background` | `Portable Apps` / `Custom App Folders` inside `ToolsView`; `Registry Backups` / `Plist Backups` | `Operation History` inside `BackupsView`).
- **Responsive `@container` Application List (`AppListView.tsx`):**
  - The list pane wraps header and virtualized rows in a CSS `@container` (`container-type: inline-size`) with a single shared grid track definition so column headers and row cells stay pixel-aligned at every window width (`1440px`, `1220px`, `940px` minWidth) with zero clipping of `Uninstall` and folder actions.
  - Shows 5 columns (`Name`, `Version`, `Installed`, `Size`, `Actions`) when the Inspector drawer is closed and container width `>= 720px`; collapses the redundant `Installed` date column into a 4-column layout whenever the `312px` Inspector is open or container width `< 720px`; collapses `Version` into a 3-column layout below `540px`.
- **Developer Cache Scanner Surface (`DevCacheView.tsx`):**
  - **Header & Summary KPI Strip:** Reclaimable total, safe-to-clean subtotal, and workspace artifact subtotal (`.num-tabular`), `Scan / Rescan` action with live streaming progress bar and `Cancel`, plus `Select Safe` / `Clear Selection` controls.
  - **Flat Secondary Mode & Filter Strip:** Borderless mode tabs (`All` | `Toolchain & IDE` | `Workspace Artifacts`), staleness/safety filter pills (`Inactive > 30d`, `Inactive > 90d`, `Large > 500 MB`, `Safe Only`), floating hairline search (`.ui-search-float`), and a monospace Workspace Root chip bar synced with `SettingsView`.
  - **Grouped Rows & Drill-Down:** Custom monochrome `.ui-checkbox` (disabled for `Advisory` items), monochrome ecosystem icon, name + monospace path, proportional `--bar-fill` bar, `.num-tabular` size, `Safe` / `Review` / `Active` / `Advisory` badge, expand chevron for per-project/per-model children (e.g. Xcode `DerivedData`, HuggingFace Hub), hover-reveal `Reveal in Finder / Explorer` icon, and `Copy Command` button for `Advisory` items (`docker system prune -af`).
  - **Sticky Bottom Action Bar:** Appears on non-empty selection with selected count + reclaimable GB (`.num-tabular`), Trash vs Direct Permanent Delete toggle (explicit warning when permanent delete is active), and primary **`Clean Selected`** action opening a multi-line `ConfirmDialog`.
- **Toolbar Ghost Button (`.ui-btn-ghost`):** `32px` height, `8px` radius, transparent at rest, `--bg-hover` on hover
- **Primary Action Button (`.ui-btn-primary`):** Deep charcoal `--accent-primary` with `--accent-primary-fg`
- **Hover-Reveal Destructive Buttons (`.ui-btn-danger-ghost` / `.ui-btn-danger-subtle`):** Neutral at rest, `180ms` ease-out wash to `--danger-bg-hover` + `--danger-text` on hover
- **Custom Checkbox (`.ui-checkbox`):** Pure monochrome charcoal check & indeterminate dash (zero OS blue accent)
- **Sortable Borderless Table Header:** Transparent header + single `1px` `--border-hairline` rule; clickable column headers highlight active field in `--text-primary` with `12px` `1.5px`-stroke sort arrow
- **Confirmation & Preview Modals (`ConfirmDialog`, `BackupPreviewModal`, `DropActionModal`):** Replace all native browser `window.confirm` dialogs; `16px` radius, `Esc` dismissible, `whitespace-pre-line` scrollable multi-line detail list, neutral confirmation footer with hover-reveal destructive button
- **Settings Auto-Save Pattern:** Every toggle and segmented switch persists immediately without a redundant Save button, surfacing a subtle quiet `Auto-saved` checkmark in the page header
- **Custom System Tray / Menu Bar Popover (`.tray-popover`):** Frameless transparent Tauri popup window (`tray-menu`, `264px` logical width including `8px` shadow inset, `14px` outer card radius -> `6px` group padding -> `8px` concentric item radius) styled strictly from `src/index.css` Light/Dark tokens with `--shadow-tray`, `140ms` ease-out entrance, live bilingual `EN / ZH` and `System / Light / Dark` inline segmented controls synced across both windows, `Dev Caches` quick jump, active tracking indicator, full keyboard navigation, and hover-reveal destructive Quit action (`.tray-item-danger`). Anchors above the taskbar on Windows (right-click) and directly below the top Menu Bar on macOS (left-click on `tray-macos-template.png`).
- **In-App Self-Update Surface (TitleBar Pill + Settings Update Panel):** Restrained monochrome titlebar pill appears only when an update is available, downloading, or verified ready (deep charcoal `--accent-primary` for `Restart to Update`, hairline `--bg-surface` for `Update vX.Y.Z` / live `.num-tabular` download percentage); Settings surfaces silent startup check toggle, inline progress bar (`--bg-track` + `--accent-primary` fill), cancel/retry actions, collapsible monospace release notes, and one-click `Restart to Update` backed by mandatory `SHA256SUMS.txt` + binary integrity verification (PE header on Windows; `Info.plist` bundle ID + Mach-O magic on macOS) and atomic rollback swap
