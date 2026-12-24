<p align="center">
  <img src="assets/social-preview.png" alt="Unbind - Precision Cross-Platform Uninstaller & Developer Cache Cleaner" width="100%" />
</p>

<h1 align="center">Unbind</h1>

<p align="center">
  <strong>Cleanly decouple software and reclaim developer disk space on Windows and macOS.</strong><br />
  A lightweight, fast cross-platform uninstaller, leftover scanner, Developer Cache Scanner, install tracer, and startup manager built with <strong>Rust</strong>, <strong>Tauri v2</strong>, and <strong>React</strong>.
</p>

<p align="center">
  <strong>English</strong> | <a href="./README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <a href="https://github.com/Nexusyyan/unbind/releases/latest">
    <img alt="Latest Release" src="https://img.shields.io/github/v/release/Nexusyyan/unbind?style=flat-square&color=18181b" />
  </a>
  <a href="https://github.com/Nexusyyan/unbind/actions/workflows/ci.yml">
    <img alt="CI" src="https://img.shields.io/github/actions/workflow/status/Nexusyyan/unbind/ci.yml?style=flat-square&label=CI" />
  </a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%2010%2F11%20%7C%20macOS%2013%2B-27272a?style=flat-square" />
  <img alt="Stack" src="https://img.shields.io/badge/stack-Rust%20%2B%20Tauri%20v2-52525b?style=flat-square" />
  <img alt="License" src="https://img.shields.io/badge/license-MIT-71717a?style=flat-square" />
</p>

---

## Download

Grab the latest prebuilt Windows and macOS binaries from **[GitHub Releases](https://github.com/Nexusyyan/unbind/releases/latest)** (built transparently from source via GitHub Actions with a unified `SHA256SUMS.txt`):

### Windows (`x86_64`)
- **Portable ZIP** (`unbind-v*-x86_64-windows-portable.zip`): Includes `unbind.exe` and `portable.json`. Extract anywhere to keep all settings, registry backups, size caches, traces, and logs inside `./unbind-data`.
- **Standalone EXE** (`unbind-v*-x86_64-windows.exe`): Single-file executable storing data under `%LOCALAPPDATA%\Unbind` (Portable Mode can be toggled anytime in Settings).

### macOS (`Apple Silicon / aarch64`, macOS 13+)
- **Disk Image Installer** (`unbind-v*-aarch64-macos.dmg`): Drag `Unbind.app` into `/Applications`. Stores data cleanly in `~/Library/Application Support/Unbind`.
- **App Bundle Archive** (`unbind-v*-aarch64-macos.app.tar.gz`): Pre-signed `Unbind.app` archive, also used by the verified in-app self-updater.

> **macOS Gatekeeper note:** Open-source macOS releases are ad-hoc signed without paid Apple notarization. If Gatekeeper blocks first launch, clear the download quarantine attribute after copying to `/Applications`:
> ```bash
> xattr -cr /Applications/Unbind.app
> ```

## Features

- **Cross-Platform Developer Cache Scanner (Windows & macOS)**: Dedicated top-level **Dev Caches** view with live reclaimable-size badge combining two fast parallel modes:
  - **Global Toolchain, IDE & AI Caches**: Zero-config scan honoring environment overrides (`$CARGO_HOME`, `$GOPATH`, `$UV_CACHE_DIR`, `$GRADLE_USER_HOME`, `$HOMEBREW_CACHE`, etc.) across Apple/Xcode (`DerivedData`, `Archives`, `DeviceSupport`, `CoreSimulator`, CocoaPods, SwiftPM), Package Managers (Homebrew, Cargo, npm, pnpm, Yarn, Bun, uv, pip, Poetry, Go, Gradle, Maven, NuGet), IDEs (JetBrains, Android Studio, VS Code/Cursor code caches without touching settings or extensions, Playwright), and Containers/AI (HuggingFace Hub, Ollama, OrbStack, plus non-destructive `docker system prune -af` advisory for Docker VM disks) with expandable per-project and per-model children.
  - **Workspace Project Build Artifacts**: `kondo`-style parallel scanner over user-configured repo roots supporting 9 ecosystems (Rust `target`, Node `node_modules`/`.next`/`.turbo`/`.vite`, Python `.venv`/`__pycache__`, Swift `.build`, Gradle, Maven, Flutter/Dart, CMake, .NET) with true source-activity staleness filters (`> 30d`, `> 90d`), active-project protection (`< 7d`), and Trash or Direct Permanent Delete options.
- **Unified Software Discovery, Real Disk Sizing & Package Updates**:
  - **Windows**: Parallel discovery across 64/32-bit `HKLM`/`HKCU` Uninstall views and WinRT `PackageManager` (UWP/Store), mtime-aware real size caching, `Scoop`/`Chocolatey`/`Winget` badges, 1-click invalid entry cleanup, and on-demand **Winget** update check & single/batch 1-click upgrades.
  - **macOS**: Parallel discovery across `/Applications`, `~/Applications`, and `/System/Applications` with `Info.plist` parsing, Mac App Store receipt detection (integrated as an `App Store` filter pill), pure-Rust Mach-O architecture detection (`arm64` / `x64` / `Universal`) and `.icns` icon extraction, Homebrew Caskroom matching, and on-demand **Homebrew Cask** update check & 1-click upgrades.
- **Step-by-Step Uninstall Wizard & Deep Leftover Scanner**:
  - Detects and closes running target processes before uninstall (`Restart Manager` on Windows; `libproc` + `lsof` on macOS).
  - **Windows**: Tracks vendor uninstallers via **Job Object** and scans Registry, AppData, ProgramData, Shortcuts, App Paths, MuiCache, Explorer Context Menus, File Associations, Scheduled Tasks, UWP package data, and Windows Services (cleanly stopped & removed via SCM).
  - **macOS**: Runs `brew uninstall --cask` when managed by Homebrew and scans Bundle-ID matched `~/Library/*` and `/Library/*` leftovers (`Application Support`, `Caches`, `Preferences`, `Containers`, `Group Containers`, `Saved Application State`, `HTTPStorages`, `WebKit`, `Logs`, `Cookies`, `Application Scripts`, `LaunchAgents`, `LaunchDaemons`, `PrivilegedHelperTools`, and `/var/db/receipts`), cleanly unloading launchd jobs via `launchctl bootout` before deletion.
- **Safety Guardrails & In-App Backup Restore**: Hardcoded OS protection denylists (Windows system paths/hives; macOS SIP, `/System`, `com.apple.*`, and TCC user folder boundaries), confidence grading (`Safe` vs `Review`), automatic backups before removal (`.reg` on Windows; `.plist.json` with readable XML preview on macOS) with in-app preview & 1-click restore, Recycle Bin / Trash deletion by default, and Windows System Restore Point / `MoveFileExW` delete-on-reboot support.
- **Smart Drag-and-Drop, Force Removal & Install Tracker**: Drop `.exe`/`.msi` (Windows) or `.app`/`.dmg`/`.pkg` (macOS) installers/bundles to choose between **Force Removal** and **Track Install**. Windows offers driverless **ETW real-time kernel + hybrid snapshot** tracking inside `--elevated-worker`; macOS provides fast **Snapshot Diff** tracking across `/Applications` and Library trees with `.ubtrace.json` import/export.
- **System Tools (Startup / Login & Background Manager + Portable / Standalone Apps)**: Manage Windows Registry `Run`/`RunOnce`, Startup Folders, and Scheduled Tasks (`StartupApproved`-synced) or macOS User/Global `LaunchAgents` and System `LaunchDaemons` (`plutil -lint` + `launchctl`), alongside a custom folder library for portable Windows `.exe` tools or standalone macOS `.app` bundles.
- **Native Desktop Polish, Tray / Menu Bar Popover & Verified Self-Updater**: Frameless Mica/Acrylic window on Windows and native **Overlay TitleBar** on macOS, custom CSS-styled bilingual system tray / macOS Menu Bar popover (`tray-macos-template.png`), zero-UAC Windows Explorer `HKCU` context menu, and verified in-app self-updater (`WinHTTP` + PE verification on Windows; `ureq` + `scutil --proxy` + Mach-O/`Info.plist` verification + atomic `.app` swap on macOS) backed by `SHA256SUMS.txt`.
- **Privilege-Separated Architecture**: Main UI always stays non-elevated; privileged tasks route on demand to `--elevated-worker` over a PID- and token-verified Named Pipe (Windows UAC) or `0600` Unix Domain Socket + `LOCAL_PEERPID` handshake (macOS SecurityAgent prompt only for `/Library/*` or root-owned targets). Bilingual UI (English / Simplified Chinese) with pure neutral Light and Dark themes.

## AI Integration

Unbind ships a single-executable AI-first surface (`unbind <cmd> --json` and `unbind mcp` over stdio) sharing the same core engine as the desktop GUI:

### CLI (`--json`)

Every command supports `--json` (emitting a single `{"ok":true,"data":...}` or `{"ok":false,"error":{"code","message","hint"}}` envelope on stdout; exit `0` ok, `1` domain error, `2` usage) and `--profile <DIR>` / `UNBIND_PROFILE` for full profile isolation:

```bash
# Diagnostics, runtime snapshot, structured logs, and redacted offline debug bundle
unbind doctor --json
unbind status --json
unbind logs --lines 50 --json
unbind debug-bundle --out /tmp/unbind-diag.zip --json

# Read-only inventory, leftover scan, history, backups, and developer caches
unbind apps list --query vscode --json
unbind leftovers scan --target "/path/to/target" --json
unbind dev-cache scan --workspace-root "/path/to/projects" --skip-global --json
unbind history --lines 20 --json
unbind backups list --json

# Safe mutations: preview with --dry-run; destructive removal REQUIRES --confirm
unbind settings set --theme dark --dry-run --json
unbind uninstall --target "/path/to/fixture" --dry-run --json
unbind uninstall --target "/path/to/fixture" --confirm --json
```

### MCP Server (`unbind mcp`)

Print a ready-to-paste client configuration pointing at the current executable:

```bash
unbind mcp --print-config
```

**Antigravity (AGY)** (`~/.gemini/config/mcp_config.json`) & **Claude Code** (`.mcp.json`):

```json
{
  "mcpServers": {
    "unbind": {
      "command": "/Applications/Unbind.app/Contents/MacOS/unbind",
      "args": ["mcp"]
    }
  }
}
```

**Claude Code CLI**:

```bash
claude mcp add unbind -- /Applications/Unbind.app/Contents/MacOS/unbind mcp
```

**Codex** (`~/.codex/config.toml`):

```toml
[mcp_servers.unbind]
command = "/Applications/Unbind.app/Contents/MacOS/unbind"
args = ["mcp"]
```

*(On Windows, replace the command path with `C:\\path\\to\\unbind.exe`.)*

Exposed MCP tools include read-only diagnostics/inventory (`doctor`, `status`, `tail_logs`, `list_apps`, `scan_leftovers`, `list_history`, `list_backups`, `scan_dev_caches`), non-destructive operations (`create_debug_bundle`, `update_settings` with `dry_run`), and confirmation-gated destructive tools (`uninstall_target`, `clean_paths` -- both support `dry_run: true` and reject calls missing `confirm: true` with `CONFIRMATION_REQUIRED`).

## Architecture

```text
unbind/
├── assets/                          # Brand & GitHub social preview assets (1280x640)
├── scripts/
│   └── generate-macos-icons.mjs     # Reproducible macOS icon.icns & tray-macos-template.png generator
├── crates/unbind-core/              # Cross-platform engine (discovery, dev_cache, safety, uninstaller,
│                                    # unlocker, startup, portable_apps, tracker, winget, homebrew,
│                                    # shell_ext, updater, export, ipc)
├── src-tauri/                       # Tauri v2 host (tauri.conf.json + tauri.macos.conf.json),
│                                    # tray popover, Named Pipe / Unix Socket elevation, self-updater
├── src/                             # Minimalist neutral React 19 + TypeScript + Tailwind CSS v4 UI
├── .github/workflows/               # Dual-platform CI (Windows + macOS) & 3-job Release pipeline
├── CHANGELOG.md                     # Structured version history
├── DESIGN.md                        # Canonical UI design system & brand specification
└── AGENTS.md                        # Verification commands & project invariants
```

## Development & Build

### Prerequisites
- **Common**: Rust stable, Node.js 20+ (CI uses Node 24), `pnpm`
- **Windows**: Windows 10/11 (WebView2 built in) + Visual Studio Build Tools (MSVC + Windows SDK)
- **macOS**: macOS 13+ (Apple Silicon or Intel) + Xcode Command Line Tools

### macOS Commands

```bash
# Install frontend dependencies
pnpm install

# Run automated quality gates & tests
pnpm typecheck && pnpm test && pnpm build
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Regenerate macOS icons from src-tauri/icons/logo.svg (optional)
node scripts/generate-macos-icons.mjs

# Launch in development mode
pnpm tauri dev

# Build native .app bundle, ad-hoc sign/verify, and optionally package ULMO .dmg via hdiutil
pnpm tauri build --bundles app
codesign --force --deep --sign - target/release/bundle/macos/Unbind.app
codesign --verify --deep --strict target/release/bundle/macos/Unbind.app
# Optional DMG packaging from the verified signed .app:
# stage=$(mktemp -d) && cp -a target/release/bundle/macos/Unbind.app "$stage/" && ln -s /Applications "$stage/Applications" && hdiutil create -volname "Unbind" -srcfolder "$stage" -ov -format ULMO Unbind.dmg && rm -rf "$stage"
```

### Windows Commands

```powershell
# Install frontend dependencies
pnpm install

# Run automated quality gates & tests
pnpm typecheck && pnpm test && pnpm build
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Launch in development mode
pnpm tauri dev

# Build compact portable single-file release executable
pnpm tauri build --no-bundle
# Output: target/release/unbind.exe
```

## License

MIT
