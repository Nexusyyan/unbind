pub mod agent;
pub mod baseline;
pub mod dev_cache;
pub mod discovery;
pub mod etw_tracker;
pub mod export;
pub mod homebrew;
pub mod ipc;
pub mod models;
pub mod portable;
pub mod portable_apps;
pub mod process_util;
pub mod safety;
pub mod shell_ext;
pub mod startup;
pub mod tracker;
pub mod uninstaller;
pub mod unlocker;
pub mod updater;
pub mod winget;

use crate::models::{PlatformCapabilities, PlatformKind};

/// Return the compile-time target platform identifier.
pub fn get_platform_kind() -> PlatformKind {
    #[cfg(windows)]
    {
        PlatformKind::Windows
    }
    #[cfg(target_os = "macos")]
    {
        PlatformKind::Macos
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        PlatformKind::Linux
    }
}

/// Return platform-specific capabilities used by the UI and host commands to adapt features.
pub fn get_platform_capabilities() -> PlatformCapabilities {
    #[cfg(windows)]
    {
        PlatformCapabilities {
            has_registry: true,
            has_restore_points: true,
            has_etw_tracker: true,
            has_shell_integration: true,
            has_portable_mode: true,
            has_separate_store_tab: true,
            package_manager_name: "winget".to_string(),
        }
    }
    #[cfg(target_os = "macos")]
    {
        PlatformCapabilities {
            has_registry: false,
            has_restore_points: false,
            has_etw_tracker: false,
            has_shell_integration: false,
            has_portable_mode: false,
            has_separate_store_tab: false,
            package_manager_name: "homebrew".to_string(),
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        PlatformCapabilities {
            has_registry: false,
            has_restore_points: false,
            has_etw_tracker: false,
            has_shell_integration: false,
            has_portable_mode: false,
            has_separate_store_tab: false,
            package_manager_name: String::new(),
        }
    }
}

/// Return the host CPU architecture identifier (e.g. "aarch64" or "x86_64").
pub fn get_host_arch() -> String {
    std::env::consts::ARCH.to_string()
}

/// Read a friendly operating system version string across Windows, macOS, and Linux.
#[cfg(windows)]
pub fn get_os_version_string() -> String {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let Ok(cv) = hklm.open_subkey_with_flags(
        "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion",
        KEY_READ,
    ) else {
        return "Windows".to_string();
    };

    let product: String = cv.get_value("ProductName").unwrap_or_else(|_| "Windows".into());
    let build: String = cv.get_value("CurrentBuildNumber").unwrap_or_default();
    let display_ver: String = cv.get_value("DisplayVersion").unwrap_or_default();
    let build_num: u32 = build.parse().unwrap_or(0);

    // Microsoft keeps "Windows 10" in ProductName even on Windows 11 (build >= 22000).
    let adjusted_product = if build_num >= 22000 && product.contains("Windows 10") {
        product.replace("Windows 10", "Windows 11")
    } else {
        product
    };

    if !display_ver.is_empty() && !build.is_empty() {
        format!("{} {} (Build {})", adjusted_product, display_ver, build)
    } else if !build.is_empty() {
        format!("{} (Build {})", adjusted_product, build)
    } else {
        adjusted_product
    }
}

/// Read a friendly macOS version string (e.g. "macOS 15.3.1 (Apple Silicon)").
#[cfg(target_os = "macos")]
pub fn get_os_version_string() -> String {
    let product_ver = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let machine = std::process::Command::new("/usr/bin/uname")
        .arg("-m")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| std::env::consts::ARCH.to_string());

    let arch_label = match machine.as_str() {
        "arm64" | "aarch64" => "Apple Silicon",
        "x86_64" => "Intel",
        other => other,
    };

    if !product_ver.is_empty() && !arch_label.is_empty() {
        format!("macOS {} ({})", product_ver, arch_label)
    } else if !product_ver.is_empty() {
        format!("macOS {}", product_ver)
    } else {
        "macOS".to_string()
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn get_os_version_string() -> String {
    format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
}

/// Backward-compatible alias that delegates to `get_os_version_string()`.
pub fn get_windows_version_string() -> String {
    get_os_version_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_platform_metadata() {
        let kind = get_platform_kind();
        let caps = get_platform_capabilities();
        let os_ver = get_os_version_string();
        assert!(!os_ver.is_empty());
        assert_eq!(get_windows_version_string(), os_ver);

        #[cfg(target_os = "macos")]
        {
            assert_eq!(kind, PlatformKind::Macos);
            assert!(!caps.has_registry);
            assert!(!caps.has_restore_points);
            assert!(!caps.has_etw_tracker);
            assert!(!caps.has_shell_integration);
            assert!(!caps.has_portable_mode);
            assert!(!caps.has_separate_store_tab);
            assert_eq!(caps.package_manager_name, "homebrew");
            assert!(os_ver.starts_with("macOS"));
        }

        #[cfg(windows)]
        {
            assert_eq!(kind, PlatformKind::Windows);
            assert!(caps.has_registry);
            assert!(caps.has_restore_points);
            assert!(caps.has_etw_tracker);
            assert!(caps.has_shell_integration);
            assert!(caps.has_portable_mode);
            assert!(caps.has_separate_store_tab);
            assert_eq!(caps.package_manager_name, "winget");
        }
    }
}
