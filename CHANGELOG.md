# Changelog

All notable changes to **Unbind** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.6.3] - 2026-12-20

### Fixed
- **Windows File Association, Default App (`UserChoice`), and Shell Cache Leftover Cleanup (`leftover.rs`, `safety.rs`, `uninstaller/mod.rs`)**:
  - Preserved specific `WindowsApps\<PackageFullName>` install paths as read-only reference anchors (`reference_install_dir_norm`) for Store/MSIX apps while keeping `WindowsApps` strictly protected from direct filesystem deletion, fixing skipped registry scans after uninstalling Store apps such as ImageGlass.
  - Added full Windows file-association leftover scanning across `RegisteredApplications` + `Capabilities\FileAssociations`/`URLAssociations`, `Software\Classes\<ProgID>`, `Software\Classes\Applications\<exe>`, `Software\Classes\.<ext>` (`(Default)`, `OpenWithProgids`, `OpenWithList`), `Explorer\FileExts\.<ext>` (`OpenWithProgids`, `OpenWithList`, `UserChoice`, `UserChoiceLatest`), `Shell\Associations\UrlAssociations`, `ApplicationAssociationToasts`, and dead-target `MuiCache` entries, with live-external executable guardrails to never touch associations belonging to another installed binary.
  - Expanded protected registry container guardrails (`Classes\.<ext>`, `FileExts\.<ext>`, `OpenWithProgids`, `OpenWithList`, `RegisteredApplications`, `ApplicationAssociationToasts`, `UrlAssociations`), preserved `REG_NONE` (`hex(0):`) in `.reg` backups, added a `RegDeleteKeyExW` bottom-up fallback for `UserChoice` keys with `Deny SetValue` ACLs, and invoked `SHChangeNotify(SHCNE_ASSOCCHANGED, ...)` after cleanup so Windows Explorer and Open With menus refresh immediately.
  - Prevented `build_force_target_from_path` from climbing to the parent directory when given an already-deleted folder path or bare application name.
- **Uninstall Wizard File Associations Group & `(Default)` Registry Value Display (`UninstallWizardModal.tsx`, `en.json`, `zh-CN.json`)**:
  - Added a dedicated collapsible **File Associations & Open With** leftover group (auto-collapsed when > 15 items, auto-expanded while filtering) and fixed empty-string `valueName` rendering so default registry values explicitly display `-> [(Default)]` instead of appearing as full key deletions.

## [0.6.2] - 2026-12-08

### Fixed
- **Windows Job Object Uninstaller Hang Prevention (`uninstaller/mod.rs`, `ipc.rs`, `commands.rs`)**:
  - Inspect live Job Object member PIDs via `JobObjectBasicProcessIdList` + `QueryFullProcessImageNameW` (skipping already-terminated zombie handles) and automatically detach after a short settle window once the root uninstaller exits and only known non-uninstaller bystander processes remain (such as `dllhost.exe`, feedback survey browsers, `explorer.exe`, `conhost.exe`, or `WerFault.exe`), preserving exact exit-code outcome classification (`Succeeded`, `RebootRequired`, `Cancelled`, `Failed`).
  - Replaced blocking single-RPC uninstall tracking with a non-blocking `UninstallSessionManager` (`start_uninstall_session` / `poll_uninstall_session` / `detach_uninstall_session`) and `spawn_blocking` isolation so neither the Tokio runtime nor the elevated Named Pipe mutex can deadlock when an uninstaller lingers.
- **Uninstall Wizard Live Wait Telemetry & Escape Hatches (`UninstallWizardModal.tsx`)**:
  - Surfaced elapsed wait duration, active tracked process chips (`name (PID)`), and automatic bystander-detach notices during Step 2, plus explicit **Stop Waiting** (safe return without scanning) and **Finished? Scan Leftovers** (cleanly detach wait and proceed directly to leftover review) controls so users are never trapped on lingering vendor uninstallers.

## [0.6.1] - 2026-12-01

### Added
- **Installed Software Inventory Baseline Diff (`baseline.rs`, `BaselineDiffModal.tsx`)**:
  - Save atomic versioned inventory snapshots (`formatVersion: 1`, explicit `scanScope`) under `baselines/` and export/load `.ubbaseline.json` files for read-only comparison against the full unfiltered system inventory.
  - Stable identity keying partitioned by `(kind, scope, arch)` distinguishes same-name `x86`/`x64`, `User`/`Machine`, `Win32`/`MSI`/`StoreApp`/`MacApp` installs while tracking upgraded AppX packages via `PackageFamilyName` and macOS bundles via `bundleId`.
  - Legacy JSON export guardrail detects missing `scanScope` metadata (`LEGACY_SCOPE_REQUIRED`) and prompts for explicit scope confirmation before diffing; active app-list filter notice reassures that hidden items are never misreported as removed.

### Fixed
- **Cleanup Safety (`safety.rs`, `uninstaller/mod.rs`, `UninstallWizardModal.tsx`)**: Never silently fall back to permanent or reboot deletion when Recycle Bin/Trash removal fails; preserve original files intact and require explicit user confirmation to permanently delete failed items. Detect depth-limit truncation (>24 levels) and subkey/value enumeration or open errors during `.reg` backup export, blocking deletion of incomplete registry trees.
- **Uninstaller Outcome Classification (`uninstaller/mod.rs`, `uninstallOutcome.ts`, `BatchUninstallModal.tsx`)**: Classify native uninstaller exit codes and timeouts into canonical `Succeeded`, `RebootRequired`, `Cancelled`, `Failed`, and `StillRunning` outcomes across both single and batch wizards, skipping automatic leftover scans unless removal succeeded.
- **Install Tracker Rollback Provenance & Persistence (`tracker.rs`, `etw_tracker.rs`, `InstallTrackerView.tsx`)**: Preserve per-item provenance (`etwProcessTree` vs `snapshotDiff`), only pre-selecting installer-attributed items; snapshot and losslessly restore modified pre-existing registry values instead of deleting them; retain pending traces in memory on disk write failure so users can retry saving without reinstalling.

## [0.6.0] - 2026-11-29

### Added
- **Full macOS Parity (Apple Silicon & Intel, macOS 13+)**:
  - **Native App Discovery (`discovery/macos.rs`, `discovery/icon.rs`)**: Parallel discovery of `/Applications`, `~/Applications`, and `/System/Applications` with `plist` `Info.plist` parsing, Mac App Store receipt detection (surfaced as an `App Store` filter pill inside `Installed Apps`), pure-Rust Mach-O architecture detection (`arm64` / `x64` / `Universal`) and fast embedded PNG `.icns` extraction with `sips` fallback, plus Homebrew Caskroom matching.
  - **Bundle-ID Leftover Scanner & Safe Cleanup (`uninstaller/macos_leftover.rs`)**: Scans `~/Library/*`, `/Library/*`, and `/var/db/receipts` with SIP/TCC/`com.apple.*` safety guardrails, runs `brew uninstall --cask` when managed by Homebrew, backs up preference and launchd plists to `.plist.json` (with readable XML preview and 1-click restore in `BackupsView`), unloads `LaunchAgents`/`LaunchDaemons` via `launchctl bootout` prior to removal, and supports `.app`/`.dmg`/`.pkg` Force Removal.
  - **macOS System Tools & Utilities**: Native `LaunchAgents` / `LaunchDaemons` Startup Manager (`startup_macos.rs` with `plutil -lint` and `launchctl` live state), on-demand **Homebrew Cask** update check and 1-click upgrade (`homebrew.rs`), `libproc` + `lsof` process/lock detector (`unlocker.rs`), macOS Snapshot Install Tracker (`tracker.rs`), and standalone `.app` folder library (`portable_apps.rs`).
  - **macOS On-Demand Elevation & Verified Self-Updater**: `0600` Unix Domain Socket (`LOCAL_PEERPID` + 256-bit token handshake + parent-PID watchdog) spawned on demand via SecurityAgent only for `/Library/*` or root-owned targets; `ureq` HTTPS updater honoring `scutil --proxy` and env proxies with `SHA256SUMS.txt` + Mach-O/`Info.plist` verification and atomic `.app` bundle swap with rollback.
  - **Native macOS Chrome & Brand Assets**: Added `src-tauri/tauri.macos.conf.json` (`Overlay` titlebar, hidden title, positioned traffic lights, `.app` bundling, ad-hoc signing), clean `pl-[78px]` macOS `TitleBar`, left-click Menu Bar popover with `tray-macos-template.png` (`44x44` template tinting) and `RunEvent::Reopen` Dock restore, plus reproducible `scripts/generate-macos-icons.mjs` generating `src-tauri/icons/icon.icns` and `tray-macos-template.png`.
- **Cross-Platform Developer Cache Scanner (`crates/unbind-core/src/dev_cache/`, `src/components/DevCacheView.tsx`)**:
  - Dedicated top-level **Dev Caches** sidebar item with live `.num-tabular` reclaimable-size badge (keeping a 6-item sidebar on macOS and 7-item sidebar on Windows).
  - **Global Toolchain, IDE & AI Caches**: Zero-config env-aware scanning across Apple/Xcode (`DerivedData`, `Archives`, `DeviceSupport`, `CoreSimulator`, CocoaPods, SwiftPM), Package Managers (Homebrew, Cargo, npm, pnpm, Yarn, Bun, uv, pip, Poetry, Go, Gradle, Maven, NuGet), IDEs (JetBrains, Android Studio, VS Code/Cursor code caches, Playwright), and Containers/AI (HuggingFace Hub, Ollama, OrbStack, plus advisory `docker system prune -af` copy action for Docker VM disks) with expandable per-project and per-model breakdown.
  - **Workspace Project Build Artifacts**: Parallel `kondo`-style scanner over user-configured repo roots across 9 ecosystems (Rust, Node/Web, Python, Swift, Gradle, Maven, Flutter/Dart, CMake, .NET) with true source-activity staleness filters (`> 30d`, `> 90d`), active-project protection (`< 7d`), symlink skipping, protected/credential denylist enforcement, and Trash or Direct Permanent Delete modes.
- **Dual-Platform CI & Release Automation (`.github/workflows/{ci,release}.yml`)**:
  - Upgraded CI to a dual-platform `windows-latest` + `macos-latest` matrix with cross-platform Node pure-ASCII verification, `pnpm typecheck/test/build`, `cargo clippy -D warnings`, and `cargo test`.
  - Split Release workflow into a 3-job pipeline (`build-windows`, `build-macos` with `codesign --force --deep --sign -` + `--verify --deep --strict` + `COPYFILE_DISABLE=1` `.app.tar.gz` + `.dmg`, and `publish-release` generating a unified `SHA256SUMS.txt` and cross-platform GitHub Release).

### Changed
- Added YAML frontmatter (`preset: "custom"`, `pinned: true`) and v0.6.0 macOS/DevCache specifications to `DESIGN.md`; updated `AGENTS.md`, `README.md`, and `README.zh-CN.md` for Windows + macOS cross-platform support.
- Updated base font stack in `src/index.css` to prepend `-apple-system, BlinkMacSystemFont, "SF Pro Text"` ahead of Windows Segoe UI for native macOS crispness with zero token drift.

## [0.5.1] - 2026-11-26

### Added
- **In-App Verified Self-Updater & One-Click Restart to Update (`updater.rs`, `self_update.rs`)**: Replaced manual browser-download links with native WinHTTP streaming downloads (env proxy -> automatic proxy -> direct fallback), explicit GitHub/CDN HTTPS redirect allowlist, mandatory `SHA256SUMS.txt` SHA-256 and Windows PE (`MZ` / `PE\0\0`) verification, detached `%TEMP%` `--apply-update` helper with automatic cross-volume atomic swap & rollback, on-demand UAC elevation only for read-only install directories, Explorer-token privilege drop (`CreateProcessWithTokenW`) on GUI relaunch, and post-update outcome toasts.
- **Silent Startup Update Check & TitleBar Pill**: Lifted update state into `App.tsx` with a 12-hour throttled silent startup check toggle (`AppSettings.auto_check_updates`), a restrained monochrome TitleBar status pill (`Update vX.Y.Z` / live progress / `Restart to Update`), inline Settings progress bar with cancel/retry controls, and collapsible release notes.
- **Custom CSS-Styled Bilingual System Tray Popover (`tray.rs`, `TrayMenuApp.tsx`)**: Added a frameless transparent `tray-menu` popup aligned with `DESIGN.md` Light/Dark tokens, live `EN / ZH` and `System / Light / Dark` controls synced across windows, localized hover tooltips, optional Close-to-Tray behavior (`AppSettings.close_to_tray`), and clean full-exit handling.

### Fixed
- **ETW Final Buffer Draining (`etw_tracker.rs`)**: Kept the ETW callback active until `ControlTraceW(STOP)` finishes flushing per-CPU buffers so tail installer events are never dropped on session stop.
- **SemVer Prerelease Comparison (`updater.rs`)**: Fixed prerelease-to-stable comparisons (e.g. `0.6.0-beta.1` -> `0.6.0`) and tightened GitHub release URL validation.

## [0.5.0] - 2026-11-25

### Added
- **ETW Real-Time Kernel Install Tracker (`etw_tracker.rs`)**: Named real-time ETW session hosted inside `--elevated-worker` (zero driver signing) subscribing to Windows built-in `Microsoft-Windows-Kernel-Process`, `Microsoft-Windows-Kernel-File`, and `Microsoft-Windows-Kernel-Registry` providers with pre-bind event buffering, PID-tree isolation, NT-device-to-DOS conversion (`QueryDosDeviceW`), post-stop `Path::exists()` filtering of transient `%TEMP%` files, and snapshot fusion for Services, Scheduled Tasks, and MSI `msiserver` compatibility.
- **Portable / Green Software Library Manager (`portable_apps.rs` + `PortableAppsView`)**: Configure portable library root directories, scan depth 1-2 app folders and single-file `.exe` utilities, read PE version metadata via native `GetFileVersionInfoW` / `VerQueryValueW`, extract native icons via `IconCache`, measure real directory sizes, launch apps with proper working directories, create Desktop / Start Menu `.lnk` shortcuts via COM `IShellLinkW`, and deep-clean leftovers via `UninstallWizardModal`.
- **On-Demand Winget Update Check & 1-Click Upgrade (`winget.rs`)**: Strictly on-demand update scanning (zero cold-start impact) using a locale-independent right-to-left table parser resilient to CJK double-width terminal output, matching updates into `AppListView` with an `Updatable` filter pill, subtle version diff cues, inspector upgrade button, and batch upgrade flow guarded by `ConfirmDialog`.
- **Unified System Tools View (`ToolsView`)**: Aggregates `Startup Manager` and `Portable Apps` under clean borderless secondary tabs, keeping the minimalist sidebar strictly at 6 items.

### Changed
- Upgraded GitHub Actions workflows (`ci.yml`, `release.yml`) to Node 24 native actions (`actions/checkout@v6`, `pnpm/action-setup@v5`, `actions/setup-node@v6` with `node-version: 24`).
- Bundled `README.zh-CN.md` inside the portable Windows ZIP release artifact and added pure ASCII validation to `release.yml`.

## [0.4.0] - 2026-11-25

### Added
- Background real disk size resolver for Win32 and UWP apps with persistent mtime-aware `size-cache.json` and streaming `apps://size-batch` updates.
- Deep leftover scanner expansion covering Scheduled Tasks, Explorer shell context menus, file associations, UWP `%LOCALAPPDATA%\Packages\<PFN>`, WOW6432Node Run entries, and clean SCM service stop/delete (`Win32_System_Services`).
- Zero-UAC `HKCU` Windows Explorer context menu integration (`--force-remove`, `--track-install`) with `tauri-plugin-single-instance` window handoff.
- Portable-safe window bounds persistence in `settings.json`, in-app `.reg` backup preview and 1-click restore, running-process pre-check in the Uninstall Wizard, smart installer drag-and-drop routing, native `WinHTTP` GitHub Releases update checker, and `.ubtrace.json` import/export.

### Changed
- Migrated canonical UI design specification to root `DESIGN.md`; added bilingual `README.zh-CN.md` and `AGENTS.md`.
- Replaced all native `window.confirm` calls with bespoke `ConfirmDialog` and upgraded Settings to immediate auto-save.

## [0.3.0] - 2026-11-24

### Added
- Automated GitHub Actions Windows CI (`ci.yml`) and portable single-file GitHub Release workflow (`release.yml`) with `SHA256SUMS.txt`.
- Full brand and icon suite derived from the `Decouple` vector master (`src-tauri/icons/logo.svg`, `.ico`, multi-DPI PNGs, `favicon.svg`, and 1280x640 social preview banner).

## [0.2.0] - 2026-11-23

### Changed
- Redesigned UI around pure neutral surfaces (`#FFFFFF` / `#F9F9FA` light, `#161618` / `#111113` dark), zero cool-blue accents, `strokeWidth={1.5}` Lucide icons, `.num-tabular` numeric discipline, hover-reveal destructive buttons, and custom monochrome `.ui-checkbox` controls.

## [0.1.0] - 2026-11-22

### Added
- Initial MVP featuring Rust `unbind-core` + Tauri v2 + React 19 desktop host, dual-mode `--elevated-worker` Named Pipe privilege separation, Win32/MSI/UWP app discovery, Job Object uninstaller monitoring, leftover scanning & safe cleanup, Startup Manager, Install Tracker, and Portable Mode (`portable.json`).
