use crate::discovery::macos::parse_app_bundle;
use crate::models::{
    AppKind, Arch, ConfidenceLevel, InstallScope, InstallTrace, InstalledApp, LeftoverItem,
    LeftoverKind, PackageManagerKind,
};
use crate::safety::{is_generic_token, is_protected_path, normalize_fs_path};
use crate::uninstaller::leftover::{
    compute_dir_size_bounded, make_item, path_likely_needs_elevation, SearchAnchors,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone)]
struct MacAnchors {
    base: SearchAnchors,
    bundle_id: Option<String>,
    bundle_id_lower: Option<String>,
    bundle_suffix_lower: Option<String>,
    app_stem_lower: Option<String>,
    cask_token_lower: Option<String>,
    install_location_lower: Option<String>,
}

impl MacAnchors {
    fn from_app(app: &InstalledApp) -> Self {
        let base = SearchAnchors::from_app(app);
        let bundle_id = Some(app.bundle_id.trim().to_string()).filter(|s| !s.is_empty());
        let bundle_id_lower = bundle_id.as_ref().map(|s| s.to_ascii_lowercase());

        let bundle_suffix_lower = bundle_id_lower.as_ref().and_then(|bid| {
            bid.rsplit('.')
                .next()
                .filter(|seg| seg.len() >= 4 && !is_generic_token(seg))
                .map(|s| s.to_string())
        });

        let app_stem_lower = if !app.install_location.trim().is_empty() {
            let p = Path::new(&app.install_location);
            let is_app = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("app"))
                .unwrap_or(false);
            if is_app {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| s.len() >= 3 && !is_generic_token(s))
            } else {
                None
            }
        } else {
            None
        };

        let cask_token_lower = Some(app.cask_token.trim().to_ascii_lowercase())
            .filter(|s| s.len() >= 3 && !is_generic_token(s));

        let install_location_lower = if !app.install_location.trim().is_empty() {
            Some(normalize_fs_path(Path::new(&app.install_location)).to_ascii_lowercase())
        } else {
            None
        };

        Self {
            base,
            bundle_id,
            bundle_id_lower,
            bundle_suffix_lower,
            app_stem_lower,
            cask_token_lower,
            install_location_lower,
        }
    }

    fn is_apple_first_party(&self) -> bool {
        if let Some(ref bid) = self.bundle_id_lower {
            if bid.starts_with("com.apple.") {
                return true;
            }
        }
        if let Some(ref loc) = self.install_location_lower {
            if loc.starts_with("/system/") {
                return true;
            }
        }
        false
    }

    fn matches_bundle_id_exact_or_prefix(&self, candidate_lower: &str) -> bool {
        let Some(ref bid) = self.bundle_id_lower else {
            return false;
        };
        if bid.len() < 4 {
            return false;
        }
        candidate_lower == bid
            || candidate_lower.starts_with(&format!("{}.", bid))
            || candidate_lower.starts_with(&format!("{}-", bid))
            || candidate_lower.starts_with(&format!("{}_", bid))
    }

    fn matches_group_container(&self, candidate_lower: &str) -> bool {
        let Some(ref bid) = self.bundle_id_lower else {
            return false;
        };
        if bid.len() < 5 {
            return false;
        }
        // Group containers typically follow `<TEAMID>.<bundle_id>` or `group.<bundle_id>`.
        candidate_lower == bid
            || candidate_lower.ends_with(&format!(".{}", bid))
            || candidate_lower.contains(&format!(".{}.", bid))
            || candidate_lower.starts_with(&format!("{}.", bid))
    }

    fn match_entry_name(&self, raw_name: &str) -> Option<(ConfidenceLevel, String, &'static str, Option<String>)> {
        let trimmed = raw_name.trim();
        if trimmed.len() < 3 {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("com.apple.") || lower.contains("com.unbind.desktop") {
            return None;
        }

        // Strip well-known macOS artifact suffixes before matching.
        let stripped = lower
            .strip_suffix(".plist")
            .or_else(|| lower.strip_suffix(".savedstate"))
            .or_else(|| lower.strip_suffix(".binarycookies"))
            .or_else(|| lower.strip_suffix(".app"))
            .unwrap_or(&lower);

        // 1. Exact or dotted-prefix Bundle ID match (highest precision).
        if self.matches_bundle_id_exact_or_prefix(stripped) {
            let bid = self.bundle_id.clone().unwrap_or_default();
            return Some((
                ConfidenceLevel::High,
                format!("Exact match with Bundle ID '{}'", bid),
                "macos_bundle_id_match",
                Some(bid),
            ));
        }

        // 2. Exact match with `.app` bundle stem.
        if let Some(ref stem) = self.app_stem_lower {
            if stripped == stem {
                return Some((
                    ConfidenceLevel::High,
                    format!("Name matches application '{}'", self.base.clean_name),
                    "macos_name_match",
                    Some(self.base.clean_name.clone()),
                ));
            }
        }

        // 3. Exact match with Homebrew Cask token.
        if let Some(ref token) = self.cask_token_lower {
            if stripped == token {
                return Some((
                    ConfidenceLevel::High,
                    format!("Name matches application '{}'", token),
                    "macos_name_match",
                    Some(token.clone()),
                ));
            }
        }

        // 4. Shared anchor name matching (clean_name / compact_name / substring).
        if let Some(hit) = self.base.match_name(stripped) {
            return Some((
                hit.confidence,
                hit.reason,
                "macos_name_match",
                hit.reason_param,
            ));
        }

        // 5. Bundle suffix match (medium confidence only, e.g. `com.vendor.mytool` -> `mytool`).
        if let Some(ref suffix) = self.bundle_suffix_lower {
            if suffix.len() >= 5 && stripped == suffix {
                return Some((
                    ConfidenceLevel::Medium,
                    format!("Name matches bundle suffix '{}'", suffix),
                    "macos_name_match",
                    Some(suffix.clone()),
                ));
            }
        }

        None
    }
}

/// Scan macOS leftovers for an installed (or dropped) application across the `.app` bundle,
/// `~/Library/*`, `/Library/*`, `/var/db/receipts`, Homebrew Caskroom, and saved install traces.
/// Strictly honors `is_protected_path()`, skips `com.apple.*`, and never scans TCC user folders.
pub fn scan_macos_leftovers(app: &InstalledApp, trace: Option<&InstallTrace>) -> Vec<LeftoverItem> {
    let home_dir = std::env::var("HOME")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/nonexistent"));
    let sys_library = PathBuf::from("/Library");
    let receipts_dir = PathBuf::from("/var/db/receipts");
    let caskroom_dirs = vec![
        PathBuf::from("/opt/homebrew/Caskroom"),
        PathBuf::from("/usr/local/Caskroom"),
    ];
    scan_macos_leftovers_in_roots(
        app,
        &home_dir,
        &sys_library,
        &receipts_dir,
        &caskroom_dirs,
        trace,
    )
}

/// Testable macOS leftover scanner with injectable root directories (for sandbox E2E tests).
pub fn scan_macos_leftovers_in_roots(
    app: &InstalledApp,
    home_dir: &Path,
    sys_library: &Path,
    receipts_dir: &Path,
    caskroom_dirs: &[PathBuf],
    trace: Option<&InstallTrace>,
) -> Vec<LeftoverItem> {
    if app.is_system_component {
        return Vec::new();
    }
    let anchors = MacAnchors::from_app(app);
    if anchors.is_apple_first_party() {
        return Vec::new();
    }

    let user_library = home_dir.join("Library");

    let mut items = Vec::new();

    // 1. Primary `.app` bundle or target path itself.
    if !app.install_location.trim().is_empty() {
        let p = Path::new(&app.install_location);
        if p.exists() && !is_protected_path(p) {
            let size = compute_dir_size_bounded(p, 8000);
            let is_app_bundle = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("app"))
                .unwrap_or(false);
            let (reason, reason_code) = if is_app_bundle {
                (
                    format!("Application bundle ({})", app.name),
                    "macos_app_bundle",
                )
            } else {
                (
                    "Remaining installation directory".to_string(),
                    "remaining_install_dir",
                )
            };
            items.push(make_item(
                if p.is_dir() {
                    LeftoverKind::Directory
                } else {
                    LeftoverKind::File
                },
                normalize_fs_path(p),
                None,
                size,
                ConfidenceLevel::High,
                reason,
                reason_code,
                Some(app.name.clone()),
                true,
                path_likely_needs_elevation(p),
            ));
        }
    }

    // 2. Scan User Library & System Library targets in parallel.
    let (user_items, sys_items) = rayon::join(
        || scan_user_library(&user_library, &anchors),
        || scan_system_library(sys_library, receipts_dir, caskroom_dirs, app, &anchors),
    );
    items.extend(user_items);
    items.extend(sys_items);

    // 3. Merge recorded Install Tracker trace items (if any still exist on disk).
    if let Some(tr) = trace {
        append_macos_trace_leftovers(tr, &mut items);
    }

    // Deduplicate by (kind, lowercase normalized path).
    let mut seen: HashSet<String> = HashSet::new();
    let mut deduped = Vec::with_capacity(items.len());
    for item in items {
        let key = format!("{:?}|{}", item.kind, item.path.to_ascii_lowercase());
        if seen.insert(key) {
            deduped.push(item);
        }
    }

    // Sort High confidence first, then `.app` bundle first, then path alphabetically.
    deduped.sort_by(|a, b| {
        let conf_ord = |c: ConfidenceLevel| match c {
            ConfidenceLevel::High => 0,
            ConfidenceLevel::Medium => 1,
            ConfidenceLevel::Protected => 2,
        };
        let bundle_ord = |item: &LeftoverItem| {
            if item.reason_code == "macos_app_bundle" {
                0u8
            } else {
                1u8
            }
        };
        conf_ord(a.confidence)
            .cmp(&conf_ord(b.confidence))
            .then_with(|| bundle_ord(a).cmp(&bundle_ord(b)))
            .then_with(|| a.path.to_ascii_lowercase().cmp(&b.path.to_ascii_lowercase()))
    });

    deduped
}

fn scan_user_library(user_library: &Path, anchors: &MacAnchors) -> Vec<LeftoverItem> {
    if !user_library.is_dir() {
        return Vec::new();
    }

    let mut out = Vec::new();

    // General user library directories (Application Support, Caches, Logs, HTTPStorages, WebKit,
    // Saved Application State, Cookies, Application Scripts).
    let general_dirs = [
        ("Application Support", true),
        ("Caches", true),
        ("Logs", true),
        ("Saved Application State", false),
        ("HTTPStorages", false),
        ("WebKit", false),
        ("Cookies", false),
        ("Application Scripts", false),
    ];

    for (sub, allow_vendor_subdir) in general_dirs {
        let container = user_library.join(sub);
        if container.is_dir() {
            scan_library_container(&container, anchors, false, allow_vendor_subdir, &mut out);
        }
    }

    // ~/Library/Preferences & ~/Library/Preferences/ByHost
    let prefs = user_library.join("Preferences");
    if prefs.is_dir() {
        scan_preferences_dir(&prefs, anchors, false, &mut out);
        let by_host = prefs.join("ByHost");
        if by_host.is_dir() {
            scan_preferences_dir(&by_host, anchors, false, &mut out);
        }
    }

    // ~/Library/Containers/<bundle_id>
    let containers = user_library.join("Containers");
    if containers.is_dir() {
        scan_containers_dir(&containers, anchors, &mut out);
    }

    // ~/Library/Group Containers/*<bundle_id>*
    let group_containers = user_library.join("Group Containers");
    if group_containers.is_dir() {
        scan_group_containers_dir(&group_containers, anchors, &mut out);
    }

    // ~/Library/LaunchAgents/*.plist
    let launch_agents = user_library.join("LaunchAgents");
    if launch_agents.is_dir() {
        scan_launchd_dir(
            &launch_agents,
            anchors,
            LeftoverKind::LaunchAgent,
            "macos_launch_agent",
            false,
            &mut out,
        );
    }

    out
}

fn scan_system_library(
    sys_library: &Path,
    receipts_dir: &Path,
    caskroom_dirs: &[PathBuf],
    app: &InstalledApp,
    anchors: &MacAnchors,
) -> Vec<LeftoverItem> {
    let mut out = Vec::new();

    if sys_library.is_dir() {
        for sub in ["Application Support", "Caches"] {
            let container = sys_library.join(sub);
            if container.is_dir() {
                scan_library_container(&container, anchors, true, true, &mut out);
            }
        }

        let prefs = sys_library.join("Preferences");
        if prefs.is_dir() {
            scan_preferences_dir(&prefs, anchors, true, &mut out);
        }

        let agents = sys_library.join("LaunchAgents");
        if agents.is_dir() {
            scan_launchd_dir(
                &agents,
                anchors,
                LeftoverKind::LaunchAgent,
                "macos_launch_agent",
                true,
                &mut out,
            );
        }

        let daemons = sys_library.join("LaunchDaemons");
        if daemons.is_dir() {
            scan_launchd_dir(
                &daemons,
                anchors,
                LeftoverKind::LaunchDaemon,
                "macos_launch_daemon",
                true,
                &mut out,
            );
        }

        let helpers = sys_library.join("PrivilegedHelperTools");
        if helpers.is_dir() {
            scan_privileged_helpers(&helpers, anchors, &mut out);
        }
    }

    // Package receipts: `/var/db/receipts/<bundle_id>.*` (honoring is_protected_path).
    if receipts_dir.is_dir() {
        if let Some(ref bid_lower) = anchors.bundle_id_lower {
            if let Ok(entries) = fs::read_dir(receipts_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if !p.is_file() || is_protected_path(&p) {
                        continue;
                    }
                    let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    let lower = fname.to_ascii_lowercase();
                    if lower.starts_with("com.apple.") {
                        continue;
                    }
                    if lower.starts_with(&format!("{}.", bid_lower)) {
                        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                        out.push(make_item(
                            LeftoverKind::File,
                            normalize_fs_path(&p),
                            None,
                            size,
                            ConfidenceLevel::High,
                            format!("Installer package receipt ({})", fname),
                            "macos_receipt",
                            Some(fname.to_string()),
                            true,
                            path_likely_needs_elevation(&p),
                        ));
                    }
                }
            }
        }
    }

    // Homebrew Caskroom directory when cask_token is known.
    let token = app.cask_token.trim();
    if !token.is_empty() && !token.contains('/') && !token.contains("..") {
        for caskroom in caskroom_dirs {
            let cask_dir = caskroom.join(token);
            if cask_dir.is_dir() && !is_protected_path(&cask_dir) {
                let size = compute_dir_size_bounded(&cask_dir, 3000);
                out.push(make_item(
                    LeftoverKind::Directory,
                    normalize_fs_path(&cask_dir),
                    None,
                    size,
                    ConfidenceLevel::High,
                    format!("Homebrew Caskroom metadata ({})", token),
                    "macos_homebrew_cask",
                    Some(token.to_string()),
                    true,
                    path_likely_needs_elevation(&cask_dir),
                ));
            }
        }
    }

    out
}

fn scan_library_container(
    container: &Path,
    anchors: &MacAnchors,
    default_elevated: bool,
    allow_vendor_subdir: bool,
    out: &mut Vec<LeftoverItem>,
) {
    let Ok(entries) = fs::read_dir(container) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if is_protected_path(&p) {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("com.apple.") || lower.contains("com.unbind.desktop") {
            continue;
        }

        if let Some((conf, reason, code, param)) = anchors.match_entry_name(name) {
            let is_dir = p.is_dir();
            let size = if is_dir {
                compute_dir_size_bounded(&p, 3000)
            } else {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            };
            let req_elev = default_elevated || path_likely_needs_elevation(&p);
            out.push(make_item(
                if is_dir {
                    LeftoverKind::Directory
                } else {
                    LeftoverKind::File
                },
                normalize_fs_path(&p),
                None,
                size,
                conf,
                reason,
                code,
                param,
                conf == ConfidenceLevel::High,
                req_elev,
            ));
            continue;
        }

        // Check 2nd-level child inside a matching publisher/vendor folder.
        if allow_vendor_subdir && p.is_dir() && anchors.base.publisher_matches_folder(name) {
            if let Ok(sub_entries) = fs::read_dir(&p) {
                for sub in sub_entries.flatten() {
                    let sub_path = sub.path();
                    if is_protected_path(&sub_path) {
                        continue;
                    }
                    let Some(sub_name) = sub_path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if let Some((conf, reason, _code, param)) = anchors.match_entry_name(sub_name) {
                        let is_dir = sub_path.is_dir();
                        let size = if is_dir {
                            compute_dir_size_bounded(&sub_path, 3000)
                        } else {
                            sub.metadata().map(|m| m.len()).unwrap_or(0)
                        };
                        let req_elev = default_elevated || path_likely_needs_elevation(&sub_path);
                        out.push(make_item(
                            if is_dir {
                                LeftoverKind::Directory
                            } else {
                                LeftoverKind::File
                            },
                            normalize_fs_path(&sub_path),
                            None,
                            size,
                            conf,
                            format!("{} (under publisher folder)", reason),
                            "publisher_subdir_match",
                            param,
                            conf == ConfidenceLevel::High,
                            req_elev,
                        ));
                    }
                }
            }
        }
    }
}

fn scan_preferences_dir(
    prefs_dir: &Path,
    anchors: &MacAnchors,
    default_elevated: bool,
    out: &mut Vec<LeftoverItem>,
) {
    let Ok(entries) = fs::read_dir(prefs_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() || is_protected_path(&p) {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        if !lower.ends_with(".plist")
            || lower.starts_with("com.apple.")
            || lower.contains("com.unbind.desktop")
        {
            continue;
        }

        let stem = lower.strip_suffix(".plist").unwrap_or(&lower);
        let matched = if anchors.matches_bundle_id_exact_or_prefix(stem) {
            Some((ConfidenceLevel::High, true))
        } else if let Some((conf, _, _, _)) = anchors.match_entry_name(fname) {
            Some((
                ConfidenceLevel::Medium,
                conf == ConfidenceLevel::High && anchors.bundle_id_lower.is_none(),
            ))
        } else {
            None
        };

        if let Some((conf, selected)) = matched {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let req_elev = default_elevated || path_likely_needs_elevation(&p);
            out.push(make_item(
                LeftoverKind::PreferencePlist,
                normalize_fs_path(&p),
                None,
                size,
                conf,
                format!("Application preference plist ({})", fname),
                "macos_preference_plist",
                Some(fname.to_string()),
                selected,
                req_elev,
            ));
        }
    }
}

fn scan_containers_dir(containers_dir: &Path, anchors: &MacAnchors, out: &mut Vec<LeftoverItem>) {
    let Some(ref bid_lower) = anchors.bundle_id_lower else {
        return;
    };
    let Ok(entries) = fs::read_dir(containers_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() || is_protected_path(&p) {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("com.apple.") || lower.contains("com.unbind.desktop") {
            continue;
        }
        if lower == *bid_lower {
            let size = compute_dir_size_bounded(&p, 4000);
            out.push(make_item(
                LeftoverKind::Directory,
                normalize_fs_path(&p),
                None,
                size,
                ConfidenceLevel::High,
                format!("Sandboxed app container ({})", name),
                "macos_container",
                Some(name.to_string()),
                true,
                path_likely_needs_elevation(&p),
            ));
        }
    }
}

fn scan_group_containers_dir(
    group_dir: &Path,
    anchors: &MacAnchors,
    out: &mut Vec<LeftoverItem>,
) {
    let Ok(entries) = fs::read_dir(group_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() || is_protected_path(&p) {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("com.apple.") || lower.contains("com.unbind.desktop") {
            continue;
        }
        if anchors.matches_group_container(&lower) {
            let size = compute_dir_size_bounded(&p, 4000);
            out.push(make_item(
                LeftoverKind::Directory,
                normalize_fs_path(&p),
                None,
                size,
                ConfidenceLevel::High,
                format!("Shared App Group container ({})", name),
                "macos_group_container",
                Some(name.to_string()),
                true,
                path_likely_needs_elevation(&p),
            ));
        }
    }
}

fn scan_launchd_dir(
    dir: &Path,
    anchors: &MacAnchors,
    kind: LeftoverKind,
    reason_code: &'static str,
    default_elevated: bool,
    out: &mut Vec<LeftoverItem>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() || is_protected_path(&p) {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        if !lower.ends_with(".plist")
            || lower.starts_with("com.apple.")
            || lower.contains("com.unbind.desktop")
        {
            continue;
        }

        let stem = lower.strip_suffix(".plist").unwrap_or(&lower);
        let mut matched_label: Option<String> = None;
        let mut high_conf = false;

        if anchors.matches_bundle_id_exact_or_prefix(stem) {
            matched_label = Some(fname.trim_end_matches(".plist").to_string());
            high_conf = true;
        } else if let Ok(plist::Value::Dictionary(dict)) = plist::Value::from_file(&p) {
            let label = dict
                .get("Label")
                .and_then(|v| v.as_string())
                .unwrap_or("")
                .trim();
            let label_lower = label.to_ascii_lowercase();
            if label_lower.starts_with("com.apple.") || label_lower.contains("com.unbind.desktop") {
                continue;
            }
            if anchors.matches_bundle_id_exact_or_prefix(&label_lower) {
                matched_label = Some(label.to_string());
                high_conf = true;
            } else if let Some(ref inst_lower) = anchors.install_location_lower {
                if inst_lower.len() >= 6 && plist_references_install_path(&dict, inst_lower) {
                    matched_label = Some(if label.is_empty() {
                        fname.to_string()
                    } else {
                        label.to_string()
                    });
                    high_conf = true;
                }
            }
        }

        if matched_label.is_none() {
            if let Some((conf, _, _, _)) = anchors.match_entry_name(fname) {
                if conf == ConfidenceLevel::High {
                    matched_label = Some(fname.trim_end_matches(".plist").to_string());
                    high_conf = false;
                }
            }
        }

        if let Some(label) = matched_label {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let conf = if high_conf {
                ConfidenceLevel::High
            } else {
                ConfidenceLevel::Medium
            };
            let req_elev = default_elevated || path_likely_needs_elevation(&p);
            let reason = if kind == LeftoverKind::LaunchDaemon {
                format!("System LaunchDaemon ({})", label)
            } else {
                format!("Background LaunchAgent ({})", label)
            };
            out.push(make_item(
                kind,
                normalize_fs_path(&p),
                None,
                size,
                conf,
                reason,
                reason_code,
                Some(label),
                high_conf,
                req_elev,
            ));
        }
    }
}

fn plist_references_install_path(dict: &plist::Dictionary, inst_lower: &str) -> bool {
    if let Some(prog) = dict.get("Program").and_then(|v| v.as_string()) {
        if normalize_fs_path(Path::new(prog))
            .to_ascii_lowercase()
            .starts_with(inst_lower)
        {
            return true;
        }
    }
    if let Some(args) = dict.get("ProgramArguments").and_then(|v| v.as_array()) {
        for arg in args {
            if let Some(s) = arg.as_string() {
                if normalize_fs_path(Path::new(s))
                    .to_ascii_lowercase()
                    .starts_with(inst_lower)
                {
                    return true;
                }
            }
        }
    }
    false
}

fn scan_privileged_helpers(dir: &Path, anchors: &MacAnchors, out: &mut Vec<LeftoverItem>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() || is_protected_path(&p) {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("com.apple.") || lower.contains("com.unbind.desktop") {
            continue;
        }
        if anchors.matches_bundle_id_exact_or_prefix(&lower) {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(make_item(
                LeftoverKind::File,
                normalize_fs_path(&p),
                None,
                size,
                ConfidenceLevel::High,
                format!("Exact match with Bundle ID ({})", name),
                "macos_bundle_id_match",
                Some(name.to_string()),
                true,
                true,
            ));
        }
    }
}

fn append_macos_trace_leftovers(trace: &InstallTrace, out: &mut Vec<LeftoverItem>) {
    for dir_str in &trace.added_dirs {
        let p = Path::new(dir_str);
        if p.exists() && !is_protected_path(p) {
            out.push(make_item(
                LeftoverKind::Directory,
                normalize_fs_path(p),
                None,
                compute_dir_size_bounded(p, 2000),
                ConfidenceLevel::High,
                "Captured by Install Tracker".to_string(),
                "tracked_install",
                None,
                true,
                path_likely_needs_elevation(p),
            ));
        }
    }
    for file_str in &trace.added_files {
        let p = Path::new(file_str);
        if p.exists() && p.is_file() && !is_protected_path(p) {
            let sz = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            let kind = classify_macos_file_kind(p);
            out.push(make_item(
                kind,
                normalize_fs_path(p),
                None,
                sz,
                ConfidenceLevel::High,
                "Captured by Install Tracker".to_string(),
                "tracked_install",
                None,
                true,
                path_likely_needs_elevation(p),
            ));
        }
    }
}

pub fn classify_macos_file_kind(path: &Path) -> LeftoverKind {
    let lower = normalize_fs_path(path).to_ascii_lowercase();
    if lower.ends_with(".plist") {
        if lower.contains("/launchdaemons/") {
            return LeftoverKind::LaunchDaemon;
        }
        if lower.contains("/launchagents/") {
            return LeftoverKind::LaunchAgent;
        }
        if lower.contains("/preferences/") {
            return LeftoverKind::PreferencePlist;
        }
    }
    LeftoverKind::File
}

/// Build a synthetic `InstalledApp` target for macOS Force Removal from any dropped `.app` bundle,
/// folder, `.dmg`, `.pkg`, or standalone file (parsing `Info.plist` when targeting a `.app`).
pub fn build_macos_force_target_from_path(raw_path: &Path) -> InstalledApp {
    let resolved = fs::read_link(raw_path)
        .map(|target| {
            if target.is_absolute() {
                target
            } else {
                raw_path
                    .parent()
                    .map(|p| p.join(&target))
                    .unwrap_or(target)
            }
        })
        .unwrap_or_else(|_| raw_path.to_path_buf());

    // If the dropped path is inside a `.app` bundle (or is the `.app` bundle itself), parse Info.plist.
    let enclosing_app = resolved.ancestors().find(|anc| {
        anc.is_dir()
            && anc
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("app"))
                .unwrap_or(false)
    });

    if let Some(app_bundle) = enclosing_app {
        let scope = std::env::var("HOME")
            .ok()
            .filter(|h| {
                normalize_fs_path(app_bundle)
                    .to_ascii_lowercase()
                    .starts_with(&normalize_fs_path(Path::new(h)).to_ascii_lowercase())
            })
            .map(|_| InstallScope::User)
            .unwrap_or(InstallScope::Machine);
        if let Some(mut parsed) = parse_app_bundle(app_bundle, scope, false, &HashMap::new()) {
            parsed.id = format!("force:{}", Uuid::new_v4());
            return parsed;
        }
    }

    let (install_location, display_name) = if resolved.is_dir() {
        let name = resolved
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown App")
            .to_string();
        (normalize_fs_path(&resolved), name)
    } else {
        let stem = resolved
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown App")
            .to_string();
        let norm = normalize_fs_path(&resolved);
        (norm, stem)
    };

    InstalledApp {
        id: format!("force:{}", Uuid::new_v4()),
        name: display_name,
        publisher: String::new(),
        version: String::new(),
        install_date: String::new(),
        estimated_size_kb: 0,
        install_location,
        uninstall_string: String::new(),
        quiet_uninstall_string: String::new(),
        display_icon: normalize_fs_path(&resolved),
        url_info_about: String::new(),
        registry_key: String::new(),
        registry_hive: String::new(),
        registry_view: String::new(),
        product_code: String::new(),
        package_full_name: String::new(),
        package_family_name: String::new(),
        kind: AppKind::MacApp,
        scope: InstallScope::User,
        arch: Arch::Neutral,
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_scan_macos_leftovers_and_apple_blocking() {
        let tmp = tempdir().unwrap();
        let app_bundle = tmp.path().join("Apps").join("FluxNote.app");
        let home = tmp.path().join("home");
        let user_lib = home.join("Library");
        let sys_lib = tmp.path().join("sys_library");
        let receipts = tmp.path().join("receipts");
        let caskroom = tmp.path().join("Caskroom");

        fs::create_dir_all(app_bundle.join("Contents")).unwrap();
        fs::create_dir_all(user_lib.join("Application Support/FluxNote")).unwrap();
        fs::create_dir_all(user_lib.join("Caches/com.fluxlabs.fluxnote")).unwrap();
        fs::create_dir_all(user_lib.join("Preferences")).unwrap();
        fs::create_dir_all(user_lib.join("Containers/com.fluxlabs.fluxnote")).unwrap();
        fs::create_dir_all(user_lib.join("Group Containers/ABCDE12345.com.fluxlabs.fluxnote"))
            .unwrap();
        fs::create_dir_all(user_lib.join("LaunchAgents")).unwrap();
        fs::create_dir_all(sys_lib.join("LaunchDaemons")).unwrap();
        fs::create_dir_all(&receipts).unwrap();
        fs::create_dir_all(caskroom.join("fluxnote")).unwrap();

        fs::write(
            user_lib.join("Preferences/com.fluxlabs.fluxnote.plist"),
            b"bplist00",
        )
        .unwrap();
        fs::write(
            user_lib.join("Preferences/com.apple.finder.plist"),
            b"bplist00",
        )
        .unwrap();
        fs::write(
            user_lib.join("LaunchAgents/com.fluxlabs.fluxnote.agent.plist"),
            b"<plist/>",
        )
        .unwrap();
        fs::write(
            sys_lib.join("LaunchDaemons/com.fluxlabs.fluxnote.helper.plist"),
            b"<plist/>",
        )
        .unwrap();
        fs::write(receipts.join("com.fluxlabs.fluxnote.plist"), b"<plist/>").unwrap();

        let app = InstalledApp {
            id: "macos:/tmp/FluxNote.app".into(),
            name: "FluxNote".into(),
            publisher: "Flux Labs".into(),
            version: "1.0.0".into(),
            install_date: "2026-11-28".into(),
            estimated_size_kb: 0,
            install_location: normalize_fs_path(&app_bundle),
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
            package_manager: PackageManagerKind::Homebrew,
            size_measured: false,
            bundle_id: "com.fluxlabs.fluxnote".into(),
            cask_token: "fluxnote".into(),
        };

        let found = scan_macos_leftovers_in_roots(
            &app,
            &home,
            &sys_lib,
            &receipts,
            &[caskroom],
            None,
        );

        assert!(found.iter().any(|i| i.reason_code == "macos_app_bundle"));
        assert!(found.iter().any(|i| i.kind == LeftoverKind::PreferencePlist));
        assert!(found.iter().any(|i| i.kind == LeftoverKind::LaunchAgent));
        assert!(found.iter().any(|i| i.kind == LeftoverKind::LaunchDaemon && i.requires_elevation));
        assert!(found.iter().any(|i| i.reason_code == "macos_container"));
        assert!(found.iter().any(|i| i.reason_code == "macos_group_container"));
        assert!(found.iter().any(|i| i.reason_code == "macos_homebrew_cask"));
        assert!(found.iter().any(|i| i.reason_code == "macos_receipt"));
        assert!(!found.iter().any(|i| i.path.contains("com.apple.")));

        // Apple first-party apps must return zero leftovers.
        let mut apple_app = app.clone();
        apple_app.bundle_id = "com.apple.Safari".into();
        let apple_found =
            scan_macos_leftovers_in_roots(&apple_app, &home, &sys_lib, &receipts, &[], None);
        assert!(apple_found.is_empty());
    }
}
