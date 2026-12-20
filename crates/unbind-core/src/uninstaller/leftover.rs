#[cfg(windows)]
use crate::discovery::size::uwp_package_data_dir;
use crate::models::{
    AppKind, ConfidenceLevel, InstallTrace, InstalledApp, LeftoverItem, LeftoverKind,
};
#[cfg(not(target_os = "macos"))]
use crate::models::{Arch, InstallScope, PackageManagerKind};
#[cfg(windows)]
use crate::safety::{is_protected_registry_key, open_predef_hive, split_registry_path};
use crate::safety::{is_generic_token, is_protected_path, normalize_fs_path};
#[cfg(windows)]
use crate::startup::enumerate_third_party_scheduled_tasks;
#[cfg(not(target_os = "macos"))]
use crate::unlocker::resolve_shortcut_target;
#[cfg(windows)]
use rayon::prelude::*;
#[cfg(windows)]
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;
#[cfg(windows)]
use winreg::enums::*;
#[cfg(windows)]
use winreg::RegKey;

#[derive(Debug, Clone)]
pub struct SearchAnchors {
    pub app_name: String,
    pub clean_name: String,
    pub compact_name: String,
    pub publisher: String,
    pub kind: AppKind,
    pub install_dir: Option<PathBuf>,
    pub install_dir_norm: Option<String>,
    /// Normalized install path used for read-only reference matching in registry, shortcuts,
    /// services, and tasks even when `install_dir` is protected from direct filesystem deletion
    /// (for example a specific `WindowsApps\<PackageFullName>` package directory).
    pub reference_install_dir_norm: Option<String>,
    pub install_dir_leaf: Option<String>,
    pub product_code: Option<String>,
    pub registry_key: Option<String>,
    pub package_full_name: Option<String>,
    pub package_family_name: Option<String>,
    pub initial_exe_names: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct MatchHit {
    pub confidence: ConfidenceLevel,
    pub reason: String,
    pub reason_code: &'static str,
    pub reason_param: Option<String>,
}

#[cfg(windows)]
fn is_specific_windowsapps_package_dir(path: &Path) -> bool {
    let norm = normalize_fs_path(path);
    let system_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .to_lowercase();
    let prefix = format!("{}\\program files\\windowsapps\\", system_drive);
    if let Some(rest) = norm.strip_prefix(&prefix) {
        let first_seg = rest.split('\\').next().unwrap_or("").trim();
        first_seg.len() >= 4
    } else {
        false
    }
}

#[cfg(not(windows))]
fn is_specific_windowsapps_package_dir(_path: &Path) -> bool {
    false
}

/// Extract an executable or icon file path from a Windows registry command or icon string, e.g.
/// `"C:\Program Files\App\App.exe" "%1"`, `"C:\App\App.exe",0`, or `C:\Tools\App.exe %1`.
pub(crate) fn extract_command_target_path(raw: &str) -> Option<String> {
    #[cfg(not(target_os = "macos"))]
    let expanded = crate::discovery::win32::expand_env_vars(raw);
    #[cfg(target_os = "macos")]
    let expanded = raw.to_string();

    let trimmed = expanded.trim();
    if trimmed.is_empty() {
        return None;
    }

    let candidate = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").trim().to_string()
    } else {
        let without_at = trimmed.strip_prefix('@').unwrap_or(trimmed).trim();
        let lower = without_at.to_ascii_lowercase();
        let mut cut = None;
        for ext in [".exe", ".com", ".bat", ".cmd", ".ico", ".dll"] {
            if let Some(idx) = lower.find(ext) {
                let end = idx + ext.len();
                let next_ch = without_at.as_bytes().get(end).copied();
                if next_ch.is_none()
                    || matches!(next_ch, Some(b' ' | b'\t' | b',' | b'"' | b'\''))
                {
                    cut = Some(end);
                    break;
                }
            }
        }
        if let Some(end) = cut {
            without_at[..end].trim().to_string()
        } else {
            without_at
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(',')
                .trim()
                .to_string()
        }
    };

    let clean = candidate.trim_matches('"').trim();
    if clean.len() < 4 {
        return None;
    }
    let bytes = clean.as_bytes();
    let is_drive_abs =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/');
    let is_unc = clean.starts_with("\\\\");
    if is_drive_abs || is_unc {
        Some(clean.replace('/', "\\"))
    } else {
        None
    }
}

/// Extract a lowercase `.exe` basename from a path if it is specific to an application (excluding
/// Windows host processes, scripting runtimes, and generic installer/updater names).
pub(crate) fn extract_non_generic_exe_basename(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_matches('"');
    let base = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .trim()
        .to_ascii_lowercase();
    let stem = base.strip_suffix(".exe")?;
    if stem.len() < 3 || is_generic_token(stem) {
        return None;
    }
    if matches!(
        base.as_str(),
        "rundll32.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "explorer.exe"
            | "msiexec.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "mshta.exe"
            | "conhost.exe"
            | "dllhost.exe"
            | "svchost.exe"
            | "javaw.exe"
            | "java.exe"
            | "python.exe"
            | "pythonw.exe"
            | "node.exe"
            | "unins000.exe"
            | "unins001.exe"
            | "unins002.exe"
            | "squirrel.exe"
            | "elevate.exe"
    ) {
        return None;
    }
    Some(base)
}

/// Check whether `haystack_norm` contains `needle_norm` on Windows path boundaries so `d:\app`
/// matches `d:\app\foo.exe` and `"d:\app"`, but never `d:\apple\foo.exe`.
#[cfg(any(windows, test))]
pub(crate) fn text_contains_path_prefix(haystack_norm: &str, needle_norm: &str) -> bool {
    if needle_norm.len() < 8 || haystack_norm.len() < needle_norm.len() {
        return false;
    }
    let mut start = 0usize;
    while let Some(rel_idx) = haystack_norm[start..].find(needle_norm) {
        let idx = start + rel_idx;
        let before_ok = if idx == 0 {
            true
        } else {
            let prev = haystack_norm[..idx].chars().next_back().unwrap_or(' ');
            !prev.is_alphanumeric() && !matches!(prev, '\\' | '_' | '-')
        };
        let end = idx + needle_norm.len();
        let after_ok = if end == haystack_norm.len() {
            true
        } else {
            let next = haystack_norm[end..].chars().next().unwrap_or(' ');
            matches!(next, '\\' | '"' | '\'' | ' ' | '\t' | ',' | ';' | ')' | '\0')
        };
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn push_unique_exe(target: &mut Vec<String>, exe: String) {
    if !target.iter().any(|existing| existing == &exe) {
        target.push(exe);
    }
}

impl SearchAnchors {
    pub fn from_app(app: &InstalledApp) -> Self {
        let clean_name = strip_version_and_noise(&app.name);
        let compact_name: String = clean_name
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();

        let raw_install_path = if !app.install_location.trim().is_empty() {
            Some(PathBuf::from(app.install_location.trim()))
        } else {
            None
        };

        let install_dir = raw_install_path
            .as_ref()
            .filter(|p| !is_protected_path(p))
            .cloned();

        let install_dir_norm = install_dir.as_ref().map(|p| normalize_fs_path(p));
        let reference_install_dir_norm = install_dir_norm.clone().or_else(|| {
            raw_install_path
                .as_ref()
                .filter(|p| is_specific_windowsapps_package_dir(p))
                .map(|p| normalize_fs_path(p))
        });

        let install_dir_leaf = install_dir
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
            .filter(|s| !is_generic_token(s));

        let product_code = if app.product_code.trim().is_empty() {
            None
        } else {
            Some(app.product_code.trim().to_uppercase())
        };

        let registry_key = if app.registry_key.trim().is_empty() {
            None
        } else {
            Some(app.registry_key.trim().to_string())
        };

        let package_full_name = if app.package_full_name.trim().is_empty() {
            None
        } else {
            Some(app.package_full_name.trim().to_string())
        };

        let package_family_name = if app.package_family_name.trim().is_empty() {
            None
        } else {
            Some(app.package_family_name.trim().to_string())
        };

        let mut initial_exe_names = Vec::new();
        if let Some(icon_path) = extract_command_target_path(&app.display_icon) {
            if let Some(exe) = extract_non_generic_exe_basename(&icon_path) {
                push_unique_exe(&mut initial_exe_names, exe);
            }
        }
        let clean_lower = clean_name.trim().to_lowercase();
        if !is_generic_token(&clean_lower) && clean_lower.len() >= 4 {
            if !clean_lower.contains(char::is_whitespace) {
                if let Some(exe) = extract_non_generic_exe_basename(&format!("{}.exe", clean_lower))
                {
                    push_unique_exe(&mut initial_exe_names, exe);
                }
            }
            if compact_name.len() >= 4 {
                if let Some(exe) =
                    extract_non_generic_exe_basename(&format!("{}.exe", compact_name))
                {
                    push_unique_exe(&mut initial_exe_names, exe);
                }
            }
        }
        if let Some(ref leaf) = install_dir_leaf {
            let leaf_lower = leaf.trim().to_lowercase();
            if leaf_lower.len() >= 4 && !leaf_lower.contains(char::is_whitespace) {
                if let Some(exe) = extract_non_generic_exe_basename(&format!("{}.exe", leaf_lower))
                {
                    push_unique_exe(&mut initial_exe_names, exe);
                }
            }
            let leaf_compact: String = leaf_lower
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect();
            if leaf_compact.len() >= 4 {
                if let Some(exe) =
                    extract_non_generic_exe_basename(&format!("{}.exe", leaf_compact))
                {
                    push_unique_exe(&mut initial_exe_names, exe);
                }
            }
        }
        if let Some(ref pfn) = package_family_name {
            let pkg_name_part = pfn.split('_').next().unwrap_or("");
            if let Some(last_seg) = pkg_name_part.rsplit('.').next() {
                let seg_lower = last_seg.trim().to_lowercase();
                if seg_lower.len() >= 4 && !is_generic_token(&seg_lower) {
                    if let Some(exe) =
                        extract_non_generic_exe_basename(&format!("{}.exe", seg_lower))
                    {
                        push_unique_exe(&mut initial_exe_names, exe);
                    }
                }
            }
        }

        Self {
            app_name: app.name.clone(),
            clean_name,
            compact_name,
            publisher: app.publisher.trim().to_string(),
            kind: app.kind,
            install_dir,
            install_dir_norm,
            reference_install_dir_norm,
            install_dir_leaf,
            product_code,
            registry_key,
            package_full_name,
            package_family_name,
            initial_exe_names,
        }
    }

    /// Match strength against a candidate folder or registry key name.
    pub fn match_name(&self, candidate: &str) -> Option<MatchHit> {
        let cand_trim = candidate.trim();
        if cand_trim.len() < 3 || is_generic_token(cand_trim) {
            return None;
        }
        let cand_lower = cand_trim.to_lowercase();
        let cand_compact: String = cand_lower
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect();

        // 1. Exact ProductCode GUID match
        if let Some(guid) = &self.product_code {
            if cand_trim.eq_ignore_ascii_case(guid) {
                return Some(MatchHit {
                    confidence: ConfidenceLevel::High,
                    reason: "Matches MSI ProductCode".to_string(),
                    reason_code: "match_msi_guid",
                    reason_param: Some(guid.clone()),
                });
            }
        }

        // 2. Exact match with install folder leaf name
        if let Some(leaf) = &self.install_dir_leaf {
            if cand_lower == leaf.to_lowercase() {
                return Some(MatchHit {
                    confidence: ConfidenceLevel::High,
                    reason: format!("Exact match with install folder '{}'", leaf),
                    reason_code: "exact_install_folder",
                    reason_param: Some(leaf.clone()),
                });
            }
        }

        // 3. Exact match with cleaned app name (normal or compact)
        let clean_lower = self.clean_name.to_lowercase();
        if !is_generic_token(&clean_lower) {
            if cand_lower == clean_lower
                || (self.compact_name.len() >= 4 && cand_compact == self.compact_name)
            {
                return Some(MatchHit {
                    confidence: ConfidenceLevel::High,
                    reason: format!("Exact match with application name '{}'", self.clean_name),
                    reason_code: "exact_app_name",
                    reason_param: Some(self.clean_name.clone()),
                });
            }
            // Substring match requires longer anchor (>= 6 chars) to prevent false positives.
            if clean_lower.len() >= 6 && cand_lower.contains(&clean_lower) {
                return Some(MatchHit {
                    confidence: ConfidenceLevel::Medium,
                    reason: format!("Name contains '{}'", self.clean_name),
                    reason_code: "contains_app_name",
                    reason_param: Some(self.clean_name.clone()),
                });
            }
            if self.compact_name.len() >= 6 && cand_compact.contains(&self.compact_name) {
                return Some(MatchHit {
                    confidence: ConfidenceLevel::Medium,
                    reason: format!("Normalized name contains '{}'", self.compact_name),
                    reason_code: "contains_app_name",
                    reason_param: Some(self.compact_name.clone()),
                });
            }
        }

        None
    }

    pub fn publisher_matches_folder(&self, folder_name: &str) -> bool {
        if self.publisher.len() < 3 {
            return false;
        }
        let pub_clean = strip_company_suffix(&self.publisher).to_lowercase();
        let f_lower = folder_name.trim().to_lowercase();
        if pub_clean.len() < 3 || f_lower.len() < 3 {
            return false;
        }
        f_lower == pub_clean || (pub_clean.len() >= 5 && f_lower.contains(&pub_clean))
    }
}

/// Strip version suffixes and architecture noise from display names, e.g.:
/// "7-Zip 24.08 (x64 edition)" -> "7-Zip"
pub fn strip_version_and_noise(name: &str) -> String {
    let mut s = name.to_string();
    while let (Some(start), Some(end)) = (s.find('('), s.find(')')) {
        if end > start {
            s.replace_range(start..=end, " ");
        } else {
            break;
        }
    }

    let tokens: Vec<&str> = s
        .split_whitespace()
        .filter(|tok| {
            let lower = tok.to_lowercase();
            if matches!(
                lower.as_str(),
                "x64" | "x86" | "arm64" | "64-bit" | "32-bit" | "win64" | "win32" | "edition" | "setup"
            ) {
                return false;
            }
            let stripped = lower.trim_start_matches('v');
            let is_ver = !stripped.is_empty()
                && stripped.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-')
                && stripped.contains('.');
            !is_ver
        })
        .collect();

    let joined = tokens.join(" ").trim().to_string();
    if joined.is_empty() {
        name.trim().to_string()
    } else {
        joined
    }
}

fn strip_company_suffix(pub_name: &str) -> String {
    let cleaned = pub_name.replace([',', '.'], " ");
    let tokens: Vec<&str> = cleaned
        .split_whitespace()
        .filter(|t| {
            !matches!(
                t.to_lowercase().as_str(),
                "inc" | "llc" | "ltd" | "corp" | "corporation" | "co" | "gmbh" | "limited" | "sa" | "ag" | "bv"
            )
        })
        .collect();
    tokens.join(" ")
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn make_item(
    kind: LeftoverKind,
    path: String,
    value_name: Option<String>,
    size_bytes: u64,
    confidence: ConfidenceLevel,
    reason: String,
    reason_code: &str,
    reason_param: Option<String>,
    selected_by_default: bool,
    requires_elevation: bool,
) -> LeftoverItem {
    LeftoverItem {
        id: Uuid::new_v4().to_string(),
        kind,
        path,
        value_name,
        size_bytes,
        confidence,
        reason,
        reason_code: reason_code.to_string(),
        reason_param,
        selected_by_default,
        requires_elevation,
        provenance: None,
        reg_action: None,
        previous_reg_value: None,
    }
}

/// Run a multi-threaded deep leftover scan for an installed (or recently uninstalled) app.
#[cfg(windows)]
pub fn scan_leftovers(app: &InstalledApp, trace: Option<&InstallTrace>) -> Vec<LeftoverItem> {
    let anchors = SearchAnchors::from_app(app);

    let ((fs_items, reg_items), task_items) = rayon::join(
        || {
            rayon::join(
                || scan_filesystem_leftovers(&anchors),
                || scan_registry_leftovers(&anchors),
            )
        },
        || scan_scheduled_task_leftovers(&anchors),
    );

    let mut combined = Vec::with_capacity(fs_items.len() + reg_items.len() + task_items.len() + 16);
    combined.extend(reg_items);
    combined.extend(fs_items);
    combined.extend(task_items);

    // Merge recorded Install Tracker trace items (if any still exist on disk/registry/SCM/tasks).
    if let Some(tr) = trace {
        append_trace_leftovers(tr, &mut combined);
    }

    // Deduplicate by (kind, normalized path, value_name).
    let mut seen = HashSet::new();
    let mut deduped = Vec::with_capacity(combined.len());
    for item in combined {
        let key = format!(
            "{:?}|{}|{}",
            item.kind,
            item.path.to_lowercase(),
            item.value_name.as_deref().unwrap_or("").to_lowercase()
        );
        if seen.insert(key) {
            deduped.push(item);
        }
    }

    // Sort High confidence first, then path alphabetically.
    deduped.sort_by(|a, b| {
        let conf_ord = |c: ConfidenceLevel| match c {
            ConfidenceLevel::High => 0,
            ConfidenceLevel::Medium => 1,
            ConfidenceLevel::Protected => 2,
        };
        conf_ord(a.confidence)
            .cmp(&conf_ord(b.confidence))
            .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
    });

    deduped
}

#[cfg(target_os = "macos")]
pub fn scan_leftovers(app: &InstalledApp, trace: Option<&InstallTrace>) -> Vec<LeftoverItem> {
    crate::uninstaller::macos_leftover::scan_macos_leftovers(app, trace)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn scan_leftovers(_app: &InstalledApp, _trace: Option<&InstallTrace>) -> Vec<LeftoverItem> {
    Vec::new()
}

/// Build a synthetic InstalledApp target from any dropped file, shortcut, `.app`, or folder path
/// for Force Removal.
#[cfg(target_os = "macos")]
pub fn build_force_target_from_path(raw_path: &Path) -> InstalledApp {
    crate::uninstaller::macos_leftover::build_macos_force_target_from_path(raw_path)
}

#[cfg(not(target_os = "macos"))]
pub fn build_force_target_from_path(raw_path: &Path) -> InstalledApp {
    let resolved = if raw_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("lnk"))
        .unwrap_or(false)
    {
        resolve_shortcut_target(raw_path).unwrap_or_else(|| raw_path.to_path_buf())
    } else {
        raw_path.to_path_buf()
    };

    let treat_as_dir_or_name =
        resolved.is_dir() || (!resolved.exists() && resolved.extension().is_none());

    let (install_dir, display_name) = if treat_as_dir_or_name {
        let name = resolved
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown App")
            .to_string();
        let has_parent_dir = resolved
            .parent()
            .map(|p| !p.as_os_str().is_empty())
            .unwrap_or(false);
        let dir = if has_parent_dir && !is_protected_path(&resolved) {
            resolved.to_string_lossy().to_string()
        } else {
            String::new()
        };
        (dir, name)
    } else {
        let stem = resolved
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown App")
            .to_string();
        let dir = resolved
            .parent()
            .filter(|p| !is_protected_path(p))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let dir_name = Path::new(&dir)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !is_generic_token(s))
            .map(|s| s.to_string())
            .unwrap_or(stem);
        (dir, dir_name)
    };

    InstalledApp {
        id: format!("force:{}", Uuid::new_v4()),
        name: display_name,
        publisher: String::new(),
        version: String::new(),
        install_date: String::new(),
        estimated_size_kb: 0,
        install_location: install_dir,
        uninstall_string: String::new(),
        quiet_uninstall_string: String::new(),
        display_icon: resolved.to_string_lossy().to_string(),
        url_info_about: String::new(),
        registry_key: String::new(),
        registry_hive: String::new(),
        registry_view: String::new(),
        product_code: String::new(),
        package_full_name: String::new(),
        package_family_name: String::new(),
        kind: AppKind::Win32,
        scope: InstallScope::Machine,
        arch: Arch::X64,
        is_system_component: false,
        is_windows_update: false,
        is_valid_entry: true,
        has_uninstaller: false,
        tracked_trace_id: None,
        package_manager: PackageManagerKind::None,
        size_measured: false,
        bundle_id: String::new(),
        cask_token: String::new(),
    }
}

#[cfg(windows)]
fn scan_filesystem_leftovers(anchors: &SearchAnchors) -> Vec<LeftoverItem> {
    let mut items = Vec::new();

    // 1. Original install directory itself (if still present and safe).
    if let Some(dir) = &anchors.install_dir {
        if dir.exists() && !is_protected_path(dir) {
            let size = compute_dir_size_bounded(dir, 5000);
            let req_elev = path_likely_needs_elevation(dir);
            items.push(make_item(
                if dir.is_dir() {
                    LeftoverKind::Directory
                } else {
                    LeftoverKind::File
                },
                dir.to_string_lossy().to_string(),
                None,
                size,
                ConfidenceLevel::High,
                "Remaining installation directory".to_string(),
                "remaining_install_dir",
                None,
                true,
                req_elev,
            ));
        }
    }

    // 1b. UWP / Store App user data directory under %LOCALAPPDATA%\Packages\<PackageFamilyName>.
    if anchors.kind == AppKind::StoreApp {
        if let Some(pfn) = &anchors.package_family_name {
            if let Some(pkg_data) = uwp_package_data_dir(pfn) {
                if !is_protected_path(&pkg_data) {
                    let size = compute_dir_size_bounded(&pkg_data, 5000);
                    items.push(make_item(
                        LeftoverKind::Directory,
                        pkg_data.to_string_lossy().to_string(),
                        None,
                        size,
                        ConfidenceLevel::High,
                        format!("Microsoft Store app data folder ({})", pfn),
                        "uwp_package_data",
                        Some(pfn.clone()),
                        true,
                        false,
                    ));
                }
            }
        }
    }

    // 2. Standard app data & installation containers.
    let mut containers: Vec<PathBuf> = Vec::new();
    for var in ["APPDATA", "LOCALAPPDATA", "ProgramData", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(v) = std::env::var(var) {
            let p = PathBuf::from(v);
            if p.is_dir() {
                containers.push(p);
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let local_low = PathBuf::from(&profile).join("AppData\\LocalLow");
        if local_low.is_dir() {
            containers.push(local_low);
        }
        let local_programs = PathBuf::from(&profile).join("AppData\\Local\\Programs");
        if local_programs.is_dir() {
            containers.push(local_programs);
        }
    }

    let scanned_containers: Vec<LeftoverItem> = containers
        .par_iter()
        .flat_map(|container| scan_fs_container(container, anchors))
        .collect();
    items.extend(scanned_containers);

    // 3. Shortcuts on Desktop & Start Menu.
    let mut shortcut_dirs = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        shortcut_dirs.push(PathBuf::from(&profile).join("Desktop"));
        shortcut_dirs.push(
            PathBuf::from(&profile)
                .join("AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs"),
        );
    }
    if let Ok(pub_dir) = std::env::var("PUBLIC") {
        shortcut_dirs.push(PathBuf::from(pub_dir).join("Desktop"));
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        shortcut_dirs
            .push(PathBuf::from(pd).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }

    for sc_dir in shortcut_dirs {
        if sc_dir.is_dir() {
            scan_shortcuts_dir(&sc_dir, anchors, &mut items);
        }
    }

    items
}

#[cfg(windows)]
fn scan_fs_container(container: &Path, anchors: &SearchAnchors) -> Vec<LeftoverItem> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(container) else {
        return found;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || is_protected_path(&path) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if let Some(inst_norm) = &anchors.install_dir_norm {
            if normalize_fs_path(&path) == *inst_norm {
                continue;
            }
        }

        if let Some(hit) = anchors.match_name(name) {
            let size = compute_dir_size_bounded(&path, 3000);
            found.push(make_item(
                LeftoverKind::Directory,
                path.to_string_lossy().to_string(),
                None,
                size,
                hit.confidence,
                hit.reason,
                hit.reason_code,
                hit.reason_param,
                hit.confidence == ConfidenceLevel::High,
                path_likely_needs_elevation(&path),
            ));
            continue;
        }

        // Check 2nd-level child inside a matching vendor/publisher directory.
        if anchors.publisher_matches_folder(name) {
            if let Ok(sub_entries) = fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    let sub_path = sub.path();
                    if is_protected_path(&sub_path) {
                        continue;
                    }
                    let Some(sub_name) = sub_path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if let Some(hit) = anchors.match_name(sub_name) {
                        let size = if sub_path.is_dir() {
                            compute_dir_size_bounded(&sub_path, 3000)
                        } else {
                            sub.metadata().map(|m| m.len()).unwrap_or(0)
                        };
                        found.push(make_item(
                            if sub_path.is_dir() {
                                LeftoverKind::Directory
                            } else {
                                LeftoverKind::File
                            },
                            sub_path.to_string_lossy().to_string(),
                            None,
                            size,
                            hit.confidence,
                            format!("{} (under publisher folder)", hit.reason),
                            "publisher_subdir_match",
                            hit.reason_param,
                            hit.confidence == ConfidenceLevel::High,
                            path_likely_needs_elevation(&sub_path),
                        ));
                    }
                }
            }
        }
    }
    found
}

#[cfg(windows)]
fn scan_shortcuts_dir(dir: &Path, anchors: &SearchAnchors, out: &mut Vec<LeftoverItem>) {
    for entry in walkdir::WalkDir::new(dir)
        .max_depth(3)
        .into_iter()
        .flatten()
    {
        let p = entry.path();
        if p == dir || is_protected_path(p) {
            continue;
        }

        if p.is_dir() {
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if let Some(hit) = anchors.match_name(name) {
                    out.push(make_item(
                        LeftoverKind::Shortcut,
                        p.to_string_lossy().to_string(),
                        None,
                        compute_dir_size_bounded(p, 200),
                        hit.confidence,
                        format!("Start Menu folder: {}", hit.reason),
                        "start_menu_folder",
                        hit.reason_param,
                        hit.confidence == ConfidenceLevel::High,
                        path_likely_needs_elevation(p),
                    ));
                }
            }
            continue;
        }

        if !p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            .unwrap_or(false)
        {
            continue;
        }

        let mut matched: Option<MatchHit> = None;
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            matched = anchors.match_name(stem);
        }
        if matched.is_none() {
            if let (Some(inst_norm), Some(target)) = (
                &anchors.reference_install_dir_norm,
                resolve_shortcut_target(p),
            ) {
                let t_norm = normalize_fs_path(&target);
                if text_contains_path_prefix(&t_norm, inst_norm) {
                    matched = Some(MatchHit {
                        confidence: ConfidenceLevel::High,
                        reason: "Shortcut targets uninstalled application directory".to_string(),
                        reason_code: "shortcut_target_match",
                        reason_param: None,
                    });
                }
            }
        }

        if let Some(hit) = matched {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(make_item(
                LeftoverKind::Shortcut,
                p.to_string_lossy().to_string(),
                None,
                size,
                hit.confidence,
                hit.reason,
                hit.reason_code,
                hit.reason_param,
                hit.confidence == ConfidenceLevel::High,
                path_likely_needs_elevation(p),
            ));
        }
    }
}

#[cfg(windows)]
fn scan_registry_leftovers(anchors: &SearchAnchors) -> Vec<LeftoverItem> {
    let mut items = Vec::new();

    // 1. Original Uninstall registry key if still lingering.
    if let Some(reg_path) = &anchors.registry_key {
        if let Some((hive, subkey)) = split_registry_path(reg_path) {
            if !is_protected_registry_key(&hive, &subkey) {
                if let Ok(root) = open_predef_hive(&hive) {
                    if root.open_subkey_with_flags(&subkey, KEY_READ).is_ok() {
                        items.push(make_item(
                            LeftoverKind::RegistryKey,
                            reg_path.clone(),
                            None,
                            0,
                            ConfidenceLevel::High,
                            "Remaining Uninstall registry entry".to_string(),
                            "remaining_uninstall_reg",
                            None,
                            true,
                            hive.eq_ignore_ascii_case("HKLM"),
                        ));
                    }
                }
            }
        }
    }

    // 2. Software trees (HKCU\Software, HKLM\SOFTWARE, HKLM\SOFTWARE\WOW6432Node).
    let sw_roots = [
        ("HKCU", HKEY_CURRENT_USER, "Software", KEY_READ | KEY_WOW64_64KEY, false),
        ("HKLM", HKEY_LOCAL_MACHINE, "SOFTWARE", KEY_READ | KEY_WOW64_64KEY, true),
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\WOW6432Node",
            KEY_READ | KEY_WOW64_64KEY,
            true,
        ),
    ];

    for (hive_name, hkey, base_sub, flags, needs_elev) in sw_roots {
        let root = RegKey::predef(hkey);
        let Ok(base) = root.open_subkey_with_flags(base_sub, flags) else {
            continue;
        };

        for sub_name in base.enum_keys().flatten() {
            let full_sub = format!("{}\\{}", base_sub, sub_name);
            if is_protected_registry_key(hive_name, &full_sub) {
                continue;
            }
            if let Some(hit) = anchors.match_name(&sub_name) {
                items.push(make_item(
                    LeftoverKind::RegistryKey,
                    format!("{}\\{}", hive_name, full_sub),
                    None,
                    0,
                    hit.confidence,
                    hit.reason,
                    hit.reason_code,
                    hit.reason_param,
                    hit.confidence == ConfidenceLevel::High,
                    needs_elev,
                ));
                continue;
            }

            if anchors.publisher_matches_folder(&sub_name) {
                if let Ok(vendor_key) = base.open_subkey_with_flags(&sub_name, flags) {
                    for child in vendor_key.enum_keys().flatten() {
                        let child_sub = format!("{}\\{}", full_sub, child);
                        if is_protected_registry_key(hive_name, &child_sub) {
                            continue;
                        }
                        if let Some(hit) = anchors.match_name(&child) {
                            items.push(make_item(
                                LeftoverKind::RegistryKey,
                                format!("{}\\{}", hive_name, child_sub),
                                None,
                                0,
                                hit.confidence,
                                format!("{} (under publisher key)", hit.reason),
                                "publisher_subkey_match",
                                hit.reason_param,
                                hit.confidence == ConfidenceLevel::High,
                                needs_elev,
                            ));
                        }
                    }
                }
            }
        }
    }

    // 3. Startup Run values (64/32-bit), App Paths, Services, and Shell Context Menus referencing
    // the application's install directory (including Store package WindowsApps directories).
    if let Some(inst_norm) = &anchors.reference_install_dir_norm {
        if inst_norm.len() >= 8 {
            scan_reg_values_referencing_path(
                "HKCU",
                HKEY_CURRENT_USER,
                "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
                inst_norm,
                false,
                "Startup entry references uninstalled directory",
                "startup_run_ref",
                &mut items,
            );
            scan_reg_values_referencing_path(
                "HKLM",
                HKEY_LOCAL_MACHINE,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run",
                inst_norm,
                true,
                "Machine startup entry references uninstalled directory",
                "startup_run_ref",
                &mut items,
            );
            scan_reg_values_referencing_path(
                "HKLM",
                HKEY_LOCAL_MACHINE,
                "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run",
                inst_norm,
                true,
                "32-bit machine startup entry references uninstalled directory",
                "startup_run_ref",
                &mut items,
            );
            scan_app_paths(inst_norm, &mut items);
            scan_services_referencing_path(inst_norm, &mut items);
            scan_shell_context_menus(inst_norm, &mut items);
        }
    }

    // 4. Windows file associations, ProgIDs, Open With lists, UserChoice, RegisteredApplications,
    // ApplicationAssociationToasts, and MuiCache (works for Win32, MSI, Store/MSIX, and Force Removal).
    scan_file_association_leftovers(anchors, &mut items);

    items
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn scan_reg_values_referencing_path(
    hive_name: &str,
    hkey: winreg::HKEY,
    subkey: &str,
    inst_norm: &str,
    needs_elev: bool,
    reason: &str,
    reason_code: &str,
    out: &mut Vec<LeftoverItem>,
) {
    let root = RegKey::predef(hkey);
    let Ok(key) = root.open_subkey_with_flags(subkey, KEY_READ) else {
        return;
    };
    for (val_name, val) in key.enum_values().flatten() {
        let name_norm = val_name.replace('/', "\\").to_lowercase();
        let data_norm = val.to_string().replace('/', "\\").to_lowercase();
        if text_contains_path_prefix(&name_norm, inst_norm)
            || text_contains_path_prefix(&data_norm, inst_norm)
        {
            out.push(make_item(
                LeftoverKind::RegistryValue,
                format!("{}\\{}", hive_name, subkey),
                Some(val_name),
                0,
                ConfidenceLevel::High,
                reason.to_string(),
                reason_code,
                None,
                true,
                needs_elev,
            ));
        }
    }
}

#[cfg(windows)]
fn scan_app_paths(inst_norm: &str, out: &mut Vec<LeftoverItem>) {
    let base_sub = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths";
    for (hive_name, hkey, needs_elev) in [
        ("HKCU", HKEY_CURRENT_USER, false),
        ("HKLM", HKEY_LOCAL_MACHINE, true),
    ] {
        let root = RegKey::predef(hkey);
        let Ok(key) = root.open_subkey_with_flags(base_sub, KEY_READ) else {
            continue;
        };
        for exe_key_name in key.enum_keys().flatten() {
            if let Ok(sub) = key.open_subkey_with_flags(&exe_key_name, KEY_READ) {
                let default_val: String = sub.get_value("").unwrap_or_default();
                let path_val: String = sub.get_value("Path").unwrap_or_default();
                let d_norm = default_val.replace('/', "\\").to_lowercase();
                let p_norm = path_val.replace('/', "\\").to_lowercase();
                if text_contains_path_prefix(&d_norm, inst_norm)
                    || text_contains_path_prefix(&p_norm, inst_norm)
                {
                    out.push(make_item(
                        LeftoverKind::RegistryKey,
                        format!("{}\\{}\\{}", hive_name, base_sub, exe_key_name),
                        None,
                        0,
                        ConfidenceLevel::High,
                        "App Paths registration references uninstalled directory".to_string(),
                        "app_paths_ref",
                        None,
                        true,
                        needs_elev,
                    ));
                }
            }
        }
    }
}

#[cfg(windows)]
fn scan_services_referencing_path(inst_norm: &str, out: &mut Vec<LeftoverItem>) {
    let base_sub = "SYSTEM\\CurrentControlSet\\Services";
    let root = RegKey::predef(HKEY_LOCAL_MACHINE);
    let Ok(key) = root.open_subkey_with_flags(base_sub, KEY_READ) else {
        return;
    };
    for svc_name in key.enum_keys().flatten() {
        if let Ok(sub) = key.open_subkey_with_flags(&svc_name, KEY_READ) {
            let img: String = sub.get_value("ImagePath").unwrap_or_default();
            let norm = img.replace('/', "\\").to_lowercase();
            if !norm.is_empty() && text_contains_path_prefix(&norm, inst_norm) {
                out.push(make_item(
                    LeftoverKind::Service,
                    format!("HKLM\\{}\\{}", base_sub, svc_name),
                    None,
                    0,
                    ConfidenceLevel::Medium,
                    format!("Windows Service '{}' references application folder", svc_name),
                    "service_ref",
                    Some(svc_name),
                    false,
                    true,
                ));
            }
        }
    }
}

/// Scan Explorer shell context menu verbs under HKCU\Software\Classes and HKLM\SOFTWARE\Classes
/// referencing `inst_norm`.
#[cfg(windows)]
fn scan_shell_context_menus(inst_norm: &str, out: &mut Vec<LeftoverItem>) {
    let shell_parents = [
        "Software\\Classes\\*\\shell",
        "Software\\Classes\\Directory\\shell",
        "Software\\Classes\\Directory\\Background\\shell",
    ];
    for (hive_name, hkey, needs_elev) in [
        ("HKCU", HKEY_CURRENT_USER, false),
        ("HKLM", HKEY_LOCAL_MACHINE, true),
    ] {
        let root = RegKey::predef(hkey);
        for parent_sub in shell_parents {
            let Ok(parent_key) = root.open_subkey_with_flags(parent_sub, KEY_READ) else {
                continue;
            };
            for verb in parent_key.enum_keys().flatten() {
                if verb.starts_with("Unbind") {
                    continue;
                }
                let Ok(verb_key) = parent_key.open_subkey_with_flags(&verb, KEY_READ) else {
                    continue;
                };
                let icon: String = verb_key.get_value("Icon").unwrap_or_default();
                let cmd: String = verb_key
                    .open_subkey_with_flags("command", KEY_READ)
                    .ok()
                    .and_then(|c| c.get_value("").ok())
                    .unwrap_or_default();

                let icon_norm = icon.replace('/', "\\").to_lowercase();
                let cmd_norm = cmd.replace('/', "\\").to_lowercase();
                if text_contains_path_prefix(&cmd_norm, inst_norm)
                    || text_contains_path_prefix(&icon_norm, inst_norm)
                {
                    let full_sub = format!("{}\\{}", parent_sub, verb);
                    if !is_protected_registry_key(hive_name, &full_sub) {
                        out.push(make_item(
                            LeftoverKind::RegistryKey,
                            format!("{}\\{}", hive_name, full_sub),
                            None,
                            0,
                            ConfidenceLevel::High,
                            format!("Explorer context menu '{}' references application", verb),
                            "shell_context_menu",
                            Some(verb),
                            true,
                            needs_elev,
                        ));
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandTargetStatus {
    PointsToUninstalledDir,
    DeadPath(String),
    LiveExternalPath(String),
    Unknown,
}

#[cfg(windows)]
fn command_references_anchor(raw: &str, anchors: &SearchAnchors) -> bool {
    let expanded = crate::discovery::win32::expand_env_vars(raw);
    let norm = expanded.replace('/', "\\").to_lowercase();
    if let Some(ref inst_norm) = anchors.reference_install_dir_norm {
        if text_contains_path_prefix(&norm, inst_norm) {
            return true;
        }
    }
    if anchors.kind == AppKind::StoreApp {
        if let Some(ref pfn) = anchors.package_full_name {
            if pfn.len() >= 8 && norm.contains(&pfn.to_lowercase()) {
                return true;
            }
        }
        if let Some(ref fam) = anchors.package_family_name {
            if fam.len() >= 8 && norm.contains(&fam.to_lowercase()) {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
fn classify_command_target(raw: &str, anchors: &SearchAnchors) -> CommandTargetStatus {
    if raw.trim().is_empty() {
        return CommandTargetStatus::Unknown;
    }
    if command_references_anchor(raw, anchors) {
        return CommandTargetStatus::PointsToUninstalledDir;
    }
    if let Some(target_path) = extract_command_target_path(raw) {
        if Path::new(&target_path).exists() {
            CommandTargetStatus::LiveExternalPath(target_path)
        } else {
            CommandTargetStatus::DeadPath(target_path)
        }
    } else {
        CommandTargetStatus::Unknown
    }
}

#[cfg(windows)]
fn is_builtin_or_container_class(name_lower: &str) -> bool {
    if name_lower.is_empty() || name_lower.starts_with('.') {
        return true;
    }
    matches!(
        name_lower,
        "*" | "allfilesystemobjects"
            | "appid"
            | "applications"
            | "activatableclasses"
            | "batfile"
            | "chm.file"
            | "clsid"
            | "cmdfile"
            | "comfile"
            | "cplfile"
            | "directory"
            | "dllfile"
            | "drive"
            | "drvfile"
            | "exefile"
            | "extensions"
            | "folder"
            | "giffile"
            | "hlpfile"
            | "htmlfile"
            | "icofile"
            | "inffile"
            | "inifile"
            | "installer"
            | "interface"
            | "jpegfile"
            | "jpgfile"
            | "lnkfile"
            | "local settings"
            | "mime"
            | "mscfile"
            | "msi.package"
            | "msi.patch"
            | "ocxfile"
            | "packagedcom"
            | "piffile"
            | "pngfile"
            | "regfile"
            | "scrfile"
            | "svgfile"
            | "sysfile"
            | "systemfileassociations"
            | "tiffile"
            | "txtfile"
            | "typelib"
            | "unknown"
            | "virtualstore"
            | "vxdfile"
            | "webpfile"
            | "wow6432node"
            | "xmlfile"
            | "bmpfile"
    )
}

#[cfg(windows)]
fn match_progid_name(progid: &str, anchors: &SearchAnchors) -> Option<MatchHit> {
    let trimmed = progid.trim();
    let lower = trimmed.to_lowercase();
    if is_builtin_or_container_class(&lower) {
        return None;
    }

    // Check first dot-separated namespace segment (e.g., "ImageGlass" in "ImageGlass.AssocFile.PNG").
    if let Some((first_seg, _rest)) = trimmed.split_once('.') {
        if let Some(hit) = anchors.match_name(first_seg) {
            if hit.confidence == ConfidenceLevel::High {
                return Some(hit);
            }
        }
    }

    // Check underscore/hyphen prefix (e.g., "ImageGlass_PNG", "SumatraPDF-file").
    for sep in ['_', '-'] {
        if let Some((first_seg, _rest)) = trimmed.split_once(sep) {
            if let Some(hit) = anchors.match_name(first_seg) {
                if hit.confidence == ConfidenceLevel::High {
                    return Some(hit);
                }
            }
        }
    }

    anchors.match_name(trimmed)
}

#[cfg(windows)]
fn read_progid_command_and_icon(key: &RegKey) -> (String, String) {
    let mut cmd: String = String::new();
    if let Ok(shell_key) = key.open_subkey_with_flags("shell", KEY_READ) {
        let default_verb: String = shell_key.get_value("").unwrap_or_default();
        let mut candidate_verbs: Vec<String> = Vec::with_capacity(5);
        if !default_verb.trim().is_empty() {
            candidate_verbs.push(default_verb.trim().to_string());
        }
        for v in ["open", "edit", "view", "play"] {
            if !candidate_verbs.iter().any(|x| x.eq_ignore_ascii_case(v)) {
                candidate_verbs.push(v.to_string());
            }
        }
        for verb in candidate_verbs {
            let path = format!("{}\\command", verb);
            if let Ok(cmd_key) = shell_key.open_subkey_with_flags(&path, KEY_READ) {
                let val: String = cmd_key.get_value("").unwrap_or_default();
                if !val.trim().is_empty() {
                    cmd = val;
                    break;
                }
            }
        }
    }

    let icon: String = key
        .open_subkey_with_flags("DefaultIcon", KEY_READ)
        .ok()
        .and_then(|k| k.get_value("").ok())
        .unwrap_or_default();

    (cmd, icon)
}

#[cfg(windows)]
fn matches_assoc_identity(
    candidate: &str,
    anchors: &SearchAnchors,
    matched_progids: &HashSet<String>,
    matched_app_exes: &HashSet<String>,
) -> bool {
    let lower = candidate.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    if matched_progids.contains(&lower) {
        return true;
    }
    if let Some(exe) = lower.strip_prefix("applications\\") {
        if matched_app_exes.contains(exe) {
            return true;
        }
    }
    if anchors.kind == AppKind::StoreApp {
        if let Some(ref pfn) = anchors.package_family_name {
            let pfn_prefix = format!("{}!", pfn.to_lowercase());
            if lower.starts_with(&pfn_prefix) {
                return true;
            }
        }
    }
    false
}

/// Scan Windows file associations, ProgIDs, Open With registrations, UserChoice defaults,
/// RegisteredApplications, ApplicationAssociationToasts, and stale MuiCache entries.
#[cfg(windows)]
fn scan_file_association_leftovers(anchors: &SearchAnchors, out: &mut Vec<LeftoverItem>) {
    let mut matched_progids: HashSet<String> = HashSet::new();
    let mut matched_app_exes: HashSet<String> = anchors.initial_exe_names.iter().cloned().collect();

    // 1. RegisteredApplications + Capabilities\FileAssociations / URLAssociations.
    scan_registered_applications(anchors, &mut matched_progids, &mut matched_app_exes, out);

    // 2. ProgID keys under HKCU\Software\Classes and HKLM\SOFTWARE\Classes.
    scan_classes_progids(anchors, &mut matched_progids, &mut matched_app_exes, out);

    // 3. Software\Classes\Applications\<exe> registrations.
    scan_applications_keys(anchors, &mut matched_app_exes, out);

    // 4. Software\Classes\.<ext> (default) values, OpenWithProgids values, and OpenWithList keys.
    if !matched_progids.is_empty() || !matched_app_exes.is_empty() {
        scan_classes_extensions(&matched_progids, &matched_app_exes, out);
    }

    // 5. Explorer\FileExts\.<ext> (OpenWithProgids, OpenWithList, UserChoice, UserChoiceLatest)
    //    and Shell\Associations\UrlAssociations\<proto> (UserChoice, UserChoiceLatest).
    if !matched_progids.is_empty()
        || !matched_app_exes.is_empty()
        || (anchors.kind == AppKind::StoreApp && anchors.package_family_name.is_some())
    {
        scan_explorer_file_exts(anchors, &matched_progids, &matched_app_exes, out);
        scan_url_associations(anchors, &matched_progids, &matched_app_exes, out);
        scan_association_toasts(anchors, &matched_progids, &matched_app_exes, out);
    }

    // 6. MuiCache entries referencing either the uninstalled directory or dead executables.
    scan_muicache_leftovers(anchors, &matched_app_exes, out);
}

#[cfg(windows)]
fn scan_registered_applications(
    anchors: &SearchAnchors,
    matched_progids: &mut HashSet<String>,
    matched_app_exes: &mut HashSet<String>,
    out: &mut Vec<LeftoverItem>,
) {
    let reg_app_roots = [
        (
            "HKCU",
            HKEY_CURRENT_USER,
            "Software\\RegisteredApplications",
            false,
        ),
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\RegisteredApplications",
            true,
        ),
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\WOW6432Node\\RegisteredApplications",
            true,
        ),
    ];

    for (hive_name, hkey, base_sub, needs_elev) in reg_app_roots {
        let root = RegKey::predef(hkey);
        let Ok(reg_apps_key) = root.open_subkey_with_flags(base_sub, KEY_READ | KEY_WOW64_64KEY)
        else {
            continue;
        };

        for (val_name, val) in reg_apps_key.enum_values().flatten() {
            let cap_subkey = val.to_string().trim().trim_matches('\\').to_string();
            if cap_subkey.is_empty() {
                continue;
            }

            let name_hit = anchors.match_name(&val_name);
            let cap_key_opt = root
                .open_subkey_with_flags(&cap_subkey, KEY_READ | KEY_WOW64_64KEY)
                .or_else(|_| root.open_subkey_with_flags(&cap_subkey, KEY_READ | KEY_WOW64_32KEY))
                .ok();

            if let Some(cap_key) = cap_key_opt {
                let app_display_name: String = cap_key.get_value("ApplicationName").unwrap_or_default();
                let app_icon: String = cap_key.get_value("ApplicationIcon").unwrap_or_default();
                let icon_status = classify_command_target(&app_icon, anchors);

                // Never touch a RegisteredApplications entry owned by another still-installed binary.
                if matches!(icon_status, CommandTargetStatus::LiveExternalPath(_)) {
                    continue;
                }

                let mut cap_progids: Vec<String> = Vec::new();
                for sub_name in ["FileAssociations", "URLAssociations", "MIMEAssociations"] {
                    if let Ok(assoc_key) = cap_key.open_subkey_with_flags(sub_name, KEY_READ) {
                        for (_ext, progid_val) in assoc_key.enum_values().flatten() {
                            let pid = progid_val.to_string().trim().to_string();
                            if !pid.is_empty() {
                                cap_progids.push(pid);
                            }
                        }
                    }
                }

                let mut any_progid_live_external = false;
                let mut any_progid_points_to_dir = false;
                for pid in &cap_progids {
                    let classes_path = format!("Software\\Classes\\{}", pid);
                    if let Ok(pk) = root.open_subkey_with_flags(&classes_path, KEY_READ) {
                        let (cmd, icon) = read_progid_command_and_icon(&pk);
                        match classify_command_target(&cmd, anchors) {
                            CommandTargetStatus::PointsToUninstalledDir => {
                                any_progid_points_to_dir = true;
                            }
                            CommandTargetStatus::LiveExternalPath(_) => {
                                any_progid_live_external = true;
                            }
                            _ => {
                                if classify_command_target(&icon, anchors)
                                    == CommandTargetStatus::PointsToUninstalledDir
                                {
                                    any_progid_points_to_dir = true;
                                }
                            }
                        }
                    }
                }

                if any_progid_live_external {
                    continue;
                }

                let app_name_hit = if !app_display_name.is_empty() {
                    anchors.match_name(&app_display_name)
                } else {
                    None
                };

                let high_name_match = name_hit
                    .as_ref()
                    .map(|h| h.confidence == ConfidenceLevel::High)
                    .unwrap_or(false)
                    || app_name_hit
                        .as_ref()
                        .map(|h| h.confidence == ConfidenceLevel::High)
                        .unwrap_or(false);

                let matched = icon_status == CommandTargetStatus::PointsToUninstalledDir
                    || any_progid_points_to_dir
                    || (high_name_match
                        && matches!(
                            icon_status,
                            CommandTargetStatus::DeadPath(_) | CommandTargetStatus::Unknown
                        ));

                if matched {
                    for pid in cap_progids {
                        matched_progids.insert(pid.to_lowercase());
                    }
                    if let Some(icon_target) = extract_command_target_path(&app_icon) {
                        if let Some(exe) = extract_non_generic_exe_basename(&icon_target) {
                            matched_app_exes.insert(exe);
                        }
                    }

                    out.push(make_item(
                        LeftoverKind::RegistryValue,
                        format!("{}\\{}", hive_name, base_sub),
                        Some(val_name.clone()),
                        0,
                        ConfidenceLevel::High,
                        format!(
                            "RegisteredApplications entry '{}' references uninstalled application",
                            val_name
                        ),
                        "registered_app_ref",
                        Some(val_name),
                        true,
                        needs_elev,
                    ));

                    // Also remove client key under Software\Clients\<Category>\<ClientName> if present.
                    let cap_lower = cap_subkey.to_lowercase();
                    if cap_lower.starts_with("software\\clients\\") {
                        let parts: Vec<&str> = cap_subkey.split('\\').collect();
                        if parts.len() >= 4 {
                            let client_sub = parts[..4].join("\\");
                            if !is_protected_registry_key(hive_name, &client_sub) {
                                out.push(make_item(
                                    LeftoverKind::RegistryKey,
                                    format!("{}\\{}", hive_name, client_sub),
                                    None,
                                    0,
                                    ConfidenceLevel::High,
                                    format!(
                                        "Client Capabilities registration '{}' references application",
                                        parts[3]
                                    ),
                                    "registered_app_ref",
                                    Some(parts[3].to_string()),
                                    true,
                                    needs_elev,
                                ));
                            }
                        }
                    }
                }
            } else {
                // Dangling RegisteredApplications value whose Capabilities key is already gone.
                let seg_match = cap_subkey.split('\\').any(|seg| {
                    anchors
                        .match_name(seg)
                        .map(|h| h.confidence == ConfidenceLevel::High)
                        .unwrap_or(false)
                });
                let high_name = name_hit
                    .as_ref()
                    .map(|h| h.confidence == ConfidenceLevel::High)
                    .unwrap_or(false);
                if high_name || (name_hit.is_some() && seg_match) {
                    out.push(make_item(
                        LeftoverKind::RegistryValue,
                        format!("{}\\{}", hive_name, base_sub),
                        Some(val_name.clone()),
                        0,
                        ConfidenceLevel::High,
                        format!(
                            "Dangling RegisteredApplications entry '{}' points to removed Capabilities",
                            val_name
                        ),
                        "registered_app_ref",
                        Some(val_name),
                        true,
                        needs_elev,
                    ));
                }
            }
        }
    }
}

#[cfg(windows)]
fn scan_classes_progids(
    anchors: &SearchAnchors,
    matched_progids: &mut HashSet<String>,
    matched_app_exes: &mut HashSet<String>,
    out: &mut Vec<LeftoverItem>,
) {
    let has_path_or_pkg_anchor = anchors.reference_install_dir_norm.is_some()
        || (anchors.kind == AppKind::StoreApp
            && (anchors.package_full_name.is_some() || anchors.package_family_name.is_some()));

    let roots = [
        ("HKCU", HKEY_CURRENT_USER, "Software\\Classes", false),
        ("HKLM", HKEY_LOCAL_MACHINE, "SOFTWARE\\Classes", true),
    ];

    for (hive_name, hkey, classes_sub, needs_elev) in roots {
        let root = RegKey::predef(hkey);
        let Ok(classes_key) = root.open_subkey_with_flags(classes_sub, KEY_READ | KEY_WOW64_64KEY)
        else {
            continue;
        };

        let subkeys: Vec<String> = classes_key
            .enum_keys()
            .flatten()
            .filter(|name| !is_builtin_or_container_class(&name.to_lowercase()))
            .collect();

        let cap_snapshot = &*matched_progids;
        let is_hklm = needs_elev;
        let matches: Vec<(LeftoverItem, Option<String>, Option<String>)> = subkeys
            .par_iter()
            .filter_map(|progid_name| {
                let full_sub = format!("{}\\{}", classes_sub, progid_name);
                if is_protected_registry_key(hive_name, &full_sub) {
                    return None;
                }

                let progid_lower = progid_name.to_lowercase();
                let known_from_caps = cap_snapshot.contains(&progid_lower);
                let name_hit = match_progid_name(progid_name, anchors);

                if !known_from_caps && name_hit.is_none() && !has_path_or_pkg_anchor {
                    return None;
                }

                let sub_root = RegKey::predef(if is_hklm {
                    HKEY_LOCAL_MACHINE
                } else {
                    HKEY_CURRENT_USER
                });
                let Ok(prog_key) =
                    sub_root.open_subkey_with_flags(&full_sub, KEY_READ | KEY_WOW64_64KEY)
                else {
                    return None;
                };

                let (cmd, icon) = read_progid_command_and_icon(&prog_key);
                let cmd_status = classify_command_target(&cmd, anchors);
                let icon_status = classify_command_target(&icon, anchors);

                // Never delete a ProgID whose command targets another live, existing executable.
                if matches!(cmd_status, CommandTargetStatus::LiveExternalPath(_)) {
                    return None;
                }
                if cmd.trim().is_empty()
                    && matches!(icon_status, CommandTargetStatus::LiveExternalPath(_))
                {
                    return None;
                }

                let decision: Option<(ConfidenceLevel, bool)> =
                    if cmd_status == CommandTargetStatus::PointsToUninstalledDir
                        || icon_status == CommandTargetStatus::PointsToUninstalledDir
                        || known_from_caps
                    {
                        Some((ConfidenceLevel::High, true))
                    } else if let Some(ref hit) = name_hit {
                        if matches!(cmd_status, CommandTargetStatus::DeadPath(_))
                            || matches!(icon_status, CommandTargetStatus::DeadPath(_))
                        {
                            Some((ConfidenceLevel::High, true))
                        } else if cmd.trim().is_empty()
                            && icon.trim().is_empty()
                            && hit.confidence == ConfidenceLevel::High
                            && progid_name.contains('.')
                        {
                            Some((ConfidenceLevel::Medium, false))
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                let (confidence, selected_by_default) = decision?;

                let exe_opt = if confidence == ConfidenceLevel::High {
                    extract_command_target_path(&cmd)
                        .and_then(|p| extract_non_generic_exe_basename(&p))
                        .or_else(|| {
                            extract_command_target_path(&icon)
                                .and_then(|p| extract_non_generic_exe_basename(&p))
                        })
                } else {
                    None
                };

                let propagate_progid = if confidence == ConfidenceLevel::High {
                    Some(progid_lower)
                } else {
                    None
                };

                let item = make_item(
                    LeftoverKind::RegistryKey,
                    format!("{}\\{}", hive_name, full_sub),
                    None,
                    0,
                    confidence,
                    format!("File association ProgID '{}' references application", progid_name),
                    "file_assoc_progid",
                    Some(progid_name.clone()),
                    selected_by_default,
                    needs_elev,
                );

                Some((item, propagate_progid, exe_opt))
            })
            .collect();

        for (item, pid_opt, exe_opt) in matches {
            if let Some(pid) = pid_opt {
                matched_progids.insert(pid);
            }
            if let Some(exe) = exe_opt {
                matched_app_exes.insert(exe);
            }
            out.push(item);
        }
    }
}

#[cfg(windows)]
fn scan_applications_keys(
    anchors: &SearchAnchors,
    matched_app_exes: &mut HashSet<String>,
    out: &mut Vec<LeftoverItem>,
) {
    for (hive_name, hkey, apps_sub, needs_elev) in [
        ("HKCU", HKEY_CURRENT_USER, "Software\\Classes\\Applications", false),
        ("HKLM", HKEY_LOCAL_MACHINE, "SOFTWARE\\Classes\\Applications", true),
    ] {
        let root = RegKey::predef(hkey);
        let Ok(apps_key) = root.open_subkey_with_flags(apps_sub, KEY_READ | KEY_WOW64_64KEY) else {
            continue;
        };

        for exe_key in apps_key.enum_keys().flatten() {
            let full_sub = format!("{}\\{}", apps_sub, exe_key);
            if is_protected_registry_key(hive_name, &full_sub) {
                continue;
            }
            let Ok(app_entry_key) = apps_key.open_subkey_with_flags(&exe_key, KEY_READ) else {
                continue;
            };
            let (cmd, icon) = read_progid_command_and_icon(&app_entry_key);
            let cmd_status = classify_command_target(&cmd, anchors);
            let icon_status = classify_command_target(&icon, anchors);

            if matches!(cmd_status, CommandTargetStatus::LiveExternalPath(_)) {
                continue;
            }
            if cmd.trim().is_empty()
                && matches!(icon_status, CommandTargetStatus::LiveExternalPath(_))
            {
                continue;
            }

            let exe_lower = exe_key.trim().to_lowercase();
            let stem_high_match = exe_lower
                .strip_suffix(".exe")
                .and_then(|stem| anchors.match_name(stem))
                .map(|h| h.confidence == ConfidenceLevel::High)
                .unwrap_or(false);
            let exe_matches = matched_app_exes.contains(&exe_lower) || stem_high_match;

            let matched = if cmd_status == CommandTargetStatus::PointsToUninstalledDir
                || icon_status == CommandTargetStatus::PointsToUninstalledDir
                || (exe_matches
                    && (matches!(cmd_status, CommandTargetStatus::DeadPath(_))
                        || matches!(icon_status, CommandTargetStatus::DeadPath(_))))
            {
                Some((ConfidenceLevel::High, true))
            } else if exe_matches && cmd.trim().is_empty() && icon.trim().is_empty() {
                Some((ConfidenceLevel::Medium, false))
            } else {
                None
            };

            if let Some((confidence, selected_by_default)) = matched {
                if confidence == ConfidenceLevel::High {
                    if let Some(clean_exe) = extract_non_generic_exe_basename(&exe_key) {
                        matched_app_exes.insert(clean_exe);
                    }
                }
                out.push(make_item(
                    LeftoverKind::RegistryKey,
                    format!("{}\\{}", hive_name, full_sub),
                    None,
                    0,
                    confidence,
                    format!("File association '{}' references application", exe_key),
                    "file_association_ref",
                    Some(exe_key),
                    selected_by_default,
                    needs_elev,
                ));
            }
        }
    }
}

#[cfg(windows)]
fn scan_classes_extensions(
    matched_progids: &HashSet<String>,
    matched_app_exes: &HashSet<String>,
    out: &mut Vec<LeftoverItem>,
) {
    for (hive_name, hkey, classes_sub, needs_elev) in [
        ("HKCU", HKEY_CURRENT_USER, "Software\\Classes", false),
        ("HKLM", HKEY_LOCAL_MACHINE, "SOFTWARE\\Classes", true),
    ] {
        let root = RegKey::predef(hkey);
        let Ok(classes_key) = root.open_subkey_with_flags(classes_sub, KEY_READ | KEY_WOW64_64KEY)
        else {
            continue;
        };

        for ext in classes_key.enum_keys().flatten() {
            if !ext.starts_with('.') {
                continue;
            }
            let Ok(ext_key) = classes_key.open_subkey_with_flags(&ext, KEY_READ) else {
                continue;
            };

            // 1. Default ProgID value on Software\Classes\.<ext>
            if !matched_progids.is_empty() {
                if let Ok(def_val) = ext_key.get_value::<String, _>("") {
                    let trimmed = def_val.trim();
                    if !trimmed.is_empty() && matched_progids.contains(&trimmed.to_lowercase()) {
                        out.push(make_item(
                            LeftoverKind::RegistryValue,
                            format!("{}\\{}\\{}", hive_name, classes_sub, ext),
                            Some(String::new()),
                            0,
                            ConfidenceLevel::High,
                            format!("Extension '{}' default ProgID points to '{}'", ext, trimmed),
                            "file_ext_default_progid",
                            Some(trimmed.to_string()),
                            true,
                            needs_elev,
                        ));
                    }
                }

                // 2. Software\Classes\.<ext>\OpenWithProgids values
                if let Ok(owp) = ext_key.open_subkey_with_flags("OpenWithProgids", KEY_READ) {
                    for (val_name, _) in owp.enum_values().flatten() {
                        if matched_progids.contains(&val_name.trim().to_lowercase()) {
                            out.push(make_item(
                                LeftoverKind::RegistryValue,
                                format!(
                                    "{}\\{}\\{}\\OpenWithProgids",
                                    hive_name, classes_sub, ext
                                ),
                                Some(val_name),
                                0,
                                ConfidenceLevel::High,
                                format!(
                                    "OpenWithProgids entry under '{}' references application",
                                    ext
                                ),
                                "open_with_progid",
                                Some(ext.clone()),
                                true,
                                needs_elev,
                            ));
                        }
                    }
                }
            }

            // 3. Software\Classes\.<ext>\OpenWithList\<exe> subkeys
            if !matched_app_exes.is_empty() {
                if let Ok(owl) = ext_key.open_subkey_with_flags("OpenWithList", KEY_READ) {
                    for exe_sub in owl.enum_keys().flatten() {
                        if matched_app_exes.contains(&exe_sub.trim().to_lowercase()) {
                            let full_sub =
                                format!("{}\\{}\\OpenWithList\\{}", classes_sub, ext, exe_sub);
                            if !is_protected_registry_key(hive_name, &full_sub) {
                                out.push(make_item(
                                    LeftoverKind::RegistryKey,
                                    format!("{}\\{}", hive_name, full_sub),
                                    None,
                                    0,
                                    ConfidenceLevel::High,
                                    format!(
                                        "OpenWithList entry '{}' under '{}' references application",
                                        exe_sub, ext
                                    ),
                                    "open_with_list_ref",
                                    Some(exe_sub),
                                    true,
                                    needs_elev,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
fn scan_explorer_file_exts(
    anchors: &SearchAnchors,
    matched_progids: &HashSet<String>,
    matched_app_exes: &HashSet<String>,
    out: &mut Vec<LeftoverItem>,
) {
    let base_sub = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts";
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(base_key) = root.open_subkey_with_flags(base_sub, KEY_READ | KEY_WOW64_64KEY) else {
        return;
    };

    for ext in base_key.enum_keys().flatten() {
        let Ok(ext_key) = base_key.open_subkey_with_flags(&ext, KEY_READ) else {
            continue;
        };

        // 1. OpenWithProgids values
        if let Ok(owp) = ext_key.open_subkey_with_flags("OpenWithProgids", KEY_READ) {
            for (val_name, _) in owp.enum_values().flatten() {
                if matches_assoc_identity(&val_name, anchors, matched_progids, matched_app_exes) {
                    out.push(make_item(
                        LeftoverKind::RegistryValue,
                        format!("HKCU\\{}\\{}\\OpenWithProgids", base_sub, ext),
                        Some(val_name),
                        0,
                        ConfidenceLevel::High,
                        format!(
                            "Explorer OpenWithProgids entry for '{}' references application",
                            ext
                        ),
                        "open_with_progid",
                        Some(ext.clone()),
                        true,
                        false,
                    ));
                }
            }
        }

        // 2. OpenWithList values (a, b, c... = ImageGlass.exe; skip MRUList)
        if let Ok(owl) = ext_key.open_subkey_with_flags("OpenWithList", KEY_READ) {
            for (val_name, val) in owl.enum_values().flatten() {
                if val_name.eq_ignore_ascii_case("MRUList") {
                    continue;
                }
                let target = val.to_string().trim().to_string();
                let target_lower = target.to_lowercase();
                let matches_exe = matched_app_exes.contains(&target_lower);
                let matches_uwp = anchors.kind == AppKind::StoreApp
                    && anchors
                        .package_family_name
                        .as_ref()
                        .map(|pfn| target_lower.starts_with(&format!("{}!", pfn.to_lowercase())))
                        .unwrap_or(false);
                if matches_exe || matches_uwp {
                    out.push(make_item(
                        LeftoverKind::RegistryValue,
                        format!("HKCU\\{}\\{}\\OpenWithList", base_sub, ext),
                        Some(val_name),
                        0,
                        ConfidenceLevel::High,
                        format!("Explorer OpenWithList for '{}' references '{}'", ext, target),
                        "open_with_list_ref",
                        Some(target),
                        true,
                        false,
                    ));
                }
            }
        }

        // 3. UserChoice default app key
        if let Ok(uc) = ext_key.open_subkey_with_flags("UserChoice", KEY_READ) {
            let progid: String = uc.get_value("ProgId").unwrap_or_default();
            if matches_assoc_identity(&progid, anchors, matched_progids, matched_app_exes) {
                let full_sub = format!("{}\\{}\\UserChoice", base_sub, ext);
                if !is_protected_registry_key("HKCU", &full_sub) {
                    out.push(make_item(
                        LeftoverKind::RegistryKey,
                        format!("HKCU\\{}", full_sub),
                        None,
                        0,
                        ConfidenceLevel::High,
                        format!("Default app (UserChoice) for '{}' points to '{}'", ext, progid),
                        "file_ext_user_choice",
                        Some(ext.clone()),
                        true,
                        false,
                    ));
                }
            }
        }

        // 4. Windows 11 24H2+/26H2 UserChoiceLatest default app key
        if let Ok(ucl_prog) = ext_key.open_subkey_with_flags("UserChoiceLatest\\ProgId", KEY_READ) {
            let progid: String = ucl_prog.get_value("ProgId").unwrap_or_default();
            if matches_assoc_identity(&progid, anchors, matched_progids, matched_app_exes) {
                let full_sub = format!("{}\\{}\\UserChoiceLatest", base_sub, ext);
                if !is_protected_registry_key("HKCU", &full_sub) {
                    out.push(make_item(
                        LeftoverKind::RegistryKey,
                        format!("HKCU\\{}", full_sub),
                        None,
                        0,
                        ConfidenceLevel::High,
                        format!(
                            "Default app (UserChoiceLatest) for '{}' points to '{}'",
                            ext, progid
                        ),
                        "file_ext_user_choice",
                        Some(ext.clone()),
                        true,
                        false,
                    ));
                }
            }
        }
    }
}

#[cfg(windows)]
fn scan_url_associations(
    anchors: &SearchAnchors,
    matched_progids: &HashSet<String>,
    matched_app_exes: &HashSet<String>,
    out: &mut Vec<LeftoverItem>,
) {
    let base_sub = "Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations";
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(base_key) = root.open_subkey_with_flags(base_sub, KEY_READ | KEY_WOW64_64KEY) else {
        return;
    };

    for proto in base_key.enum_keys().flatten() {
        let Ok(proto_key) = base_key.open_subkey_with_flags(&proto, KEY_READ) else {
            continue;
        };
        if let Ok(uc) = proto_key.open_subkey_with_flags("UserChoice", KEY_READ) {
            let progid: String = uc.get_value("ProgId").unwrap_or_default();
            if matches_assoc_identity(&progid, anchors, matched_progids, matched_app_exes) {
                let full_sub = format!("{}\\{}\\UserChoice", base_sub, proto);
                if !is_protected_registry_key("HKCU", &full_sub) {
                    out.push(make_item(
                        LeftoverKind::RegistryKey,
                        format!("HKCU\\{}", full_sub),
                        None,
                        0,
                        ConfidenceLevel::High,
                        format!(
                            "URL protocol default (UserChoice) for '{}' points to '{}'",
                            proto, progid
                        ),
                        "file_ext_user_choice",
                        Some(proto.clone()),
                        true,
                        false,
                    ));
                }
            }
        }
        if let Ok(ucl_prog) = proto_key.open_subkey_with_flags("UserChoiceLatest\\ProgId", KEY_READ)
        {
            let progid: String = ucl_prog.get_value("ProgId").unwrap_or_default();
            if matches_assoc_identity(&progid, anchors, matched_progids, matched_app_exes) {
                let full_sub = format!("{}\\{}\\UserChoiceLatest", base_sub, proto);
                if !is_protected_registry_key("HKCU", &full_sub) {
                    out.push(make_item(
                        LeftoverKind::RegistryKey,
                        format!("HKCU\\{}", full_sub),
                        None,
                        0,
                        ConfidenceLevel::High,
                        format!(
                            "URL protocol default (UserChoiceLatest) for '{}' points to '{}'",
                            proto, progid
                        ),
                        "file_ext_user_choice",
                        Some(proto.clone()),
                        true,
                        false,
                    ));
                }
            }
        }
    }
}

#[cfg(windows)]
fn scan_association_toasts(
    anchors: &SearchAnchors,
    matched_progids: &HashSet<String>,
    matched_app_exes: &HashSet<String>,
    out: &mut Vec<LeftoverItem>,
) {
    let base_sub = "Software\\Microsoft\\Windows\\CurrentVersion\\ApplicationAssociationToasts";
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(key) = root.open_subkey_with_flags(base_sub, KEY_READ | KEY_WOW64_64KEY) else {
        return;
    };

    for (val_name, _) in key.enum_values().flatten() {
        let prefix = val_name
            .rsplit_once('_')
            .map(|(head, _)| head)
            .unwrap_or(&val_name);
        if matches_assoc_identity(prefix, anchors, matched_progids, matched_app_exes) {
            out.push(make_item(
                LeftoverKind::RegistryValue,
                format!("HKCU\\{}", base_sub),
                Some(val_name),
                0,
                ConfidenceLevel::High,
                "Windows file association toast cache references uninstalled application".to_string(),
                "assoc_toast_ref",
                None,
                true,
                false,
            ));
        }
    }
}

#[cfg(windows)]
fn scan_muicache_leftovers(
    anchors: &SearchAnchors,
    matched_app_exes: &HashSet<String>,
    out: &mut Vec<LeftoverItem>,
) {
    let base_sub =
        "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache";
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(key) = root.open_subkey_with_flags(base_sub, KEY_READ | KEY_WOW64_64KEY) else {
        return;
    };

    for (val_name, val) in key.enum_values().flatten() {
        let data_str = val.to_string();
        let name_norm = val_name.replace('/', "\\").to_lowercase();
        let data_norm = data_str.replace('/', "\\").to_lowercase();

        if let Some(ref inst_norm) = anchors.reference_install_dir_norm {
            if text_contains_path_prefix(&name_norm, inst_norm)
                || text_contains_path_prefix(&data_norm, inst_norm)
            {
                out.push(make_item(
                    LeftoverKind::RegistryValue,
                    format!("HKCU\\{}", base_sub),
                    Some(val_name),
                    0,
                    ConfidenceLevel::High,
                    "MUI shell cache references uninstalled executable".to_string(),
                    "muicache_ref",
                    None,
                    true,
                    false,
                ));
                continue;
            }
        }

        // Also match dead executable entries in MuiCache (for example an earlier copy in another folder).
        let exe_part = val_name
            .strip_suffix(".FriendlyAppName")
            .or_else(|| val_name.strip_suffix(".ApplicationCompany"));
        let Some(raw_exe_path) = exe_part else {
            continue;
        };
        let Some(exe_path) = extract_command_target_path(raw_exe_path) else {
            continue;
        };
        if Path::new(&exe_path).exists() {
            continue;
        }

        let exe_matches = extract_non_generic_exe_basename(&exe_path)
            .map(|exe| matched_app_exes.contains(&exe))
            .unwrap_or(false);
        let parent_high_match = Path::new(&exe_path)
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .and_then(|leaf| anchors.match_name(leaf))
            .map(|h| h.confidence == ConfidenceLevel::High)
            .unwrap_or(false);
        let friendly_high_match = val_name.ends_with(".FriendlyAppName")
            && anchors
                .match_name(&data_str)
                .map(|h| h.confidence == ConfidenceLevel::High)
                .unwrap_or(false);

        if exe_matches || parent_high_match || friendly_high_match {
            out.push(make_item(
                LeftoverKind::RegistryValue,
                format!("HKCU\\{}", base_sub),
                Some(val_name),
                0,
                ConfidenceLevel::High,
                "MUI shell cache references uninstalled executable".to_string(),
                "muicache_ref",
                None,
                true,
                false,
            ));
        }
    }
}

/// Scan third-party Windows Scheduled Tasks whose command targets the application directory
/// or whose task name matches the application anchor.
#[cfg(windows)]
fn scan_scheduled_task_leftovers(anchors: &SearchAnchors) -> Vec<LeftoverItem> {
    let mut items = Vec::new();
    let tasks = enumerate_third_party_scheduled_tasks();
    for task in tasks {
        let cmd_norm = task.command.replace('/', "\\").to_lowercase();
        let exe_norm = task.executable_path.replace('/', "\\").to_lowercase();

        if let Some(inst_norm) = &anchors.reference_install_dir_norm {
            if text_contains_path_prefix(&cmd_norm, inst_norm)
                || text_contains_path_prefix(&exe_norm, inst_norm)
            {
                items.push(make_item(
                    LeftoverKind::ScheduledTask,
                    task.task_path,
                    None,
                    0,
                    ConfidenceLevel::High,
                    format!("Scheduled task '{}' targets application directory", task.name),
                    "scheduled_task_ref",
                    Some(task.name),
                    true,
                    true,
                ));
                continue;
            }
        }

        if let Some(hit) = anchors.match_name(&task.name) {
            items.push(make_item(
                LeftoverKind::ScheduledTask,
                task.task_path,
                None,
                0,
                ConfidenceLevel::Medium,
                format!("Scheduled task name matches ({})", hit.reason),
                "scheduled_task_name",
                Some(task.name),
                false,
                true,
            ));
        }
    }
    items
}

#[cfg(windows)]
fn append_trace_leftovers(trace: &InstallTrace, out: &mut Vec<LeftoverItem>) {
    out.extend(crate::tracker::trace_to_leftover_items(trace));
}

pub fn compute_dir_size_bounded(dir: &Path, max_files: usize) -> u64 {
    if dir.is_file() {
        return fs::metadata(dir).map(|m| m.len()).unwrap_or(0);
    }
    let mut total = 0u64;
    let mut seen = 0usize;
    for entry in walkdir::WalkDir::new(dir).into_iter().flatten() {
        if entry.file_type().is_file() {
            total = total.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
            seen += 1;
            if seen >= max_files {
                break;
            }
        }
    }
    total
}

#[cfg(windows)]
pub fn path_likely_needs_elevation(path: &Path) -> bool {
    let norm = normalize_fs_path(path);
    norm.contains("\\program files\\")
        || norm.contains("\\program files (x86)\\")
        || norm.contains("\\programdata\\")
        || norm.contains("\\users\\public\\")
}

#[cfg(target_os = "macos")]
pub fn path_likely_needs_elevation(path: &Path) -> bool {
    let lower = normalize_fs_path(path).to_ascii_lowercase();
    if lower.starts_with("/library/")
        || lower.starts_with("/var/db/")
        || lower.starts_with("/private/var/db/")
        || lower.starts_with("/system/")
        || lower.starts_with("/usr/")
    {
        return true;
    }

    // Check actual write permission on the path (and its parent directory for unlinking).
    if let Some(parent) = path.parent() {
        if parent.exists() && !is_path_writable_unix(parent) {
            return true;
        }
    }
    path.exists() && !is_path_writable_unix(path)
}

#[cfg(target_os = "macos")]
fn is_path_writable_unix(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(cstr) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(cstr.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn path_likely_needs_elevation(path: &Path) -> bool {
    let lower = normalize_fs_path(path).to_ascii_lowercase();
    lower.starts_with("/usr/") || lower.starts_with("/etc/") || lower.starts_with("/opt/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Arch, InstallScope, PackageManagerKind};

    #[test]
    fn test_strip_version_and_noise() {
        assert_eq!(strip_version_and_noise("7-Zip 24.08 (x64 edition)"), "7-Zip");
        assert_eq!(
            strip_version_and_noise("Notepad++ (64-bit x64) v8.6.9"),
            "Notepad++"
        );
        assert_eq!(
            strip_version_and_noise("Visual Studio Code (User)"),
            "Visual Studio Code"
        );
    }

    #[test]
    fn test_anchor_matching_rejects_generic_names() {
        let install_loc = if cfg!(windows) {
            "C:\\Users\\Test\\AppData\\Local\\Programs\\Obsidian"
        } else {
            "/Applications/Obsidian.app"
        };
        let app = InstalledApp {
            id: "test".into(),
            name: "Obsidian 1.7.4".into(),
            publisher: "Dynalist Inc.".into(),
            version: "1.7.4".into(),
            install_date: String::new(),
            estimated_size_kb: 0,
            install_location: install_loc.into(),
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
            kind: AppKind::Win32,
            scope: InstallScope::User,
            arch: Arch::X64,
            is_system_component: false,
            is_windows_update: false,
            is_valid_entry: true,
            has_uninstaller: true,
            tracked_trace_id: None,
            package_manager: PackageManagerKind::None,
            size_measured: false,
            bundle_id: String::new(),
            cask_token: String::new(),
        };
        let anchors = SearchAnchors::from_app(&app);
        let hit = anchors.match_name("Obsidian").unwrap();
        assert!(hit.reason_code == "exact_install_folder" || hit.reason_code == "exact_app_name");
        assert!(anchors.match_name("Microsoft").is_none());
        assert!(anchors.match_name("Windows").is_none());
        assert!(anchors.match_name("Temp").is_none());
    }

    #[test]
    fn test_command_target_parsing_and_path_boundaries() {
        assert_eq!(
            extract_command_target_path(
                "\"C:\\Program Files\\WindowsApps\\DuongDieuPhap.ImageGlass_10.0.906.0_x64__dhvarhd5k2r8t\\ImageGlass\\ImageGlass.exe\" \"%1\""
            ),
            Some(
                "C:\\Program Files\\WindowsApps\\DuongDieuPhap.ImageGlass_10.0.906.0_x64__dhvarhd5k2r8t\\ImageGlass\\ImageGlass.exe"
                    .to_string()
            )
        );
        assert_eq!(
            extract_command_target_path("\"D:\\ImageGlass\\ImageGlass.exe\", 0"),
            Some("D:\\ImageGlass\\ImageGlass.exe".to_string())
        );
        assert_eq!(
            extract_command_target_path("C:\\Program Files\\MyApp\\MyViewer.exe %1"),
            Some("C:\\Program Files\\MyApp\\MyViewer.exe".to_string())
        );
        assert_eq!(
            extract_non_generic_exe_basename("D:\\ImageGlass\\ImageGlass.exe"),
            Some("imageglass.exe".to_string())
        );
        assert_eq!(
            extract_non_generic_exe_basename("C:\\Windows\\System32\\rundll32.exe"),
            None
        );

        assert!(text_contains_path_prefix(
            "\"d:\\imageglass\\imageglass.exe\" \"%1\"",
            "d:\\imageglass"
        ));
        assert!(!text_contains_path_prefix(
            "\"d:\\imageglasspro\\app.exe\" \"%1\"",
            "d:\\imageglass"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn test_store_app_preserves_reference_install_dir_without_allowing_fs_delete() {
        let app = InstalledApp {
            id: "appx:DuongDieuPhap.ImageGlass_10.0.906.0_x64__dhvarhd5k2r8t".into(),
            name: "ImageGlass".into(),
            publisher: "Duong Dieu Phap".into(),
            version: "10.0.906.0".into(),
            install_date: String::new(),
            estimated_size_kb: 0,
            install_location:
                "C:\\Program Files\\WindowsApps\\DuongDieuPhap.ImageGlass_10.0.906.0_x64__dhvarhd5k2r8t"
                    .into(),
            uninstall_string: String::new(),
            quiet_uninstall_string: String::new(),
            display_icon: String::new(),
            url_info_about: String::new(),
            registry_key: String::new(),
            registry_hive: String::new(),
            registry_view: String::new(),
            product_code: String::new(),
            package_full_name: "DuongDieuPhap.ImageGlass_10.0.906.0_x64__dhvarhd5k2r8t".into(),
            package_family_name: "DuongDieuPhap.ImageGlass_dhvarhd5k2r8t".into(),
            kind: AppKind::StoreApp,
            scope: InstallScope::User,
            arch: Arch::X64,
            is_system_component: false,
            is_windows_update: false,
            is_valid_entry: true,
            has_uninstaller: true,
            tracked_trace_id: None,
            package_manager: PackageManagerKind::None,
            size_measured: false,
            bundle_id: String::new(),
            cask_token: String::new(),
        };

        let anchors = SearchAnchors::from_app(&app);
        assert!(
            anchors.install_dir.is_none(),
            "WindowsApps path must never be scheduled for direct filesystem deletion"
        );
        assert_eq!(
            anchors.reference_install_dir_norm.as_deref(),
            Some("c:\\program files\\windowsapps\\duongdieuphap.imageglass_10.0.906.0_x64__dhvarhd5k2r8t")
        );
        assert!(anchors.initial_exe_names.iter().any(|e| e == "imageglass.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn test_build_force_target_nonexistent_folder_does_not_climb_to_parent() {
        let missing_dir = Path::new("Z:\\UnbindNonexistentApps\\GhostPhotoViewer");
        let target = build_force_target_from_path(missing_dir);
        assert_eq!(target.name, "GhostPhotoViewer");
        assert_eq!(
            target.install_location,
            "Z:\\UnbindNonexistentApps\\GhostPhotoViewer"
        );

        let bare_name = build_force_target_from_path(Path::new("GhostPhotoViewer"));
        assert_eq!(bare_name.name, "GhostPhotoViewer");
        assert!(bare_name.install_location.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn test_file_association_scanner_and_cleanup_roundtrip() {
        let token = Uuid::new_v4().simple().to_string();
        let short = &token[..8];
        let app_name = format!("UnbindAssocApp{}", short);
        let exe_name = format!("UnbindAssocApp{}.exe", short);
        let progid = format!("{}.AssocFile.TEST", app_name);
        let live_progid = format!("{}.LiveExternal.TEST", app_name);
        let ext = format!(".ubt{}", short);
        let fake_dir = format!("Z:\\UnbindMissing_{}\\{}", short, app_name);
        let fake_exe = format!("{}\\{}", fake_dir, exe_name);
        let live_exe = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .to_string();

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let sw_sub = format!("Software\\{}", app_name);
        let cap_sub = format!("{}\\Capabilities", sw_sub);
        let cap_fa_sub = format!("{}\\FileAssociations", cap_sub);
        let progid_sub = format!("Software\\Classes\\{}", progid);
        let live_progid_sub = format!("Software\\Classes\\{}", live_progid);
        let app_cls_sub = format!("Software\\Classes\\Applications\\{}", exe_name);
        let ext_cls_sub = format!("Software\\Classes\\{}", ext);
        let ext_owp_sub = format!("{}\\OpenWithProgids", ext_cls_sub);
        let fe_ext_sub = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\{}",
            ext
        );
        let fe_owp_sub = format!("{}\\OpenWithProgids", fe_ext_sub);
        let fe_owl_sub = format!("{}\\OpenWithList", fe_ext_sub);
        let fe_uc_sub = format!("{}\\UserChoice", fe_ext_sub);
        let toast_sub = "Software\\Microsoft\\Windows\\CurrentVersion\\ApplicationAssociationToasts";
        let toast_val = format!("{}_{}", progid, ext);
        let mui_sub =
            "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache";
        let mui_val = format!("{}.FriendlyAppName", fake_exe);
        let reg_apps_sub = "Software\\RegisteredApplications";

        struct CleanupGuard {
            keys: Vec<String>,
            vals: Vec<(String, String)>,
        }
        impl Drop for CleanupGuard {
            fn drop(&mut self) {
                let hkcu = RegKey::predef(HKEY_CURRENT_USER);
                for (k, v) in &self.vals {
                    if let Ok(key) = hkcu.open_subkey_with_flags(k, KEY_SET_VALUE) {
                        let _ = key.delete_value(v);
                    }
                }
                for k in &self.keys {
                    let _ = hkcu.delete_subkey_all(k);
                }
            }
        }
        let _guard = CleanupGuard {
            keys: vec![
                sw_sub.clone(),
                progid_sub.clone(),
                live_progid_sub.clone(),
                app_cls_sub.clone(),
                ext_cls_sub.clone(),
                fe_ext_sub.clone(),
            ],
            vals: vec![
                (reg_apps_sub.to_string(), app_name.clone()),
                (toast_sub.to_string(), toast_val.clone()),
                (mui_sub.to_string(), mui_val.clone()),
            ],
        };

        // 1. Capabilities + RegisteredApplications
        let (cap_key, _) = hkcu.create_subkey(&cap_sub).unwrap();
        cap_key.set_value("ApplicationName", &app_name).unwrap();
        cap_key
            .set_value("ApplicationIcon", &format!("\"{}\", 0", fake_exe))
            .unwrap();
        let (cap_fa_key, _) = hkcu.create_subkey(&cap_fa_sub).unwrap();
        cap_fa_key.set_value(&ext, &progid).unwrap();
        let (reg_apps_key, _) = hkcu.create_subkey(reg_apps_sub).unwrap();
        reg_apps_key.set_value(&app_name, &cap_sub).unwrap();

        // 2. Dead ProgID (should be caught) + Live external ProgID (must be skipped!)
        let (prog_cmd_key, _) = hkcu
            .create_subkey(format!("{}\\shell\\open\\command", progid_sub))
            .unwrap();
        prog_cmd_key
            .set_value("", &format!("\"{}\" \"%1\"", fake_exe))
            .unwrap();
        let (live_cmd_key, _) = hkcu
            .create_subkey(format!("{}\\shell\\open\\command", live_progid_sub))
            .unwrap();
        live_cmd_key
            .set_value("", &format!("\"{}\" \"%1\"", live_exe))
            .unwrap();

        // 3. Classes\Applications\<exe>
        let (app_cmd_key, _) = hkcu
            .create_subkey(format!("{}\\shell\\open\\command", app_cls_sub))
            .unwrap();
        app_cmd_key
            .set_value("", &format!("\"{}\" \"%1\"", fake_exe))
            .unwrap();

        // 4. Classes\.<ext> (default) + OpenWithProgids
        let (ext_key, _) = hkcu.create_subkey(&ext_cls_sub).unwrap();
        ext_key.set_value("", &progid).unwrap();
        let (ext_owp_key, _) = hkcu.create_subkey(&ext_owp_sub).unwrap();
        ext_owp_key.set_value(&progid, &"").unwrap();

        // 5. Explorer\FileExts\.<ext> OpenWithProgids, OpenWithList, UserChoice
        let (fe_owp_key, _) = hkcu.create_subkey(&fe_owp_sub).unwrap();
        fe_owp_key.set_value(&progid, &"").unwrap();
        let (fe_owl_key, _) = hkcu.create_subkey(&fe_owl_sub).unwrap();
        fe_owl_key.set_value("a", &exe_name).unwrap();
        fe_owl_key.set_value("MRUList", &"a").unwrap();
        let (fe_uc_key, _) = hkcu.create_subkey(&fe_uc_sub).unwrap();
        fe_uc_key.set_value("ProgId", &progid).unwrap();

        // 6. ApplicationAssociationToasts + MuiCache
        let (toast_key, _) = hkcu.create_subkey(toast_sub).unwrap();
        toast_key.set_value(&toast_val, &0u32).unwrap();
        let (mui_key, _) = hkcu.create_subkey(mui_sub).unwrap();
        mui_key.set_value(&mui_val, &app_name).unwrap();

        let app = build_force_target_from_path(Path::new(&app_name));
        let leftovers = scan_leftovers(&app, None);

        let has_item = |kind: LeftoverKind, path_suffix: &str, val: Option<&str>| {
            leftovers.iter().any(|i| {
                i.kind == kind
                    && i.path
                        .to_lowercase()
                        .ends_with(&path_suffix.to_lowercase())
                    && i.value_name.as_deref() == val
                    && i.selected_by_default
            })
        };

        assert!(has_item(
            LeftoverKind::RegistryValue,
            "Software\\RegisteredApplications",
            Some(app_name.as_str())
        ));
        assert!(has_item(LeftoverKind::RegistryKey, &progid_sub, None));
        assert!(
            !leftovers
                .iter()
                .any(|i| i.path.to_lowercase().ends_with(&live_progid_sub.to_lowercase())),
            "ProgID pointing to an existing live external binary must never be flagged"
        );
        assert!(has_item(LeftoverKind::RegistryKey, &app_cls_sub, None));
        assert!(has_item(
            LeftoverKind::RegistryValue,
            &ext_cls_sub,
            Some("")
        ));
        assert!(has_item(
            LeftoverKind::RegistryValue,
            &ext_owp_sub,
            Some(progid.as_str())
        ));
        assert!(has_item(
            LeftoverKind::RegistryValue,
            &fe_owp_sub,
            Some(progid.as_str())
        ));
        assert!(has_item(
            LeftoverKind::RegistryValue,
            &fe_owl_sub,
            Some("a")
        ));
        assert!(has_item(LeftoverKind::RegistryKey, &fe_uc_sub, None));
        assert!(has_item(
            LeftoverKind::RegistryValue,
            toast_sub,
            Some(toast_val.as_str())
        ));
        assert!(has_item(
            LeftoverKind::RegistryValue,
            mui_sub,
            Some(mui_val.as_str())
        ));

        // Execute full backup + cleanup through production hooks (without real SHChangeNotify flash).
        let backup_dir = tempfile::tempdir().unwrap();
        let selected: Vec<LeftoverItem> = leftovers
            .into_iter()
            .filter(|i| i.selected_by_default)
            .collect();
        let report = crate::uninstaller::execute_cleanup_with_hooks(
            &app_name,
            &selected,
            &crate::models::CleanupOptions {
                use_recycle_bin: true,
                backup_registry: true,
                create_restore_point: false,
                schedule_reboot_on_lock: false,
                terminate_locking_processes: false,
            },
            backup_dir.path(),
            &crate::safety::WinRegExportReader,
            |_p, _rb, _reb| Ok(false),
        )
        .unwrap();

        assert_eq!(report.failed, 0, "Cleanup details: {:?}", report.details);
        assert!(report.reg_backup_path.is_some());

        // Verify all targeted file-association entries are gone while extension container remains intact.
        assert!(hkcu.open_subkey_with_flags(&progid_sub, KEY_READ).is_err());
        assert!(hkcu.open_subkey_with_flags(&app_cls_sub, KEY_READ).is_err());
        assert!(hkcu.open_subkey_with_flags(&fe_uc_sub, KEY_READ).is_err());
        assert!(hkcu
            .open_subkey_with_flags(&ext_cls_sub, KEY_READ)
            .unwrap()
            .get_value::<String, _>("")
            .is_err());
        assert!(hkcu
            .open_subkey_with_flags(&fe_owp_sub, KEY_READ)
            .unwrap()
            .get_raw_value(&progid)
            .is_err());
        assert!(hkcu
            .open_subkey_with_flags(&fe_owl_sub, KEY_READ)
            .unwrap()
            .get_raw_value("a")
            .is_err());
        // Live external ProgID was preserved untouched.
        assert!(hkcu
            .open_subkey_with_flags(&live_progid_sub, KEY_READ)
            .is_ok());
    }
}
