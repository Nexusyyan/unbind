use crate::models::{AppKind, Arch, InstallScope, InstalledApp, PackageManagerKind};
use crate::safety::normalize_fs_path;
use chrono::{DateTime, Local};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const CPU_TYPE_X86: i32 = 7;
const CPU_TYPE_ABI64: i32 = 0x0100_0000;
const CPU_TYPE_X86_64: i32 = CPU_TYPE_X86 | CPU_TYPE_ABI64;
const CPU_TYPE_ARM: i32 = 12;
const CPU_TYPE_ARM64: i32 = CPU_TYPE_ARM | CPU_TYPE_ABI64;

const MH_MAGIC: u32 = 0xFEED_FACE;
const MH_CIGAM: u32 = 0xCEFA_EDFE;
const MH_MAGIC_64: u32 = 0xFEED_FACF;
const MH_CIGAM_64: u32 = 0xCFFA_EDFE;
const FAT_MAGIC: u32 = 0xCAFE_BABE;
const FAT_CIGAM: u32 = 0xBEBA_FECA;
const FAT_MAGIC_64: u32 = 0xCAFE_BABF;
const FAT_CIGAM_64: u32 = 0xBFBA_FECA;

/// Discover installed macOS `.app` bundles in parallel across `/Applications`,
/// `~/Applications`, `/System/Applications`, and `/System/Applications/Utilities`.
/// Strictly avoids scanning TCC-protected user folders (`~/Desktop`, `~/Documents`, etc.).
pub fn discover_macos_apps() -> Vec<InstalledApp> {
    let cask_map = build_homebrew_cask_map();

    let mut roots: Vec<(PathBuf, InstallScope, bool, usize)> = vec![
        (PathBuf::from("/Applications"), InstallScope::Machine, false, 2),
        (
            PathBuf::from("/System/Applications"),
            InstallScope::Machine,
            true,
            1,
        ),
        (
            PathBuf::from("/System/Applications/Utilities"),
            InstallScope::Machine,
            true,
            1,
        ),
    ];

    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            let user_apps = PathBuf::from(trimmed).join("Applications");
            if user_apps.is_dir() {
                roots.push((user_apps, InstallScope::User, false, 2));
            }
        }
    }

    let mut bundle_candidates: Vec<(PathBuf, InstallScope, bool)> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    for (root, scope, is_system, max_depth) in roots {
        if !root.is_dir() {
            continue;
        }
        collect_app_bundles(&root, max_depth, scope, is_system, &mut seen_paths, &mut bundle_candidates);
    }

    let mut apps: Vec<InstalledApp> = bundle_candidates
        .par_iter()
        .filter_map(|(path, scope, is_system)| parse_app_bundle(path, *scope, *is_system, &cask_map))
        .collect();

    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

fn collect_app_bundles(
    dir: &Path,
    remaining_depth: usize,
    scope: InstallScope,
    is_system: bool,
    seen: &mut HashSet<String>,
    out: &mut Vec<(PathBuf, InstallScope, bool)>,
) {
    if remaining_depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.starts_with('.') {
            continue;
        }
        let lower = fname.to_ascii_lowercase();
        if lower.ends_with(".app") {
            if path.is_dir() {
                let key = normalize_fs_path(&path).to_ascii_lowercase();
                if seen.insert(key) {
                    out.push((path, scope, is_system));
                }
            }
            // Never recurse inside a `.app` bundle.
            continue;
        }

        if remaining_depth > 1 && path.is_dir() {
            // Avoid following symlink loops into external volumes or TCC folders.
            if let Ok(meta) = fs::symlink_metadata(&path) {
                if !meta.file_type().is_symlink() {
                    collect_app_bundles(&path, remaining_depth - 1, scope, is_system, seen, out);
                }
            }
        }
    }
}

/// Build a lookup map from lowercase `.app` bundle filename (e.g. `"visual studio code.app"`)
/// to Homebrew Cask token by scanning `/opt/homebrew/Caskroom` and `/usr/local/Caskroom`.
pub fn build_homebrew_cask_map() -> HashMap<String, String> {
    let roots = [
        PathBuf::from("/opt/homebrew/Caskroom"),
        PathBuf::from("/usr/local/Caskroom"),
    ];
    build_homebrew_cask_map_in_roots(&roots)
}

pub fn build_homebrew_cask_map_in_roots(caskroom_roots: &[PathBuf]) -> HashMap<String, String> {
    let mut map = HashMap::new();

    for root in caskroom_roots {
        if !root.is_dir() {
            continue;
        }
        let Ok(casks) = fs::read_dir(root) else {
            continue;
        };
        for cask_entry in casks.flatten() {
            let cask_dir = cask_entry.path();
            if !cask_dir.is_dir() {
                continue;
            }
            let Some(token) = cask_dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with('.'))
            else {
                continue;
            };
            let token_str = token.to_string();

            // 1. Inspect installed version directories directly for `.app` bundles.
            if let Ok(ver_entries) = fs::read_dir(&cask_dir) {
                for ver_entry in ver_entries.flatten() {
                    let ver_path = ver_entry.path();
                    let Some(ver_name) = ver_path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if ver_name == ".metadata" {
                        collect_cask_apps_from_metadata(&ver_path, &token_str, &mut map);
                        continue;
                    }
                    if ver_name.starts_with('.') || !ver_path.is_dir() {
                        continue;
                    }
                    collect_cask_apps_in_version_dir(&ver_path, &token_str, 2, &mut map);
                }
            }
        }
    }

    map
}

fn collect_cask_apps_in_version_dir(
    dir: &Path,
    token: &str,
    depth: usize,
    map: &mut HashMap<String, String>,
) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".app") {
            map.entry(lower).or_insert_with(|| token.to_string());
        } else if depth > 1 && p.is_dir() {
            collect_cask_apps_in_version_dir(&p, token, depth - 1, map);
        }
    }
}

fn collect_cask_apps_from_metadata(
    meta_dir: &Path,
    token: &str,
    map: &mut HashMap<String, String>,
) {
    // Bounded walk under `.metadata/<ver>/<ts>/Casks/<token>.{rb,json}` to catch moved `.app` casks.
    for entry in walkdir::WalkDir::new(meta_dir)
        .max_depth(4)
        .into_iter()
        .flatten()
        .take(32)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "rb" && ext != "json" {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > 64 * 1024 {
            continue;
        }
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        for app_name in extract_app_names_from_cask_definition(&content) {
            map.entry(app_name.to_ascii_lowercase())
                .or_insert_with(|| token.to_string());
        }
    }
}

/// Extract quoted `*.app` filenames referenced inside Homebrew Cask `.rb` or `.json` metadata.
pub fn extract_app_names_from_cask_definition(content: &str) -> Vec<String> {
    let mut results = Vec::new();
    for quote in ['"', '\''] {
        let mut rest = content;
        while let Some(start) = rest.find(quote) {
            let after = &rest[start + 1..];
            let Some(end) = after.find(quote) else {
                break;
            };
            let segment = &after[..end];
            if segment.len() >= 5
                && segment.len() <= 160
                && segment.to_ascii_lowercase().ends_with(".app")
                && !segment.contains('\n')
                && !segment.contains('\r')
            {
                let leaf = segment.rsplit('/').next().unwrap_or(segment).trim();
                if leaf.len() >= 5 && !leaf.starts_with('.') {
                    results.push(leaf.to_string());
                }
            }
            rest = &after[end + 1..];
        }
    }
    results
}

/// Parse a single macOS `.app` bundle into an `InstalledApp`.
pub fn parse_app_bundle(
    app_path: &Path,
    scope: InstallScope,
    is_system_dir: bool,
    cask_map: &HashMap<String, String>,
) -> Option<InstalledApp> {
    if !app_path.is_dir() {
        return None;
    }

    let app_file_name = app_path.file_name()?.to_string_lossy().to_string();
    let app_stem = app_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&app_file_name)
        .trim()
        .to_string();

    let contents_dir = app_path.join("Contents");
    let info_plist_path = contents_dir.join("Info.plist");
    let dict = plist::Value::from_file(&info_plist_path)
        .ok()
        .and_then(|v| v.into_dictionary());

    let get_str = |key: &str| -> String {
        dict.as_ref()
            .and_then(|d| d.get(key))
            .and_then(|v| v.as_string())
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };

    let display_name = {
        let disp = get_str("CFBundleDisplayName");
        let name = get_str("CFBundleName");
        if !disp.is_empty() {
            disp
        } else if !name.is_empty() {
            name
        } else {
            app_stem.clone()
        }
    };
    if display_name.is_empty() {
        return None;
    }

    let bundle_id = get_str("CFBundleIdentifier");
    let version = {
        let short_ver = get_str("CFBundleShortVersionString");
        let build_ver = get_str("CFBundleVersion");
        if !short_ver.is_empty() {
            short_ver
        } else {
            build_ver
        }
    };

    let copyright = get_str("NSHumanReadableCopyright");
    let publisher = derive_publisher(&copyright, &bundle_id);

    let executable_name = get_str("CFBundleExecutable");
    let arch = detect_bundle_arch(&contents_dir, &executable_name);

    let icon_file = get_str("CFBundleIconFile");
    let icon_name = get_str("CFBundleIconName");
    let display_icon = resolve_bundle_icon_path(app_path, &contents_dir, &icon_file, &icon_name);

    let is_mas = contents_dir.join("_MASReceipt").join("receipt").exists();
    let kind = if is_mas {
        AppKind::StoreApp
    } else {
        AppKind::MacApp
    };

    let norm_path = normalize_fs_path(app_path);
    let lower_path = norm_path.to_ascii_lowercase();
    let is_system_component = is_system_dir || lower_path.starts_with("/system/");

    // Detect Homebrew Cask via Caskroom map or symlink target pointing into Caskroom.
    let cask_token = detect_cask_token(app_path, &app_file_name, cask_map);
    let package_manager = if !cask_token.is_empty() {
        PackageManagerKind::Homebrew
    } else {
        PackageManagerKind::None
    };

    let install_date = read_bundle_date(app_path);
    let id = format!("macos:{}", norm_path);

    Some(InstalledApp {
        id,
        name: display_name,
        publisher,
        version,
        install_date,
        estimated_size_kb: 0,
        install_location: norm_path,
        uninstall_string: String::new(),
        quiet_uninstall_string: String::new(),
        display_icon,
        url_info_about: String::new(),
        registry_key: String::new(),
        registry_hive: String::new(),
        registry_view: String::new(),
        product_code: String::new(),
        package_full_name: String::new(),
        package_family_name: String::new(),
        kind,
        scope,
        arch,
        is_system_component,
        is_windows_update: false,
        is_valid_entry: true,
        has_uninstaller: !is_system_component,
        tracked_trace_id: None,
        package_manager,
        size_measured: false,
        bundle_id,
        cask_token,
    })
}

fn detect_cask_token(
    app_path: &Path,
    app_file_name: &str,
    cask_map: &HashMap<String, String>,
) -> String {
    if let Some(tok) = cask_map.get(&app_file_name.to_ascii_lowercase()) {
        return tok.clone();
    }
    if let Ok(target) = fs::read_link(app_path) {
        let target_str = target.to_string_lossy();
        if let Some(idx) = target_str.find("/Caskroom/") {
            let after = &target_str[idx + "/Caskroom/".len()..];
            if let Some(token) = after.split('/').next() {
                if !token.is_empty() && !token.starts_with('.') {
                    return token.to_string();
                }
            }
        }
    }
    String::new()
}

fn read_bundle_date(app_path: &Path) -> String {
    let Ok(meta) = fs::metadata(app_path) else {
        return String::new();
    };
    let Ok(time) = meta.created().or_else(|_| meta.modified()) else {
        return String::new();
    };
    let dt: DateTime<Local> = time.into();
    dt.format("%Y-%m-%d").to_string()
}

fn resolve_bundle_icon_path(
    app_path: &Path,
    contents_dir: &Path,
    icon_file: &str,
    icon_name: &str,
) -> String {
    let resources = contents_dir.join("Resources");
    if resources.is_dir() {
        for raw in [icon_file, icon_name] {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let direct = resources.join(trimmed);
            if direct.is_file() {
                return direct.to_string_lossy().to_string();
            }
            if !trimmed.to_ascii_lowercase().ends_with(".icns") {
                let with_ext = resources.join(format!("{}.icns", trimmed));
                if with_ext.is_file() {
                    return with_ext.to_string_lossy().to_string();
                }
            }
        }

        // Fallback: pick AppIcon.icns or first .icns inside Resources.
        let mut fallback_icns: Option<PathBuf> = None;
        if let Ok(entries) = fs::read_dir(&resources) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("icns"))
                    .unwrap_or(false)
                {
                    let fname = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if fname == "appicon.icns" || fname == "icon.icns" {
                        return p.to_string_lossy().to_string();
                    }
                    if fallback_icns.is_none() {
                        fallback_icns = Some(p);
                    }
                }
            }
        }
        if let Some(p) = fallback_icns {
            return p.to_string_lossy().to_string();
        }
    }

    // Fallback to `.app` bundle path so `icon.rs` can inspect Assets or fallback PNGs.
    app_path.to_string_lossy().to_string()
}

fn detect_bundle_arch(contents_dir: &Path, executable_name: &str) -> Arch {
    let macos_dir = contents_dir.join("MacOS");
    if !macos_dir.is_dir() {
        return Arch::Neutral;
    }

    if !executable_name.is_empty() {
        let exe_path = macos_dir.join(executable_name);
        if exe_path.is_file() {
            return parse_macho_arch(&exe_path);
        }
    }

    if let Ok(entries) = fs::read_dir(&macos_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                let arch = parse_macho_arch(&p);
                if arch != Arch::Neutral {
                    return arch;
                }
            }
        }
    }

    Arch::Neutral
}

/// Pure-Rust Mach-O header reader supporting Thin (64/32-bit) and Fat/Universal binaries.
pub fn parse_macho_arch(path: &Path) -> Arch {
    let Ok(mut file) = File::open(path) else {
        return Arch::Neutral;
    };
    let mut buf = [0u8; 512];
    let Ok(n) = file.read(&mut buf) else {
        return Arch::Neutral;
    };
    parse_macho_arch_bytes(&buf[..n])
}

/// Pure-Rust Mach-O header parser operating on raw header bytes (at least 8 bytes).
pub fn parse_macho_arch_bytes(data: &[u8]) -> Arch {
    if data.len() < 8 {
        return Arch::Neutral;
    }

    let magic_be = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    let magic_le = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);

    // Thin 64-bit / 32-bit Mach-O
    if magic_le == MH_MAGIC_64 || magic_le == MH_MAGIC {
        let cputype = i32::from_le_bytes([data[4], data[5], data[6], data[7]]);
        return cputype_to_arch(cputype);
    }
    if magic_be == MH_MAGIC_64 || magic_be == MH_MAGIC || magic_le == MH_CIGAM_64 || magic_le == MH_CIGAM {
        let cputype = i32::from_be_bytes([data[4], data[5], data[6], data[7]]);
        return cputype_to_arch(cputype);
    }

    // Fat (Universal) Mach-O: 32-bit (`0xCAFEBABE`) or 64-bit (`0xCAFEBABF`).
    // Guard against Java `.class` files which also start with `0xCAFEBABE` by bounding slice count.
    let (is_fat, is_be, entry_size) = if magic_be == FAT_MAGIC {
        (true, true, 20usize)
    } else if magic_be == FAT_MAGIC_64 {
        (true, true, 32usize)
    } else if magic_be == FAT_CIGAM {
        (true, false, 20usize)
    } else if magic_be == FAT_CIGAM_64 {
        (true, false, 32usize)
    } else {
        (false, true, 0usize)
    };

    if !is_fat {
        return Arch::Neutral;
    }

    let nfat = if is_be {
        u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize
    } else {
        u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize
    };
    if nfat == 0 || nfat > 20 {
        return Arch::Neutral;
    }

    let mut has_arm64 = false;
    let mut has_x64 = false;
    let mut has_x86 = false;

    for i in 0..nfat {
        let offset = 8 + i * entry_size;
        if offset + 4 > data.len() {
            break;
        }
        let cputype = if is_be {
            i32::from_be_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ])
        } else {
            i32::from_le_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ])
        };
        match cputype {
            CPU_TYPE_ARM64 => has_arm64 = true,
            CPU_TYPE_X86_64 => has_x64 = true,
            CPU_TYPE_X86 => has_x86 = true,
            _ => {}
        }
    }

    if has_arm64 && has_x64 {
        Arch::Universal
    } else if has_arm64 {
        Arch::Arm64
    } else if has_x64 {
        Arch::X64
    } else if has_x86 {
        Arch::X86
    } else {
        Arch::Neutral
    }
}

fn cputype_to_arch(cputype: i32) -> Arch {
    match cputype {
        CPU_TYPE_ARM64 => Arch::Arm64,
        CPU_TYPE_X86_64 => Arch::X64,
        CPU_TYPE_X86 => Arch::X86,
        _ => Arch::Neutral,
    }
}

/// Derive a clean publisher name from reverse-DNS `CFBundleIdentifier` or `NSHumanReadableCopyright`.
pub fn derive_publisher(copyright: &str, bundle_id: &str) -> String {
    if let Some(vendor) = vendor_from_bundle_id(bundle_id) {
        return vendor;
    }
    clean_copyright_publisher(copyright)
}

fn vendor_from_bundle_id(bundle_id: &str) -> Option<String> {
    let parts: Vec<&str> = bundle_id
        .trim()
        .split('.')
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 2 {
        return None;
    }

    let seg = if matches!(
        parts[0].to_ascii_lowercase().as_str(),
        "com" | "org" | "net" | "io" | "dev" | "app" | "co" | "me" | "ch" | "de" | "uk" | "jp" | "cn" | "edu" | "gov"
    ) {
        parts[1]
    } else {
        parts[0]
    };

    let lower = seg.to_ascii_lowercase();
    if lower.len() < 2 || matches!(lower.as_str(), "github" | "electron" | "tauri" | "desktop") {
        return None;
    }

    let known = match lower.as_str() {
        "apple" => Some("Apple Inc."),
        "microsoft" => Some("Microsoft"),
        "google" => Some("Google"),
        "jetbrains" => Some("JetBrains"),
        "adobe" => Some("Adobe"),
        "mozilla" => Some("Mozilla"),
        "docker" => Some("Docker"),
        "openai" => Some("OpenAI"),
        "anthropic" => Some("Anthropic"),
        "figma" => Some("Figma"),
        "slack" => Some("Slack"),
        "tinyspeck" => Some("Slack Technologies"),
        "spotify" => Some("Spotify"),
        "valve" | "valvesoftware" => Some("Valve"),
        "tencent" => Some("Tencent"),
        "bytedance" => Some("ByteDance"),
        "raycast" => Some("Raycast"),
        "linear" => Some("Linear"),
        "obsidian" | "md" => None,
        "1password" | "agilebits" => Some("1Password"),
        "brave" => Some("Brave Software"),
        "discord" | "hnc" => Some("Discord"),
        "kdrag0n" => Some("OrbStack"),
        "sublimehq" => Some("Sublime HQ"),
        "todesktop" => None,
        "vscodium" => Some("VSCodium"),
        "cursor" | "todesktop-cursor" => Some("Cursor"),
        "notion" => Some("Notion Labs"),
        "telegram" => Some("Telegram"),
        "videolan" => Some("VideoLAN"),
        "iina" => Some("IINA"),
        "iterm2" | "googlecode" => None,
        _ => None,
    };
    if let Some(name) = known {
        return Some(name.to_string());
    }

    // Title-case unknown reverse-DNS vendor segment.
    let mut chars = seg.chars();
    let first = chars.next()?.to_ascii_uppercase();
    let rest: String = chars.collect();
    Some(format!("{}{}", first, rest))
}

fn clean_copyright_publisher(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut s = trimmed
        .replace('\u{00a9}', " ")
        .replace("(c)", " ")
        .replace("(C)", " ");

    // Drop trailing "All rights reserved" clause.
    let lower = s.to_ascii_lowercase();
    if let Some(idx) = lower.find("all rights reserved") {
        s = s[..idx].to_string();
    }

    let tokens: Vec<&str> = s
        .split_whitespace()
        .filter(|tok| {
            let t = tok
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '-')
                .to_ascii_lowercase();
            if t.is_empty() || t == "copyright" {
                return false;
            }
            // Drop standalone years or year ranges like "2024" or "2020-2026".
            let is_year_tok = t
                .split('-')
                .all(|part| part.len() == 4 && part.chars().all(|c| c.is_ascii_digit()));
            !is_year_tok
        })
        .collect();

    let joined = tokens
        .join(" ")
        .trim_matches(|c: char| matches!(c, '.' | ',' | '-' | ';' | ':'))
        .trim()
        .to_string();

    if joined.len() > 64 {
        joined.chars().take(64).collect()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn make_thin_macho(cputype: i32) -> Vec<u8> {
        let mut bytes = vec![0u8; 32];
        bytes[0..4].copy_from_slice(&MH_MAGIC_64.to_le_bytes());
        bytes[4..8].copy_from_slice(&cputype.to_le_bytes());
        bytes
    }

    fn make_fat_macho(cputypes: &[i32]) -> Vec<u8> {
        let mut bytes = vec![0u8; 8 + cputypes.len() * 20];
        bytes[0..4].copy_from_slice(&FAT_MAGIC.to_be_bytes());
        bytes[4..8].copy_from_slice(&(cputypes.len() as u32).to_be_bytes());
        for (i, ct) in cputypes.iter().enumerate() {
            let off = 8 + i * 20;
            bytes[off..off + 4].copy_from_slice(&ct.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn test_parse_macho_arch_bytes_thin_fat_and_invalid() {
        assert_eq!(parse_macho_arch_bytes(&make_thin_macho(CPU_TYPE_ARM64)), Arch::Arm64);
        assert_eq!(parse_macho_arch_bytes(&make_thin_macho(CPU_TYPE_X86_64)), Arch::X64);
        assert_eq!(
            parse_macho_arch_bytes(&make_fat_macho(&[CPU_TYPE_ARM64, CPU_TYPE_X86_64])),
            Arch::Universal
        );
        assert_eq!(
            parse_macho_arch_bytes(&make_fat_macho(&[CPU_TYPE_ARM64])),
            Arch::Arm64
        );
        // Java class file starts with 0xCAFEBABE + version 0x0000003D (61 > 20 slices) -> Neutral.
        let java_class = [0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x3D];
        assert_eq!(parse_macho_arch_bytes(&java_class), Arch::Neutral);
        assert_eq!(parse_macho_arch_bytes(b"#!/bin/sh\necho hi"), Arch::Neutral);
    }

    #[test]
    fn test_parse_synthetic_app_bundle_and_cask_enrichment() {
        let tmp = tempdir().unwrap();
        let app_dir = tmp.path().join("DemoStudio.app");
        let macos_dir = app_dir.join("Contents").join("MacOS");
        let res_dir = app_dir.join("Contents").join("Resources");
        fs::create_dir_all(&macos_dir).unwrap();
        fs::create_dir_all(&res_dir).unwrap();

        let plist_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDisplayName</key>
    <string>Demo Studio</string>
    <key>CFBundleIdentifier</key>
    <string>com.jetbrains.demostudio</string>
    <key>CFBundleShortVersionString</key>
    <string>3.2.1</string>
    <key>CFBundleExecutable</key>
    <string>DemoStudio</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
</dict>
</plist>"#;
        fs::write(app_dir.join("Contents").join("Info.plist"), plist_xml).unwrap();
        fs::write(
            macos_dir.join("DemoStudio"),
            make_fat_macho(&[CPU_TYPE_ARM64, CPU_TYPE_X86_64]),
        )
        .unwrap();
        fs::write(res_dir.join("AppIcon.icns"), b"icns").unwrap();

        let caskroom = tmp.path().join("Caskroom");
        let cask_ver = caskroom.join("demo-studio").join("3.2.1");
        fs::create_dir_all(cask_ver.join("DemoStudio.app")).unwrap();
        let cask_map = build_homebrew_cask_map_in_roots(&[caskroom]);

        let parsed =
            parse_app_bundle(&app_dir, InstallScope::Machine, false, &cask_map).unwrap();
        assert_eq!(parsed.name, "Demo Studio");
        assert_eq!(parsed.bundle_id, "com.jetbrains.demostudio");
        assert_eq!(parsed.publisher, "JetBrains");
        assert_eq!(parsed.version, "3.2.1");
        assert_eq!(parsed.arch, Arch::Universal);
        assert_eq!(parsed.kind, AppKind::MacApp);
        assert_eq!(parsed.package_manager, PackageManagerKind::Homebrew);
        assert_eq!(parsed.cask_token, "demo-studio");
        assert!(parsed.display_icon.ends_with("AppIcon.icns"));
        assert!(parsed.has_uninstaller);

        // Adding _MASReceipt/receipt switches AppKind to StoreApp.
        let mas_dir = app_dir.join("Contents").join("_MASReceipt");
        fs::create_dir_all(&mas_dir).unwrap();
        fs::write(mas_dir.join("receipt"), b"mas-receipt").unwrap();
        let parsed_mas =
            parse_app_bundle(&app_dir, InstallScope::Machine, false, &HashMap::new()).unwrap();
        assert_eq!(parsed_mas.kind, AppKind::StoreApp);
    }

    #[test]
    fn test_extract_app_names_from_cask_definition() {
        let rb = r##"
cask "visual-studio-code" do
  version "1.96.0"
  app "Visual Studio Code.app"
  binary "#{appdir}/Visual Studio Code.app/Contents/Resources/app/bin/code"
end
"##;
        let names = extract_app_names_from_cask_definition(rb);
        assert!(names.iter().any(|n| n == "Visual Studio Code.app"));
    }

    #[test]
    fn test_clean_copyright_publisher() {
        assert_eq!(
            clean_copyright_publisher("Copyright (c) 2020-2026 Acme Corp. All rights reserved."),
            "Acme Corp"
        );
    }
}
