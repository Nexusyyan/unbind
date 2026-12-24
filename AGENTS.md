# Unbind -- Repository Agent Guide

Lightweight, cross-platform Windows & macOS software uninstaller, leftover scanner, Developer Cache Scanner, install tracker, and startup manager built with Rust, Tauri v2, and React.

## Stack & Layout

- **Stack**: Rust + Tauri v2 + React 19 + TypeScript + Tailwind CSS v4 + `pnpm` (single root Cargo Workspace)
- **Key paths**:
  - `crates/unbind-core/` -- Cross-platform core engine (`agent` shared AI-first CLI/MCP core + redaction + debug-bundle, `discovery` Win32/UWP + macOS `.app`/App Store/Mach-O/pure-Rust `.icns`, `dev_cache` global toolchain/IDE/AI caches + `kondo`-style workspace build artifacts, `uninstaller` deep leftover scanners + SCM/`launchctl`, `safety` Windows + macOS SIP/TCC denylist & `.reg`/`.plist.json` backups, `unlocker` Restart Manager/`libproc`+`lsof`, `startup` Registry/Tasks + macOS `LaunchAgents`/`LaunchDaemons`, `portable_apps`, `tracker` ETW + snapshots, `winget` & `homebrew` timeout-guarded update engines, `shell_ext`, `updater` WinHTTP/`ureq` + tar/PE64/Mach-O/`codesign` verification, `ipc` Named Pipe + Unix Domain Socket)
  - `src-tauri/` -- Tauri v2 desktop host (`tauri.conf.json` + `tauri.macos.conf.json`), single-binary CLI/MCP dispatcher (`main.rs`, `mcp.rs`), profile-isolated single-instance lock, window bounds persistence, custom system tray / menu bar popover (`tray.rs`), Named Pipe / `0700`-enclosed Unix Domain Socket elevation bridge (`elevation.rs`), atomic self-updater (`self_update.rs`), dual-mode `--elevated-worker`, real-binary contract tests (`tests/cli_contract.rs`, `tests/mcp_contract.rs`)
  - `src/` -- Minimalist neutral React + TypeScript UI (`src/i18n/locales/{en,zh-CN}.json`)
  - `scripts/generate-macos-icons.mjs` -- Reproducible macOS `icon.icns` & `tray-macos-template.png` generator using built-in `sips` + `iconutil`
  - `scripts/check-privacy.mjs` -- Repository privacy and secret hygiene checker
  - `DESIGN.md` -- Canonical UI design system and brand specification (`@google/design.md` YAML frontmatter + 10-section spec)
  - `CHANGELOG.md` -- Structured version history
  - `.github/workflows/{ci,release}.yml` & `.github/dependabot.yml` -- Dual-platform Windows + macOS CI (Node 24), 3-job GitHub Release workflow (`ULMO` DMG + unified `SHA256SUMS.txt`), and monthly grouped Dependabot updates

## Agent Interfaces

- **Single Executable**: `unbind` serves the desktop GUI (no subcommand), headless CLI (`unbind <cmd> --json`), and official `rmcp` 3.17 stdio MCP server (`unbind mcp`). Headless subcommands dispatch before Tauri initialization so they never create windows, tray icons, or GUI locks.
- **CLI `--json`**: `unbind <command> --json` prints exactly one JSON envelope on stdout: `{"ok":true,"data":...}` or `{"ok":false,"error":{"code","message","hint"}}`; exit `0` ok, `1` domain error, `2` clap usage error.
  - Read-only: `doctor`, `status`, `logs --lines N`, `apps list`, `leftovers scan --target <ID_OR_PATH>`, `dev-cache scan`, `history --lines N`, `backups list`.
  - Non-destructive mutations: `settings set --theme ... [--dry-run]`, `debug-bundle --out <ZIP>`.
  - Destructive mutations (ALL support `--dry-run` and REQUIRE `--confirm`, returning `CONFIRMATION_REQUIRED` otherwise): `uninstall --target <ID_OR_PATH> [--dry-run] [--confirm] [--permanent]`, `leftovers clean --path <PATH>... [--dry-run] [--confirm] [--permanent]`.
- **MCP**: `unbind mcp` (stdio JSON-RPC, `serverInfo` = `unbind` + crate version, honest `readOnlyHint` / `destructiveHint` / `idempotentHint` annotations, `dry_run`, and mandatory `confirm: true` on `uninstall_target` / `clean_paths`). Print ready-to-paste client config with `unbind mcp --print-config`.
- **Logs**: Daily rolling JSONL under `<profile>/logs/app.jsonl.YYYY-MM-DD` (14-day retention, `UNBIND_LOG` env filter, WARN+ stderr-only, never stdout) with `target: "audit"` records on every mutation (alongside UI-compatible `operations.jsonl`).
- **Isolation**: ALWAYS pass `--profile <TEMP_DIR>` (or `UNBIND_PROFILE=<TEMP_DIR>`) when testing or operating via agents; never touch the user's live profile or uninstall real host applications.

## Verification Commands

### macOS / Unix (bash/zsh)

```bash
# 1. Pure 7-bit ASCII source check, privacy check, and DESIGN.md token lint
node -e 'const fs=require("node:fs"),p=require("node:path"),ex=new Set(["target","node_modules","dist",".git","release-artifacts","release-stage"]),ok=/\.(rs|ts|tsx|js|jsx|mjs|cjs|ps1|yml|yaml)$/i;(function w(d){for(const e of fs.readdirSync(d,{withFileTypes:true})){const f=p.join(d,e.name);if(e.isDirectory()){if(!ex.has(e.name))w(f)}else if(e.isFile()&&ok.test(e.name)&&fs.readFileSync(f).some(b=>b>127)){console.error("Non-ASCII:",f);process.exit(1)}}})(".");console.log("OK: pure 7-bit ASCII");'
node scripts/check-privacy.mjs
npx -p @google/design.md designmd lint DESIGN.md

# 2. Frontend typecheck, unit tests, and production build
pnpm typecheck && pnpm test && pnpm build

# 3. Rust strict lint and full workspace tests (incl. CLI & MCP real-binary contract tests)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 4. Isolated agent-interface smoke run (never touches real profile)
tmp_profile="$(mktemp -d)"
cargo run -q -p unbind -- --profile "$tmp_profile" --json doctor
cargo run -q -p unbind -- --profile "$tmp_profile" --json status
cargo run -q -p unbind -- mcp --print-config
rm -rf "$tmp_profile"

# 5. Native macOS Release bundle (.app), ad-hoc signature verification, and ULMO .dmg packaging
pnpm tauri build --bundles app
codesign --force --deep --sign - target/release/bundle/macos/Unbind.app
codesign --verify --deep --strict target/release/bundle/macos/Unbind.app
# Optional DMG (avoids Tauri bundle_dmg.sh Finder AppleScript timeout):
# stage=$(mktemp -d) && cp -a target/release/bundle/macos/Unbind.app "$stage/" && ln -s /Applications "$stage/Applications" && hdiutil create -volname "Unbind" -srcfolder "$stage" -ov -format ULMO Unbind.dmg && rm -rf "$stage"
```

### Windows (PowerShell)

```powershell
# 1. Pure 7-bit ASCII source check, privacy check, and DESIGN.md token lint
Get-ChildItem -Recurse -File -Include *.rs,*.ts,*.tsx,*.mjs,*.ps1,*.yml | Where-Object { $_.FullName -notmatch '\\(target|node_modules|dist|\.git)\\' } | ForEach-Object { if ([System.IO.File]::ReadAllBytes($_.FullName) | Where-Object { $_ -gt 127 }) { throw "Non-ASCII: $($_.FullName)" } }
node scripts/check-privacy.mjs
npx -p @google/design.md designmd lint DESIGN.md

# 2. Frontend typecheck, unit tests, and production build
pnpm typecheck
pnpm test
pnpm build

# 3. Rust strict lint and full workspace tests (incl. CLI & MCP contract tests)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 4. Standalone portable Release build
pnpm tauri build --no-bundle
```

## Project-Specific Constraints

- Keep all `*.rs`, `*.ts`, `*.tsx`, `*.mjs`, `*.ps1`, and `*.yml` files 100% pure 7-bit ASCII English; isolate Simplified Chinese UI strings exclusively in `src/i18n/locales/zh-CN.json`. Never commit hardcoded personal home paths or private credentials.
- Follow `DESIGN.md` strictly: pure neutral surfaces (`#FFFFFF` / `#F9F9FA` light, `#161618` / `#111113` dark), zero cool-blue accents, `strokeWidth={1.5}` Lucide icons, `.num-tabular` on all numeric fields, hover-reveal destructive buttons, custom monochrome `.ui-checkbox` controls, and clean macOS Overlay TitleBar (`pl-[78px]` traffic-light safe zone without left brand/version clutter or Win32 window controls).
- Keep UI non-elevated on both platforms (preserves Explorer drag-and-drop and avoids WebView2 elevated profile issues on Windows; avoids unnecessary admin prompts on macOS). Route privileged operations on demand through `--elevated-worker` over a PID- and token-verified Named Pipe (Windows UAC) or `0700`-enclosed `0600` Unix Domain Socket + `LOCAL_PEERPID` handshake (macOS SecurityAgent, triggered only for `/Library/*` or root-owned items).
- Never allow `--elevated-worker`, `--apply-update`, or headless CLI/MCP commands to initialize Tauri or global single-instance locks (`main.rs` short-circuits them first).
- **macOS Bundle & TCC Safety**: Never write `portable.json` or app data inside `Unbind.app/Contents/MacOS/` (mutating the bundle breaks its code signature); macOS data always lives in `~/Library/Application Support/Unbind` (or `--profile <DIR>` when isolated). Discovery and leftover scans must never touch TCC-protected folders (`Desktop`, `Documents`, `Downloads`, `Pictures`, `Music`, `Movies`, `Library/Mail`, `Library/Messages`, `Library/Safari`, `Library/Calendars`) unless explicitly selected as a custom root or dropped by the user. Always ad-hoc sign (`codesign --force --deep --sign -`) and verify (`codesign --verify --deep --strict`) macOS release bundles before packaging.
- Close any running `unbind.exe` (Windows) or `Unbind.app` (macOS) before rebuilding release binaries.
