pub mod appx;
pub mod icon;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod size;
pub mod win32;

use crate::models::{CoreError, CoreResult, InstalledApp};
use crate::tracker::load_all_traces;
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

/// Discover installed applications for the current OS, enriched with Install Tracker metadata.
pub fn discover_all_apps(traces_dir: &Path) -> Vec<InstalledApp> {
    discover_all_apps_with_cache(traces_dir, None)
}

/// Discover all applications and immediately apply warm disk size cache when provided.
pub fn discover_all_apps_with_cache(
    traces_dir: &Path,
    size_cache_path: Option<&Path>,
) -> Vec<InstalledApp> {
    #[cfg(windows)]
    let mut apps = {
        let (mut win32_apps, appx_apps) =
            rayon::join(win32::discover_win32_apps, appx::discover_appx_apps);
        win32_apps.extend(appx_apps);
        win32_apps
    };
    #[cfg(target_os = "macos")]
    let mut apps = macos::discover_macos_apps();
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut apps: Vec<InstalledApp> = Vec::new();

    // Annotate apps that have matching saved Install Tracker traces.
    let traces = load_all_traces(traces_dir);
    if !traces.is_empty() {
        let trace_map: HashMap<String, String> = traces
            .into_iter()
            .map(|t| (t.app_name.to_lowercase(), t.id))
            .collect();
        for app in &mut apps {
            let lower = app.name.to_lowercase();
            if let Some(tid) = trace_map.get(&lower) {
                app.tracked_trace_id = Some(tid.clone());
            } else if let Some((_, tid)) = trace_map.iter().find(|(tname, _)| {
                tname.len() >= 4 && (lower.contains(tname.as_str()) || tname.contains(lower.as_str()))
            }) {
                app.tracked_trace_id = Some(tid.clone());
            }
        }
    }

    if let Some(cache_path) = size_cache_path {
        size::apply_cached_sizes(&mut apps, cache_path);
    }

    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// Open a folder or highlight a file / `.app` bundle in Explorer (Windows) or Finder (macOS).
pub fn open_in_explorer(path: &str) -> CoreResult<()> {
    let p = Path::new(path);
    if !p.exists() {
        return Err(CoreError::NotFound(format!("Path does not exist: {}", path)));
    }
    #[cfg(windows)]
    {
        if p.is_file() {
            Command::new("explorer.exe")
                .args(["/select,", path])
                .spawn()?;
        } else {
            Command::new("explorer.exe").arg(path).spawn()?;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let is_bundle = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("app"))
            .unwrap_or(false);
        if p.is_file() || is_bundle {
            Command::new("/usr/bin/open").args(["-R", path]).spawn()?;
        } else {
            Command::new("/usr/bin/open").arg(path).spawn()?;
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn()?;
    }
    Ok(())
}

/// Open Windows Registry Editor directly at the given registry key using the `LastKey` trick.
#[cfg(windows)]
pub fn open_in_regedit(full_reg_path: &str) -> CoreResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use winreg::enums::*;
    use winreg::RegKey;

    let Some((hive, subkey)) = crate::safety::split_registry_path(full_reg_path) else {
        return Err(CoreError::InvalidInput(format!(
            "Invalid registry key: {}",
            full_reg_path
        )));
    };
    let long_hive = crate::safety::hive_to_long_name(&hive);
    let last_key = format!("Computer\\{}\\{}", long_hive, subkey);

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok((regedit_key, _)) =
        hkcu.create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Applets\\Regedit")
    {
        let _ = regedit_key.set_value("LastKey", &last_key);
    }

    // Launch regedit (will prompt UAC if non-elevated; ShellExecute handles elevation smoothly).
    let exe: Vec<u16> = std::ffi::OsStr::new("regedit.exe")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let args: Vec<u16> = std::ffi::OsStr::new("-m")
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(exe.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn open_in_regedit(_full_reg_path: &str) -> CoreResult<()> {
    Err(CoreError::InvalidInput(
        "Windows Registry Editor is not supported on this platform".to_string(),
    ))
}

/// Validate and open an external http(s) URL in the default system browser.
pub fn open_url(url: &str) -> CoreResult<()> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '|' | ';' | '<' | '>' | '`' | '$' | '"' | '\'' | '\\')
        })
    {
        return Err(CoreError::InvalidInput(
            "URL contains forbidden control or shell characters".to_string(),
        ));
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|e| CoreError::InvalidInput(format!("Invalid URL: {}", e)))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(CoreError::InvalidInput(
            "Only standard http:// and https:// URLs without embedded credentials are allowed"
                .to_string(),
        ));
    }
    let canonical = parsed.as_str();
    #[cfg(windows)]
    {
        use std::mem::size_of;
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let wide: Vec<u16> = std::ffi::OsStr::new(canonical)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            lpVerb: w!("open"),
            lpFile: PCWSTR(wide.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe {
            ShellExecuteExW(&mut sei)
                .map_err(|e| CoreError::WinApi(format!("ShellExecuteExW failed: {}", e)))?;
        }
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open").arg(canonical).spawn()?;
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(canonical).spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use crate::models::AppKind;

    #[test]
    fn test_live_discovery_and_icon_extraction() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = discover_all_apps(tmp.path());
        assert!(!apps.is_empty(), "Expected at least one installed app on host");

        #[cfg(windows)]
        {
            let win32_count = apps.iter().filter(|a| a.kind != AppKind::StoreApp).count();
            assert!(win32_count > 0, "Expected Win32/MSI apps");
        }

        // Verify icon extraction works for at least one real app on the host.
        let cache = icon::IconCache::new();
        let extracted = apps
            .iter()
            .take(40)
            .filter_map(|a| cache.get_or_extract(a))
            .filter(|uri| uri.starts_with("data:image/"))
            .count();
        assert!(extracted > 0, "Expected at least one extracted app icon");
    }
}
