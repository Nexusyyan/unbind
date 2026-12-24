#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::{
    filter::LevelFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer,
};
use unbind_core::agent::{
    AgentCore, AppResult, CleanPathsArgs, DebugBundleArgs, HistoryArgs, ListAppsArgs,
    MutationSource, ScanDevCacheArgs, ScanLeftoversArgs, TailLogsArgs, UninstallTargetArgs,
    UpdateSettingsArgs, APP_LOG_PREFIX, LOG_RETENTION_DAYS,
};
use unbind_core::portable::{AppStorage, PROFILE_ENV_VAR};

#[derive(Parser)]
#[command(
    name = "unbind",
    version,
    about = "Cross-platform desktop uninstaller, leftover scanner, and developer cache cleaner"
)]
struct Cli {
    /// Emit a single machine-readable JSON envelope on stdout.
    #[arg(long, global = true)]
    json: bool,
    /// Isolated profile/data directory (agents and tests must use this instead of live user data).
    #[arg(long, global = true, env = PROFILE_ENV_VAR)]
    profile: Option<PathBuf>,
    /// Legacy Explorer context-menu force-removal path (GUI mode).
    #[arg(long, hide = true)]
    force_remove: Option<String>,
    /// Legacy Explorer context-menu install-tracker path (GUI mode).
    #[arg(long, hide = true)]
    track_install: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run read-only self-diagnostics with remediation hints.
    Doctor,
    /// Return a read-only runtime state snapshot (redacted config, window/tray state, counts).
    Status,
    /// Tail daily structured JSONL logs.
    Logs(TailLogsArgs),
    /// Package redacted logs, config, doctor, and status into an offline diagnostic zip archive.
    DebugBundle(DebugBundleArgs),
    /// Inspect discovered installed applications.
    #[command(subcommand)]
    Apps(AppsCmd),
    /// Scan or clean application leftovers.
    #[command(subcommand)]
    Leftovers(LeftoversCmd),
    /// Scan developer caches and stale workspace build artifacts.
    #[command(subcommand)]
    DevCache(DevCacheCmd),
    /// Read operation history entries (operations.jsonl).
    History(HistoryArgs),
    /// Inspect registry / plist backup files.
    #[command(subcommand)]
    Backups(BackupsCmd),
    /// Update profile settings (supports --dry-run).
    #[command(subcommand)]
    Settings(SettingsCmd),
    /// Remove a target path or application leftovers (supports --dry-run; requires --confirm).
    Uninstall(UninstallTargetArgs),
    #[cfg(feature = "mcp")]
    /// Serve the Model Context Protocol (MCP) server on stdio (stdout reserved for JSON-RPC frames).
    Mcp {
        /// Print a ready-to-paste mcpServers JSON configuration snippet and exit.
        #[arg(long)]
        print_config: bool,
    },
}

#[derive(Subcommand)]
enum AppsCmd {
    /// List installed applications.
    List(ListAppsArgs),
}

#[derive(Subcommand)]
enum LeftoversCmd {
    /// Scan leftovers for an app ID/name or filesystem path (read-only).
    Scan(ScanLeftoversArgs),
    /// Delete explicit leftover filesystem paths (supports --dry-run; requires --confirm).
    Clean(CleanPathsArgs),
}

#[derive(Subcommand)]
enum DevCacheCmd {
    /// Scan global developer caches and workspace build artifacts (read-only).
    Scan(ScanDevCacheArgs),
}

#[derive(Subcommand)]
enum BackupsCmd {
    /// List saved backup files in the active profile.
    List,
}

#[derive(Subcommand)]
enum SettingsCmd {
    /// Update settings inside the active profile.
    Set(UpdateSettingsArgs),
}

/// Attach to parent console on Windows GUI subsystem ONLY for non-MCP CLI invocations
/// (never for `unbind mcp` stdio transport, `--elevated-worker`, `--apply-update`, or GUI launch).
#[cfg(windows)]
fn attach_parent_console_if_needed(args: &[String]) {
    let mut has_cli_subcommand = false;
    let mut is_mcp_stdio = false;
    let mut has_print_config = false;
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--profile" | "--force-remove" | "--track-install" => {
                i += 2;
                continue;
            }
            "--print-config" => {
                has_print_config = true;
            }
            "--help" | "-h" | "--version" | "-V" | "doctor" | "status" | "logs"
            | "debug-bundle" | "apps" | "leftovers" | "dev-cache" | "history" | "backups"
            | "settings" | "uninstall" => {
                has_cli_subcommand = true;
            }
            "mcp" => {
                is_mcp_stdio = true;
            }
            _ => {}
        }
        i += 1;
    }

    if is_mcp_stdio && !has_print_config {
        return;
    }
    if has_cli_subcommand || (is_mcp_stdio && has_print_config) {
        unsafe {
            let _ = windows::Win32::System::Console::AttachConsole(
                windows::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }
}

/// Initialize daily rolling JSONL logs (`<profile>/logs/app.jsonl.YYYY-MM-DD`, 14-day retention)
/// plus human-readable WARN+ output on stderr. Never writes anything to stdout.
fn init_logging(log_dir: &Path) -> WorkerGuard {
    let _ = std::fs::create_dir_all(log_dir);
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(APP_LOG_PREFIX)
        .max_log_files(LOG_RETENTION_DAYS)
        .build(log_dir)
        .unwrap_or_else(|_| tracing_appender::rolling::daily(log_dir, APP_LOG_PREFIX));

    let (file_writer, guard) = tracing_appender::non_blocking(appender);
    let file_filter =
        EnvFilter::try_from_env("UNBIND_LOG").unwrap_or_else(|_| EnvFilter::new("info"));

    let _ = tracing_subscriber::registry()
        .with(fmt::layer().json().with_writer(file_writer).with_filter(file_filter))
        .with(
            fmt::layer()
                .with_writer(std::io::stderr)
                .with_filter(LevelFilter::WARN),
        )
        .try_init();

    guard
}

fn emit(json_mode: bool, result: AppResult) -> ExitCode {
    match result {
        Ok(data) => {
            if json_mode {
                let out: Value = json!({ "ok": true, "data": data });
                println!("{}", serde_json::to_string(&out).unwrap_or_default());
            } else {
                println!("{}", serde_json::to_string_pretty(&data).unwrap_or_default());
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            if json_mode {
                println!("{}", err.to_json());
            } else {
                eprintln!("error [{}]: {}\nhint: {}", err.code, err.message, err.hint);
            }
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();

    // 1. Self-update helper mode: runs from a temporary copy of the binary, waits for the main
    // app and elevated worker to exit, atomically swaps the executable/bundle, and relaunches Unbind.
    // Must exit before touching Tauri, WebView2, clap, or single-instance locks.
    if args.iter().any(|a| a == "--apply-update") {
        let code = unbind_lib::self_update::run_apply_update_from_args(&args);
        return ExitCode::from(code.clamp(0, 255) as u8);
    }

    // 2. Dual-mode elevated worker: enter headless IPC loop immediately without touching Tauri.
    if args.iter().any(|a| a == "--elevated-worker") {
        let mut endpoint = String::new();
        let mut token = String::new();
        let mut parent_pid: u32 = 0;

        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--pipe" | "--socket" if i + 1 < args.len() => {
                    endpoint = args[i + 1].clone();
                    i += 2;
                }
                "--token" if i + 1 < args.len() => {
                    token = args[i + 1].clone();
                    i += 2;
                }
                "--parent-pid" if i + 1 < args.len() => {
                    parent_pid = args[i + 1].parse().unwrap_or(0);
                    i += 2;
                }
                _ => i += 1,
            }
        }

        if !endpoint.is_empty() && !token.is_empty() {
            let _ = unbind_core::ipc::run_elevated_worker(&endpoint, &token, parent_pid);
        }
        return ExitCode::SUCCESS;
    }

    #[cfg(windows)]
    attach_parent_console_if_needed(&args);

    let cli = Cli::parse();

    // 3. Headless CLI / MCP subcommands: dispatch BEFORE initializing Tauri, GUI windows,
    // tray icons, or single-instance locks.
    if let Some(cmd) = cli.cmd {
        #[cfg(feature = "mcp")]
        if let Cmd::Mcp { print_config: true } = cmd {
            let exe = std::env::current_exe().unwrap_or_default();
            let cfg = json!({
                "mcpServers": {
                    "unbind": {
                        "command": exe.display().to_string(),
                        "args": ["mcp"]
                    }
                }
            });
            println!("{}", serde_json::to_string_pretty(&cfg).unwrap_or_default());
            return ExitCode::SUCCESS;
        }

        let core = match AgentCore::open(cli.profile.as_deref()) {
            Ok(c) => Arc::new(c),
            Err(err) => return emit(cli.json, Err(err)),
        };
        let guard = init_logging(&core.log_dir());

        let code = match cmd {
            Cmd::Doctor => emit(cli.json, core.doctor()),
            Cmd::Status => emit(cli.json, core.status()),
            Cmd::Logs(req) => emit(cli.json, core.tail_logs(&req)),
            Cmd::DebugBundle(req) => emit(cli.json, core.debug_bundle(&req, MutationSource::Cli)),
            Cmd::Apps(AppsCmd::List(req)) => emit(cli.json, core.list_apps(&req)),
            Cmd::Leftovers(LeftoversCmd::Scan(req)) => emit(cli.json, core.scan_leftovers(&req)),
            Cmd::Leftovers(LeftoversCmd::Clean(req)) => {
                emit(cli.json, core.clean_paths(&req, MutationSource::Cli))
            }
            Cmd::DevCache(DevCacheCmd::Scan(req)) => emit(cli.json, core.scan_dev_caches(&req)),
            Cmd::History(req) => emit(cli.json, core.list_history(&req)),
            Cmd::Backups(BackupsCmd::List) => emit(cli.json, core.list_backups()),
            Cmd::Settings(SettingsCmd::Set(req)) => {
                emit(cli.json, core.update_settings(&req, MutationSource::Cli))
            }
            Cmd::Uninstall(req) => {
                emit(cli.json, core.uninstall_target(&req, MutationSource::Cli))
            }
            #[cfg(feature = "mcp")]
            Cmd::Mcp {
                print_config: false,
            } => {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        tracing::error!(error = %e, "failed to create tokio runtime for MCP");
                        drop(guard);
                        return ExitCode::from(1);
                    }
                };
                match rt.block_on(unbind_lib::mcp::serve(core)) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        tracing::error!(error = %e, "mcp server failed");
                        ExitCode::from(1)
                    }
                }
            }
            #[cfg(feature = "mcp")]
            Cmd::Mcp { print_config: true } => ExitCode::SUCCESS,
        };

        drop(guard);
        return code;
    }

    // 4. Desktop GUI mode: honor `--profile` / `UNBIND_PROFILE` isolation and initialize logging.
    let storage = match cli.profile.as_deref() {
        Some(dir) => match AppStorage::open_profile(dir) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("Failed opening profile {}: {}", dir.display(), err);
                return ExitCode::from(1);
            }
        },
        None => AppStorage::detect(),
    };
    let _guard = init_logging(&storage.logs_dir());

    // Isolate WebView2 user data dir on Windows when running under a custom `--profile` or elevated.
    #[cfg(windows)]
    if std::env::var("WEBVIEW2_USER_DATA_FOLDER").is_err() {
        if storage.custom_profile {
            let wv2_dir: PathBuf = storage.data_dir.join("WebView2");
            let _ = std::fs::create_dir_all(&wv2_dir);
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", wv2_dir);
        } else if unbind_core::safety::is_process_elevated() {
            let wv2_dir: PathBuf = storage.data_dir.join("WebView2Admin");
            let _ = std::fs::create_dir_all(&wv2_dir);
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", wv2_dir);
        }
    }

    let initial_action = cli
        .force_remove
        .filter(|p| !p.trim().is_empty())
        .map(|p| unbind_lib::CliAction {
            action: "forceRemove".to_string(),
            path: p.trim().to_string(),
        })
        .or_else(|| {
            cli.track_install
                .filter(|p| !p.trim().is_empty())
                .map(|p| unbind_lib::CliAction {
                    action: "trackInstall".to_string(),
                    path: p.trim().to_string(),
                })
        })
        .or_else(|| unbind_lib::parse_cli_action(&args));

    unbind_lib::run_with_storage(storage, initial_action);
    ExitCode::SUCCESS
}
