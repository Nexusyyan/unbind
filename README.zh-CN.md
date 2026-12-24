<p align="center">
  <img src="assets/social-preview.png" alt="Unbind - 轻量极简跨平台深度卸载与开发者缓存清理工具" width="100%" />
</p>

<h1 align="center">Unbind</h1>

<p align="center">
  <strong>干净解耦 Windows 与 macOS 软件，一键回收开发者磁盘缓存。</strong><br />
  基于 <strong>Rust</strong>、<strong>Tauri v2</strong> 与 <strong>React</strong> 打造的轻量、高速跨平台软件卸载器、残留扫描器、开发者缓存清理器、安装追踪器与启动项管理工具。
</p>

<p align="center">
  <a href="./README.md">English</a> | <strong>简体中文</strong>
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

## 下载使用

前往 **[GitHub Releases](https://github.com/Nexusyyan/unbind/releases/latest)** 获取由 GitHub Actions 自动从源码构建的 Windows / macOS 发行包（附带统一 `SHA256SUMS.txt` 校验）：

### Windows (`x86_64`)
- **绿色便携压缩包** (`unbind-v*-x86_64-windows-portable.zip`)：内含 `unbind.exe` 与 `portable.json`。解压到任意目录即可使用，所有配置、注册表备份、体积缓存、追踪记录与日志均保存在同目录 `./unbind-data` 中，零系统残留。
- **独立单文件版** (`unbind-v*-x86_64-windows.exe`)：开箱即用，默认将数据存于 `%LOCALAPPDATA%\Unbind`（随时可在设置页一键切换便携模式）。

### macOS（Apple Silicon / `aarch64`，macOS 13+）
- **磁盘镜像安装包** (`unbind-v*-aarch64-macos.dmg`)：打开后将 `Unbind.app` 拖入 `/Applications` 即可使用；配置与备份统一保存在 `~/Library/Application Support/Unbind`。
- **应用包压缩归档** (`unbind-v*-aarch64-macos.app.tar.gz`)：已 Ad-hoc 签名的 `Unbind.app` 归档，同时供应用内自更新器校验并原地升级使用。

> **macOS Gatekeeper 说明**：开源 macOS 发行包采用 Ad-hoc 本地签名（未经付费 Apple 公证）。若首次打开提示“已损坏”或“无法验证开发者”，拖入 `/Applications` 后在终端执行一次以下命令移除下载隔离属性即可：
> ```bash
> xattr -cr /Applications/Unbind.app
> ```

## 核心特性

- **跨平台开发者缓存清理器（Windows & macOS）**：侧边栏独立入口「开发者缓存」实时展示可回收空间，融合双模式并行扫描：
  - **全局工具链、IDE 与 AI 缓存**：零配置瞬时扫描并自动识别环境变量（`$CARGO_HOME`、`$GOPATH`、`$UV_CACHE_DIR`、`$GRADLE_USER_HOME`、`$HOMEBREW_CACHE` 等），覆盖 Apple/Xcode（`DerivedData`、`Archives`、`DeviceSupport`、`CoreSimulator`、CocoaPods、SwiftPM）、包管理器（Homebrew、Cargo、npm、pnpm、Yarn、Bun、uv、pip、Poetry、Go、Gradle、Maven、NuGet）、IDE 缓存（JetBrains、Android Studio、VS Code / Cursor 代码缓存，严格保护配置与扩展；Playwright 浏览器）及容器与 AI 模型（HuggingFace Hub、Ollama、OrbStack，对 Docker VM 磁盘提供安全的 `docker system prune -af` 一键复制命令），支持按项目/模型展开细粒度勾选。
  - **工作区项目构建产物**：借鉴 `kondo` 思路并行扫描自定义代码仓库目录，支持 9 大生态（Rust `target`、Node `node_modules`/`.next`/`.turbo`/`.vite`、Python `.venv`/`__pycache__`、Swift `.build`、Gradle、Maven、Flutter/Dart、CMake、.NET），基于源码与 `.git` 真实活跃时间提供陈旧度筛选（`> 30 天` / `> 90 天`）、活跃项目（`< 7 天`）防误删保护，并支持移入回收站/废纸篓或直接永久删除。
- **统一软件发现、真实体积测算与包管理更新**：
  - **Windows**：并行扫描 64/32 位 `HKLM`/`HKCU` 卸载项与 WinRT 微软商店应用 (UWP/MSIX)，后台 mtime 缓存测算真实体积，识别 `Scoop` / `Chocolatey` / `Winget` 来源，支持失效条目一键清理及按需 **Winget** 更新检测与单个/批量升级。
  - **macOS**：并行扫描 `/Applications`、`~/Applications` 与 `/System/Applications`，原生解析 `Info.plist`、Mac App Store 凭证（整合为「App Store」筛选胶囊）、纯 Rust 解析 Mach-O 架构（`arm64` / `x64` / `Universal`）与 `.icns` 图标，自动匹配 Homebrew Caskroom 并支持按需 **Homebrew Cask** 更新检测与一键升级。
- **分步卸载向导与深度残留扫描**：
  - 卸载前自动检测运行中进程与文件占用（Windows Restart Manager；macOS `libproc` + `lsof`）。
  - **Windows**：通过 **Job Object** 跟踪卸载进程树，深度扫描注册表、AppData、ProgramData、快捷方式、App Paths、MuiCache、右键菜单、文件关联、计划任务、UWP 包数据及 Windows 服务（经 SCM 规范停止与删除）。
  - **macOS**：对 Homebrew 托管应用调用 `brew uninstall --cask`，并基于 Bundle ID 深度扫描 `~/Library/*` 与 `/Library/*`（`Application Support`、`Caches`、`Preferences`、`Containers`、`Group Containers`、`Saved Application State`、`HTTPStorages`、`WebKit`、`Logs`、`Cookies`、`Application Scripts`、`LaunchAgents`、`LaunchDaemons`、`PrivilegedHelperTools` 与 `/var/db/receipts`），删前自动通过 `launchctl bootout` 卸载后台任务防止拉起。
- **多层安全护栏与应用内备份还原**：内置平台系统保护黑名单（Windows 系统目录/注册表；macOS SIP、`/System`、`com.apple.*` 及 TCC 隐私目录边界）、安全/复核置信度分级、删前自动备份（Windows UTF-16LE `.reg`；macOS `.plist.json` 并支持可读 XML 预览）与应用内一键还原、默认移入回收站/废纸篓，Windows 另支持系统还原点与重启后删除 (`MoveFileExW`)。
- **智能拖放、强制卸载与安装追踪器**：拖入 `.exe` / `.msi`（Windows）或 `.app` / `.dmg` / `.pkg`（macOS）可选择「强制卸载」或「追踪安装」。Windows 支持 `--elevated-worker` 托管的免驱 **ETW 实时内核级 + 快照混合追踪**；macOS 提供覆盖 `/Applications` 与资源库目录的**快照差分追踪**，均支持 `.ubtrace.json` 导入/导出。
- **系统工具（启动项 / 登录与后台项 + 便携/独立软件库）**：Windows 管理注册表 `Run`/`RunOnce`、启动文件夹与计划任务（同步 `StartupApproved`）；macOS 管理用户/全局 `LaunchAgents` 与系统 `LaunchDaemons`（`plutil -lint` + `launchctl`）；内置独立目录软件库，管理绿色便携 `.exe` 或自定义目录中的 `.app` 应用。
- **原生桌面外观、托盘/菜单栏弹层与校验自更新**：Windows 采用无边框 Mica/Acrylic 界面与 `WinHTTP` + PE 校验自更新；macOS 采用原生 **Overlay 透明标题栏**、原生菜单栏模板图标 (`tray-macos-template.png`) 左键弹层以及基于 `ureq` + `scutil --proxy` + Mach-O/`Info.plist` 校验与 `.app` 原子替换的应用内自更新（统一校验 `SHA256SUMS.txt`）。
- **权限分离架构**：主界面始终以普通用户运行；高权限操作按需交由 `--elevated-worker` 执行——Windows 经由双向校验的命名管道（单次会话一次 UAC），macOS 经由 `0600` Unix Domain Socket + `LOCAL_PEERPID` 校验（仅在操作 `/Library/*` 或 root 所属目标时按需弹窗）。内置中/英双语与纯中性浅色/深色主题。

## AI 集成（CLI 与 MCP）

Unbind 在同一可执行文件中内置了面向 AI 代理的完整机器接口（`unbind <cmd> --json` 与基于官方 `rmcp` 的 `unbind mcp` stdio 服务），与桌面界面共享同一核心引擎：

### CLI (`--json`)

所有子命令均支持 `--json`（stdout 仅输出单条 `{"ok":true,"data":...}` 或 `{"ok":false,"error":{"code","message","hint"}}` 信封；退出码 `0` 成功、`1` 业务错误、`2` 参数错误）及 `--profile <DIR>` / `UNBIND_PROFILE` 隔离环境：

```bash
# 自检诊断、运行态快照、按日轮转结构化日志与脱敏诊断包
unbind doctor --json
unbind status --json
unbind logs --lines 50 --json
unbind debug-bundle --out /tmp/unbind-diag.zip --json

# 只读软件清单、残留扫描、开发者缓存扫描、操作历史与备份列表
unbind apps list --query vscode --json
unbind leftovers scan --target "/path/to/target" --json
unbind dev-cache scan --workspace-root "/path/to/projects" --skip-global --json
unbind history --lines 20 --json
unbind backups list --json

# 安全变更：支持 --dry-run 预览；所有破坏性卸载/清理必须显式携带 --confirm
unbind settings set --theme dark --dry-run --json
unbind uninstall --target "/path/to/fixture" --dry-run --json
unbind uninstall --target "/path/to/fixture" --confirm --json
```

### MCP Server (`unbind mcp`)

一键输出指向当前可执行文件的 MCP 客户端配置片段：

```bash
unbind mcp --print-config
```

**Antigravity (AGY)**（`~/.gemini/config/mcp_config.json`）与 **Claude Code**（`.mcp.json`）：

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

**Claude Code CLI**：

```bash
claude mcp add unbind -- /Applications/Unbind.app/Contents/MacOS/unbind mcp
```

**Codex**（`~/.codex/config.toml`）：

```toml
[mcp_servers.unbind]
command = "/Applications/Unbind.app/Contents/MacOS/unbind"
args = ["mcp"]
```

*（Windows 下请将路径替换为 `C:\\path\\to\\unbind.exe`。）*

MCP 服务暴露只读诊断与发现工具（`doctor`、`status`、`tail_logs`、`list_apps`、`scan_leftovers`、`list_history`、`list_backups`、`scan_dev_caches`）、非破坏性工具（`create_debug_bundle`、支持 `dry_run` 的 `update_settings`），以及强制确认门禁的破坏性工具（`uninstall_target`、`clean_paths`——均支持 `dry_run: true`，未显式传入 `confirm: true` 时一律拒绝并返回 `CONFIRMATION_REQUIRED`）。

## 架构概览

```text
unbind/
├── assets/                          # 品牌与 GitHub 社交预览资产 (1280x640)
├── scripts/
│   └── generate-macos-icons.mjs     # 可复现 macOS icon.icns 与菜单栏模板图标生成脚本
├── crates/unbind-core/              # 跨平台核心引擎（发现、开发者缓存、安全与备份、卸载残留、
│                                    # 进程解锁、启动项、便携软件库、安装追踪、Winget/Homebrew、
│                                    # 右键集成、自更新、IPC）
├── src-tauri/                       # Tauri v2 桌面宿主（Windows/macOS 配置、托盘弹层、提权桥接、自更新）
├── src/                             # 纯中性极简 React 19 + TypeScript + Tailwind CSS v4 前端
├── .github/workflows/               # Windows + macOS 双平台 CI 与三阶段自动发布流水线
├── CHANGELOG.md                     # 版本更新日志
├── DESIGN.md                        # 视觉设计系统规范
└── AGENTS.md                        # 工程验证命令与约束说明
```

## 本地开发与构建

### macOS

```bash
# 安装前端依赖
pnpm install

# 运行类型检查、单元测试、前端构建与 Rust 严格门禁
pnpm typecheck && pnpm test && pnpm build
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 从 logo.svg 重新生成 macOS 图标与菜单栏模板图标（可选）
node scripts/generate-macos-icons.mjs

# 启动开发模式
pnpm tauri dev

# 构建原生 .app 应用包、完成 Ad-hoc 签名校验，并可按需使用 hdiutil 打包 ULMO .dmg
pnpm tauri build --bundles app
codesign --force --deep --sign - target/release/bundle/macos/Unbind.app
codesign --verify --deep --strict target/release/bundle/macos/Unbind.app
# 可选：从已签名的 .app 直接生成 .dmg（绕开无头环境 Finder AppleScript 超时）
# stage=$(mktemp -d) && cp -a target/release/bundle/macos/Unbind.app "$stage/" && ln -s /Applications "$stage/Applications" && hdiutil create -volname "Unbind" -srcfolder "$stage" -ov -format ULMO Unbind.dmg && rm -rf "$stage"
```

### Windows (PowerShell)

```powershell
# 安装前端依赖
pnpm install

# 运行类型检查、单元测试、前端构建与 Rust 严格门禁
pnpm typecheck && pnpm test && pnpm build
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 启动开发模式
pnpm tauri dev

# 构建便携单文件 Release 可执行程序
pnpm tauri build --no-bundle
# 产物位置: target/release/unbind.exe
```

## 开源协议

MIT
