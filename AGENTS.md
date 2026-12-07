# Unbind -- Repository Agent Guide

Lightweight, cross-platform Windows & macOS software uninstaller, leftover scanner, Developer Cache Scanner, install tracker, and startup manager built with Rust, Tauri v2, and React.

## Stack & Layout

- **Stack**: Rust + Tauri v2 + React 19 + TypeScript + Tailwind CSS v4 + `pnpm` (single root Cargo Workspace)
- **Key paths**:
  - `crates/unbind-core/` -- Cross-platform core engine (`discovery` Win32/UWP + macOS `.app`/App Store/Mach-O/pure-Rust `.icns`, `dev_cache` global toolchain/IDE/AI caches + `kondo`-style workspace build artifacts, `uninstaller` deep leftover scanners + SCM/`launchctl`, `safety` Windows + macOS SIP/TCC denylist & `.reg`/`.plist.json` backups, `unlocker` Restart Manager/`libproc`+`lsof`, `startup` Registry/Tasks + macOS `LaunchAgents`/`LaunchDaemons`, `portable_apps`, `tracker` ETW + snapshots, `winget` & `homebrew` update engines, `shell_ext`, `updater` WinHTTP/`ureq`, `ipc` Named Pipe + Unix Domain Socket)
  - `src-tauri/` -- Tauri v2 desktop host (`tauri.conf.json` + `tauri.macos.conf.json`), single-instance CLI router, window bounds persistence, custom system tray / menu bar popover (`tray.rs`), Named Pipe (Windows) / Unix Domain Socket (macOS) elevation bridge, atomic self-updater (`self_update.rs`), dual-mode `--elevated-worker`
  - `src/` -- Minimalist neutral React + TypeScript UI (`src/i18n/locales/{en,zh-CN}.json`)
  - `scripts/generate-macos-icons.mjs` -- Reproducible macOS `icon.icns` & `tray-macos-template.png` generator using built-in `sips` + `iconutil`
  - `DESIGN.md` -- Canonical UI design system and brand specification (YAML frontmatter `preset: "custom"`, `pinned: true`)
  - `CHANGELOG.md` -- Structured version history
  - `.github/workflows/{ci,release}.yml` -- Dual-platform Windows + macOS CI (Node 24) and 3-job GitHub Release workflow (`build-windows`, `build-macos`, `publish-release` with unified `SHA256SUMS.txt`)

## Verification Commands

### macOS / Unix (bash/zsh)

```bash
# 1. Pure 7-bit ASCII source check & privacy/secret hygiene check
node -e 'const fs=require("node:fs"),p=require("node:path"),ex=new Set(["target","node_modules","dist",".git","release-artifacts","release-stage"]),ok=/\.(rs|ts|tsx|js|jsx|mjs|cjs|ps1|yml|yaml)$/i;(function w(d){for(const e of fs.readdirSync(d,{withFileTypes:true})){const f=p.join(d,e.name);if(e.isDirectory()){if(!ex.has(e.name))w(f)}else if(e.isFile()&&ok.test(e.name)&&fs.readFileSync(f).some(b=>b>127)){console.error("Non-ASCII:",f);process.exit(1)}}})(".");console.log("OK: pure 7-bit ASCII");'
node scripts/check-privacy.mjs

# 2. Frontend typecheck, unit tests, and production build
pnpm typecheck && pnpm test && pnpm build

# 3. Rust strict lint and full workspace tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 4. Native macOS Release bundle (.app), ad-hoc signature verification, and UDZO .dmg packaging
pnpm tauri build --bundles app
codesign --force --deep --sign - target/release/bundle/macos/Unbind.app
codesign --verify --deep --strict target/release/bundle/macos/Unbind.app
# Optional DMG (avoids Tauri bundle_dmg.sh Finder AppleScript timeout):
# stage=$(mktemp -d) && cp -a target/release/bundle/macos/Unbind.app "$stage/" && ln -s /Applications "$stage/Applications" && hdiutil create -volname "Unbind" -srcfolder "$stage" -ov -format UDZO Unbind.dmg && rm -rf "$stage"
```

### Windows (PowerShell)

```powershell
# 1. Pure 7-bit ASCII source check
Get-ChildItem -Recurse -File -Include *.rs,*.ts,*.tsx,*.mjs,*.ps1,*.yml | Where-Object { $_.FullName -notmatch '\\(target|node_modules|dist|\.git)\\' } | ForEach-Object { if ([System.IO.File]::ReadAllBytes($_.FullName) | Where-Object { $_ -gt 127 }) { throw "Non-ASCII: $($_.FullName)" } }

# 2. Frontend typecheck, unit tests, and production build
pnpm typecheck
pnpm test
pnpm build

# 3. Rust strict lint and full workspace tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 4. Standalone portable Release build
pnpm tauri build --no-bundle
```

## Project-Specific Constraints

- Keep all `*.rs`, `*.ts`, `*.tsx`, `*.mjs`, `*.ps1`, and `*.yml` files 100% pure 7-bit ASCII English; isolate Simplified Chinese UI strings exclusively in `src/i18n/locales/zh-CN.json`. Never commit hardcoded personal home paths or private credentials.
- Follow `DESIGN.md` strictly: pure neutral surfaces (`#FFFFFF` / `#F9F9FA` light, `#161618` / `#111113` dark), zero cool-blue accents, `strokeWidth={1.5}` Lucide icons, `.num-tabular` on all numeric fields, hover-reveal destructive buttons, custom monochrome `.ui-checkbox` controls, and clean macOS Overlay TitleBar (`pl-[78px]` traffic-light safe zone without left brand/version clutter or Win32 window controls).
- Keep UI non-elevated on both platforms (preserves Explorer drag-and-drop and avoids WebView2 elevated profile issues on Windows; avoids unnecessary admin prompts on macOS). Route privileged operations on demand through `--elevated-worker` over a PID- and token-verified Named Pipe (Windows UAC) or `0600` Unix Domain Socket + `LOCAL_PEERPID` handshake (macOS SecurityAgent, triggered only for `/Library/*` or root-owned items).
- Never allow `--elevated-worker` to initialize Tauri or single-instance locks (`main.rs` must short-circuit worker mode first for both `--pipe` and `--socket`).
- **macOS Bundle & TCC Safety**: Never write `portable.json` or app data inside `Unbind.app/Contents/MacOS/` (mutating the bundle breaks its code signature); macOS data always lives in `~/Library/Application Support/Unbind`. Discovery and leftover scans must never touch TCC-protected folders (`Desktop`, `Documents`, `Downloads`, `Pictures`, `Music`, `Movies`, `Library/Mail`, `Library/Messages`, `Library/Safari`, `Library/Calendars`) unless explicitly selected as a custom root or dropped by the user. Always ad-hoc sign (`codesign --force --deep --sign -`) and verify (`codesign --verify --deep --strict`) macOS release bundles before packaging.
- Close any running `unbind.exe` (Windows) or `Unbind.app` (macOS) before rebuilding release binaries.
