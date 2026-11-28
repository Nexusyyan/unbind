#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Self-update helper mode: runs from a temporary copy of the binary, waits for the main
    // app and elevated worker to exit, atomically swaps the executable/bundle, and relaunches Unbind.
    // Must exit before touching Tauri, WebView2, or the single-instance lock.
    if args.iter().any(|a| a == "--apply-update") {
        let code = unbind_lib::self_update::run_apply_update_from_args(&args);
        std::process::exit(code);
    }

    // Dual-mode single-binary support: when spawned with `--elevated-worker`,
    // immediately enter the headless Named Pipe (Windows) or Unix Domain Socket (macOS)
    // worker loop without touching Tauri or the GUI single-instance lock.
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
        return;
    }

    // If the user explicitly launched the UI as Administrator on Windows, isolate WebView2
    // user data dir to prevent Windows 11 Administrator Protection EBWebView lockouts.
    #[cfg(windows)]
    if unbind_core::safety::is_process_elevated()
        && std::env::var("WEBVIEW2_USER_DATA_FOLDER").is_err()
    {
        let storage = unbind_core::portable::AppStorage::detect();
        let wv2_dir: PathBuf = storage.data_dir.join("WebView2Admin");
        let _ = std::fs::create_dir_all(&wv2_dir);
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", wv2_dir);
    }

    let initial_action = unbind_lib::parse_cli_action(&args);
    unbind_lib::run(initial_action);
}
