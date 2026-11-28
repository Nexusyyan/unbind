use crate::discovery::macos::derive_publisher;
use crate::models::{CoreError, CoreResult, StartupItem, StartupSource};
use crate::portable::AppStorage;
use crate::safety::{delete_fs_item, export_plist_files_backup, is_protected_path, normalize_fs_path};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Discover third-party macOS LaunchAgents and LaunchDaemons across:
/// - `~/Library/LaunchAgents/*.plist`
/// - `/Library/LaunchAgents/*.plist`
/// - `/Library/LaunchDaemons/*.plist`
pub fn list_macos_startup_items() -> Vec<StartupItem> {
    let user_agents = std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join("Library").join("LaunchAgents"));
    let global_agents = PathBuf::from("/Library/LaunchAgents");
    let global_daemons = PathBuf::from("/Library/LaunchDaemons");

    let uid = unsafe { libc::geteuid() };
    let user_disabled = query_launchctl_disabled(&format!("gui/{}", uid));
    let sys_disabled = query_launchctl_disabled("system");

    list_macos_startup_items_in_dirs(
        user_agents.as_deref(),
        Some(&global_agents),
        Some(&global_daemons),
        &user_disabled,
        &sys_disabled,
    )
}

/// Testable implementation allowing injected launchd directories and disabled-override maps.
pub fn list_macos_startup_items_in_dirs(
    user_agents: Option<&Path>,
    global_agents: Option<&Path>,
    global_daemons: Option<&Path>,
    user_disabled: &HashMap<String, bool>,
    sys_disabled: &HashMap<String, bool>,
) -> Vec<StartupItem> {
    let mut items = Vec::new();

    if let Some(dir) = user_agents {
        scan_launchd_plist_dir(
            dir,
            StartupSource::MacLaunchAgentUser,
            false,
            user_disabled,
            &mut items,
        );
    }
    if let Some(dir) = global_agents {
        scan_launchd_plist_dir(
            dir,
            StartupSource::MacLaunchAgentGlobal,
            true,
            user_disabled,
            &mut items,
        );
    }
    if let Some(dir) = global_daemons {
        scan_launchd_plist_dir(
            dir,
            StartupSource::MacLaunchDaemon,
            true,
            sys_disabled,
            &mut items,
        );
    }

    items.sort_by_key(|a| a.name.to_lowercase());
    items
}

fn scan_launchd_plist_dir(
    dir: &Path,
    source: StartupSource,
    requires_elevation: bool,
    disabled_overrides: &HashMap<String, bool>,
    out: &mut Vec<StartupItem>,
) {
    if !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        if !lower.ends_with(".plist")
            || lower.starts_with("com.apple.")
            || lower.contains("com.unbind.desktop")
        {
            continue;
        }

        let Ok(plist::Value::Dictionary(dict)) = plist::Value::from_file(&path) else {
            continue;
        };

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(fname)
            .to_string();
        let label = dict
            .get("Label")
            .and_then(|v| v.as_string())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| stem.clone());

        let label_lower = label.to_ascii_lowercase();
        if label_lower.starts_with("com.apple.") || label_lower.contains("com.unbind.desktop") {
            continue;
        }

        let (executable_path, command) = extract_launchd_command(&dict);
        let is_valid_target = !executable_path.is_empty() && Path::new(&executable_path).exists();

        let plist_disabled = dict
            .get("Disabled")
            .and_then(|v| v.as_boolean())
            .unwrap_or(false);

        let enabled = match disabled_overrides.get(&label_lower) {
            Some(&is_disabled) => !is_disabled,
            None => !plist_disabled,
        };

        let publisher = derive_publisher("", &label);
        let location = normalize_fs_path(&path);
        let id = format!("startup:{:?}:{}", source, label);

        out.push(StartupItem {
            id,
            name: label,
            command,
            executable_path,
            publisher,
            source,
            location,
            enabled,
            is_valid_target,
            requires_elevation,
        });
    }
}

fn extract_launchd_command(dict: &plist::Dictionary) -> (String, String) {
    let mut parts: Vec<String> = Vec::new();
    if let Some(args) = dict.get("ProgramArguments").and_then(|v| v.as_array()) {
        for arg in args {
            if let Some(s) = arg.as_string() {
                parts.push(s.to_string());
            }
        }
    }
    let program = dict
        .get("Program")
        .and_then(|v| v.as_string())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let exe = program
        .clone()
        .or_else(|| parts.first().cloned())
        .unwrap_or_default();

    let command = if !parts.is_empty() {
        parts
            .iter()
            .map(|p| {
                if p.contains(' ') {
                    format!("\"{}\"", p)
                } else {
                    p.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        exe.clone()
    };

    (exe, command)
}

fn query_launchctl_disabled(domain: &str) -> HashMap<String, bool> {
    let Ok(out) = Command::new("/bin/launchctl")
        .args(["print-disabled", domain])
        .output()
    else {
        return HashMap::new();
    };
    if !out.status.success() {
        return HashMap::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_launchctl_disabled_output(&text)
}

/// Parse `launchctl print-disabled <domain>` output into `lowercase_label -> is_disabled`.
pub fn parse_launchctl_disabled_output(stdout: &str) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        let Some((lhs, rhs)) = line.split_once("=>") else {
            continue;
        };
        let label = lhs.trim().trim_matches('"').trim();
        if label.is_empty() {
            continue;
        }
        let val = rhs.trim().trim_end_matches(';').trim().to_ascii_lowercase();
        let is_disabled = match val.as_str() {
            "disabled" | "true" | "1" => true,
            "enabled" | "false" | "0" => false,
            _ => continue,
        };
        map.insert(label.to_ascii_lowercase(), is_disabled);
    }
    map
}

fn launchd_domain_for_item(item: &StartupItem) -> CoreResult<String> {
    match item.source {
        StartupSource::MacLaunchAgentUser => {
            let uid = unsafe { libc::geteuid() };
            Ok(format!("gui/{}", uid))
        }
        StartupSource::MacLaunchAgentGlobal | StartupSource::MacLaunchDaemon => {
            Ok("system".to_string())
        }
        other => Err(CoreError::InvalidInput(format!(
            "Unsupported macOS startup source: {:?}",
            other
        ))),
    }
}

/// Enable or disable a macOS LaunchAgent / LaunchDaemon via `plutil -lint` + `launchctl`.
pub fn set_macos_startup_enabled(item: &StartupItem, enabled: bool) -> CoreResult<()> {
    let plist_path = Path::new(&item.location);
    if is_protected_path(plist_path) {
        return Err(CoreError::SafetyBlocked(format!(
            "Protected launchd plist cannot be modified: {}",
            item.location
        )));
    }
    if !plist_path.is_file() {
        return Err(CoreError::NotFound(format!(
            "Launchd plist file not found: {}",
            item.location
        )));
    }

    let domain = launchd_domain_for_item(item)?;
    let label = read_plist_label(plist_path).unwrap_or_else(|| item.name.clone());
    let service_target = format!("{}/{}", domain, label);

    if enabled {
        // Validate plist syntax before enabling/bootstrapping.
        let lint = Command::new("/usr/bin/plutil")
            .args(["-lint", "--"])
            .arg(plist_path)
            .output()?;
        if !lint.status.success() {
            let err = String::from_utf8_lossy(&lint.stderr).trim().to_string();
            return Err(CoreError::InvalidInput(format!(
                "Invalid plist syntax for {}: {}",
                item.location, err
            )));
        }

        let en = Command::new("/bin/launchctl")
            .args(["enable", &service_target])
            .output()?;
        if !en.status.success() {
            return Err(map_launchctl_error(&en.stderr, &service_target));
        }

        let boot = Command::new("/bin/launchctl")
            .arg("bootstrap")
            .arg(&domain)
            .arg(plist_path)
            .output()?;
        if !boot.status.success() {
            let stderr = String::from_utf8_lossy(&boot.stderr);
            let lower = stderr.to_ascii_lowercase();
            // Exit 37 ("Operation already in progress") or "already loaded" / "service already loaded" is benign.
            if !lower.contains("already")
                && boot.status.code() != Some(37)
                && boot.status.code() != Some(5)
            {
                return Err(map_launchctl_error(&boot.stderr, &item.location));
            }
        }
    } else {
        let dis = Command::new("/bin/launchctl")
            .args(["disable", &service_target])
            .output()?;
        if !dis.status.success() {
            return Err(map_launchctl_error(&dis.stderr, &service_target));
        }

        let bootout = Command::new("/bin/launchctl")
            .arg("bootout")
            .arg(&domain)
            .arg(plist_path)
            .output()?;
        if !bootout.status.success() {
            let stderr = String::from_utf8_lossy(&bootout.stderr);
            let lower = stderr.to_ascii_lowercase();
            // Not currently running (exit 3 / "No such process" / "Could not find service") is fine.
            if !lower.contains("no such process")
                && !lower.contains("could not find")
                && bootout.status.code() != Some(3)
                && bootout.status.code() != Some(5)
            {
                return Err(map_launchctl_error(&bootout.stderr, &item.location));
            }
        }
    }

    Ok(())
}

/// Unload a macOS LaunchAgent / LaunchDaemon via `launchctl bootout`, back up its `.plist`,
/// and move the `.plist` file to Trash.
pub fn delete_macos_startup_item(item: &StartupItem) -> CoreResult<()> {
    let plist_path = Path::new(&item.location);
    if is_protected_path(plist_path) {
        return Err(CoreError::SafetyBlocked(format!(
            "Protected launchd plist cannot be deleted: {}",
            item.location
        )));
    }
    if !plist_path.exists() {
        return Ok(());
    }

    if let Ok(domain) = launchd_domain_for_item(item) {
        let label = read_plist_label(plist_path).unwrap_or_else(|| item.name.clone());
        let service_target = format!("{}/{}", domain, label);
        let _ = Command::new("/bin/launchctl")
            .args(["disable", &service_target])
            .output();
        let _ = Command::new("/bin/launchctl")
            .arg("bootout")
            .arg(&domain)
            .arg(plist_path)
            .output();
    }

    // Best-effort `.plist.json` backup before removing from disk.
    let backup_dir = AppStorage::detect().backups_dir();
    let _ = export_plist_files_backup(&[plist_path.to_path_buf()], &item.name, &backup_dir);

    delete_fs_item(plist_path, true, false)?;
    Ok(())
}

fn read_plist_label(plist_path: &Path) -> Option<String> {
    let plist::Value::Dictionary(dict) = plist::Value::from_file(plist_path).ok()? else {
        return None;
    };
    dict.get("Label")
        .and_then(|v| v.as_string())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn map_launchctl_error(stderr: &[u8], target: &str) -> CoreError {
    let msg = String::from_utf8_lossy(stderr).trim().to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("operation not permitted")
        || lower.contains("permission denied")
        || lower.contains("privileges")
        || lower.contains("must be root")
    {
        CoreError::ElevationRequired(format!(
            "Administrator privileges required for launchctl on {}",
            target
        ))
    } else if msg.is_empty() {
        CoreError::WinApi(format!("launchctl failed for {}", target))
    } else {
        CoreError::WinApi(format!("launchctl failed for {}: {}", target, msg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_parse_launchctl_disabled_output() {
        let sample = r#"
disabled services = {
    "com.example.updater" => disabled
    "com.example.sync" => enabled
    "com.legacy.agent" => true
    "com.legacy.active" => false
}
"#;
        let map = parse_launchctl_disabled_output(sample);
        assert_eq!(map.get("com.example.updater"), Some(&true));
        assert_eq!(map.get("com.example.sync"), Some(&false));
        assert_eq!(map.get("com.legacy.agent"), Some(&true));
        assert_eq!(map.get("com.legacy.active"), Some(&false));
    }

    #[test]
    fn test_list_macos_startup_items_in_sandbox_dirs() {
        let tmp = tempdir().unwrap();
        let user_dir = tmp.path().join("UserLaunchAgents");
        let sys_dir = tmp.path().join("SysLaunchDaemons");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&sys_dir).unwrap();

        let real_bin = tmp.path().join("demo-helper");
        fs::write(&real_bin, b"#!/bin/sh\n").unwrap();

        let agent_plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.acme.helper</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>--daemon</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>"#,
            real_bin.display()
        );
        fs::write(user_dir.join("com.acme.helper.plist"), agent_plist).unwrap();

        // Apple first-party plist must be filtered out.
        fs::write(
            user_dir.join("com.apple.system.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>Label</key><string>com.apple.system</string></dict></plist>"#,
        )
        .unwrap();

        let daemon_plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.acme.rootdaemon</string>
    <key>Program</key>
    <string>/nonexistent/bin/daemon</string>
</dict>
</plist>"#;
        fs::write(sys_dir.join("com.acme.rootdaemon.plist"), daemon_plist).unwrap();

        let mut user_disabled = HashMap::new();
        user_disabled.insert("com.acme.helper".to_string(), true);

        let items = list_macos_startup_items_in_dirs(
            Some(&user_dir),
            None,
            Some(&sys_dir),
            &user_disabled,
            &HashMap::new(),
        );
        assert_eq!(items.len(), 2);

        let helper = items.iter().find(|i| i.name == "com.acme.helper").unwrap();
        assert_eq!(helper.source, StartupSource::MacLaunchAgentUser);
        assert!(!helper.enabled);
        assert!(helper.is_valid_target);
        assert!(!helper.requires_elevation);

        let daemon = items
            .iter()
            .find(|i| i.name == "com.acme.rootdaemon")
            .unwrap();
        assert_eq!(daemon.source, StartupSource::MacLaunchDaemon);
        assert!(daemon.enabled);
        assert!(!daemon.is_valid_target);
        assert!(daemon.requires_elevation);
    }
}
