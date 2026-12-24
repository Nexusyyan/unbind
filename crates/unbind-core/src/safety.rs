use crate::models::{
    BackupEntry, CapturedRegValueData, CoreError, CoreResult, LeftoverItem, LeftoverKind,
    RegistryBackupExportResult,
};
#[cfg(windows)]
use crate::models::{RegistryBackupIssue, RegistryBackupIssueKind, RegistryBackupItemStatus};
#[cfg(windows)]
use base64::Engine;
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use winreg::enums::*;
#[cfg(windows)]
use winreg::{RegKey, RegValue};

pub const MAX_REGISTRY_EXPORT_DEPTH: usize = 24;

/// Normalize a Windows filesystem path to lowercase trimmed backslashes without trailing slash
/// (except drive root like `c:\`).
#[cfg(windows)]
pub fn normalize_fs_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("\\\\?\\")
        .unwrap_or(trimmed)
        .to_lowercase();
    if stripped.len() > 3 && stripped.ends_with('\\') {
        stripped.trim_end_matches('\\').to_string()
    } else {
        stripped
    }
}

/// Normalize a Unix/macOS filesystem path preserving `/` separators and case,
/// expanding leading `~` when `$HOME` is set, collapsing redundant slashes,
/// and removing trailing `/` except for root `/`.
#[cfg(not(windows))]
pub fn normalize_fs_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let expanded = if trimmed == "~" {
        std::env::var("HOME")
            .ok()
            .filter(|h| !h.trim().is_empty())
            .unwrap_or_else(|| trimmed.to_string())
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        match std::env::var("HOME").ok().filter(|h| !h.trim().is_empty()) {
            Some(home) => format!("{}/{}", home.trim_end_matches('/'), rest),
            None => trimmed.to_string(),
        }
    } else {
        trimmed.to_string()
    };

    let mut collapsed = String::with_capacity(expanded.len());
    let mut prev_slash = false;
    for ch in expanded.chars() {
        if ch == '/' {
            if !prev_slash {
                collapsed.push('/');
                prev_slash = true;
            }
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }

    if collapsed.len() > 1 && collapsed.ends_with('/') {
        collapsed.trim_end_matches('/').to_string()
    } else {
        collapsed
    }
}

/// Returns true if deleting this filesystem path would risk breaking Windows or shared system state.
#[cfg(windows)]
pub fn is_protected_path(path: &Path) -> bool {
    let norm = normalize_fs_path(path);
    if norm.is_empty() {
        return true;
    }

    // Drive roots like "c:", "c:\", "d:\"
    if norm.len() <= 3 && norm.as_bytes().get(1) == Some(&b':') {
        return true;
    }

    // Never allow UNC roots or parent-traversal paths
    if norm.contains("\\..\\") || norm.ends_with("\\..") || norm.starts_with("\\\\") {
        return true;
    }

    let system_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .to_lowercase();
    let windir = std::env::var("SystemRoot")
        .unwrap_or_else(|_| format!("{}\\windows", system_drive))
        .to_lowercase();

    // Anything inside Windows / System32 / WinSxS / Boot / Recovery is protected.
    let protected_prefixes = [
        windir.clone(),
        format!("{}\\boot", system_drive),
        format!("{}\\recovery", system_drive),
        format!("{}\\system volume information", system_drive),
        format!("{}\\$recycle.bin", system_drive),
        format!("{}\\perflogs", system_drive),
        format!("{}\\windows.old", system_drive),
    ];
    for prefix in &protected_prefixes {
        if norm == *prefix || norm.starts_with(&format!("{}\\", prefix)) {
            return true;
        }
    }

    // Exact container directories that must NEVER be deleted themselves.
    let mut exact_protected: HashSet<String> = HashSet::new();
    for var in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PUBLIC",
        "TEMP",
        "TMP",
    ] {
        if let Ok(v) = std::env::var(var) {
            let n = normalize_fs_path(Path::new(&v));
            exact_protected.insert(n.clone());
            // Also protect shallow Microsoft / Windows vendor folders directly inside containers.
            exact_protected.insert(format!("{}\\microsoft", n));
            exact_protected.insert(format!("{}\\windows", n));
            exact_protected.insert(format!("{}\\common files", n));
            exact_protected.insert(format!("{}\\windowsapps", n));
            exact_protected.insert(format!("{}\\packages", n));
        }
    }

    if let Ok(profile) = std::env::var("USERPROFILE") {
        let p = normalize_fs_path(Path::new(&profile));
        for sub in [
            "appdata",
            "appdata\\local",
            "appdata\\locallow",
            "appdata\\roaming",
            "desktop",
            "documents",
            "downloads",
            "favorites",
            "links",
            "music",
            "pictures",
            "videos",
            "saved games",
            "appdata\\roaming\\microsoft\\windows\\start menu",
            "appdata\\roaming\\microsoft\\windows\\start menu\\programs",
            "appdata\\roaming\\microsoft\\windows\\start menu\\programs\\startup",
        ] {
            exact_protected.insert(format!("{}\\{}", p, sub));
        }
    }

    if let Ok(pd) = std::env::var("ProgramData") {
        let p = normalize_fs_path(Path::new(&pd));
        for sub in [
            "microsoft\\windows\\start menu",
            "microsoft\\windows\\start menu\\programs",
            "microsoft\\windows\\start menu\\programs\\startup",
            "package cache",
        ] {
            exact_protected.insert(format!("{}\\{}", p, sub));
        }
    }

    exact_protected.insert(format!("{}\\users", system_drive));
    exact_protected.insert(format!("{}\\program files", system_drive));
    exact_protected.insert(format!("{}\\program files (x86)", system_drive));
    exact_protected.insert(format!("{}\\programdata", system_drive));

    if exact_protected.contains(&norm) {
        return true;
    }

    // Protect critical shared OS subdirectories inside Program Files / ProgramData.
    let shared_protected_prefixes = [
        format!("{}\\program files\\windows defender", system_drive),
        format!("{}\\program files\\windows nt", system_drive),
        format!("{}\\program files\\windowsapps", system_drive),
        format!("{}\\program files\\common files\\microsoft shared", system_drive),
        format!("{}\\program files\\common files\\system", system_drive),
        format!("{}\\program files (x86)\\common files\\microsoft shared", system_drive),
        format!("{}\\program files (x86)\\common files\\system", system_drive),
        format!("{}\\programdata\\microsoft\\windows defender", system_drive),
    ];
    for prefix in &shared_protected_prefixes {
        if norm == *prefix || norm.starts_with(&format!("{}\\", prefix)) {
            return true;
        }
    }

    false
}

/// Returns true if deleting this filesystem path would risk breaking macOS SIP/TCC/OS state,
/// shared container directories, user data roots, or Unbind itself.
#[cfg(target_os = "macos")]
pub fn is_protected_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }

    // Reject any path traversal component before normalization.
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
        || trimmed == ".."
        || trimmed.contains("/../")
        || trimmed.ends_with("/..")
        || trimmed.starts_with("../")
    {
        return true;
    }

    let norm = normalize_fs_path(path);
    if norm.is_empty() || !norm.starts_with('/') || norm == "/" {
        return true;
    }

    // macOS APFS is case-insensitive by default; perform protection matching case-insensitively.
    let lower = norm.to_ascii_lowercase();

    // Never allow deleting Unbind's own identifier or running .app bundle.
    if lower.contains("com.unbind.desktop") {
        return true;
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            if let Some(name) = anc.file_name().and_then(|n| n.to_str()) {
                if name.to_ascii_lowercase().ends_with(".app") {
                    let app_lower = normalize_fs_path(anc).to_ascii_lowercase();
                    if !app_lower.is_empty()
                        && (lower == app_lower || lower.starts_with(&format!("{}/", app_lower)))
                    {
                        return true;
                    }
                    break;
                }
            }
        }
    }

    // Protected OS directory subtrees (exact or any descendant).
    // Allow explicit non-Apple third-party installer receipts at
    // `/var/db/receipts/<bundle>.{bom,plist}` and `/private/var/db/receipts/<bundle>.{bom,plist}`,
    // while keeping `/var/db`, `/private/var/db`, `/var/db/receipts`, and `com.apple.*` blocked.
    let is_third_party_pkg_receipt = ["/var/db/receipts/", "/private/var/db/receipts/"]
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
        .is_some_and(|leaf| {
            !leaf.is_empty()
                && !leaf.contains('/')
                && !leaf.starts_with("com.apple.")
                && (leaf.ends_with(".bom") || leaf.ends_with(".plist"))
        });

    let protected_prefixes = [
        "/system",
        "/usr",
        "/bin",
        "/sbin",
        "/private/var/db",
        "/var/db",
        "/private/etc",
        "/etc",
        "/dev",
        "/cores",
        "/library/apple",
    ];
    for prefix in &protected_prefixes {
        if (*prefix == "/private/var/db" || *prefix == "/var/db") && is_third_party_pkg_receipt {
            continue;
        }
        if lower == *prefix || lower.starts_with(&format!("{}/", prefix)) {
            return true;
        }
    }

    // Exact container roots that must never be deleted themselves.
    let exact_protected = [
        "/applications",
        "/applications/utilities",
        "/users",
        "/users/shared",
        "/library",
        "/volumes",
        "/private",
        "/private/var",
        "/private/tmp",
        "/var",
        "/tmp",
        "/opt",
        "/opt/homebrew",
    ];
    if exact_protected.contains(&lower.as_str()) {
        return true;
    }

    // Protect mounted volume roots directly under /Volumes/<VolumeName>.
    if let Some(rest) = lower.strip_prefix("/volumes/") {
        if !rest.contains('/') {
            return true;
        }
    }

    // Protect every /Users/<username> home directory root itself.
    if let Some(rest) = lower.strip_prefix("/users/") {
        if !rest.contains('/') {
            return true;
        }
    }

    // Protect all top-level /Library/* containers (Application Support, Caches, Preferences,
    // LaunchAgents, LaunchDaemons, PrivilegedHelperTools, Frameworks, Extensions, etc.).
    if let Some(rest) = lower.strip_prefix("/library/") {
        if !rest.contains('/') {
            return true;
        }
    }

    let home_lower = std::env::var("HOME")
        .ok()
        .map(|h| normalize_fs_path(Path::new(&h)).to_ascii_lowercase())
        .filter(|h| !h.is_empty() && h != "/");

    if let Some(ref home) = home_lower {
        if lower == *home {
            return true;
        }

        // Protect $HOME/Library and every direct top-level $HOME/Library/* container.
        let home_lib = format!("{}/library", home);
        if lower == home_lib {
            return true;
        }
        if let Some(rest) = lower.strip_prefix(&format!("{}/", home_lib)) {
            if !rest.contains('/') {
                return true;
            }
        }

        // Exact user home containers that must never be deleted themselves.
        for sub in [
            "applications",
            "desktop",
            "documents",
            "downloads",
            "pictures",
            "music",
            "movies",
            "public",
            ".config",
            ".cache",
            ".cargo",
            ".cargo/registry",
            ".cargo/git",
            ".npm",
            ".gradle",
            ".m2",
            ".ollama",
            ".bun",
            ".nuget",
            "library/preferences/byhost",
            "library/developer/xcode",
            "library/developer/coresimulator",
        ] {
            if lower == format!("{}/{}", home, sub) {
                return true;
            }
        }

        // Sensitive user subtrees protected recursively (exact or any child).
        for sub in [
            ".ssh",
            ".gnupg",
            "library/keychains",
            "library/mail",
            "library/messages",
            "library/safari",
            "library/calendars",
            "library/contacts",
            "library/application support/apple",
            "library/application support/unbind",
        ] {
            let prefix = format!("{}/{}", home, sub);
            if lower == prefix || lower.starts_with(&format!("{}/", prefix)) {
                return true;
            }
        }
    }

    // Protect Apple first-party com.apple.* entries, with an explicit exception for
    // Xcode's rebuildable developer cache at ~/Library/Caches/com.apple.dt.Xcode.
    let has_apple_bundle_segment = lower
        .split('/')
        .any(|seg| seg.starts_with("com.apple."));
    if has_apple_bundle_segment {
        let is_xcode_dev_cache = home_lower.as_ref().is_some_and(|home| {
            let xcode_cache = format!("{}/library/caches/com.apple.dt.xcode", home);
            lower == xcode_cache || lower.starts_with(&format!("{}/", xcode_cache))
        });
        if !is_xcode_dev_cache {
            return true;
        }
    }

    false
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn is_protected_path(path: &Path) -> bool {
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return true;
    }
    let norm = normalize_fs_path(path);
    if norm.is_empty() || !norm.starts_with('/') || norm == "/" {
        return true;
    }
    for prefix in ["/usr", "/bin", "/sbin", "/etc", "/dev", "/proc", "/sys", "/boot", "/lib"] {
        if norm == prefix || norm.starts_with(&format!("{}/", prefix)) {
            return true;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let h = normalize_fs_path(Path::new(&home));
        if norm == h {
            return true;
        }
    }
    false
}

/// Parse a full registry path like `HKLM\SOFTWARE\Vendor\App` into `(hive_abbrev, subkey)`.
pub fn split_registry_path(full_path: &str) -> Option<(String, String)> {
    let trimmed = full_path.trim().trim_matches('\\');
    let (hive_raw, subkey) = match trimmed.split_once('\\') {
        Some((h, s)) => (h, s),
        None => (trimmed, ""),
    };
    let hive = match hive_raw.to_uppercase().as_str() {
        "HKLM" | "HKEY_LOCAL_MACHINE" => "HKLM",
        "HKCU" | "HKEY_CURRENT_USER" => "HKCU",
        "HKCR" | "HKEY_CLASSES_ROOT" => "HKCR",
        "HKU" | "HKEY_USERS" => "HKU",
        _ => return None,
    };
    Some((hive.to_string(), subkey.trim_matches('\\').to_string()))
}

pub fn hive_to_long_name(hive: &str) -> &'static str {
    match hive.to_uppercase().as_str() {
        "HKLM" | "HKEY_LOCAL_MACHINE" => "HKEY_LOCAL_MACHINE",
        "HKCU" | "HKEY_CURRENT_USER" => "HKEY_CURRENT_USER",
        "HKCR" | "HKEY_CLASSES_ROOT" => "HKEY_CLASSES_ROOT",
        "HKU" | "HKEY_USERS" => "HKEY_USERS",
        _ => "HKEY_CURRENT_USER",
    }
}

#[cfg(windows)]
pub fn open_predef_hive(hive: &str) -> CoreResult<RegKey> {
    match hive.to_uppercase().as_str() {
        "HKLM" | "HKEY_LOCAL_MACHINE" => Ok(RegKey::predef(HKEY_LOCAL_MACHINE)),
        "HKCU" | "HKEY_CURRENT_USER" => Ok(RegKey::predef(HKEY_CURRENT_USER)),
        "HKCR" | "HKEY_CLASSES_ROOT" => Ok(RegKey::predef(HKEY_CLASSES_ROOT)),
        "HKU" | "HKEY_USERS" => Ok(RegKey::predef(HKEY_USERS)),
        other => Err(CoreError::InvalidInput(format!(
            "Unsupported registry hive: {}",
            other
        ))),
    }
}

/// Returns true if deleting the registry key itself would damage Windows or shared registries.
pub fn is_protected_registry_key(hive: &str, subkey: &str) -> bool {
    let sub = subkey.trim().trim_matches('\\').to_lowercase();
    if sub.is_empty() {
        return true;
    }

    let exact_protected = [
        "software",
        "software\\classes",
        "software\\classes\\*",
        "software\\classes\\allfilesystemobjects",
        "software\\classes\\appid",
        "software\\classes\\applications",
        "software\\classes\\activatableclasses",
        "software\\classes\\batfile",
        "software\\classes\\clsid",
        "software\\classes\\cmdfile",
        "software\\classes\\comfile",
        "software\\classes\\directory",
        "software\\classes\\drive",
        "software\\classes\\exefile",
        "software\\classes\\extensions",
        "software\\classes\\folder",
        "software\\classes\\installer",
        "software\\classes\\interface",
        "software\\classes\\lnkfile",
        "software\\classes\\local settings",
        "software\\classes\\mime",
        "software\\classes\\packagedcom",
        "software\\classes\\regfile",
        "software\\classes\\systemfileassociations",
        "software\\classes\\typelib",
        "software\\classes\\unknown",
        "software\\classes\\virtualstore",
        "software\\classes\\wow6432node",
        "software\\clients",
        "software\\clients\\mail",
        "software\\clients\\media",
        "software\\clients\\startmenuinternet",
        "software\\registeredapplications",
        "software\\microsoft",
        "software\\microsoft\\windows",
        "software\\microsoft\\windows\\currentversion",
        "software\\microsoft\\windows\\currentversion\\applicationassociationtoasts",
        "software\\microsoft\\windows\\currentversion\\uninstall",
        "software\\microsoft\\windows\\currentversion\\run",
        "software\\microsoft\\windows\\currentversion\\runonce",
        "software\\microsoft\\windows\\currentversion\\explorer",
        "software\\microsoft\\windows\\currentversion\\explorer\\fileexts",
        "software\\microsoft\\windows\\currentversion\\app paths",
        "software\\microsoft\\windows nt",
        "software\\microsoft\\windows nt\\currentversion",
        "software\\wow6432node",
        "software\\wow6432node\\registeredapplications",
        "software\\wow6432node\\microsoft",
        "software\\wow6432node\\microsoft\\windows",
        "software\\wow6432node\\microsoft\\windows\\currentversion",
        "software\\wow6432node\\microsoft\\windows\\currentversion\\uninstall",
        "software\\wow6432node\\microsoft\\windows\\currentversion\\run",
        "software\\policies",
        "system",
        "system\\currentcontrolset",
        "system\\currentcontrolset\\control",
        "system\\currentcontrolset\\services",
        "hardware",
        "sam",
        "security",
        "bcd00000000",
        "environment",
        "control panel",
    ];
    if exact_protected.contains(&sub.as_str()) {
        return true;
    }

    // Protect direct file extension keys under Software\Classes\.<ext> and their shared
    // OpenWithProgids / OpenWithList containers (only individual values or per-app subkeys
    // beneath them should ever be removed).
    if let Some(rest) = sub.strip_prefix("software\\classes\\.") {
        if !rest.contains('\\')
            || rest
                .split_once('\\')
                .map(|(_, tail)| tail == "openwithprogids" || tail == "openwithlist")
                .unwrap_or(false)
        {
            return true;
        }
    }

    // Protect Explorer\FileExts\.<ext> itself and its shared OpenWithProgids / OpenWithList
    // containers (deleting UserChoice / UserChoiceLatest subkeys or individual values is permitted).
    if let Some(rest) =
        sub.strip_prefix("software\\microsoft\\windows\\currentversion\\explorer\\fileexts\\")
    {
        if !rest.contains('\\')
            || rest
                .split_once('\\')
                .map(|(_, tail)| tail == "openwithprogids" || tail == "openwithlist")
                .unwrap_or(false)
        {
            return true;
        }
    }

    // Protect Shell\Associations\UrlAssociations and each protocol parent key (only UserChoice /
    // UserChoiceLatest subkeys beneath a protocol may be removed).
    if sub == "software\\microsoft\\windows\\shell\\associations"
        || sub == "software\\microsoft\\windows\\shell\\associations\\urlassociations"
    {
        return true;
    }
    if let Some(rest) =
        sub.strip_prefix("software\\microsoft\\windows\\shell\\associations\\urlassociations\\")
    {
        if !rest.contains('\\') {
            return true;
        }
    }

    // Never allow deleting top-level SAM/SECURITY/HARDWARE/BCD trees.
    if hive.eq_ignore_ascii_case("HKLM")
        && (sub.starts_with("sam\\")
            || sub.starts_with("security\\")
            || sub.starts_with("hardware\\")
            || sub.starts_with("bcd00000000\\")
            || sub.starts_with("system\\currentcontrolset\\control\\"))
    {
        return true;
    }

    // Protect direct HKCR root file-system classes like `*`, `Directory`, `Folder`, `Drive`, `exefile`.
    if hive.eq_ignore_ascii_case("HKCR") {
        let first = sub.split('\\').next().unwrap_or("");
        if matches!(
            first,
            "*" | "directory" | "folder" | "drive" | "exefile" | "lnkfile" | "batfile" | "cmdfile" | "clsid" | "interface" | "typelib" | "applications"
        ) && !sub.contains('\\')
        {
            return true;
        }
    }

    false
}

/// Generic tokens that must never be used alone as heuristic matching anchors.
pub fn is_generic_token(token: &str) -> bool {
    let t = token.trim().to_lowercase();
    if t.len() < 3 {
        return true;
    }
    matches!(
        t.as_str(),
        "app"
            | "apps"
            | "application"
            | "applications"
            | "bin"
            | "client"
            | "cloud"
            | "co"
            | "com"
            | "common"
            | "company"
            | "core"
            | "corp"
            | "corporation"
            | "data"
            | "desktop"
            | "dev"
            | "driver"
            | "drivers"
            | "edition"
            | "engine"
            | "file"
            | "files"
            | "free"
            | "game"
            | "games"
            | "gmbh"
            | "google"
            | "group"
            | "helper"
            | "home"
            | "inc"
            | "install"
            | "installer"
            | "intel"
            | "international"
            | "java"
            | "kit"
            | "labs"
            | "launcher"
            | "lib"
            | "lite"
            | "llc"
            | "local"
            | "ltd"
            | "manager"
            | "media"
            | "microsoft"
            | "net"
            | "network"
            | "nvidia"
            | "amd"
            | "office"
            | "online"
            | "open"
            | "org"
            | "pack"
            | "package"
            | "player"
            | "plugin"
            | "plugins"
            | "plus"
            | "portable"
            | "pro"
            | "product"
            | "program"
            | "programs"
            | "project"
            | "public"
            | "reader"
            | "redist"
            | "redistributable"
            | "release"
            | "runtime"
            | "sdk"
            | "security"
            | "server"
            | "service"
            | "services"
            | "setup"
            | "shared"
            | "software"
            | "standard"
            | "studio"
            | "support"
            | "sync"
            | "sys"
            | "system"
            | "tech"
            | "technologies"
            | "technology"
            | "temp"
            | "test"
            | "the"
            | "tool"
            | "tools"
            | "ultimate"
            | "uninstall"
            | "uninstaller"
            | "update"
            | "updater"
            | "user"
            | "users"
            | "util"
            | "utilities"
            | "utility"
            | "version"
            | "viewer"
            | "web"
            | "win"
            | "win32"
            | "win64"
            | "windows"
            | "x64"
            | "x86"
            | "adobe"
            | "apple"
            | "oracle"
            | "mozilla"
            | "jetbrains"
            | "valve"
            | "steam"
            | "tencent"
            | "alibaba"
            | "baidu"
            | "huawei"
    )
}

/// Sanitize an application name for backup filenames.
pub fn sanitize_filename(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

/// Structured macOS `.plist.json` backup entry capturing raw bytes (lossless for binary plists)
/// along with a human-readable XML preview.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlistBackupRecord {
    pub original_path: String,
    pub kind: String,
    pub content_base64: String,
    #[serde(default)]
    pub xml_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlistBackupBundle {
    pub format_version: u32,
    pub app_name: String,
    pub created_at: String,
    pub entries: Vec<PlistBackupRecord>,
}

#[cfg(target_os = "macos")]
const MAX_PLIST_BACKUP_FILE_BYTES: usize = 16 * 1024 * 1024;

fn is_reg_backup_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("reg"))
        == Some(true)
}

fn is_plist_backup_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.to_ascii_lowercase().ends_with(".plist.json"))
        == Some(true)
}

fn is_supported_backup_file(path: &Path) -> bool {
    is_reg_backup_file(path) || is_plist_backup_file(path)
}

/// Export macOS `.plist` leftover items (Preferences, LaunchAgents, LaunchDaemons)
/// into a structured `.plist.json` backup bundle before deletion.
#[cfg(target_os = "macos")]
pub fn export_plist_backup(
    items: &[LeftoverItem],
    app_name: &str,
    backup_dir: &Path,
) -> CoreResult<Option<PathBuf>> {
    let mut targets: Vec<(PathBuf, &str)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for item in items {
        let kind_label = match item.kind {
            LeftoverKind::PreferencePlist => Some("preferencePlist"),
            LeftoverKind::LaunchAgent => Some("launchAgent"),
            LeftoverKind::LaunchDaemon => Some("launchDaemon"),
            LeftoverKind::File
                if item.path.to_ascii_lowercase().ends_with(".plist") =>
            {
                Some("plistFile")
            }
            _ => None,
        };
        let Some(kind_str) = kind_label else {
            continue;
        };
        let p = PathBuf::from(&item.path);
        let key = normalize_fs_path(&p).to_ascii_lowercase();
        if seen.insert(key) {
            targets.push((p, kind_str));
        }
    }

    export_plist_pairs_backup(&targets, app_name, backup_dir)
}

/// Export an arbitrary list of `.plist` file paths (e.g. a LaunchAgent/LaunchDaemon plist
/// being removed from Startup Manager) into a `.plist.json` backup file.
#[cfg(target_os = "macos")]
pub fn export_plist_files_backup(
    paths: &[PathBuf],
    app_name: &str,
    backup_dir: &Path,
) -> CoreResult<Option<PathBuf>> {
    let pairs: Vec<(PathBuf, &str)> = paths
        .iter()
        .map(|p| {
            let lower = p.to_string_lossy().to_ascii_lowercase();
            let kind = if lower.contains("/launchdaemons/") {
                "launchDaemon"
            } else if lower.contains("/launchagents/") {
                "launchAgent"
            } else {
                "preferencePlist"
            };
            (p.clone(), kind)
        })
        .collect();
    export_plist_pairs_backup(&pairs, app_name, backup_dir)
}

#[cfg(target_os = "macos")]
fn export_plist_pairs_backup(
    targets: &[(PathBuf, &str)],
    app_name: &str,
    backup_dir: &Path,
) -> CoreResult<Option<PathBuf>> {
    use base64::Engine as _;

    if targets.is_empty() {
        return Ok(None);
    }

    let mut records = Vec::new();
    for (path, kind) in targets {
        if !path.is_file() {
            continue;
        }
        let Ok(raw) = fs::read(path) else {
            continue;
        };
        if raw.len() > MAX_PLIST_BACKUP_FILE_BYTES {
            continue;
        }

        let content_base64 = base64::engine::general_purpose::STANDARD.encode(&raw);
        let xml_preview = render_plist_xml_preview(&raw);
        records.push(PlistBackupRecord {
            original_path: normalize_fs_path(path),
            kind: (*kind).to_string(),
            content_base64,
            xml_preview,
        });
    }

    if records.is_empty() {
        return Ok(None);
    }

    fs::create_dir_all(backup_dir)?;
    let stamp = Local::now().format("%Y%m%d_%H%M%S");
    let safe_name = sanitize_filename(app_name);
    let filename = format!("{}_{}.plist.json", stamp, safe_name);
    let out_path = backup_dir.join(filename);

    let bundle = PlistBackupBundle {
        format_version: 1,
        app_name: app_name.to_string(),
        created_at: Utc::now().to_rfc3339(),
        entries: records,
    };
    let json = serde_json::to_string_pretty(&bundle)?;
    fs::write(&out_path, json)?;
    Ok(Some(out_path))
}

#[cfg(target_os = "macos")]
fn render_plist_xml_preview(raw: &[u8]) -> String {
    let cursor = std::io::Cursor::new(raw);
    if let Ok(value) = plist::Value::from_reader(cursor) {
        let mut buf = Vec::new();
        if value.to_writer_xml(&mut buf).is_ok() {
            return String::from_utf8_lossy(&buf).to_string();
        }
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        return text.to_string();
    }
    format!("<binary data: {} bytes>", raw.len())
}

#[cfg(not(target_os = "macos"))]
pub fn export_plist_backup(
    _items: &[LeftoverItem],
    _app_name: &str,
    _backup_dir: &Path,
) -> CoreResult<Option<PathBuf>> {
    Ok(None)
}

#[cfg(not(target_os = "macos"))]
pub fn export_plist_files_backup(
    _paths: &[PathBuf],
    _app_name: &str,
    _backup_dir: &Path,
) -> CoreResult<Option<PathBuf>> {
    Ok(None)
}

#[cfg(windows)]
pub trait RegistryExportKey {
    fn enum_values(&self) -> Vec<std::io::Result<(String, RegValue<'_>)>>;
    fn enum_subkey_names(&self) -> Vec<std::io::Result<String>>;
    fn open_subkey(&self, name: &str) -> std::io::Result<Box<dyn RegistryExportKey>>;
    fn get_raw_value(&self, name: &str) -> std::io::Result<RegValue<'_>>;
}

#[cfg(windows)]
pub trait RegistryExportReader {
    fn open_root_key(&self, hive: &str, subkey: &str) -> std::io::Result<Box<dyn RegistryExportKey>>;
}

#[cfg(windows)]
struct WinRegExportKey {
    key: RegKey,
    view_flag: u32,
}

#[cfg(windows)]
impl RegistryExportKey for WinRegExportKey {
    fn enum_values(&self) -> Vec<std::io::Result<(String, RegValue<'_>)>> {
        self.key.enum_values().collect()
    }

    fn enum_subkey_names(&self) -> Vec<std::io::Result<String>> {
        self.key.enum_keys().collect()
    }

    fn open_subkey(&self, name: &str) -> std::io::Result<Box<dyn RegistryExportKey>> {
        let child = self
            .key
            .open_subkey_with_flags(name, KEY_READ | self.view_flag)?;
        Ok(Box::new(WinRegExportKey {
            key: child,
            view_flag: self.view_flag,
        }))
    }

    fn get_raw_value(&self, name: &str) -> std::io::Result<RegValue<'_>> {
        self.key.get_raw_value(name)
    }
}

#[cfg(windows)]
pub struct WinRegExportReader;

#[cfg(windows)]
impl RegistryExportReader for WinRegExportReader {
    fn open_root_key(&self, hive: &str, subkey: &str) -> std::io::Result<Box<dyn RegistryExportKey>> {
        let root = open_predef_hive(hive).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, e.to_string())
        })?;
        match root.open_subkey_with_flags(subkey, KEY_READ | KEY_WOW64_64KEY) {
            Ok(key) => Ok(Box::new(WinRegExportKey {
                key,
                view_flag: KEY_WOW64_64KEY,
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = root.open_subkey_with_flags(subkey, KEY_READ | KEY_WOW64_32KEY)?;
                Ok(Box::new(WinRegExportKey {
                    key,
                    view_flag: KEY_WOW64_32KEY,
                }))
            }
            Err(e) => Err(e),
        }
    }
}

/// Export all targeted registry keys and values to a standard Windows Registry Editor v5.00
/// UTF-16LE (with BOM) `.reg` file before deletion so the user can restore with a double-click.
/// Returns structured per-item completeness metadata so incomplete exports block deletion.
#[cfg(windows)]
pub fn export_registry_backup(
    items: &[LeftoverItem],
    app_name: &str,
    backup_dir: &Path,
) -> CoreResult<RegistryBackupExportResult> {
    export_registry_backup_with_reader(items, app_name, backup_dir, &WinRegExportReader)
}

/// Export registry backup using an injectable reader (used by production and fault-injection tests).
#[cfg(windows)]
pub fn export_registry_backup_with_reader(
    items: &[LeftoverItem],
    app_name: &str,
    backup_dir: &Path,
    reader: &dyn RegistryExportReader,
) -> CoreResult<RegistryBackupExportResult> {
    let reg_items: Vec<&LeftoverItem> = items
        .iter()
        .filter(|i| {
            matches!(
                i.kind,
                LeftoverKind::RegistryKey | LeftoverKind::RegistryValue | LeftoverKind::Service
            )
        })
        .collect();

    if reg_items.is_empty() {
        return Ok(RegistryBackupExportResult {
            backup_path: None,
            complete: true,
            items: Vec::new(),
        });
    }

    let mut reg_text = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
    let mut exported_any = false;
    let mut emitted_keys: HashSet<String> = HashSet::new();
    let mut item_statuses: Vec<RegistryBackupItemStatus> = Vec::with_capacity(reg_items.len());

    for item in reg_items {
        let Some((hive, subkey)) = split_registry_path(&item.path) else {
            item_statuses.push(RegistryBackupItemStatus {
                item_id: item.id.clone(),
                path: item.path.clone(),
                value_name: item.value_name.clone(),
                complete: false,
                not_found: false,
                issues: vec![RegistryBackupIssue {
                    key_path: item.path.clone(),
                    kind: RegistryBackupIssueKind::InvalidPath,
                    detail: format!("Invalid registry path: {}", item.path),
                }],
            });
            continue;
        };

        let hive_long = hive_to_long_name(&hive);
        let full_long = format!("{}\\{}", hive_long, subkey);

        let key = match reader.open_root_key(&hive, &subkey) {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                item_statuses.push(RegistryBackupItemStatus {
                    item_id: item.id.clone(),
                    path: item.path.clone(),
                    value_name: item.value_name.clone(),
                    complete: true,
                    not_found: true,
                    issues: Vec::new(),
                });
                continue;
            }
            Err(e) => {
                item_statuses.push(RegistryBackupItemStatus {
                    item_id: item.id.clone(),
                    path: item.path.clone(),
                    value_name: item.value_name.clone(),
                    complete: false,
                    not_found: false,
                    issues: vec![RegistryBackupIssue {
                        key_path: full_long,
                        kind: RegistryBackupIssueKind::KeyOpenFailed,
                        detail: format!("Failed to open registry key for backup: {}", e),
                    }],
                });
                continue;
            }
        };

        let mut item_issues = Vec::new();
        let mut not_found = false;

        match item.kind {
            LeftoverKind::RegistryKey | LeftoverKind::Service => {
                export_key_recursive_checked(
                    key.as_ref(),
                    hive_long,
                    &subkey,
                    &mut reg_text,
                    &mut emitted_keys,
                    0,
                    &mut item_issues,
                );
                exported_any = true;
            }
            LeftoverKind::RegistryValue => {
                if let Some(val_name) = &item.value_name {
                    match key.get_raw_value(val_name) {
                        Ok(raw_val) => {
                            reg_text.push_str(&format!("[{}]\r\n", full_long));
                            reg_text.push_str(&format_reg_value_line(val_name, &raw_val));
                            reg_text.push_str("\r\n");
                            exported_any = true;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            not_found = true;
                        }
                        Err(e) => {
                            item_issues.push(RegistryBackupIssue {
                                key_path: format!("{}\\{}", full_long, val_name),
                                kind: RegistryBackupIssueKind::ValueReadFailed,
                                detail: format!("Failed to read registry value '{}': {}", val_name, e),
                            });
                        }
                    }
                } else {
                    item_issues.push(RegistryBackupIssue {
                        key_path: full_long,
                        kind: RegistryBackupIssueKind::ValueReadFailed,
                        detail: "Registry value item is missing value_name".to_string(),
                    });
                }
            }
            _ => {}
        }

        let complete = item_issues.is_empty();
        item_statuses.push(RegistryBackupItemStatus {
            item_id: item.id.clone(),
            path: item.path.clone(),
            value_name: item.value_name.clone(),
            complete,
            not_found,
            issues: item_issues,
        });
    }

    let overall_complete = item_statuses.iter().all(|s| s.complete);

    if !exported_any {
        return Ok(RegistryBackupExportResult {
            backup_path: None,
            complete: overall_complete,
            items: item_statuses,
        });
    }

    fs::create_dir_all(backup_dir)?;

    let stamp = Local::now().format("%Y%m%d_%H%M%S");
    let safe_name = sanitize_filename(app_name);
    let filename = format!("{}_{}.reg", stamp, safe_name);
    let out_path = backup_dir.join(filename);

    // Encode as UTF-16LE with BOM (standard .reg v5 format).
    let mut bytes = Vec::with_capacity(2 + reg_text.len() * 2);
    bytes.push(0xFF);
    bytes.push(0xFE);
    for unit in reg_text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(&out_path, bytes)?;
    Ok(RegistryBackupExportResult {
        backup_path: Some(out_path),
        complete: overall_complete,
        items: item_statuses,
    })
}

#[cfg(target_os = "macos")]
pub fn export_registry_backup(
    items: &[LeftoverItem],
    app_name: &str,
    backup_dir: &Path,
) -> CoreResult<RegistryBackupExportResult> {
    let backup_path = export_plist_backup(items, app_name, backup_dir)?;
    Ok(RegistryBackupExportResult {
        backup_path,
        complete: true,
        items: Vec::new(),
    })
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn export_registry_backup(
    _items: &[LeftoverItem],
    _app_name: &str,
    _backup_dir: &Path,
) -> CoreResult<RegistryBackupExportResult> {
    Ok(RegistryBackupExportResult {
        backup_path: None,
        complete: true,
        items: Vec::new(),
    })
}

#[cfg(windows)]
fn export_key_recursive_checked(
    key: &dyn RegistryExportKey,
    hive_long: &str,
    subkey: &str,
    out: &mut String,
    emitted_keys: &mut HashSet<String>,
    depth: usize,
    issues: &mut Vec<RegistryBackupIssue>,
) {
    let full = format!("{}\\{}", hive_long, subkey);
    if depth > MAX_REGISTRY_EXPORT_DEPTH {
        issues.push(RegistryBackupIssue {
            key_path: full,
            kind: RegistryBackupIssueKind::DepthLimitExceeded,
            detail: format!(
                "Registry key tree exceeded maximum backup depth ({})",
                MAX_REGISTRY_EXPORT_DEPTH
            ),
        });
        return;
    }

    let canonical = full.to_lowercase();
    let should_emit = emitted_keys.insert(canonical);

    if should_emit {
        out.push_str(&format!("[{}]\r\n", full));
    }

    for val_res in key.enum_values() {
        match val_res {
            Ok((name, val)) => {
                if should_emit {
                    out.push_str(&format_reg_value_line(&name, &val));
                }
            }
            Err(err) => {
                issues.push(RegistryBackupIssue {
                    key_path: full.clone(),
                    kind: RegistryBackupIssueKind::ValueEnumFailed,
                    detail: format!("Failed to enumerate registry values: {}", err),
                });
            }
        }
    }

    if should_emit {
        out.push_str("\r\n");
    }

    for sub_res in key.enum_subkey_names() {
        match sub_res {
            Ok(sub_name) => {
                let child_path = format!("{}\\{}", subkey, sub_name);
                let child_full = format!("{}\\{}", hive_long, child_path);
                if depth + 1 > MAX_REGISTRY_EXPORT_DEPTH {
                    issues.push(RegistryBackupIssue {
                        key_path: child_full,
                        kind: RegistryBackupIssueKind::DepthLimitExceeded,
                        detail: format!(
                            "Subkey exceeded maximum backup depth ({})",
                            MAX_REGISTRY_EXPORT_DEPTH
                        ),
                    });
                    continue;
                }
                match key.open_subkey(&sub_name) {
                    Ok(child) => {
                        export_key_recursive_checked(
                            child.as_ref(),
                            hive_long,
                            &child_path,
                            out,
                            emitted_keys,
                            depth + 1,
                            issues,
                        );
                    }
                    Err(err) => {
                        issues.push(RegistryBackupIssue {
                            key_path: child_full,
                            kind: RegistryBackupIssueKind::KeyOpenFailed,
                            detail: format!("Failed to open subkey for backup: {}", err),
                        });
                    }
                }
            }
            Err(err) => {
                issues.push(RegistryBackupIssue {
                    key_path: full.clone(),
                    kind: RegistryBackupIssueKind::SubkeyEnumFailed,
                    detail: format!("Failed to enumerate subkeys: {}", err),
                });
            }
        }
    }
}

#[cfg(windows)]
fn escape_reg_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(windows)]
fn format_hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(windows)]
fn format_reg_value_line(name: &str, val: &RegValue) -> String {
    let key_part = if name.is_empty() {
        "@".to_string()
    } else {
        format!("\"{}\"", escape_reg_string(name))
    };

    match val.vtype {
        REG_NONE => format!("{}=hex(0):{}\r\n", key_part, format_hex_bytes(&val.bytes)),
        REG_SZ => {
            let decoded = decode_utf16_reg(&val.bytes);
            format!("{}=\"{}\"\r\n", key_part, escape_reg_string(&decoded))
        }
        REG_DWORD if val.bytes.len() >= 4 => {
            let num = u32::from_le_bytes([val.bytes[0], val.bytes[1], val.bytes[2], val.bytes[3]]);
            format!("{}=dword:{:08x}\r\n", key_part, num)
        }
        REG_EXPAND_SZ => format!("{}=hex(2):{}\r\n", key_part, format_hex_bytes(&val.bytes)),
        REG_BINARY => format!("{}=hex:{}\r\n", key_part, format_hex_bytes(&val.bytes)),
        REG_MULTI_SZ => format!("{}=hex(7):{}\r\n", key_part, format_hex_bytes(&val.bytes)),
        REG_QWORD => format!("{}=hex(b):{}\r\n", key_part, format_hex_bytes(&val.bytes)),
        _ => format!("{}=hex:{}\r\n", key_part, format_hex_bytes(&val.bytes)),
    }
}

#[cfg(windows)]
fn decode_utf16_reg(bytes: &[u8]) -> String {
    let u16s: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let trimmed = match u16s.iter().position(|&c| c == 0) {
        Some(pos) => &u16s[..pos],
        None => &u16s[..],
    };
    String::from_utf16_lossy(trimmed)
}

#[cfg(windows)]
pub fn reg_type_to_u32(vtype: &RegType) -> u32 {
    match vtype {
        REG_NONE => 0,
        REG_SZ => 1,
        REG_EXPAND_SZ => 2,
        REG_BINARY => 3,
        REG_DWORD => 4,
        REG_DWORD_BIG_ENDIAN => 5,
        REG_LINK => 6,
        REG_MULTI_SZ => 7,
        REG_RESOURCE_LIST => 8,
        REG_FULL_RESOURCE_DESCRIPTOR => 9,
        REG_RESOURCE_REQUIREMENTS_LIST => 10,
        REG_QWORD => 11,
    }
}

#[cfg(windows)]
pub fn u32_to_reg_type(code: u32) -> CoreResult<RegType> {
    match code {
        0 => Ok(REG_NONE),
        1 => Ok(REG_SZ),
        2 => Ok(REG_EXPAND_SZ),
        3 => Ok(REG_BINARY),
        4 => Ok(REG_DWORD),
        5 => Ok(REG_DWORD_BIG_ENDIAN),
        6 => Ok(REG_LINK),
        7 => Ok(REG_MULTI_SZ),
        8 => Ok(REG_RESOURCE_LIST),
        9 => Ok(REG_FULL_RESOURCE_DESCRIPTOR),
        10 => Ok(REG_RESOURCE_REQUIREMENTS_LIST),
        11 => Ok(REG_QWORD),
        other => Err(CoreError::InvalidInput(format!(
            "Unsupported registry value type code: {}",
            other
        ))),
    }
}

/// Convert a live Windows `RegValue` into a serializable, losslessly recoverable payload.
#[cfg(windows)]
pub fn capture_reg_value_data(val: &RegValue) -> CapturedRegValueData {
    let display_preview = match val.vtype {
        REG_SZ | REG_EXPAND_SZ => {
            let s = decode_utf16_reg(&val.bytes);
            if s.chars().count() > 64 {
                format!("{}...", s.chars().take(61).collect::<String>())
            } else {
                s
            }
        }
        REG_DWORD if val.bytes.len() >= 4 => {
            let num = u32::from_le_bytes([val.bytes[0], val.bytes[1], val.bytes[2], val.bytes[3]]);
            format!("0x{:08x} ({})", num, num)
        }
        REG_QWORD if val.bytes.len() >= 8 => {
            let num = u64::from_le_bytes([
                val.bytes[0],
                val.bytes[1],
                val.bytes[2],
                val.bytes[3],
                val.bytes[4],
                val.bytes[5],
                val.bytes[6],
                val.bytes[7],
            ]);
            format!("0x{:016x} ({})", num, num)
        }
        _ => format!("{} bytes", val.bytes.len()),
    };

    CapturedRegValueData {
        value_type: reg_type_to_u32(&val.vtype),
        data_base64: base64::engine::general_purpose::STANDARD.encode(&val.bytes),
        display_preview,
    }
}

/// Restore a previously preserved registry value without deleting the key or value.
#[cfg(windows)]
pub fn restore_registry_value(
    full_path: &str,
    value_name: &str,
    data: &CapturedRegValueData,
) -> CoreResult<()> {
    let (hive, subkey) = split_registry_path(full_path)
        .ok_or_else(|| CoreError::InvalidInput(format!("Invalid registry path: {}", full_path)))?;
    if subkey.is_empty() {
        return Err(CoreError::SafetyBlocked(
            "Refusing to restore value at registry hive root".to_string(),
        ));
    }

    let vtype = u32_to_reg_type(data.value_type)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&data.data_base64)
        .map_err(|e| CoreError::InvalidInput(format!("Invalid base64 registry payload: {}", e)))?;

    let root = open_predef_hive(&hive)?;
    let key = root
        .open_subkey_with_flags(&subkey, KEY_SET_VALUE | KEY_WOW64_64KEY)
        .or_else(|_| root.open_subkey_with_flags(&subkey, KEY_SET_VALUE | KEY_WOW64_32KEY))
        .map_err(|e| map_reg_err(e, full_path))?;

    let raw = RegValue {
        bytes: bytes.into(),
        vtype,
    };
    key.set_raw_value(value_name, &raw)
        .map_err(|e| map_reg_err(e, full_path))?;
    Ok(())
}

#[cfg(not(windows))]
pub fn restore_registry_value(
    _full_path: &str,
    _value_name: &str,
    _data: &CapturedRegValueData,
) -> CoreResult<()> {
    Err(CoreError::InvalidInput(
        "Registry value restore is only supported on Windows".to_string(),
    ))
}

/// Delete a registry key (recursively) or value after enforcing safety guardrails.
#[cfg(windows)]
pub fn delete_registry_item(full_path: &str, value_name: Option<&str>) -> CoreResult<()> {
    let (hive, subkey) = split_registry_path(full_path)
        .ok_or_else(|| CoreError::InvalidInput(format!("Invalid registry path: {}", full_path)))?;

    if let Some(val_name) = value_name {
        // Deleting a single named value inside a container like Run or OpenWithProgids is permitted,
        // provided the hive itself is valid and subkey is non-empty.
        if subkey.is_empty() {
            return Err(CoreError::SafetyBlocked(
                "Refusing to delete value at registry hive root".to_string(),
            ));
        }
        let root = open_predef_hive(&hive)?;
        let key = match root
            .open_subkey_with_flags(&subkey, KEY_SET_VALUE | KEY_WOW64_64KEY)
            .or_else(|_| root.open_subkey_with_flags(&subkey, KEY_SET_VALUE | KEY_WOW64_32KEY))
        {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(map_reg_err(e, full_path)),
        };
        match key.delete_value(val_name) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(map_reg_err(e, full_path)),
        }
    }

    if is_protected_registry_key(&hive, &subkey) {
        return Err(CoreError::SafetyBlocked(format!(
            "Protected system registry key cannot be deleted: {}",
            full_path
        )));
    }

    let root = open_predef_hive(&hive)?;
    // Try standard 64-bit view first, then 32-bit view, plus DELETE-only bottom-up fallback for
    // keys carrying a Deny SetValue ACE (such as Explorer\FileExts\.<ext>\UserChoice).
    match root.delete_subkey_all(&subkey) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Try opening with WOW64_32KEY if it was a 32-bit redirected key
            if let Some((parent, leaf)) = subkey.rsplit_once('\\') {
                if let Ok(p) = root.open_subkey_with_flags(parent, KEY_WRITE | KEY_WOW64_32KEY) {
                    p.delete_subkey_all(leaf)
                        .map_err(|err| map_reg_err(err, full_path))?;
                    return Ok(());
                }
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(5) => {
            match delete_subkey_tree_via_delete_key(&root, &subkey, KEY_WOW64_64KEY, 0) {
                Ok(()) => Ok(()),
                Err(_) => Err(map_reg_err(e, full_path)),
            }
        }
        Err(e) => Err(map_reg_err(e, full_path)),
    }
}

/// Recursively delete a registry key tree using `RegDeleteKeyExW` bottom-up so keys with an
/// explicit `Deny SetValue` ACE (like Windows `FileExts\.<ext>\UserChoice`) can still be removed
/// cleanly without requesting `KEY_SET_VALUE`.
#[cfg(windows)]
fn delete_subkey_tree_via_delete_key(
    root: &RegKey,
    subkey: &str,
    view_flag: u32,
    depth: usize,
) -> std::io::Result<()> {
    if depth > 16 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Exceeded maximum recursive delete depth",
        ));
    }

    if let Ok(key) = root.open_subkey_with_flags(subkey, KEY_ENUMERATE_SUB_KEYS | view_flag) {
        let children: Vec<String> = key.enum_keys().flatten().collect();
        for child in children {
            let child_path = format!("{}\\{}", subkey, child);
            delete_subkey_tree_via_delete_key(root, &child_path, view_flag, depth + 1)?;
        }
    }

    match root.delete_subkey_with_flags(subkey, view_flag) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
fn map_reg_err(err: std::io::Error, path: &str) -> CoreError {
    if err.kind() == std::io::ErrorKind::PermissionDenied || err.raw_os_error() == Some(5) {
        CoreError::ElevationRequired(format!("Access denied modifying {}", path))
    } else {
        CoreError::Io(err)
    }
}

#[cfg(not(windows))]
pub fn delete_registry_item(_full_path: &str, _value_name: Option<&str>) -> CoreResult<()> {
    Err(CoreError::InvalidInput(
        "Windows registry operations are not supported on this platform".to_string(),
    ))
}

/// Delete a file or directory safely. Returns `Ok(true)` if scheduled for deletion on reboot,
/// `Ok(false)` if deleted immediately.
///
/// When `use_recycle_bin` is `true`, failure to move the item to the Recycle Bin preserves the
/// original item untouched and returns `CoreError::RecycleBinFailed` without falling back to
/// permanent deletion or reboot deletion.
pub fn delete_fs_item(
    path: &Path,
    use_recycle_bin: bool,
    schedule_reboot_on_lock: bool,
) -> CoreResult<bool> {
    delete_fs_item_with(
        path,
        use_recycle_bin,
        schedule_reboot_on_lock,
        |p| trash::delete(p).map_err(|e| e.to_string()),
        permanent_delete_fs_item,
        schedule_delete_on_reboot,
    )
}

fn permanent_delete_fs_item(path: &Path) -> std::io::Result<()> {
    let is_symlink = fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if is_symlink {
        fs::remove_file(path)
    } else if path.is_dir() {
        clear_readonly_recursive(path);
        fs::remove_dir_all(path)
    } else {
        clear_readonly_single(path);
        fs::remove_file(path)
    }
}

pub fn delete_fs_item_with<FTrash, FDirect, FReboot>(
    path: &Path,
    use_recycle_bin: bool,
    schedule_reboot_on_lock: bool,
    mut trash_fn: FTrash,
    mut direct_delete_fn: FDirect,
    mut reboot_delete_fn: FReboot,
) -> CoreResult<bool>
where
    FTrash: FnMut(&Path) -> Result<(), String>,
    FDirect: FnMut(&Path) -> std::io::Result<()>,
    FReboot: FnMut(&Path) -> CoreResult<()>,
{
    if is_protected_path(path) {
        return Err(CoreError::SafetyBlocked(format!(
            "Protected system path cannot be deleted: {}",
            path.display()
        )));
    }

    let symlink_meta = fs::symlink_metadata(path);
    if !path.exists() && symlink_meta.is_err() {
        return Ok(false);
    }

    if use_recycle_bin {
        return match trash_fn(path) {
            Ok(()) => Ok(false),
            Err(err) => Err(CoreError::RecycleBinFailed(format!(
                "Failed to move {} to Recycle Bin ({}). Original item was kept; choose permanent deletion explicitly to remove it.",
                path.display(),
                err
            ))),
        };
    }

    let remove_res = direct_delete_fn(path);

    match remove_res {
        Ok(()) => Ok(false),
        Err(err) => {
            #[cfg(windows)]
            {
                let os_code = err.raw_os_error();
                // ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33), ERROR_DIR_NOT_EMPTY (145)
                if schedule_reboot_on_lock && matches!(os_code, Some(32) | Some(33) | Some(145)) {
                    reboot_delete_fn(path)?;
                    return Ok(true);
                }
                if os_code == Some(5) || err.kind() == std::io::ErrorKind::PermissionDenied {
                    if schedule_reboot_on_lock && is_process_elevated() {
                        reboot_delete_fn(path)?;
                        return Ok(true);
                    }
                    return Err(CoreError::ElevationRequired(format!(
                        "Access denied deleting {}",
                        path.display()
                    )));
                }
            }
            #[cfg(target_os = "macos")]
            {
                let _ = (&schedule_reboot_on_lock, &mut reboot_delete_fn);
                let os_code = err.raw_os_error();
                if matches!(os_code, Some(libc::EACCES) | Some(libc::EPERM))
                    || err.kind() == std::io::ErrorKind::PermissionDenied
                {
                    return Err(CoreError::ElevationRequired(format!(
                        "Administrator privileges required to delete {}",
                        path.display()
                    )));
                }
            }
            #[cfg(all(not(windows), not(target_os = "macos")))]
            {
                let _ = (&schedule_reboot_on_lock, &mut reboot_delete_fn);
                if err.kind() == std::io::ErrorKind::PermissionDenied {
                    return Err(CoreError::ElevationRequired(format!(
                        "Access denied deleting {}",
                        path.display()
                    )));
                }
            }
            Err(CoreError::Io(err))
        }
    }
}

#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly_single(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

fn clear_readonly_recursive(dir: &Path) {
    for entry in walkdir::WalkDir::new(dir).into_iter().flatten() {
        clear_readonly_single(entry.path());
    }
}

#[cfg(windows)]
pub fn schedule_delete_on_reboot(path: &Path) -> CoreResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};

    if is_protected_path(path) {
        return Err(CoreError::SafetyBlocked(format!(
            "Protected path blocked from reboot delete: {}",
            path.display()
        )));
    }

    // For directories, schedule leaf files bottom-up first, then the directory itself.
    if path.is_dir() {
        let mut entries: Vec<PathBuf> = walkdir::WalkDir::new(path)
            .contents_first(true)
            .into_iter()
            .flatten()
            .map(|e| e.into_path())
            .collect();
        if entries.is_empty() {
            entries.push(path.to_path_buf());
        }
        for p in entries {
            let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
            unsafe {
                MoveFileExW(PCWSTR(wide.as_ptr()), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT)
                    .map_err(|e| CoreError::WinApi(format!("MoveFileExW failed: {}", e)))?;
            }
        }
        return Ok(());
    }

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        MoveFileExW(PCWSTR(wide.as_ptr()), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT)
            .map_err(|e| CoreError::WinApi(format!("MoveFileExW failed: {}", e)))?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn schedule_delete_on_reboot(_path: &Path) -> CoreResult<()> {
    Ok(())
}

/// Check whether the current process is running with elevated Administrator privileges.
#[cfg(windows)]
pub fn is_process_elevated() -> bool {
    use std::mem::size_of;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

#[cfg(target_os = "macos")]
pub fn is_process_elevated() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn is_process_elevated() -> bool {
    false
}

/// Create a Windows System Restore Point via `srclient.dll!SRSetRestorePointW`.
/// Requires Administrator privileges and System Protection enabled on the OS drive.
#[cfg(windows)]
pub fn create_system_restore_point(description: &str) -> CoreResult<bool> {
    use std::ffi::c_void;
    use windows::core::{s, w};
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    if !is_process_elevated() {
        return Err(CoreError::ElevationRequired(
            "Administrator privileges required to create a System Restore Point".to_string(),
        ));
    }

    #[repr(C, packed)]
    struct RestorePointInfoW {
        dw_event_type: u32,
        dw_restore_pt_type: u32,
        ll_sequence_number: i64,
        sz_description: [u16; 256],
    }

    #[repr(C, packed)]
    struct StateMgrStatus {
        n_status: u32,
        ll_sequence_number: i64,
    }

    type SrSetRestorePointWFn =
        unsafe extern "system" fn(*const RestorePointInfoW, *mut StateMgrStatus) -> i32;

    const BEGIN_SYSTEM_CHANGE: u32 = 100;
    const APPLICATION_UNINSTALL: u32 = 1;

    unsafe {
        let module = LoadLibraryW(w!("srclient.dll"))
            .map_err(|e| CoreError::WinApi(format!("Failed to load srclient.dll: {}", e)))?;
        let proc = GetProcAddress(module, s!("SRSetRestorePointW"));
        let Some(proc_fn) = proc else {
            let _ = FreeLibrary(module);
            return Ok(false);
        };

        let sr_set: SrSetRestorePointWFn = std::mem::transmute(proc_fn as *const c_void);

        let mut desc_buf = [0u16; 256];
        for (idx, unit) in description.encode_utf16().take(255).enumerate() {
            desc_buf[idx] = unit;
        }

        let info = RestorePointInfoW {
            dw_event_type: BEGIN_SYSTEM_CHANGE,
            dw_restore_pt_type: APPLICATION_UNINSTALL,
            ll_sequence_number: 0,
            sz_description: desc_buf,
        };
        let mut status = StateMgrStatus {
            n_status: 0,
            ll_sequence_number: 0,
        };

        let ok = sr_set(&info, &mut status) != 0;
        let _ = FreeLibrary(module);
        Ok(ok)
    }
}

#[cfg(not(windows))]
pub fn create_system_restore_point(_description: &str) -> CoreResult<bool> {
    Ok(false)
}

/// List saved `.reg` (Windows) and `.plist.json` (macOS) backup files sorted newest first.
pub fn list_backups(backup_dir: &Path) -> Vec<BackupEntry> {
    let Ok(entries) = fs::read_dir(backup_dir) else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_supported_backup_file(&path) {
            continue;
        }
        let filename = entry.file_name().to_string_lossy().to_string();
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let created_at = meta
            .modified()
            .ok()
            .map(|t| DateTime::<Utc>::from(t).to_rfc3339())
            .unwrap_or_default();

        // Parse app name from `<YYYYMMDD_HHMMSS>_<AppName>.reg` or `.plist.json`.
        let lower_name = filename.to_ascii_lowercase();
        let stem = if lower_name.ends_with(".plist.json") && filename.len() > 11 {
            &filename[..filename.len() - 11]
        } else {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&filename)
        };
        let app_name = stem
            .splitn(3, '_')
            .nth(2)
            .unwrap_or(stem)
            .replace('_', " ");

        results.push(BackupEntry {
            id: filename.clone(),
            filename,
            path: path.to_string_lossy().to_string(),
            created_at,
            size_bytes: meta.len(),
            app_name,
        });
    }
    results.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    results
}

pub fn ensure_backup_path_contained(path: &Path, backup_dir: &Path) -> CoreResult<PathBuf> {
    if !is_supported_backup_file(path) {
        return Err(CoreError::InvalidInput(
            "Only .reg and .plist.json backup files are permitted".to_string(),
        ));
    }
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CoreError::SafetyBlocked(
            "Backup file path must not contain parent directory traversal".to_string(),
        ));
    }
    let meta = fs::symlink_metadata(path)
        .map_err(|_| CoreError::NotFound(format!("Backup file not found: {}", path.display())))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(CoreError::SafetyBlocked(
            "Backup file must be a regular file and not a symlink".to_string(),
        ));
    }
    let canon_dir = fs::canonicalize(backup_dir)
        .map_err(|_| CoreError::NotFound("Backups directory does not exist".to_string()))?;
    let canon_file = fs::canonicalize(path)
        .map_err(|_| CoreError::NotFound(format!("Backup file not found: {}", path.display())))?;
    if !canon_file.starts_with(&canon_dir) || canon_file == canon_dir {
        return Err(CoreError::SafetyBlocked(
            "Backup file path escapes backups directory".to_string(),
        ));
    }
    Ok(canon_file)
}

/// Restore a backup only after verifying strict containment inside `backup_dir`.
/// Enforces defense-in-depth inside both the main host and the elevated worker process.
pub fn restore_registry_backup_contained(path: &Path, backup_dir: &Path) -> CoreResult<()> {
    let valid_path = ensure_backup_path_contained(path, backup_dir)?;
    restore_registry_backup(&valid_path)
}

fn decode_reg_file_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
        String::from_utf8_lossy(&bytes[3..]).to_string()
    } else {
        String::from_utf8_lossy(bytes).to_string()
    }
}

fn format_plist_backup_preview(bundle: &PlistBackupBundle) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "# Unbind macOS Plist Backup (v{})\n",
        bundle.format_version
    ));
    out.push_str(&format!("# App: {}\n", bundle.app_name));
    out.push_str(&format!("# Created: {}\n", bundle.created_at));
    out.push_str(&format!("# Files: {}\n\n", bundle.entries.len()));

    for entry in &bundle.entries {
        out.push_str(&format!("=== {} ({}) ===\n", entry.original_path, entry.kind));
        if !entry.xml_preview.is_empty() {
            out.push_str(entry.xml_preview.trim_end());
        } else {
            #[cfg(target_os = "macos")]
            {
                use base64::Engine as _;
                if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(&entry.content_base64) {
                    out.push_str(render_plist_xml_preview(&raw).trim_end());
                } else {
                    out.push_str("<unreadable plist payload>");
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                out.push_str("<plist payload>");
            }
        }
        out.push_str("\n\n");
    }
    out
}

/// Read and decode a `.reg` or `.plist.json` backup file safely for in-app preview.
pub fn preview_registry_backup(
    path: &Path,
    backup_dir: &Path,
    max_chars: usize,
) -> CoreResult<String> {
    let valid_path = ensure_backup_path_contained(path, backup_dir)?;
    if is_plist_backup_file(&valid_path) {
        let raw = fs::read_to_string(&valid_path)?;
        let bundle: PlistBackupBundle = serde_json::from_str(&raw)?;
        let text = format_plist_backup_preview(&bundle);
        if text.chars().count() > max_chars {
            let truncated: String = text.chars().take(max_chars).collect();
            return Ok(format!(
                "{}\n\n# --- Preview truncated (open file to inspect full content) ---",
                truncated
            ));
        }
        return Ok(text);
    }

    let bytes = fs::read(&valid_path)?;
    let text = decode_reg_file_text(&bytes);
    if text.chars().count() > max_chars {
        let truncated: String = text.chars().take(max_chars).collect();
        Ok(format!(
            "{}\r\n\r\n; --- Preview truncated (open file to inspect full content) ---",
            truncated
        ))
    } else {
        Ok(text)
    }
}

/// Check whether restoring a backup requires elevated privileges:
/// - Windows `.reg`: touches HKLM / HKCR / HKU
/// - macOS `.plist.json`: restores any plist under `/Library/`, `/System/`, `/usr/`,
///   `/private/etc/`, `/etc/`, `/private/var/db/`, or `/var/db/`
pub fn reg_backup_requires_elevation(path: &Path, backup_dir: &Path) -> CoreResult<bool> {
    let valid_path = ensure_backup_path_contained(path, backup_dir)?;
    if is_plist_backup_file(&valid_path) {
        let raw = fs::read_to_string(&valid_path)?;
        let bundle: PlistBackupBundle = serde_json::from_str(&raw)?;
        let needs_elev = bundle.entries.iter().any(|entry| {
            let lower = normalize_fs_path(Path::new(&entry.original_path)).to_ascii_lowercase();
            lower.starts_with("/library/")
                || lower.starts_with("/system/")
                || lower.starts_with("/usr/")
                || lower.starts_with("/private/etc/")
                || lower.starts_with("/etc/")
                || lower.starts_with("/private/var/db/")
                || lower.starts_with("/var/db/")
        });
        return Ok(needs_elev);
    }

    let bytes = fs::read(&valid_path)?;
    let upper = decode_reg_file_text(&bytes).to_uppercase();
    Ok(upper.contains("[HKEY_LOCAL_MACHINE\\")
        || upper.contains("[-HKEY_LOCAL_MACHINE\\")
        || upper.contains("[HKEY_CLASSES_ROOT\\")
        || upper.contains("[-HKEY_CLASSES_ROOT\\")
        || upper.contains("[HKEY_USERS\\"))
}

/// Import a `.reg` backup file back into Windows Registry using `reg.exe import`.
#[cfg(windows)]
pub fn restore_registry_backup(path: &Path) -> CoreResult<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    if !path.exists() {
        return Err(CoreError::NotFound(format!(
            "Backup file not found: {}",
            path.display()
        )));
    }
    if !is_reg_backup_file(path) {
        return Err(CoreError::InvalidInput(
            "Only .reg files can be restored".to_string(),
        ));
    }

    let mut cmd = std::process::Command::new("reg.exe");
    cmd.arg("import").arg(path).creation_flags(CREATE_NO_WINDOW);
    let out = crate::process_util::run_command_with_timeout(
        &mut cmd,
        std::time::Duration::from_secs(60),
    )?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let combined = if stderr.is_empty() { stdout } else { stderr };
        if combined.to_lowercase().contains("access is denied")
            || combined.to_lowercase().contains("error accessing")
        {
            Err(CoreError::ElevationRequired(format!(
                "Administrator privileges required to restore {}",
                path.display()
            )))
        } else {
            Err(CoreError::WinApi(format!(
                "reg import failed: {}",
                combined
            )))
        }
    }
}

/// Restore a macOS `.plist.json` backup bundle back to each original `.plist` path after
/// validating paths against safety guardrails and checking plist validity.
#[cfg(target_os = "macos")]
pub fn restore_registry_backup(path: &Path) -> CoreResult<()> {
    use base64::Engine as _;

    if !path.exists() {
        return Err(CoreError::NotFound(format!(
            "Backup file not found: {}",
            path.display()
        )));
    }
    if !is_plist_backup_file(path) {
        return Err(CoreError::InvalidInput(
            "Only .plist.json backup files can be restored on macOS".to_string(),
        ));
    }

    let raw_json = fs::read_to_string(path)?;
    let bundle: PlistBackupBundle = serde_json::from_str(&raw_json)?;

    // Validate all entries before writing anything to disk.
    let mut decoded_entries: Vec<(PathBuf, Vec<u8>)> = Vec::with_capacity(bundle.entries.len());
    for entry in &bundle.entries {
        let target = PathBuf::from(&entry.original_path);
        if !target.is_absolute()
            || !entry
                .original_path
                .to_ascii_lowercase()
                .ends_with(".plist")
            || target
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(CoreError::SafetyBlocked(format!(
                "Invalid restore target path in backup: {}",
                entry.original_path
            )));
        }
        if is_protected_path(&target) {
            return Err(CoreError::SafetyBlocked(format!(
                "Protected path cannot be overwritten by restore: {}",
                entry.original_path
            )));
        }
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() {
                return Err(CoreError::SafetyBlocked(format!(
                    "Symlink target cannot be overwritten by restore: {}",
                    entry.original_path
                )));
            }
        }
        if let Some(resolved_target) = resolve_target_with_existing_ancestor(&target) {
            if is_protected_path(&resolved_target) {
                return Err(CoreError::SafetyBlocked(format!(
                    "Restore target resolves into a protected path: {}",
                    entry.original_path
                )));
            }
        }

        let raw_bytes = base64::engine::general_purpose::STANDARD
            .decode(&entry.content_base64)
            .map_err(|e| {
                CoreError::InvalidInput(format!(
                    "Invalid base64 payload for {}: {}",
                    entry.original_path, e
                ))
            })?;

        plist::Value::from_reader(std::io::Cursor::new(&raw_bytes)).map_err(|e| {
            CoreError::InvalidInput(format!(
                "Invalid plist content for {}: {}",
                entry.original_path, e
            ))
        })?;

        decoded_entries.push((target, raw_bytes));
    }

    for (target, raw_bytes) in decoded_entries {
        if let Some(parent) = target.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                if matches!(err.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM))
                    || err.kind() == std::io::ErrorKind::PermissionDenied
                {
                    return Err(CoreError::ElevationRequired(format!(
                        "Administrator privileges required to restore {}",
                        target.display()
                    )));
                }
                return Err(CoreError::Io(err));
            }
        }
        if let Err(err) = fs::write(&target, &raw_bytes) {
            if matches!(err.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM))
                || err.kind() == std::io::ErrorKind::PermissionDenied
            {
                return Err(CoreError::ElevationRequired(format!(
                    "Administrator privileges required to restore {}",
                    target.display()
                )));
            }
            return Err(CoreError::Io(err));
        }

        // Verify restored plist on disk parses cleanly.
        plist::Value::from_file(&target).map_err(|e| {
            CoreError::InvalidInput(format!(
                "Restored plist failed validation for {}: {}",
                target.display(),
                e
            ))
        })?;
    }

    Ok(())
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn restore_registry_backup(_path: &Path) -> CoreResult<()> {
    Ok(())
}

#[cfg(target_os = "macos")]
fn resolve_target_with_existing_ancestor(target: &Path) -> Option<PathBuf> {
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = target;
    loop {
        if cursor.exists() {
            let mut resolved = fs::canonicalize(cursor).ok()?;
            for part in suffix.into_iter().rev() {
                resolved.push(part);
            }
            return Some(resolved);
        }
        let name = cursor.file_name()?.to_os_string();
        suffix.push(name);
        cursor = cursor.parent()?;
    }
}

/// Safely delete a `.reg` or `.plist.json` backup file located inside `backup_dir`.
pub fn delete_backup_file(path: &Path, backup_dir: &Path) -> CoreResult<()> {
    let valid_path = ensure_backup_path_contained(path, backup_dir)?;
    fs::remove_file(valid_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[cfg(windows)]
    #[test]
    fn test_protected_paths_blocked() {
        assert!(is_protected_path(Path::new("C:\\")));
        assert!(is_protected_path(Path::new("C:\\Windows")));
        assert!(is_protected_path(Path::new("C:\\Windows\\System32\\cmd.exe")));
        assert!(is_protected_path(Path::new("C:\\Program Files")));
        assert!(is_protected_path(Path::new("C:\\Program Files (x86)")));
        assert!(is_protected_path(Path::new("C:\\ProgramData")));
        assert!(is_protected_path(Path::new("C:\\Users")));
        assert!(is_protected_path(Path::new("C:\\Program Files\\Microsoft")));
        assert!(!is_protected_path(Path::new("C:\\Program Files\\MyCustomApp")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_protected_paths_blocked() {
        assert!(is_protected_path(Path::new("/")));
        assert!(is_protected_path(Path::new("/System")));
        assert!(is_protected_path(Path::new("/System/Applications/Safari.app")));
        assert!(is_protected_path(Path::new("/usr")));
        assert!(is_protected_path(Path::new("/usr/bin/ls")));
        assert!(is_protected_path(Path::new("/bin")));
        assert!(is_protected_path(Path::new("/sbin")));
        assert!(is_protected_path(Path::new("/private/var/db")));
        assert!(is_protected_path(Path::new("/private/etc/hosts")));
        assert!(is_protected_path(Path::new("/dev")));
        assert!(is_protected_path(Path::new("/Volumes")));
        assert!(is_protected_path(Path::new("/Volumes/Macintosh HD")));
        assert!(is_protected_path(Path::new("/cores")));
        assert!(is_protected_path(Path::new("/Applications")));
        assert!(is_protected_path(Path::new("/Users")));
        assert!(is_protected_path(Path::new("/Library")));
        assert!(is_protected_path(Path::new("/Library/Application Support")));
        assert!(is_protected_path(Path::new("/Library/LaunchDaemons")));
        assert!(is_protected_path(Path::new("/Library/Preferences")));
        assert!(is_protected_path(Path::new("/tmp/../System")));
        assert!(is_protected_path(Path::new("/Applications/com.unbind.desktop.app")));
        assert!(is_protected_path(Path::new("/Library/Preferences/com.apple.finder.plist")));

        if let Ok(home) = std::env::var("HOME") {
            let h = Path::new(&home);
            assert!(is_protected_path(h));
            assert!(is_protected_path(&h.join("Library")));
            assert!(is_protected_path(&h.join("Library/Caches")));
            assert!(is_protected_path(&h.join("Library/Preferences")));
            assert!(is_protected_path(&h.join("Library/Application Support")));
            assert!(is_protected_path(&h.join("Library/LaunchAgents")));
            assert!(is_protected_path(&h.join("Library/Application Support/Unbind")));
            assert!(is_protected_path(&h.join("Desktop")));
            assert!(is_protected_path(&h.join("Documents")));
            assert!(is_protected_path(&h.join("Downloads")));
            assert!(is_protected_path(&h.join("Pictures")));
            assert!(is_protected_path(&h.join("Music")));
            assert!(is_protected_path(&h.join("Movies")));
            assert!(is_protected_path(&h.join("Public")));
            assert!(is_protected_path(&h.join(".ssh")));
            assert!(is_protected_path(&h.join(".ssh/id_ed25519")));
            assert!(is_protected_path(&h.join(".gnupg")));
            assert!(is_protected_path(&h.join(".config")));
            assert!(is_protected_path(&h.join("Library/Preferences/com.apple.dock.plist")));

            // Allowed developer cache and third-party leftover paths:
            assert!(!is_protected_path(&h.join("Library/Caches/com.apple.dt.Xcode")));
            assert!(!is_protected_path(&h.join("Library/Developer/Xcode/DerivedData")));
            assert!(!is_protected_path(&h.join("Library/Preferences/com.example.demo.plist")));
            assert!(!is_protected_path(&h.join("Desktop/dev/my-project/target")));
        }

        assert!(!is_protected_path(Path::new("/Applications/ExampleApp.app")));
        assert!(!is_protected_path(Path::new("/Library/Preferences/com.example.demo.plist")));
        assert!(is_protected_path(Path::new("/var/db/receipts")));
        assert!(is_protected_path(Path::new("/var/db/receipts/com.apple.pkg.Core.bom")));
        assert!(!is_protected_path(Path::new("/var/db/receipts/com.example.demo.bom")));
        assert!(!is_protected_path(Path::new("/private/var/db/receipts/com.example.demo.plist")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_plist_backup_preview_restore_and_delete() {
        let dir = tempdir().unwrap();
        let backup_dir = dir.path().join("backups");
        let prefs_dir = dir.path().join("prefs");
        fs::create_dir_all(&prefs_dir).unwrap();

        let plist_path = prefs_dir.join("com.example.sandboxapp.plist");
        let mut dict = plist::Dictionary::new();
        dict.insert(
            "AppLabel".to_string(),
            plist::Value::String("Sandbox Demo".to_string()),
        );
        dict.insert("LaunchCount".to_string(), plist::Value::Integer(7.into()));
        // Write as binary plist to verify binary -> XML preview conversion and lossless restore.
        plist::Value::Dictionary(dict)
            .to_file_binary(&plist_path)
            .unwrap();

        let item = LeftoverItem {
            id: "plist-1".into(),
            kind: LeftoverKind::PreferencePlist,
            path: plist_path.to_string_lossy().to_string(),
            value_name: None,
            size_bytes: 0,
            confidence: crate::models::ConfidenceLevel::High,
            reason: "Unit test plist".into(),
            reason_code: "unit_test".into(),
            reason_param: None,
            selected_by_default: true,
            requires_elevation: false,
            provenance: None,
            reg_action: None,
            previous_reg_value: None,
        };

        let backup = export_plist_backup(&[item], "Sandbox Demo", &backup_dir)
            .unwrap()
            .expect("plist backup should be created");
        assert!(backup.exists());
        assert!(backup
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with(".plist.json"));

        // Verify list_backups discovers the .plist.json entry.
        let listed = list_backups(&backup_dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].app_name, "Sandbox Demo");

        // Verify XML preview and elevation detection.
        let preview = preview_registry_backup(&backup, &backup_dir, 4000).unwrap();
        assert!(preview.contains("Sandbox Demo"));
        assert!(preview.contains("<key>AppLabel</key>"));
        assert!(!reg_backup_requires_elevation(&backup, &backup_dir).unwrap());

        // Delete original plist and verify restore recreates it with identical contents.
        delete_fs_item(&plist_path, false, false).unwrap();
        assert!(!plist_path.exists());

        restore_registry_backup(&backup).unwrap();
        assert!(plist_path.exists());
        let restored = plist::Value::from_file(&plist_path).unwrap();
        let restored_dict = restored.as_dictionary().unwrap();
        assert_eq!(
            restored_dict.get("AppLabel").and_then(|v| v.as_string()),
            Some("Sandbox Demo")
        );

        // Verify path-escape check blocks files outside backup_dir.
        let outside = dir.path().join("outside.plist.json");
        fs::write(&outside, "{}").unwrap();
        assert!(preview_registry_backup(&outside, &backup_dir, 1000).is_err());

        // Verify elevation detection flags system /Library/ plist targets.
        let system_backup = backup_dir.join("20260101_000000_SystemHelper.plist.json");
        let sys_bundle = PlistBackupBundle {
            format_version: 1,
            app_name: "SystemHelper".to_string(),
            created_at: Utc::now().to_rfc3339(),
            entries: vec![PlistBackupRecord {
                original_path: "/Library/LaunchDaemons/com.example.helper.plist".to_string(),
                kind: "launchDaemon".to_string(),
                content_base64: String::new(),
                xml_preview: String::new(),
            }],
        };
        fs::write(&system_backup, serde_json::to_string(&sys_bundle).unwrap()).unwrap();
        assert!(reg_backup_requires_elevation(&system_backup, &backup_dir).unwrap());
        delete_backup_file(&system_backup, &backup_dir).unwrap();

        // Clean up backup file through guarded API.
        delete_backup_file(&backup, &backup_dir).unwrap();
        assert!(!backup.exists());
    }

    #[test]
    fn test_protected_registry_keys_blocked() {
        assert!(is_protected_registry_key("HKLM", ""));
        assert!(is_protected_registry_key("HKLM", "SOFTWARE"));
        assert!(is_protected_registry_key("HKLM", "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"));
        assert!(is_protected_registry_key("HKCU", "Software\\Microsoft\\Windows\\CurrentVersion\\Run"));
        assert!(is_protected_registry_key("HKLM", "SYSTEM\\CurrentControlSet\\Services"));
        assert!(!is_protected_registry_key("HKCU", "Software\\MyCustomApp"));
        assert!(!is_protected_registry_key(
            "HKLM",
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\MyCustomApp"
        ));
    }

    #[test]
    fn test_generic_tokens_filtered() {
        assert!(is_generic_token("app"));
        assert!(is_generic_token("Microsoft"));
        assert!(is_generic_token("Windows"));
        assert!(is_generic_token("ab"));
        assert!(!is_generic_token("NotepadPlusPlus"));
        assert!(!is_generic_token("7-Zip"));
    }

    #[cfg(windows)]
    #[test]
    fn test_registry_backup_and_safe_delete_sandbox() {
        let dir = tempdir().unwrap();
        let test_subkey = format!("Software\\Unbind_UnitTest_{}", uuid::Uuid::new_v4());
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (k, _) = hkcu.create_subkey(&test_subkey).unwrap();
        k.set_value("DisplayName", &"Sandbox Test App").unwrap();
        k.set_value("VersionCode", &42u32).unwrap();
        drop(k);

        let full_path = format!("HKCU\\{}", test_subkey);
        let item = LeftoverItem {
            id: "1".into(),
            kind: LeftoverKind::RegistryKey,
            path: full_path.clone(),
            value_name: None,
            size_bytes: 0,
            confidence: crate::models::ConfidenceLevel::High,
            reason: "Unit test".into(),
            reason_code: "unit_test".into(),
            reason_param: None,
            selected_by_default: true,
            requires_elevation: false,
            provenance: None,
            reg_action: None,
            previous_reg_value: None,
        };

        let export_res = export_registry_backup(&[item], "Sandbox Test", dir.path()).unwrap();
        assert!(export_res.complete);
        let backup = export_res
            .backup_path
            .expect("backup file should be created");
        assert!(backup.exists());
        let raw = fs::read(&backup).unwrap();
        // Verify UTF-16LE BOM
        assert_eq!(&raw[0..2], &[0xFF, 0xFE]);

        // Verify preview and elevation detection
        let preview = preview_registry_backup(&backup, dir.path(), 4000).unwrap();
        assert!(preview.contains("Sandbox Test App"));
        assert!(!reg_backup_requires_elevation(&backup, dir.path()).unwrap());

        // Verify safe deletion removes our sandbox key
        delete_registry_item(&full_path, None).unwrap();
        assert!(hkcu.open_subkey(&test_subkey).is_err());

        // Verify in-app .reg restore brings the sandbox key right back!
        restore_registry_backup(&backup).unwrap();
        let restored = hkcu.open_subkey(&test_subkey).unwrap();
        let restored_name: String = restored.get_value("DisplayName").unwrap();
        assert_eq!(restored_name, "Sandbox Test App");

        // Clean up sandbox key and backup file
        delete_registry_item(&full_path, None).unwrap();
        delete_backup_file(&backup, dir.path()).unwrap();
        assert!(!backup.exists());
    }

    #[test]
    fn test_fs_safe_delete_sandbox() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("app_leftover");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("config.ini"), "hello").unwrap();

        let reboot = delete_fs_item(&target, false, false).unwrap();
        assert!(!reboot);
        assert!(!target.exists());
    }

    #[test]
    fn test_recycle_bin_failure_preserves_original_and_skips_direct_and_reboot_delete() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("important_readonly.txt");
        fs::write(&file, b"keep-me-intact").unwrap();

        // Mark readonly to ensure recycle failure does not even mutate file attributes.
        let mut perms = fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&file, perms).unwrap();

        let mut direct_delete_called = false;
        let mut reboot_delete_called = false;

        let res = delete_fs_item_with(
            &file,
            true,
            true,
            |_| Err("Simulated SHFileOperation Recycle Bin failure".to_string()),
            |_| {
                direct_delete_called = true;
                Ok(())
            },
            |_| {
                reboot_delete_called = true;
                Ok(())
            },
        );

        assert!(
            matches!(res, Err(CoreError::RecycleBinFailed(_))),
            "Expected RecycleBinFailed, got {:?}",
            res
        );
        assert!(
            !direct_delete_called,
            "Direct permanent deletion must not run when Recycle Bin fails"
        );
        assert!(
            !reboot_delete_called,
            "Reboot deletion must not run when Recycle Bin fails"
        );
        assert!(file.exists(), "Original file must remain intact");
        assert_eq!(fs::read(&file).unwrap(), b"keep-me-intact");
        assert!(
            fs::metadata(&file).unwrap().permissions().readonly(),
            "Readonly attribute must not be cleared on Recycle Bin failure"
        );

        // Explicit permanent deletion choice (use_recycle_bin = false) should remove the file.
        let perm_res = delete_fs_item(&file, false, false).unwrap();
        assert!(!perm_res);
        assert!(!file.exists());
    }

    #[cfg(windows)]
    #[test]
    fn test_export_registry_backup_detects_depth_truncation_over_24_levels() {
        struct RegCleanupGuard(String);
        impl Drop for RegCleanupGuard {
            fn drop(&mut self) {
                let hkcu = RegKey::predef(HKEY_CURRENT_USER);
                let _ = hkcu.delete_subkey_all(&self.0);
            }
        }

        let dir = tempdir().unwrap();
        let root_subkey = format!("Software\\Unbind_DepthTest_{}", uuid::Uuid::new_v4().simple());
        let _guard = RegCleanupGuard(root_subkey.clone());

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let mut current = root_subkey.clone();
        for level in 0..=26 {
            let (k, _) = hkcu.create_subkey(&current).unwrap();
            k.set_value("Level", &(level as u32)).unwrap();
            if level < 26 {
                current = format!("{}\\L{:02}", current, level + 1);
            }
        }

        let item = LeftoverItem {
            id: "deep-1".into(),
            kind: LeftoverKind::RegistryKey,
            path: format!("HKCU\\{}", root_subkey),
            value_name: None,
            size_bytes: 0,
            confidence: crate::models::ConfidenceLevel::High,
            reason: "Deep tree test".into(),
            reason_code: "unit_test".into(),
            reason_param: None,
            selected_by_default: true,
            requires_elevation: false,
            provenance: None,
            reg_action: None,
            previous_reg_value: None,
        };

        let result = export_registry_backup(&[item], "DeepTreeApp", dir.path()).unwrap();
        assert!(!result.complete, "Backup exceeding depth 24 must be marked incomplete");
        assert_eq!(result.items.len(), 1);
        assert!(!result.items[0].complete);
        assert!(
            result.items[0]
                .issues
                .iter()
                .any(|i| i.kind == RegistryBackupIssueKind::DepthLimitExceeded
                    && i.key_path.contains("\\L25")),
            "Expected DepthLimitExceeded issue mentioning L25, got {:?}",
            result.items[0].issues
        );
    }

    #[cfg(windows)]
    #[test]
    fn test_export_registry_backup_detects_subkey_open_and_enum_failures() {
        struct FaultyKey {
            fail_subkey_name: Option<String>,
            fail_enum_keys: bool,
            fail_enum_values: bool,
        }

        impl RegistryExportKey for FaultyKey {
            fn enum_values(&self) -> Vec<std::io::Result<(String, RegValue<'_>)>> {
                if self.fail_enum_values {
                    vec![Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "simulated value enum error",
                    ))]
                } else {
                    Vec::new()
                }
            }

            fn enum_subkey_names(&self) -> Vec<std::io::Result<String>> {
                if self.fail_enum_keys {
                    vec![Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "simulated subkey enum error",
                    ))]
                } else if let Some(ref name) = self.fail_subkey_name {
                    vec![Ok(name.clone())]
                } else {
                    Vec::new()
                }
            }

            fn open_subkey(&self, name: &str) -> std::io::Result<Box<dyn RegistryExportKey>> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("access denied opening {}", name),
                ))
            }

            fn get_raw_value(&self, _name: &str) -> std::io::Result<RegValue<'_>> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "access denied reading value",
                ))
            }
        }

        struct FaultyReader;
        impl RegistryExportReader for FaultyReader {
            fn open_root_key(
                &self,
                _hive: &str,
                subkey: &str,
            ) -> std::io::Result<Box<dyn RegistryExportKey>> {
                if subkey.ends_with("OpenFail") {
                    Ok(Box::new(FaultyKey {
                        fail_subkey_name: Some("ProtectedChild".to_string()),
                        fail_enum_keys: false,
                        fail_enum_values: false,
                    }))
                } else {
                    Ok(Box::new(FaultyKey {
                        fail_subkey_name: None,
                        fail_enum_keys: true,
                        fail_enum_values: true,
                    }))
                }
            }
        }

        let dir = tempdir().unwrap();
        let items = vec![
            LeftoverItem {
                id: "k1".into(),
                kind: LeftoverKind::RegistryKey,
                path: "HKCU\\Software\\TestOpenFail".into(),
                value_name: None,
                size_bytes: 0,
                confidence: crate::models::ConfidenceLevel::High,
                reason: "test".into(),
                reason_code: "test".into(),
                reason_param: None,
                selected_by_default: true,
                requires_elevation: false,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            },
            LeftoverItem {
                id: "k2".into(),
                kind: LeftoverKind::RegistryKey,
                path: "HKCU\\Software\\TestEnumFail".into(),
                value_name: None,
                size_bytes: 0,
                confidence: crate::models::ConfidenceLevel::High,
                reason: "test".into(),
                reason_code: "test".into(),
                reason_param: None,
                selected_by_default: true,
                requires_elevation: false,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            },
        ];

        let res = export_registry_backup_with_reader(&items, "FaultTest", dir.path(), &FaultyReader)
            .unwrap();
        assert!(!res.complete);
        assert_eq!(res.items.len(), 2);
        assert!(!res.items[0].complete);
        assert!(res.items[0].issues.iter().any(|i| {
            i.kind == RegistryBackupIssueKind::KeyOpenFailed
                && i.key_path.ends_with("\\ProtectedChild")
        }));
        assert!(!res.items[1].complete);
        assert!(res.items[1]
            .issues
            .iter()
            .any(|i| i.kind == RegistryBackupIssueKind::SubkeyEnumFailed));
        assert!(res.items[1]
            .issues
            .iter()
            .any(|i| i.kind == RegistryBackupIssueKind::ValueEnumFailed));
    }

    #[test]
    fn test_backup_path_containment_rejects_traversal_and_escape() {
        let root = tempdir().unwrap();
        let backup_dir = root.path().join("backups");
        let outside_dir = root.path().join("outside");
        fs::create_dir_all(&backup_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let outside_file = outside_dir.join("escaped.plist.json");
        fs::write(&outside_file, "{}").unwrap();

        // Direct escape outside backup_dir must fail.
        assert!(ensure_backup_path_contained(&outside_file, &backup_dir).is_err());

        // Parent directory traversal (`..`) must fail even if it lands inside backup_dir.
        let inside_file = backup_dir.join("legit.plist.json");
        fs::write(&inside_file, "{}").unwrap();
        let traversal = backup_dir.join("..").join("backups").join("legit.plist.json");
        assert!(ensure_backup_path_contained(&traversal, &backup_dir).is_err());

        // Regular file directly inside backup_dir succeeds.
        assert!(ensure_backup_path_contained(&inside_file, &backup_dir).is_ok());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link_escape = backup_dir.join("evil.plist.json");
            symlink(&outside_file, &link_escape).unwrap();
            assert!(ensure_backup_path_contained(&link_escape, &backup_dir).is_err());
            assert!(restore_registry_backup_contained(&link_escape, &backup_dir).is_err());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_plist_restore_rejects_symlink_and_parent_traversal_targets() {
        use base64::Engine as _;

        let root = tempdir().unwrap();
        let backup_dir = root.path().join("backups");
        fs::create_dir_all(&backup_dir).unwrap();

        let mut dict = plist::Dictionary::new();
        dict.insert("k".to_string(), plist::Value::String("v".to_string()));
        let mut plist_bytes = Vec::new();
        plist::Value::Dictionary(dict)
            .to_writer_xml(&mut plist_bytes)
            .unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&plist_bytes);

        // 1. Target containing `..` must be blocked.
        let traversal_backup = backup_dir.join("bad_traversal.plist.json");
        let bad_bundle = PlistBackupBundle {
            format_version: 1,
            app_name: "Test".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            entries: vec![PlistBackupRecord {
                original_path: format!("{}/../escape.plist", root.path().display()),
                kind: "preferencePlist".to_string(),
                content_base64: b64.clone(),
                xml_preview: String::new(),
            }],
        };
        fs::write(&traversal_backup, serde_json::to_string(&bad_bundle).unwrap()).unwrap();
        assert!(restore_registry_backup_contained(&traversal_backup, &backup_dir).is_err());

        // 2. Target that is itself a symlink must be blocked.
        let real_target = root.path().join("real.plist");
        fs::write(&real_target, b"original").unwrap();
        let symlink_target = root.path().join("link.plist");
        std::os::unix::fs::symlink(&real_target, &symlink_target).unwrap();
        let symlink_backup = backup_dir.join("bad_symlink.plist.json");
        let symlink_bundle = PlistBackupBundle {
            format_version: 1,
            app_name: "Test".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            entries: vec![PlistBackupRecord {
                original_path: symlink_target.to_string_lossy().to_string(),
                kind: "preferencePlist".to_string(),
                content_base64: b64,
                xml_preview: String::new(),
            }],
        };
        fs::write(
            &symlink_backup,
            serde_json::to_string(&symlink_bundle).unwrap(),
        )
        .unwrap();
        assert!(restore_registry_backup_contained(&symlink_backup, &backup_dir).is_err());
        assert_eq!(fs::read(&real_target).unwrap(), b"original");
    }

    #[test]
    fn test_protected_file_association_containers() {
        // Shared file-association containers must never be deleted as whole keys.
        assert!(is_protected_registry_key("HKCU", "Software\\RegisteredApplications"));
        assert!(is_protected_registry_key("HKLM", "SOFTWARE\\RegisteredApplications"));
        assert!(is_protected_registry_key("HKCU", "Software\\Classes\\Applications"));
        assert!(is_protected_registry_key("HKCU", "Software\\Classes\\.png"));
        assert!(is_protected_registry_key("HKCU", "Software\\Classes\\.png\\OpenWithProgids"));
        assert!(is_protected_registry_key("HKCU", "Software\\Classes\\.png\\OpenWithList"));
        assert!(is_protected_registry_key(
            "HKCU",
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts"
        ));
        assert!(is_protected_registry_key(
            "HKCU",
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png"
        ));
        assert!(is_protected_registry_key(
            "HKCU",
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png\\OpenWithProgids"
        ));
        assert!(is_protected_registry_key(
            "HKCU",
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png\\OpenWithList"
        ));
        assert!(is_protected_registry_key(
            "HKCU",
            "Software\\Microsoft\\Windows\\CurrentVersion\\ApplicationAssociationToasts"
        ));

        // App-specific ProgIDs, Applications\<exe>, and UserChoice subkeys ARE deletable.
        assert!(!is_protected_registry_key("HKCU", "Software\\Classes\\ImageGlass.AssocFile.PNG"));
        assert!(!is_protected_registry_key("HKCU", "Software\\Classes\\Applications\\ImageGlass.exe"));
        assert!(!is_protected_registry_key(
            "HKCU",
            "Software\\Classes\\.png\\OpenWithList\\ImageGlass.exe"
        ));
        assert!(!is_protected_registry_key(
            "HKCU",
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png\\UserChoice"
        ));
        assert!(!is_protected_registry_key(
            "HKCU",
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.png\\UserChoiceLatest"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn test_default_and_reg_none_value_backup_and_delete() {
        let test_subkey = format!("Software\\UnbindTest_AssocVals_{}", uuid::Uuid::new_v4());
        let full_path = format!("HKCU\\{}", test_subkey);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu.create_subkey(&test_subkey).unwrap();
        key.set_value("", &"DemoApp.AssocFile.PNG").unwrap();
        let none_val = RegValue {
            bytes: Vec::new().into(),
            vtype: REG_NONE,
        };
        key.set_raw_value("DemoApp.AssocFile.PNG", &none_val).unwrap();
        drop(key);

        struct Guard(String);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.0);
            }
        }
        let _guard = Guard(test_subkey.clone());

        let items = vec![
            LeftoverItem {
                id: "def-val".into(),
                kind: LeftoverKind::RegistryValue,
                path: full_path.clone(),
                value_name: Some(String::new()),
                size_bytes: 0,
                confidence: crate::models::ConfidenceLevel::High,
                reason: "Default ProgID".into(),
                reason_code: "file_ext_default_progid".into(),
                reason_param: Some("DemoApp.AssocFile.PNG".into()),
                selected_by_default: true,
                requires_elevation: false,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            },
            LeftoverItem {
                id: "none-val".into(),
                kind: LeftoverKind::RegistryValue,
                path: full_path.clone(),
                value_name: Some("DemoApp.AssocFile.PNG".into()),
                size_bytes: 0,
                confidence: crate::models::ConfidenceLevel::High,
                reason: "OpenWithProgids".into(),
                reason_code: "open_with_progid".into(),
                reason_param: Some(".png".into()),
                selected_by_default: true,
                requires_elevation: false,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            },
        ];

        let dir = tempdir().unwrap();
        let backup = export_registry_backup(&items, "DemoApp", dir.path()).unwrap();
        assert!(backup.complete);
        let backup_path = backup.backup_path.expect("backup .reg should be created");
        let raw_bytes = fs::read(&backup_path).unwrap();
        let utf16: Vec<u16> = raw_bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        let text = String::from_utf16_lossy(&utf16);
        assert!(text.contains("@=\"DemoApp.AssocFile.PNG\""));
        assert!(text.contains("\"DemoApp.AssocFile.PNG\"=hex(0):"));

        // Delete both values without deleting the key itself.
        delete_registry_item(&full_path, Some("")).unwrap();
        delete_registry_item(&full_path, Some("DemoApp.AssocFile.PNG")).unwrap();
        // Idempotent second delete succeeds cleanly.
        delete_registry_item(&full_path, Some("")).unwrap();

        let reopened = hkcu.open_subkey_with_flags(&test_subkey, KEY_READ).unwrap();
        assert!(reopened.get_raw_value("").is_err());
        assert!(reopened.get_raw_value("DemoApp.AssocFile.PNG").is_err());
    }
}
