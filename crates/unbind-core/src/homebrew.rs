use crate::models::{
    CoreError, CoreResult, InstalledApp, WingetCheckResult, WingetUpdateInfo, WingetUpgradeResult,
};
use crate::process_util::run_command_with_timeout;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[cfg(not(windows))]
const BREW_WHICH_TIMEOUT: Duration = Duration::from_secs(5);
const BREW_VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const BREW_CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const BREW_UPGRADE_TIMEOUT: Duration = Duration::from_secs(300);

/// Resolve the `brew` binary across Apple Silicon (`/opt/homebrew/bin/brew`),
/// Intel macOS (`/usr/local/bin/brew`), or `PATH` (macOS GUI `.app` bundles do not
/// inherit interactive shell `PATH`).
pub fn find_brew_executable() -> Option<PathBuf> {
    for candidate in ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }

    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("/usr/bin/which");
        cmd.arg("brew");
        if let Ok(out) = run_command_with_timeout(&mut cmd, BREW_WHICH_TIMEOUT) {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    let p = PathBuf::from(s);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }

    None
}

/// Check whether Homebrew is installed and query outdated Cask applications on demand.
/// Never runs automatically on cold start.
pub fn check_homebrew_updates(installed_apps: &[InstalledApp]) -> WingetCheckResult {
    let Some(brew_bin) = find_brew_executable() else {
        return WingetCheckResult {
            available: false,
            winget_version: String::new(),
            updates: Vec::new(),
            error: Some("Homebrew CLI (brew) was not found on this Mac".to_string()),
        };
    };

    let brew_version = detect_brew_version(&brew_bin).unwrap_or_else(|| "Homebrew".to_string());

    let mut cmd = Command::new(&brew_bin);
    cmd.args(["outdated", "--cask", "--json=v2"])
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1");
    let output = match run_command_with_timeout(&mut cmd, BREW_CHECK_TIMEOUT) {
        Ok(o) => o,
        Err(e) => {
            return WingetCheckResult {
                available: true,
                winget_version: brew_version,
                updates: Vec::new(),
                error: Some(format!("Failed running brew outdated: {}", e)),
            };
        }
    };

    if !output.status.success() {
        let err_text = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return WingetCheckResult {
            available: true,
            winget_version: brew_version,
            updates: Vec::new(),
            error: Some(if err_text.is_empty() {
                "brew outdated exited with non-zero status".to_string()
            } else {
                err_text
            }),
        };
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut updates = parse_brew_outdated_json(&stdout);
    match_brew_updates_to_apps(&mut updates, installed_apps);

    WingetCheckResult {
        available: true,
        winget_version: brew_version,
        updates,
        error: None,
    }
}

fn detect_brew_version(brew_bin: &Path) -> Option<String> {
    let mut cmd = Command::new(brew_bin);
    cmd.arg("--version")
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1");
    let out = run_command_with_timeout(&mut cmd, BREW_VERSION_TIMEOUT).ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Parse `brew outdated --cask --json=v2` JSON output into unified `WingetUpdateInfo` records.
pub fn parse_brew_outdated_json(json_str: &str) -> Vec<WingetUpdateInfo> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return Vec::new();
    };
    let Some(casks) = val.get("casks").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut updates = Vec::with_capacity(casks.len());
    for entry in casks {
        let token = entry
            .get("name")
            .or_else(|| entry.get("token"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if token.is_empty() {
            continue;
        }

        let current_version = match entry.get("installed_versions") {
            Some(serde_json::Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            Some(serde_json::Value::String(s)) => s.trim().to_string(),
            _ => String::new(),
        };

        let available_version = entry
            .get("current_version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_string();

        if available_version.is_empty() {
            continue;
        }

        updates.push(WingetUpdateInfo {
            name: prettify_cask_token(token),
            package_id: token.to_string(),
            current_version,
            available_version,
            source: "homebrew".to_string(),
            matched_app_id: None,
        });
    }

    updates
}

/// Match discovered Homebrew Cask updates against Unbind's discovered `InstalledApp` list.
pub fn match_brew_updates_to_apps(updates: &mut [WingetUpdateInfo], apps: &[InstalledApp]) {
    for upd in updates.iter_mut() {
        let token_lower = upd.package_id.trim().to_ascii_lowercase();
        let token_norm = normalize_token(&token_lower);
        let mut best: Option<(i32, &InstalledApp)> = None;

        for app in apps {
            let mut score = 0;

            if !app.cask_token.trim().is_empty()
                && app.cask_token.trim().eq_ignore_ascii_case(&token_lower)
            {
                score += 150;
            } else {
                let app_norm = normalize_token(&app.name);
                let stem_norm = Path::new(&app.install_location)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(normalize_token)
                    .unwrap_or_default();

                if !token_norm.is_empty() && (app_norm == token_norm || stem_norm == token_norm) {
                    score += 100;
                } else if token_norm.len() >= 4
                    && !app_norm.is_empty()
                    && (app_norm.starts_with(&token_norm) || token_norm.starts_with(&app_norm))
                    && app_norm.len().min(token_norm.len()) >= 4
                {
                    score += 70;
                } else {
                    continue;
                }
            }

            if !upd.current_version.is_empty()
                && !app.version.is_empty()
                && (upd.current_version.contains(&app.version)
                    || app.version.contains(&upd.current_version))
            {
                score += 20;
            }

            if best.map(|(s, _)| score > s).unwrap_or(true) {
                best = Some((score, app));
            }
        }

        if let Some((score, matched_app)) = best {
            if score >= 70 {
                upd.matched_app_id = Some(matched_app.id.clone());
                upd.name = matched_app.name.clone();
            }
        }
    }
}

/// Upgrade a single Homebrew Cask via `brew upgrade --cask <package_id>`.
pub fn run_homebrew_upgrade(package_id: &str, app_name: &str) -> CoreResult<WingetUpgradeResult> {
    let clean_id = package_id.trim();
    if clean_id.is_empty()
        || clean_id.starts_with('-')
        || clean_id.contains("..")
        || !clean_id.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'@' | b'+' | b'.' | b'/')
        })
    {
        return Err(CoreError::InvalidInput(format!(
            "Invalid Homebrew Cask token: '{}'",
            package_id
        )));
    }

    let brew_bin = find_brew_executable().ok_or_else(|| {
        CoreError::NotFound("Homebrew CLI (brew) was not found on this Mac".to_string())
    })?;

    let mut cmd = Command::new(&brew_bin);
    cmd.args(["upgrade", "--cask", clean_id])
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1")
        .env("NONINTERACTIVE", "1");
    let output = run_command_with_timeout(&mut cmd, BREW_UPGRADE_TIMEOUT)?;

    let exit_code = output.status.code();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let success = output.status.success();

    let last_line = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or(if success {
            "Homebrew Cask upgrade completed successfully"
        } else {
            "Homebrew Cask upgrade exited with non-zero status"
        })
        .to_string();

    Ok(WingetUpgradeResult {
        package_id: clean_id.to_string(),
        app_name: app_name.to_string(),
        success,
        exit_code,
        message: last_line,
    })
}

fn prettify_cask_token(token: &str) -> String {
    token
        .split(['-', '_'])
        .filter(|p| !p.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_token(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AppKind, Arch, InstallScope, PackageManagerKind};

    fn dummy_mac_app(id: &str, name: &str, version: &str, cask_token: &str) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            publisher: String::new(),
            version: version.to_string(),
            install_date: String::new(),
            estimated_size_kb: 0,
            install_location: format!("/Applications/{}.app", name),
            uninstall_string: String::new(),
            quiet_uninstall_string: String::new(),
            display_icon: String::new(),
            url_info_about: String::new(),
            registry_key: String::new(),
            registry_hive: String::new(),
            registry_view: String::new(),
            product_code: String::new(),
            package_full_name: String::new(),
            package_family_name: String::new(),
            kind: AppKind::MacApp,
            scope: InstallScope::Machine,
            arch: Arch::Arm64,
            is_system_component: false,
            is_windows_update: false,
            is_valid_entry: true,
            has_uninstaller: true,
            tracked_trace_id: None,
            package_manager: if cask_token.is_empty() {
                PackageManagerKind::None
            } else {
                PackageManagerKind::Homebrew
            },
            size_measured: false,
            bundle_id: String::new(),
            cask_token: cask_token.to_string(),
        }
    }

    #[test]
    fn test_parse_and_match_brew_outdated_json() {
        let json = r#"{
            "formulae": [],
            "casks": [
                {
                    "name": "visual-studio-code",
                    "installed_versions": ["1.95.0"],
                    "current_version": "1.96.2"
                },
                {
                    "name": "raycast",
                    "installed_versions": "1.84.0",
                    "current_version": "1.86.1"
                },
                {
                    "name": "unmatched-tool",
                    "installed_versions": ["0.9.0"],
                    "current_version": "1.0.0"
                }
            ]
        }"#;

        let mut updates = parse_brew_outdated_json(json);
        assert_eq!(updates.len(), 3);
        assert_eq!(updates[0].package_id, "visual-studio-code");
        assert_eq!(updates[0].current_version, "1.95.0");
        assert_eq!(updates[0].available_version, "1.96.2");
        assert_eq!(updates[0].source, "homebrew");

        let apps = vec![
            dummy_mac_app(
                "macos:/Applications/Visual Studio Code.app",
                "Visual Studio Code",
                "1.95.0",
                "visual-studio-code",
            ),
            dummy_mac_app("macos:/Applications/Raycast.app", "Raycast", "1.84.0", ""),
        ];

        match_brew_updates_to_apps(&mut updates, &apps);
        assert_eq!(
            updates[0].matched_app_id.as_deref(),
            Some("macos:/Applications/Visual Studio Code.app")
        );
        assert_eq!(updates[0].name, "Visual Studio Code");
        assert_eq!(
            updates[1].matched_app_id.as_deref(),
            Some("macos:/Applications/Raycast.app")
        );
        assert_eq!(updates[2].matched_app_id, None);
    }

    #[test]
    fn test_run_homebrew_upgrade_rejects_bad_token() {
        assert!(run_homebrew_upgrade("--evil-flag", "Evil").is_err());
        assert!(run_homebrew_upgrade("foo;rm -rf /", "Evil").is_err());
        assert!(run_homebrew_upgrade("", "Empty").is_err());
    }
}
