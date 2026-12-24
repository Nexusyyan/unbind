use crate::models::{
    CoreError, CoreResult, PendingUpdateOutcome, StagedUpdateInfo, UpdateCheckResult,
};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
#[cfg(any(windows, target_os = "macos"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
#[cfg(any(windows, target_os = "macos"))]
use std::sync::atomic::Ordering as AtomicOrdering;
#[cfg(any(windows, target_os = "macos"))]
use std::time::Instant;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const GITHUB_REPO: &str = "Nexusyyan/unbind";
pub const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/Nexusyyan/unbind/releases/latest";
pub const RELEASES_FALLBACK_URL: &str = "https://github.com/Nexusyyan/unbind/releases/latest";
pub const ALLOWED_RELEASE_URL_PREFIX: &str = "https://github.com/Nexusyyan/unbind";
pub const UPDATE_CANCELLED_CODE: &str = "UPDATE_CANCELLED";

#[cfg(any(windows, target_os = "macos"))]
const MAX_JSON_RESPONSE_BYTES: usize = 512 * 1024;
#[cfg(any(windows, target_os = "macos"))]
const MAX_CHECKSUMS_BYTES: usize = 256 * 1024;
const MAX_EXE_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024;
#[cfg(target_os = "macos")]
const MAX_MACOS_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
#[cfg(target_os = "macos")]
const MAX_MACOS_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;
#[cfg(target_os = "macos")]
const MAX_TAR_ENTRIES: usize = 2_048;
#[cfg(target_os = "macos")]
const MIN_MACHO_EXE_BYTES: u64 = 64 * 1024;
const MIN_PE_EXE_BYTES: u64 = 128 * 1024;
const IMAGE_FILE_MACHINE_I386: u16 = 0x014C;
const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
const IMAGE_FILE_MACHINE_ARM64: u16 = 0xAA64;
const PE32_PLUS_OPTIONAL_MAGIC: u16 = 0x020B;
#[cfg(any(windows, target_os = "macos"))]
const HTTP_404_SENTINEL: &str = "HTTP_404";
const MAX_NOTES_CHARS: usize = 4000;
#[cfg(any(windows, target_os = "macos"))]
const MAX_REDIRECTS: usize = 6;
const STALE_TEMP_AGE_SECS: u64 = 600;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<String>,
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let without_build = trimmed.split('+').next()?.trim();
    let (core, prerelease) = match without_build.split_once('-') {
        Some((c, pre)) => (c.trim(), Some(pre.trim().to_string()).filter(|s| !s.is_empty())),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(pa), Some(pb)) => {
                let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => pa.cmp(pb),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn compare_semver(a: &ParsedSemver, b: &ParsedSemver) -> Ordering {
    let core_ord = (a.major, a.minor, a.patch).cmp(&(b.major, b.minor, b.patch));
    if core_ord != Ordering::Equal {
        return core_ord;
    }
    match (&a.prerelease, &b.prerelease) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(pa), Some(pb)) => compare_prerelease(pa, pb),
    }
}

/// Parse a SemVer string like "v0.4.0" or "0.4.1-beta.1" into `(major, minor, patch)`.
pub fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    parse_semver(raw).map(|v| (v.major, v.minor, v.patch))
}

/// Returns true if `latest` is strictly greater than `current` (including prerelease -> stable).
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => compare_semver(&lat, &cur) == Ordering::Greater,
        _ => false,
    }
}

/// Strictly verify that a release or asset URL belongs to the official GitHub repository
/// using `url::Url`, rejecting embedded credentials, control characters, and shell metacharacters.
pub fn is_safe_release_url(url_str: &str) -> bool {
    let trimmed = url_str.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '&' | '|' | ';' | '<' | '>' | '`' | '$' | '(' | ')' | '"' | '\'' | '\\'
                )
        })
    {
        return false;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    if parsed.scheme() != "https"
        || parsed.host_str() != Some("github.com")
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return false;
    }
    let path = parsed.path();
    let expected_root = format!("/{}", GITHUB_REPO);
    let expected_prefix = format!("/{}/", GITHUB_REPO);
    if path != expected_root && !path.starts_with(&expected_prefix) {
        return false;
    }
    if parsed
        .path_segments()
        .map(|mut segs| segs.any(|s| s == "." || s == ".."))
        .unwrap_or(true)
    {
        return false;
    }
    true
}

/// Open a GitHub release URL in the default browser after strictly verifying the repository allowlist.
pub fn open_release_url(url_str: &str) -> CoreResult<()> {
    if !is_safe_release_url(url_str) {
        return Err(CoreError::SafetyBlocked(format!(
            "Blocked non-official release URL (must start with {})",
            ALLOWED_RELEASE_URL_PREFIX
        )));
    }
    crate::discovery::open_url(url_str)
}

/// Returns true if a binary path is executing inside macOS Gatekeeper App Translocation.
pub fn is_macos_translocated_path(path: &Path) -> bool {
    path.to_string_lossy()
        .to_ascii_lowercase()
        .contains("/apptranslocation/")
}

/// Evaluate macOS in-app self-update preflight conditions (App Translocation and read-only volumes).
pub fn detect_macos_update_preflight_for_path(exe_path: &Path) -> (bool, Option<String>) {
    if is_macos_translocated_path(exe_path) {
        return (false, Some("app_translocated".to_string()));
    }

    #[cfg(target_os = "macos")]
    {
        let probe_path = find_enclosing_app_bundle(exe_path).unwrap_or_else(|| exe_path.to_path_buf());
        if is_path_on_readonly_mount(&probe_path) {
            return (false, Some("readonly_volume".to_string()));
        }
    }

    (true, None)
}

#[cfg(target_os = "macos")]
fn is_path_on_readonly_mount(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let target = if path.exists() {
        path
    } else if let Some(parent) = path.parent() {
        parent
    } else {
        return false;
    };
    let Ok(c_path) = CString::new(target.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe {
        let mut st: libc::statfs = std::mem::zeroed();
        if libc::statfs(c_path.as_ptr(), &mut st) == 0 {
            return (st.f_flags & libc::MNT_RDONLY as u32) != 0;
        }
    }
    false
}

/// Return current-process in-app self-update preflight status (`(supported, blocked_reason)`).
pub fn detect_current_in_app_update_preflight() -> (bool, Option<String>) {
    #[cfg(target_os = "macos")]
    {
        match std::env::current_exe() {
            Ok(exe) => detect_macos_update_preflight_for_path(&exe),
            Err(_) => (true, None),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        (true, None)
    }
}

/// Construct a clean `UpdateCheckResult` when GitHub Releases returns HTTP 404 (no published release yet).
pub fn build_no_release_yet_result(current_version: &str) -> UpdateCheckResult {
    let clean = current_version.trim().trim_start_matches(['v', 'V']).to_string();
    let (in_app_update_supported, in_app_update_blocked_reason) =
        detect_current_in_app_update_preflight();
    UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_version: clean.clone(),
        latest_tag: format!("v{}", clean),
        has_update: false,
        no_release_yet: true,
        in_app_update_supported,
        in_app_update_blocked_reason,
        release_url: RELEASES_FALLBACK_URL.to_string(),
        published_at: String::new(),
        notes_preview: String::new(),
        exe_asset_name: None,
        exe_asset_url: None,
        exe_asset_size: None,
        checksums_url: None,
    }
}

/// Verify that a redirected HTTPS host is an official GitHub or GitHub release-asset CDN host.
pub fn is_allowed_download_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    lower == "api.github.com"
        || lower == "github.com"
        || lower == "objects.githubusercontent.com"
        || lower == "release-assets.githubusercontent.com"
        || lower.ends_with(".githubusercontent.com")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHttpsUrl {
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

/// Parse an HTTPS URL into host, port, and path+query without external URL crates.
pub fn parse_https_url(url: &str) -> CoreResult<ParsedHttpsUrl> {
    let trimmed = url.trim();
    let Some(after_scheme) = trimmed.strip_prefix("https://") else {
        return Err(CoreError::InvalidInput(
            "Only https:// URLs are allowed for updates".to_string(),
        ));
    };

    let (authority, path_and_query) = match after_scheme.find('/') {
        Some(idx) => (&after_scheme[..idx], after_scheme[idx..].to_string()),
        None => (after_scheme, "/".to_string()),
    };

    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return Err(CoreError::InvalidInput(
            "Invalid HTTPS authority in update URL".to_string(),
        ));
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p_str)) if !h.is_empty() && p_str.chars().all(|c| c.is_ascii_digit()) => {
            let port = p_str
                .parse::<u16>()
                .map_err(|_| CoreError::InvalidInput("Invalid port in update URL".to_string()))?;
            (h.to_string(), port)
        }
        _ => (authority.to_string(), 443),
    };

    if host.is_empty() {
        return Err(CoreError::InvalidInput(
            "Missing host in update URL".to_string(),
        ));
    }

    Ok(ParsedHttpsUrl {
        host,
        port,
        path_and_query,
    })
}

/// Parse a GitHub Releases `/latest` JSON payload into a validated `UpdateCheckResult`
/// for the compile-time host OS and CPU architecture.
pub fn parse_github_release_json(
    current_version: &str,
    body: &str,
) -> CoreResult<UpdateCheckResult> {
    parse_github_release_json_for_target(
        current_version,
        body,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// Parse a GitHub Releases `/latest` JSON payload matching the release asset for an explicit
/// `(target_os, target_arch)` pair (e.g. `("windows", "x86_64")`, `("macos", "aarch64")`,
/// `("macos", "x86_64")`).
pub fn parse_github_release_json_for_target(
    current_version: &str,
    body: &str,
    target_os: &str,
    target_arch: &str,
) -> CoreResult<UpdateCheckResult> {
    let parsed: serde_json::Value = serde_json::from_str(body)?;

    let raw_tag = parsed
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or(current_version)
        .trim()
        .to_string();
    let latest_clean = raw_tag.trim_start_matches(['v', 'V']).to_string();
    let latest_tag = if raw_tag.starts_with(['v', 'V']) {
        raw_tag
    } else if !latest_clean.is_empty() {
        format!("v{}", latest_clean)
    } else {
        format!("v{}", current_version.trim_start_matches(['v', 'V']))
    };

    let release_url = parsed
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|u| is_safe_release_url(u))
        .unwrap_or(RELEASES_FALLBACK_URL)
        .to_string();

    let published_at = parsed
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let raw_notes = parsed
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let notes_preview: String = raw_notes.chars().take(MAX_NOTES_CHARS).collect();

    let mut exe_asset_name: Option<String> = None;
    let mut exe_asset_url: Option<String> = None;
    let mut exe_asset_size: Option<u64> = None;
    let mut exe_asset_priority: u8 = 0;
    let mut checksums_url: Option<String> = None;

    if let Some(assets) = parsed.get("assets").and_then(|v| v.as_array()) {
        for asset in assets {
            let Some(name) = asset.get("name").and_then(|v| v.as_str()).map(str::trim) else {
                continue;
            };
            let Some(url) = asset
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|u| is_safe_release_url(u))
            else {
                continue;
            };
            let size = asset.get("size").and_then(|v| v.as_u64());
            let lower = name.to_ascii_lowercase();

            if lower == "sha256sums.txt" {
                checksums_url = Some(url.to_string());
                continue;
            }

            let match_priority = match_asset_for_target(&lower, target_os, target_arch);
            if match_priority > exe_asset_priority {
                exe_asset_priority = match_priority;
                exe_asset_name = Some(name.to_string());
                exe_asset_url = Some(url.to_string());
                exe_asset_size = size;
            }
        }
    }

    let has_update = is_newer_version(current_version, &latest_clean);
    Ok(UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_version: latest_clean,
        latest_tag,
        has_update,
        no_release_yet: false,
        in_app_update_supported: true,
        in_app_update_blocked_reason: None,
        release_url,
        published_at,
        notes_preview,
        exe_asset_name,
        exe_asset_url,
        exe_asset_size,
        checksums_url,
    })
}

fn match_asset_for_target(lower_name: &str, target_os: &str, target_arch: &str) -> u8 {
    if !lower_name.contains("unbind") {
        return 0;
    }
    match target_os {
        "windows" => {
            if lower_name.ends_with(".exe")
                && lower_name.contains("windows")
                && !lower_name.contains("setup")
                && !lower_name.contains("installer")
            {
                if lower_name.contains(target_arch) {
                    2
                } else {
                    1
                }
            } else {
                0
            }
        }
        "macos" => {
            if !lower_name.contains("macos") || !lower_name.ends_with(".app.tar.gz") {
                return 0;
            }
            let arch_tag = match target_arch {
                "aarch64" | "arm64" => "aarch64",
                "x86_64" => "x86_64",
                other => other,
            };
            if lower_name.contains(arch_tag) {
                2
            } else if lower_name.contains("universal") {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// Parse a standard `SHA256SUMS.txt` file into a map of lowercase filename -> lowercase 64-hex SHA-256.
pub fn parse_sha256sums(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, |c: char| c.is_ascii_whitespace());
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        let hash = hash_raw.trim().to_ascii_lowercase();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let cleaned_name = name_raw
            .trim()
            .trim_start_matches('*')
            .trim()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !cleaned_name.is_empty() {
            map.insert(cleaned_name, hash);
        }
    }
    map
}

/// Compute lowercase hex SHA-256 for a file on disk using streaming reads.
pub fn compute_file_sha256(path: &Path) -> CoreResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", byte);
    }
    Ok(hex)
}

/// Verify that a staged executable has valid Windows PE (`MZ` + `PE\0\0`) headers, sane size,
/// and a COFF machine architecture matching the host architecture on Windows.
pub fn verify_pe_executable(path: &Path) -> CoreResult<u64> {
    #[cfg(windows)]
    {
        verify_pe_executable_for_arch(path, Some(std::env::consts::ARCH))
    }
    #[cfg(not(windows))]
    {
        verify_pe_executable_for_arch(path, None)
    }
}

/// Verify a Windows PE executable and optionally require an exact target CPU architecture
/// (`"x86_64"`, `"aarch64"`, or `"x86"`), including PE32+ (`0x020B`) validation for 64-bit targets.
pub fn verify_pe_executable_for_arch(path: &Path, expected_arch: Option<&str>) -> CoreResult<u64> {
    let meta = fs::metadata(path)?;
    let size = meta.len();
    if size < MIN_PE_EXE_BYTES {
        return Err(CoreError::SafetyBlocked(format!(
            "Downloaded executable is unexpectedly small ({} bytes)",
            size
        )));
    }
    if size > MAX_EXE_DOWNLOAD_BYTES {
        return Err(CoreError::SafetyBlocked(format!(
            "Downloaded executable exceeds size limit ({} bytes)",
            size
        )));
    }

    let mut file = File::open(path)?;
    let mut dos_header = [0u8; 64];
    file.read_exact(&mut dos_header)?;
    if &dos_header[0..2] != b"MZ" {
        return Err(CoreError::SafetyBlocked(
            "Downloaded file is not a valid Windows executable (missing MZ header)".to_string(),
        ));
    }

    let pe_offset = u32::from_le_bytes([
        dos_header[60],
        dos_header[61],
        dos_header[62],
        dos_header[63],
    ]) as u64;
    if pe_offset < 64 || pe_offset + 26 > size {
        return Err(CoreError::SafetyBlocked(
            "Downloaded executable has an invalid PE header offset".to_string(),
        ));
    }

    file.seek(SeekFrom::Start(pe_offset))?;
    let mut pe_hdr = [0u8; 26];
    file.read_exact(&mut pe_hdr)?;
    if &pe_hdr[0..4] != b"PE\0\0" {
        return Err(CoreError::SafetyBlocked(
            "Downloaded file is missing the PE signature".to_string(),
        ));
    }

    let machine = u16::from_le_bytes([pe_hdr[4], pe_hdr[5]]);
    let opt_magic = u16::from_le_bytes([pe_hdr[24], pe_hdr[25]]);
    let detected_arch = match machine {
        IMAGE_FILE_MACHINE_AMD64 => "x86_64",
        IMAGE_FILE_MACHINE_ARM64 => "aarch64",
        IMAGE_FILE_MACHINE_I386 => "x86",
        other => {
            return Err(CoreError::SafetyBlocked(format!(
                "Downloaded PE executable has unsupported machine architecture: 0x{:04X}",
                other
            )));
        }
    };

    if matches!(detected_arch, "x86_64" | "aarch64") && opt_magic != PE32_PLUS_OPTIONAL_MAGIC {
        return Err(CoreError::SafetyBlocked(format!(
            "Downloaded 64-bit PE executable has unexpected optional header magic: 0x{:04X}",
            opt_magic
        )));
    }

    if let Some(want_arch) = expected_arch {
        if detected_arch != want_arch {
            return Err(CoreError::SafetyBlocked(format!(
                "Downloaded PE architecture mismatch: expected '{}', got '{}'",
                want_arch, detected_arch
            )));
        }
    }

    Ok(size)
}

/// Safely extract a `.tar.gz` archive into `extract_dir` while enforcing strict entry-count and
/// total decompressed-byte caps, blocking path traversal (`..` / absolute paths), and rejecting
/// symlinks, hardlinks, and special filesystem entries.
pub fn extract_tar_gz_safely(
    archive_path: &Path,
    extract_dir: &Path,
    max_entries: usize,
    max_total_bytes: u64,
) -> CoreResult<()> {
    let file = File::open(archive_path)?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);

    fs::create_dir_all(extract_dir)?;
    let canon_root = fs::canonicalize(extract_dir)?;

    let mut entry_count: usize = 0;
    let mut total_unpacked: u64 = 0;

    let entries = archive.entries().map_err(|e| {
        CoreError::SafetyBlocked(format!("Downloaded update archive is unreadable: {}", e))
    })?;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| {
            CoreError::SafetyBlocked(format!("Corrupt entry inside update archive: {}", e))
        })?;
        entry_count += 1;
        if entry_count > max_entries {
            return Err(CoreError::SafetyBlocked(format!(
                "Archive exceeds maximum allowed entry count ({})",
                max_entries
            )));
        }

        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(CoreError::SafetyBlocked(
                "Blocked symlink or hardlink inside update archive".to_string(),
            ));
        }
        if !entry_type.is_file() && !entry_type.is_dir() {
            return Err(CoreError::SafetyBlocked(format!(
                "Blocked unsupported tar entry type: {:?}",
                entry_type
            )));
        }

        let rel_path = entry
            .path()
            .map_err(|e| CoreError::SafetyBlocked(format!("Invalid tar entry path: {}", e)))?
            .into_owned();
        let mut clean_rel = PathBuf::new();
        for comp in rel_path.components() {
            match comp {
                std::path::Component::Normal(part) => clean_rel.push(part),
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_) => {
                    return Err(CoreError::SafetyBlocked(format!(
                        "Blocked unsafe tar entry path: {}",
                        rel_path.display()
                    )));
                }
            }
        }
        if clean_rel.as_os_str().is_empty() {
            continue;
        }

        let dest = canon_root.join(&clean_rel);
        if !dest.starts_with(&canon_root) {
            return Err(CoreError::SafetyBlocked(format!(
                "Tar entry escapes extraction root: {}",
                rel_path.display()
            )));
        }

        if entry_type.is_dir() {
            fs::create_dir_all(&dest)?;
            continue;
        }

        let declared_size = entry.header().size().unwrap_or(0);
        if total_unpacked.saturating_add(declared_size) > max_total_bytes {
            return Err(CoreError::SafetyBlocked(format!(
                "Archive exceeds maximum unpacked byte limit ({} bytes)",
                max_total_bytes
            )));
        }

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }

        let remaining = max_total_bytes.saturating_sub(total_unpacked);
        let mut out_file = File::create(&dest)?;
        let mut limited = (&mut entry).take(remaining.saturating_add(1));
        let copied = std::io::copy(&mut limited, &mut out_file)?;
        if copied > remaining {
            drop(out_file);
            let _ = fs::remove_file(&dest);
            return Err(CoreError::SafetyBlocked(format!(
                "Archive stream exceeded maximum unpacked byte limit ({} bytes)",
                max_total_bytes
            )));
        }
        total_unpacked = total_unpacked.saturating_add(copied);

        #[cfg(unix)]
        if let Ok(mode) = entry.header().mode() {
            use std::os::unix::fs::PermissionsExt;
            let sanitized = (mode & 0o777) | 0o600;
            let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(sanitized));
        }
    }

    Ok(())
}

/// Base directory inside `%TEMP%` used for update staging, helper copies, plans, and outcomes.
pub fn updater_temp_root() -> PathBuf {
    std::env::temp_dir().join("unbind-updater")
}

/// File written by the `--apply-update` helper and consumed once by the relaunched app.
pub fn update_outcome_path() -> PathBuf {
    updater_temp_root().join("last-outcome.json")
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn write_update_outcome(path: &Path, outcome: &PendingUpdateOutcome) -> CoreResult<()> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(outcome)?;
    fs::write(path, json)?;
    Ok(())
}

/// Read and delete the one-shot update outcome file if present.
pub fn consume_update_outcome() -> Option<PendingUpdateOutcome> {
    let path = update_outcome_path();
    let content = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    serde_json::from_str::<PendingUpdateOutcome>(&content).ok()
}

/// Remove leftover `.old` backups next to `current_exe` (or enclosing `.app` on macOS)
/// and stale staging files in temp directory.
pub fn cleanup_stale_update_artifacts(current_exe: &Path) {
    let backup = backup_path_for_exe(current_exe);
    if backup.exists() {
        if backup.is_dir() {
            let _ = fs::remove_dir_all(&backup);
        } else {
            let _ = fs::remove_file(&backup);
        }
    }
    if let Some(parent) = current_exe.parent() {
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(".unbind-update-new-") && name.ends_with(".tmp") {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(app_bundle) = find_enclosing_app_bundle(current_exe) {
            let app_backup = backup_path_for_exe(&app_bundle);
            if app_backup.is_dir() {
                let _ = fs::remove_dir_all(&app_backup);
            }
            if let Some(parent) = app_bundle.parent() {
                if let Ok(entries) = fs::read_dir(parent) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.starts_with(".unbind-update-new-") && name.ends_with(".app") {
                            let _ = fs::remove_dir_all(entry.path());
                        }
                    }
                }
            }
        }
    }

    let root = updater_temp_root();
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "last-outcome.json" {
            continue;
        }
        let is_ours = name.starts_with("stage-")
            || name.starts_with("helper-")
            || name.starts_with("plan-");
        if !is_ours {
            continue;
        }
        let old_enough = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|mtime| now.duration_since(mtime).ok())
            .map(|age| age.as_secs() >= STALE_TEMP_AGE_SECS)
            .unwrap_or(true);
        if old_enough {
            if path.is_dir() {
                let _ = fs::remove_dir_all(&path);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

pub fn backup_path_for_exe(target_exe: &Path) -> PathBuf {
    let mut os = target_exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

/// Atomically replace `target_exe` with `staged_exe` after re-verifying SHA-256 and PE headers.
/// Copies onto the target volume first so cross-drive moves (e.g. `C:\Temp` -> `D:\Portable`)
/// always finish with an atomic same-volume rename, and automatically rolls back on failure.
pub fn apply_staged_binary_swap(
    staged_exe: &Path,
    target_exe: &Path,
    expected_sha256: &str,
) -> CoreResult<()> {
    apply_staged_binary_swap_with_hook(staged_exe, target_exe, expected_sha256, || Ok(()))
}

fn apply_staged_binary_swap_with_hook<F>(
    staged_exe: &Path,
    target_exe: &Path,
    expected_sha256: &str,
    before_final_rename: F,
) -> CoreResult<()>
where
    F: FnOnce() -> std::io::Result<()>,
{
    if !staged_exe.exists() {
        return Err(CoreError::NotFound(format!(
            "Staged update executable not found: {}",
            staged_exe.display()
        )));
    }
    if !target_exe.exists() {
        return Err(CoreError::NotFound(format!(
            "Target executable not found: {}",
            target_exe.display()
        )));
    }

    verify_pe_executable(staged_exe)?;
    let actual_sha256 = compute_file_sha256(staged_exe)?;
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256.trim()) {
        return Err(CoreError::SafetyBlocked(format!(
            "SHA-256 mismatch before swap (expected {}, got {})",
            expected_sha256, actual_sha256
        )));
    }

    let target_dir = target_exe.parent().ok_or_else(|| {
        CoreError::InvalidInput("Target executable has no parent directory".to_string())
    })?;
    let temp_new = target_dir.join(format!(".unbind-update-new-{}.tmp", std::process::id()));
    let backup_exe = backup_path_for_exe(target_exe);

    // Stage onto the target directory volume first so the final swap is same-volume.
    let copy_result = (|| -> CoreResult<()> {
        fs::copy(staged_exe, &temp_new)?;
        let f = File::open(&temp_new)?;
        let _ = f.sync_all();
        Ok(())
    })();
    if let Err(e) = copy_result {
        let _ = fs::remove_file(&temp_new);
        return Err(e);
    }

    // Retry renaming the old binary briefly in case AV / Shell holds a transient handle.
    let mut moved_old = false;
    let mut last_err: Option<std::io::Error> = None;
    for _ in 0..24 {
        if backup_exe.exists() {
            let _ = fs::remove_file(&backup_exe);
        }
        match fs::rename(target_exe, &backup_exe) {
            Ok(()) => {
                moved_old = true;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }

    if !moved_old {
        let _ = fs::remove_file(&temp_new);
        return Err(CoreError::Io(last_err.unwrap_or_else(|| {
            std::io::Error::other("Failed renaming running executable for update")
        })));
    }

    // Move the verified new executable into place; roll back immediately if this fails.
    let swap_res = before_final_rename().and_then(|()| fs::rename(&temp_new, target_exe));
    if let Err(e) = swap_res {
        let _ = fs::rename(&backup_exe, target_exe);
        let _ = fs::remove_file(&temp_new);
        return Err(CoreError::Io(e));
    }

    Ok(())
}

/// Locate the enclosing `.app` bundle ancestor for a macOS binary path (or the `.app` itself).
#[cfg(target_os = "macos")]
pub fn find_enclosing_app_bundle(path: &Path) -> Option<PathBuf> {
    for anc in path.ancestors() {
        if let Some(ext) = anc.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("app") {
                return Some(anc.to_path_buf());
            }
        }
    }
    None
}

/// Check whether a Mach-O architecture is runnable on `host_arch`.
pub fn macho_arch_matches_host(binary_arch: crate::models::Arch, host_arch: &str) -> bool {
    use crate::models::Arch;
    match host_arch {
        "aarch64" | "arm64" => matches!(binary_arch, Arch::Arm64 | Arch::Universal),
        "x86_64" => matches!(binary_arch, Arch::X64 | Arch::Universal),
        _ => binary_arch != Arch::Neutral,
    }
}

/// Verify that a staged macOS `.app` bundle contains a valid `Contents/Info.plist` with
/// `CFBundleIdentifier == "com.unbind.desktop"`, a host-compatible Mach-O executable, and a valid
/// code signature (`codesign --verify --deep --strict`).
#[cfg(target_os = "macos")]
pub fn verify_macos_app_bundle(app_bundle: &Path) -> CoreResult<u64> {
    verify_macos_app_bundle_for_arch(app_bundle, std::env::consts::ARCH, true)
}

#[cfg(target_os = "macos")]
pub fn verify_macos_app_bundle_for_arch(
    app_bundle: &Path,
    host_arch: &str,
    require_codesign: bool,
) -> CoreResult<u64> {
    if !app_bundle.is_dir() {
        return Err(CoreError::SafetyBlocked(format!(
            "Staged macOS update bundle is not a directory: {}",
            app_bundle.display()
        )));
    }

    let contents = app_bundle.join("Contents");
    let plist_path = contents.join("Info.plist");
    let plist::Value::Dictionary(dict) = plist::Value::from_file(&plist_path).map_err(|e| {
        CoreError::SafetyBlocked(format!(
            "Staged macOS bundle has unreadable Info.plist: {}",
            e
        ))
    })?
    else {
        return Err(CoreError::SafetyBlocked(
            "Staged macOS Info.plist is not a dictionary".to_string(),
        ));
    };

    let bundle_id = dict
        .get("CFBundleIdentifier")
        .and_then(|v| v.as_string())
        .map(str::trim)
        .unwrap_or("");
    if bundle_id != "com.unbind.desktop" {
        return Err(CoreError::SafetyBlocked(format!(
            "Staged macOS bundle identifier mismatch: expected 'com.unbind.desktop', got '{}'",
            bundle_id
        )));
    }

    let exe_name = dict
        .get("CFBundleExecutable")
        .and_then(|v| v.as_string())
        .map(str::trim)
        .unwrap_or("");
    if exe_name.is_empty() || exe_name.contains('/') || exe_name.contains("..") {
        return Err(CoreError::SafetyBlocked(
            "Staged macOS bundle has invalid CFBundleExecutable".to_string(),
        ));
    }

    let exe_path = contents.join("MacOS").join(exe_name);
    let meta = fs::metadata(&exe_path).map_err(|_| {
        CoreError::SafetyBlocked(format!(
            "Staged macOS main executable missing: {}",
            exe_path.display()
        ))
    })?;
    let size = meta.len();
    if size < MIN_MACHO_EXE_BYTES {
        return Err(CoreError::SafetyBlocked(format!(
            "Staged macOS executable is unexpectedly small ({} bytes)",
            size
        )));
    }
    if size > MAX_MACOS_ARCHIVE_BYTES {
        return Err(CoreError::SafetyBlocked(format!(
            "Staged macOS executable exceeds size limit ({} bytes)",
            size
        )));
    }

    let arch = crate::discovery::macos::parse_macho_arch(&exe_path);
    if !macho_arch_matches_host(arch, host_arch) {
        return Err(CoreError::SafetyBlocked(format!(
            "Staged macOS executable architecture ({:?}) does not match host ({})",
            arch, host_arch
        )));
    }

    if require_codesign {
        let mut cmd = std::process::Command::new("/usr/bin/codesign");
        cmd.args(["--verify", "--deep", "--strict"]).arg(app_bundle);
        let out = crate::process_util::run_command_with_timeout(&mut cmd, Duration::from_secs(30))
            .map_err(|e| {
                CoreError::SafetyBlocked(format!("Failed running codesign verification: {}", e))
            })?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(CoreError::SafetyBlocked(format!(
                "Staged macOS bundle failed codesign verification: {}",
                if stderr.is_empty() {
                    "invalid signature".to_string()
                } else {
                    stderr
                }
            )));
        }
    }

    Ok(size)
}

/// Atomically replace `target_app` (e.g. `/Applications/Unbind.app`) with verified `staged_app`.
/// Copies onto the target volume first using `cp -Rp`, swaps `Unbind.app` -> `Unbind.app.old` ->
/// new `Unbind.app` with automatic rollback on failure, and clears `com.apple.quarantine`.
#[cfg(target_os = "macos")]
pub fn apply_staged_macos_app_swap(staged_app: &Path, target_app: &Path) -> CoreResult<()> {
    apply_staged_macos_app_swap_with_options(staged_app, target_app, true, || Ok(()))
}

#[cfg(target_os = "macos")]
fn apply_staged_macos_app_swap_with_options<F>(
    staged_app: &Path,
    target_app: &Path,
    require_codesign: bool,
    before_final_rename: F,
) -> CoreResult<()>
where
    F: FnOnce() -> std::io::Result<()>,
{
    if !staged_app.is_dir() {
        return Err(CoreError::NotFound(format!(
            "Staged macOS app bundle not found: {}",
            staged_app.display()
        )));
    }
    if !target_app.is_dir() {
        return Err(CoreError::NotFound(format!(
            "Target macOS app bundle not found: {}",
            target_app.display()
        )));
    }

    verify_macos_app_bundle_for_arch(staged_app, std::env::consts::ARCH, require_codesign)?;

    let target_dir = target_app.parent().ok_or_else(|| {
        CoreError::InvalidInput("Target app bundle has no parent directory".to_string())
    })?;
    let temp_new = target_dir.join(format!(".unbind-update-new-{}.app", std::process::id()));
    let backup_app = backup_path_for_exe(target_app);

    if temp_new.exists() {
        let _ = fs::remove_dir_all(&temp_new);
    }

    // Preserve symlinks, permissions, and code signature structure via `cp -Rp` on target volume.
    let cp_out = std::process::Command::new("/bin/cp")
        .arg("-Rp")
        .arg(staged_app)
        .arg(&temp_new)
        .output()?;
    if !cp_out.status.success() {
        let _ = fs::remove_dir_all(&temp_new);
        let stderr = String::from_utf8_lossy(&cp_out.stderr).trim().to_string();
        return Err(CoreError::Io(std::io::Error::other(format!(
            "Failed copying staged app bundle: {}",
            stderr
        ))));
    }

    if let Err(e) =
        verify_macos_app_bundle_for_arch(&temp_new, std::env::consts::ARCH, require_codesign)
    {
        let _ = fs::remove_dir_all(&temp_new);
        return Err(e);
    }

    // Move existing bundle to `.old` backup before swapping the verified replacement in.
    let mut moved_old = false;
    let mut last_err: Option<std::io::Error> = None;
    for _ in 0..12 {
        if backup_app.exists() {
            let _ = fs::remove_dir_all(&backup_app);
        }
        match fs::rename(target_app, &backup_app) {
            Ok(()) => {
                moved_old = true;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    if !moved_old {
        let _ = fs::remove_dir_all(&temp_new);
        return Err(CoreError::Io(last_err.unwrap_or_else(|| {
            std::io::Error::other("Failed renaming running macOS app bundle for update")
        })));
    }

    let swap_res = before_final_rename().and_then(|()| fs::rename(&temp_new, target_app));
    if let Err(e) = swap_res {
        let _ = fs::rename(&backup_app, target_app);
        let _ = fs::remove_dir_all(&temp_new);
        return Err(CoreError::Io(e));
    }

    // Best-effort clear quarantine attribute on verified bundle.
    let _ = std::process::Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(target_app)
        .output();

    Ok(())
}

/// Check the latest published GitHub Release via Windows built-in WinHTTP.
#[cfg(windows)]
pub fn check_github_release(current_version: &str) -> CoreResult<UpdateCheckResult> {
    let bytes = match winhttp_get_bytes(
        LATEST_RELEASE_API_URL,
        current_version,
        true,
        MAX_JSON_RESPONSE_BYTES,
    ) {
        Ok(b) => b,
        Err(CoreError::NotFound(ref msg)) if msg == HTTP_404_SENTINEL => {
            return Ok(build_no_release_yet_result(current_version));
        }
        Err(e) => return Err(e),
    };
    let body = String::from_utf8(bytes)
        .map_err(|e| CoreError::WinApi(format!("Invalid UTF-8 from GitHub API: {}", e)))?;
    let mut result = parse_github_release_json(current_version, &body)?;
    let (supported, blocked_reason) = detect_current_in_app_update_preflight();
    result.in_app_update_supported = supported;
    result.in_app_update_blocked_reason = blocked_reason;
    Ok(result)
}

/// Check the latest published GitHub Release on macOS via `ureq` with proxy & redirect guards.
#[cfg(target_os = "macos")]
pub fn check_github_release(current_version: &str) -> CoreResult<UpdateCheckResult> {
    let bytes = match macos_http_get_bytes(
        LATEST_RELEASE_API_URL,
        current_version,
        true,
        MAX_JSON_RESPONSE_BYTES,
    ) {
        Ok(b) => b,
        Err(CoreError::NotFound(ref msg)) if msg == HTTP_404_SENTINEL => {
            return Ok(build_no_release_yet_result(current_version));
        }
        Err(e) => return Err(e),
    };
    let body = String::from_utf8(bytes)
        .map_err(|e| CoreError::WinApi(format!("Invalid UTF-8 from GitHub API: {}", e)))?;
    let mut result = parse_github_release_json(current_version, &body)?;
    let (supported, blocked_reason) = detect_current_in_app_update_preflight();
    result.in_app_update_supported = supported;
    result.in_app_update_blocked_reason = blocked_reason;
    Ok(result)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn check_github_release(current_version: &str) -> CoreResult<UpdateCheckResult> {
    let mut res = build_no_release_yet_result(current_version);
    res.no_release_yet = false;
    Ok(res)
}

/// Download the standalone release executable, verify against `SHA256SUMS.txt` and PE headers,
/// and stage it into `%TEMP%\unbind-updater\stage-<version>-<id>`.
#[cfg(windows)]
pub fn download_and_stage_update<F>(
    check: &UpdateCheckResult,
    current_version: &str,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> CoreResult<StagedUpdateInfo>
where
    F: FnMut(u64, u64, bool),
{
    let asset_name = check
        .exe_asset_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            CoreError::NotFound(
                "No standalone Windows executable asset found in this release".to_string(),
            )
        })?;
    let asset_url = check
        .exe_asset_url
        .as_deref()
        .filter(|u| is_safe_release_url(u))
        .ok_or_else(|| {
            CoreError::SafetyBlocked(
                "Release asset download URL is missing or untrusted".to_string(),
            )
        })?;
    let checksums_url = check
        .checksums_url
        .as_deref()
        .filter(|u| is_safe_release_url(u))
        .ok_or_else(|| {
            CoreError::SafetyBlocked(
                "Release SHA256SUMS.txt is missing; refusing unverified binary download"
                    .to_string(),
            )
        })?;

    if cancel_flag.load(AtomicOrdering::SeqCst) {
        return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
    }

    // 1. Fetch and parse SHA256SUMS.txt first so we fail fast if manifest lacks our asset.
    let sums_bytes = winhttp_get_bytes(checksums_url, current_version, false, MAX_CHECKSUMS_BYTES)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|e| CoreError::WinApi(format!("Invalid UTF-8 in SHA256SUMS.txt: {}", e)))?;
    let sums_map = parse_sha256sums(&sums_text);
    let expected_sha256 = sums_map
        .get(&asset_name.to_ascii_lowercase())
        .cloned()
        .ok_or_else(|| {
            CoreError::SafetyBlocked(format!(
                "SHA256SUMS.txt does not contain a checksum for {}",
                asset_name
            ))
        })?;

    if cancel_flag.load(AtomicOrdering::SeqCst) {
        return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
    }

    // 2. Prepare clean temporary staging directory.
    let safe_ver: String = check
        .latest_version
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let stage_dir = updater_temp_root().join(format!(
        "stage-{}-{}",
        safe_ver,
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&stage_dir)?;

    let part_path = stage_dir.join("unbind-update.part");
    let final_exe_path = stage_dir.join("unbind.exe");

    // 3. Stream download with cancellation & progress reporting.
    let expected_total = check.exe_asset_size.unwrap_or(0);
    let download_res = winhttp_download_to_file(
        asset_url,
        current_version,
        &part_path,
        expected_total,
        cancel_flag,
        |downloaded, total| on_progress(downloaded, total, false),
    );
    let downloaded_bytes = match download_res {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    // 4. Transition to verifying phase (SHA-256 + PE headers).
    on_progress(downloaded_bytes, downloaded_bytes.max(expected_total), true);

    if cancel_flag.load(AtomicOrdering::SeqCst) {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
    }

    let verify_res = (|| -> CoreResult<u64> {
        let size = verify_pe_executable(&part_path)?;
        let actual = compute_file_sha256(&part_path)?;
        if !actual.eq_ignore_ascii_case(&expected_sha256) {
            return Err(CoreError::SafetyBlocked(format!(
                "SHA-256 verification failed (expected {}, got {})",
                expected_sha256, actual
            )));
        }
        fs::rename(&part_path, &final_exe_path)?;
        Ok(size)
    })();

    let file_size = match verify_res {
        Ok(size) => size,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    Ok(StagedUpdateInfo {
        version: check.latest_version.clone(),
        tag: check.latest_tag.clone(),
        asset_name: asset_name.to_string(),
        sha256: expected_sha256,
        file_size,
        staged_exe_path: final_exe_path.to_string_lossy().to_string(),
        staging_dir: stage_dir.to_string_lossy().to_string(),
    })
}

/// Download the macOS `.app.tar.gz` release archive via `ureq`, verify `SHA256SUMS.txt`,
/// extract safely, verify `Info.plist` (`com.unbind.desktop`) + Mach-O binary, and stage the
/// verified `Unbind.app` bundle.
#[cfg(target_os = "macos")]
pub fn download_and_stage_update<F>(
    check: &UpdateCheckResult,
    current_version: &str,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> CoreResult<StagedUpdateInfo>
where
    F: FnMut(u64, u64, bool),
{
    let asset_name = check
        .exe_asset_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            CoreError::NotFound(
                "No verified macOS app archive asset found in this release".to_string(),
            )
        })?;
    let asset_url = check
        .exe_asset_url
        .as_deref()
        .filter(|u| is_safe_release_url(u))
        .ok_or_else(|| {
            CoreError::SafetyBlocked(
                "Release asset download URL is missing or untrusted".to_string(),
            )
        })?;
    let checksums_url = check
        .checksums_url
        .as_deref()
        .filter(|u| is_safe_release_url(u))
        .ok_or_else(|| {
            CoreError::SafetyBlocked(
                "Release SHA256SUMS.txt is missing; refusing unverified binary download"
                    .to_string(),
            )
        })?;

    if cancel_flag.load(AtomicOrdering::SeqCst) {
        return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
    }

    // 1. Fetch and parse SHA256SUMS.txt first.
    let sums_bytes =
        macos_http_get_bytes(checksums_url, current_version, false, MAX_CHECKSUMS_BYTES)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|e| CoreError::WinApi(format!("Invalid UTF-8 in SHA256SUMS.txt: {}", e)))?;
    let sums_map = parse_sha256sums(&sums_text);
    let expected_sha256 = sums_map
        .get(&asset_name.to_ascii_lowercase())
        .cloned()
        .ok_or_else(|| {
            CoreError::SafetyBlocked(format!(
                "SHA256SUMS.txt does not contain a checksum for {}",
                asset_name
            ))
        })?;

    if cancel_flag.load(AtomicOrdering::SeqCst) {
        return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
    }

    // 2. Prepare clean temporary staging directory.
    let safe_ver: String = check
        .latest_version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stage_dir = updater_temp_root().join(format!(
        "stage-{}-{}",
        safe_ver,
        uuid::Uuid::new_v4().simple()
    ));
    let extract_dir = stage_dir.join("extracted");
    fs::create_dir_all(&extract_dir)?;

    let archive_path = stage_dir.join("unbind-update.app.tar.gz");
    let expected_total = check.exe_asset_size.unwrap_or(0);

    // 3. Stream download with cancellation & progress reporting.
    let download_res = macos_http_download_to_file(
        asset_url,
        current_version,
        &archive_path,
        expected_total,
        cancel_flag,
        |downloaded, total| on_progress(downloaded, total, false),
    );
    let downloaded_bytes = match download_res {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    // 4. Verify SHA-256, inspect tar entries against traversal, extract, and verify `.app`.
    on_progress(downloaded_bytes, downloaded_bytes.max(expected_total), true);

    if cancel_flag.load(AtomicOrdering::SeqCst) {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
    }

    let verify_res = (|| -> CoreResult<(PathBuf, u64)> {
        let actual = compute_file_sha256(&archive_path)?;
        if !actual.eq_ignore_ascii_case(&expected_sha256) {
            return Err(CoreError::SafetyBlocked(format!(
                "SHA-256 verification failed (expected {}, got {})",
                expected_sha256, actual
            )));
        }

        // Extract using pure-Rust tar+gzip reader enforcing entry-count caps, total unpacked
        // byte caps, path traversal rejection, and symlink/hardlink rejection.
        extract_tar_gz_safely(
            &archive_path,
            &extract_dir,
            MAX_TAR_ENTRIES,
            MAX_MACOS_UNPACKED_BYTES,
        )?;

        let staged_app = locate_extracted_app_bundle(&extract_dir).ok_or_else(|| {
            CoreError::SafetyBlocked(
                "Extracted macOS update archive does not contain an Unbind.app bundle".to_string(),
            )
        })?;
        verify_macos_app_bundle(&staged_app)?;

        let archive_size = fs::metadata(&archive_path)?.len();
        let _ = fs::remove_file(&archive_path);
        Ok((staged_app, archive_size))
    })();

    let (staged_app, file_size) = match verify_res {
        Ok(pair) => pair,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    Ok(StagedUpdateInfo {
        version: check.latest_version.clone(),
        tag: check.latest_tag.clone(),
        asset_name: asset_name.to_string(),
        sha256: expected_sha256,
        file_size,
        staged_exe_path: staged_app.to_string_lossy().to_string(),
        staging_dir: stage_dir.to_string_lossy().to_string(),
    })
}

#[cfg(target_os = "macos")]
fn locate_extracted_app_bundle(extract_dir: &Path) -> Option<PathBuf> {
    let preferred = extract_dir.join("Unbind.app");
    if preferred.is_dir() {
        return Some(preferred);
    }
    if let Ok(entries) = fs::read_dir(extract_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("app"))
                    .unwrap_or(false)
            {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn detect_macos_env_proxy() -> Option<String> {
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        let Ok(raw) = std::env::var(key) else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
            continue;
        }
        return Some(trimmed.to_string());
    }
    None
}

/// Parse `/usr/sbin/scutil --proxy` text output into a proxy URL (`http://` or `socks5://`).
#[cfg(target_os = "macos")]
pub fn parse_scutil_proxy_output(output: &str) -> Option<String> {
    let mut kv: HashMap<String, String> = HashMap::new();
    for line in output.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                kv.insert(key.to_string(), val.to_string());
            }
        }
    }

    if kv.get("HTTPSEnable").map(|s| s.as_str()) == Some("1") {
        if let (Some(host), Some(port)) = (kv.get("HTTPSProxy"), kv.get("HTTPSPort")) {
            if !host.is_empty() && !port.is_empty() {
                return Some(format!("http://{}:{}", host, port));
            }
        }
    }
    if kv.get("HTTPEnable").map(|s| s.as_str()) == Some("1") {
        if let (Some(host), Some(port)) = (kv.get("HTTPProxy"), kv.get("HTTPPort")) {
            if !host.is_empty() && !port.is_empty() {
                return Some(format!("http://{}:{}", host, port));
            }
        }
    }
    if kv.get("SOCKSEnable").map(|s| s.as_str()) == Some("1") {
        if let (Some(host), Some(port)) = (kv.get("SOCKSProxy"), kv.get("SOCKSPort")) {
            if !host.is_empty() && !port.is_empty() {
                return Some(format!("socks5://{}:{}", host, port));
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn detect_scutil_proxy() -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/scutil")
        .arg("--proxy")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_scutil_proxy_output(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(target_os = "macos")]
fn build_macos_proxy_candidates() -> Vec<Option<String>> {
    let mut candidates: Vec<Option<String>> = Vec::with_capacity(3);
    if let Some(p) = detect_macos_env_proxy() {
        candidates.push(Some(p));
    }
    if let Some(p) = detect_scutil_proxy() {
        if !candidates.iter().any(|c| c.as_deref() == Some(p.as_str())) {
            candidates.push(Some(p));
        }
    }
    candidates.push(None);
    candidates
}

#[cfg(target_os = "macos")]
enum MacosStreamTarget<'a> {
    Memory {
        buf: &'a mut Vec<u8>,
        max_bytes: usize,
    },
    File {
        file: &'a mut File,
        max_bytes: u64,
        fallback_total: u64,
        cancel_flag: &'a AtomicBool,
        on_progress: &'a mut dyn FnMut(u64, u64),
    },
}

#[cfg(target_os = "macos")]
fn macos_ureq_execute_stream(
    initial_url: &str,
    app_version: &str,
    accept_github_json: bool,
    proxy_url: Option<&str>,
    read_timeout_secs: u64,
    mut target: MacosStreamTarget<'_>,
) -> CoreResult<u64> {
    let mut builder = ureq::config::Config::builder()
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent(format!("Unbind/{}", app_version))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_per_read(Some(Duration::from_secs(read_timeout_secs)));

    if let Some(p_url) = proxy_url {
        match ureq::Proxy::new(p_url) {
            Ok(proxy) => {
                builder = builder.proxy(Some(proxy));
            }
            Err(e) => {
                return Err(CoreError::WinApi(format!("Invalid proxy '{}': {}", p_url, e)));
            }
        }
    } else {
        builder = builder.proxy(None);
    }

    let agent = ureq::Agent::new_with_config(builder.build());
    let mut current_url = initial_url.to_string();

    for _hop in 0..=MAX_REDIRECTS {
        let parsed = parse_https_url(&current_url)?;
        if !is_allowed_download_host(&parsed.host) {
            return Err(CoreError::SafetyBlocked(format!(
                "Blocked redirect to untrusted host: {}",
                parsed.host
            )));
        }

        let mut req = agent.get(&current_url);
        if accept_github_json && parsed.host.eq_ignore_ascii_case("api.github.com") {
            req = req.header("Accept", "application/vnd.github+json");
        }

        let resp = req.call().map_err(|e| {
            CoreError::WinApi(format!(
                "Network request to {} failed: {}",
                parsed.host, e
            ))
        })?;

        let status_code = resp.status().as_u16();
        if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let Some(next_loc) = location else {
                return Err(CoreError::WinApi(format!(
                    "HTTP {} redirect missing Location header",
                    status_code
                )));
            };
            if next_loc.starts_with('/') {
                current_url = format!("https://{}{}", parsed.host, next_loc);
            } else {
                current_url = next_loc;
            }
            continue;
        }

        if status_code == 404 {
            return Err(CoreError::NotFound(HTTP_404_SENTINEL.to_string()));
        }
        if status_code >= 400 {
            return Err(CoreError::WinApi(format!(
                "GitHub returned HTTP {}",
                status_code
            )));
        }

        let content_length = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);

        let mut reader = resp.into_body().into_reader();
        let mut total_read: u64 = 0;
        let mut last_emit = Instant::now();
        let mut chunk = vec![0u8; 64 * 1024];

        if let MacosStreamTarget::File {
            fallback_total,
            on_progress,
            ..
        } = &mut target
        {
            let total_hint = if content_length > 0 {
                content_length
            } else {
                *fallback_total
            };
            on_progress(0, total_hint);
        }

        loop {
            if let MacosStreamTarget::File { cancel_flag, .. } = &target {
                if cancel_flag.load(AtomicOrdering::SeqCst) {
                    return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
                }
            }

            let n = reader.read(&mut chunk).map_err(|e| {
                CoreError::WinApi(format!("Read failed while downloading update stream: {}", e))
            })?;
            if n == 0 {
                break;
            }

            match &mut target {
                MacosStreamTarget::Memory { buf, max_bytes } => {
                    if buf.len().saturating_add(n) > *max_bytes {
                        return Err(CoreError::SafetyBlocked(
                            "Remote response exceeded maximum buffer limit".to_string(),
                        ));
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    total_read += n as u64;
                }
                MacosStreamTarget::File {
                    file,
                    max_bytes,
                    fallback_total,
                    on_progress,
                    ..
                } => {
                    if total_read.saturating_add(n as u64) > *max_bytes {
                        return Err(CoreError::SafetyBlocked(
                            "Downloaded update exceeded maximum file size limit".to_string(),
                        ));
                    }
                    file.write_all(&chunk[..n])?;
                    total_read += n as u64;

                    let total_hint = if content_length > 0 {
                        content_length
                    } else {
                        *fallback_total
                    };
                    if last_emit.elapsed() >= Duration::from_millis(80)
                        || (total_hint > 0 && total_read >= total_hint)
                    {
                        on_progress(total_read, total_hint);
                        last_emit = Instant::now();
                    }
                }
            }
        }

        if let MacosStreamTarget::File {
            file,
            fallback_total,
            on_progress,
            ..
        } = &mut target
        {
            file.flush()?;
            let total_hint = if content_length > 0 {
                content_length
            } else {
                (*fallback_total).max(total_read)
            };
            on_progress(total_read, total_hint);
        }

        return Ok(total_read);
    }

    Err(CoreError::WinApi(
        "Too many HTTP redirects while fetching update".to_string(),
    ))
}

#[cfg(target_os = "macos")]
fn macos_http_get_bytes(
    url: &str,
    app_version: &str,
    accept_github_json: bool,
    max_bytes: usize,
) -> CoreResult<Vec<u8>> {
    let mut last_err: Option<CoreError> = None;
    for proxy_opt in build_macos_proxy_candidates() {
        let mut buf = Vec::new();
        match macos_ureq_execute_stream(
            url,
            app_version,
            accept_github_json,
            proxy_opt.as_deref(),
            15,
            MacosStreamTarget::Memory {
                buf: &mut buf,
                max_bytes,
            },
        ) {
            Ok(_) => return Ok(buf),
            Err(e) => {
                let retry = should_retry_with_next_proxy(&e);
                last_err = Some(e);
                if !retry {
                    break;
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| CoreError::WinApi("Network request failed".to_string())))
}

#[cfg(target_os = "macos")]
fn macos_http_download_to_file<F>(
    url: &str,
    app_version: &str,
    dest_path: &Path,
    expected_total: u64,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> CoreResult<u64>
where
    F: FnMut(u64, u64),
{
    let mut last_err: Option<CoreError> = None;
    for proxy_opt in build_macos_proxy_candidates() {
        if cancel_flag.load(AtomicOrdering::SeqCst) {
            return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
        }
        let mut file = File::create(dest_path)?;
        match macos_ureq_execute_stream(
            url,
            app_version,
            false,
            proxy_opt.as_deref(),
            45,
            MacosStreamTarget::File {
                file: &mut file,
                max_bytes: MAX_MACOS_ARCHIVE_BYTES,
                fallback_total: expected_total,
                cancel_flag,
                on_progress: &mut on_progress,
            },
        ) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => {
                drop(file);
                let _ = fs::remove_file(dest_path);
                let retry = should_retry_with_next_proxy(&e);
                last_err = Some(e);
                if !retry {
                    break;
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| CoreError::WinApi("Download failed".to_string())))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn download_and_stage_update<F>(
    _check: &UpdateCheckResult,
    _current_version: &str,
    _cancel_flag: &AtomicBool,
    _on_progress: F,
) -> CoreResult<StagedUpdateInfo>
where
    F: FnMut(u64, u64, bool),
{
    Err(CoreError::WinApi(
        "In-app updates are only supported on Windows and macOS".to_string(),
    ))
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(Some(0))
        .collect()
}

#[cfg(windows)]
fn detect_env_http_proxy() -> Option<String> {
    for key in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        let Ok(raw) = std::env::var(key) else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("socks") {
            continue;
        }
        let stripped = trimmed
            .strip_prefix("https://")
            .or_else(|| trimmed.strip_prefix("http://"))
            .unwrap_or(trimmed)
            .trim_end_matches('/');
        // Skip proxies with embedded credentials or invalid whitespace.
        if stripped.is_empty() || stripped.contains('@') || stripped.chars().any(char::is_whitespace)
        {
            continue;
        }
        return Some(stripped.to_string());
    }
    None
}

#[cfg(windows)]
#[derive(Debug, Clone)]
enum ProxyMode {
    EnvNamed(String),
    Automatic,
    Direct,
}

#[cfg(windows)]
fn build_proxy_candidates() -> Vec<ProxyMode> {
    let mut modes = Vec::with_capacity(3);
    if let Some(proxy) = detect_env_http_proxy() {
        modes.push(ProxyMode::EnvNamed(proxy));
    }
    modes.push(ProxyMode::Automatic);
    modes.push(ProxyMode::Direct);
    modes
}

#[cfg(windows)]
fn query_header_string(request: *mut std::ffi::c_void, query_flag: u32) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::WinHttpQueryHeaders;

    let mut byte_len: u32 = 0;
    unsafe {
        let _ = WinHttpQueryHeaders(
            request,
            query_flag,
            PCWSTR::null(),
            None,
            &mut byte_len,
            std::ptr::null_mut(),
        );
        if byte_len < 2 {
            return None;
        }
        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        if WinHttpQueryHeaders(
            request,
            query_flag,
            PCWSTR::null(),
            Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
            &mut byte_len,
            std::ptr::null_mut(),
        )
        .is_err()
        {
            return None;
        }
        let wide_len = (byte_len as usize) / 2;
        let slice = &buf[..wide_len.min(buf.len())];
        let trimmed = slice
            .iter()
            .position(|&c| c == 0)
            .map(|i| &slice[..i])
            .unwrap_or(slice);
        Some(String::from_utf16_lossy(trimmed).trim().to_string())
    }
}

#[cfg(windows)]
fn open_winhttp_session(app_version: &str, mode: &ProxyMode) -> CoreResult<*mut std::ffi::c_void> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpOpen, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NAMED_PROXY,
        WINHTTP_ACCESS_TYPE_NO_PROXY,
    };

    let ua = to_wide_null(&format!("Unbind/{}", app_version));
    let session = match mode {
        ProxyMode::EnvNamed(proxy) => {
            let proxy_w = to_wide_null(proxy);
            let bypass_w = to_wide_null("<local>");
            unsafe {
                WinHttpOpen(
                    PCWSTR(ua.as_ptr()),
                    WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                    PCWSTR(proxy_w.as_ptr()),
                    PCWSTR(bypass_w.as_ptr()),
                    0,
                )
            }
        }
        ProxyMode::Automatic => unsafe {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        },
        ProxyMode::Direct => unsafe {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        },
    };
    if session.is_null() {
        return Err(CoreError::WinApi("WinHttpOpen failed".to_string()));
    }
    Ok(session)
}

#[cfg(windows)]
enum StreamTarget<'a> {
    Memory {
        buf: &'a mut Vec<u8>,
        max_bytes: usize,
    },
    File {
        file: &'a mut File,
        max_bytes: u64,
        fallback_total: u64,
        cancel_flag: &'a AtomicBool,
        on_progress: &'a mut dyn FnMut(u64, u64),
    },
}

#[cfg(windows)]
fn winhttp_execute_stream(
    initial_url: &str,
    app_version: &str,
    accept_github_json: bool,
    proxy_mode: &ProxyMode,
    recv_timeout_ms: i32,
    mut target: StreamTarget<'_>,
) -> CoreResult<u64> {
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ADDREQ_FLAG_ADD,
        WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
        WINHTTP_QUERY_STATUS_CODE,
    };

    let session = open_winhttp_session(app_version, proxy_mode)?;
    unsafe {
        let _ = WinHttpSetTimeouts(session, 12_000, 15_000, 15_000, recv_timeout_ms);
    }

    let mut current_url = initial_url.to_string();
    let result = (|| -> CoreResult<u64> {
        for _hop in 0..=MAX_REDIRECTS {
            let parsed = parse_https_url(&current_url)?;
            if !is_allowed_download_host(&parsed.host) {
                return Err(CoreError::SafetyBlocked(format!(
                    "Blocked redirect to untrusted host: {}",
                    parsed.host
                )));
            }

            let host_w = to_wide_null(&parsed.host);
            let path_w = to_wide_null(&parsed.path_and_query);
            let method_w = to_wide_null("GET");

            let connect = unsafe { WinHttpConnect(session, PCWSTR(host_w.as_ptr()), parsed.port, 0) };
            if connect.is_null() {
                return Err(CoreError::WinApi(format!(
                    "WinHttpConnect failed for {}",
                    parsed.host
                )));
            }

            let request = unsafe {
                WinHttpOpenRequest(
                    connect,
                    PCWSTR(method_w.as_ptr()),
                    PCWSTR(path_w.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    std::ptr::null(),
                    WINHTTP_FLAG_SECURE,
                )
            };
            if request.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(connect);
                }
                return Err(CoreError::WinApi("WinHttpOpenRequest failed".to_string()));
            }

            // Handle redirects explicitly so every hop is validated against our HTTPS host allowlist.
            let disable_bytes = WINHTTP_DISABLE_REDIRECTS.to_ne_bytes();
            unsafe {
                let _ = WinHttpSetOption(
                    Some(request),
                    WINHTTP_OPTION_DISABLE_FEATURE,
                    Some(&disable_bytes),
                );
            }

            if accept_github_json && parsed.host.eq_ignore_ascii_case("api.github.com") {
                let headers_w = to_wide_null("Accept: application/vnd.github+json\r\n");
                unsafe {
                    let _ = WinHttpAddRequestHeaders(
                        request,
                        &headers_w[..headers_w.len().saturating_sub(1)],
                        WINHTTP_ADDREQ_FLAG_ADD,
                    );
                }
            }

            let recv_ok = unsafe {
                WinHttpSendRequest(request, None, None, 0, 0, 0).is_ok()
                    && WinHttpReceiveResponse(request, std::ptr::null_mut()).is_ok()
            };
            if !recv_ok {
                unsafe {
                    let _ = WinHttpCloseHandle(request);
                    let _ = WinHttpCloseHandle(connect);
                }
                return Err(CoreError::WinApi(format!(
                    "Network request to {} failed or timed out",
                    parsed.host
                )));
            }

            let mut status_code: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            unsafe {
                let _ = WinHttpQueryHeaders(
                    request,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some(&mut status_code as *mut u32 as *mut c_void),
                    &mut status_len,
                    std::ptr::null_mut(),
                );
            }

            if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
                let location = query_header_string(request, WINHTTP_QUERY_LOCATION);
                unsafe {
                    let _ = WinHttpCloseHandle(request);
                    let _ = WinHttpCloseHandle(connect);
                }
                let Some(next_loc) = location.filter(|s| !s.is_empty()) else {
                    return Err(CoreError::WinApi(format!(
                        "HTTP {} redirect missing Location header",
                        status_code
                    )));
                };
                if next_loc.starts_with('/') {
                    current_url = format!("https://{}{}", parsed.host, next_loc);
                } else {
                    current_url = next_loc;
                }
                continue;
            }

            if status_code == 404 {
                unsafe {
                    let _ = WinHttpCloseHandle(request);
                    let _ = WinHttpCloseHandle(connect);
                }
                return Err(CoreError::NotFound(HTTP_404_SENTINEL.to_string()));
            }
            if status_code >= 400 {
                unsafe {
                    let _ = WinHttpCloseHandle(request);
                    let _ = WinHttpCloseHandle(connect);
                }
                return Err(CoreError::WinApi(format!(
                    "GitHub returned HTTP {}",
                    status_code
                )));
            }

            let content_length = query_header_string(request, WINHTTP_QUERY_CONTENT_LENGTH)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);

            let read_res = (|| -> CoreResult<u64> {
                let mut total_read: u64 = 0;
                let mut last_emit = Instant::now();
                let mut chunk = vec![0u8; 64 * 1024];

                if let StreamTarget::File {
                    fallback_total,
                    on_progress,
                    ..
                } = &mut target
                {
                    let total_hint = if content_length > 0 {
                        content_length
                    } else {
                        *fallback_total
                    };
                    on_progress(0, total_hint);
                }

                loop {
                    if let StreamTarget::File { cancel_flag, .. } = &target {
                        if cancel_flag.load(AtomicOrdering::SeqCst) {
                            return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
                        }
                    }

                    let mut avail: u32 = 0;
                    if unsafe { WinHttpQueryDataAvailable(request, &mut avail) }.is_err() {
                        return Err(CoreError::WinApi(
                            "Connection interrupted while reading update stream".to_string(),
                        ));
                    }
                    if avail == 0 {
                        break;
                    }

                    let to_read = (avail as usize).min(chunk.len());
                    let mut got: u32 = 0;
                    if unsafe {
                        WinHttpReadData(
                            request,
                            chunk.as_mut_ptr() as *mut c_void,
                            to_read as u32,
                            &mut got,
                        )
                    }
                    .is_err()
                    {
                        return Err(CoreError::WinApi(
                            "Read failed while downloading update stream".to_string(),
                        ));
                    }
                    if got == 0 {
                        break;
                    }

                    let n = got as usize;
                    match &mut target {
                        StreamTarget::Memory { buf, max_bytes } => {
                            if buf.len().saturating_add(n) > *max_bytes {
                                return Err(CoreError::SafetyBlocked(
                                    "Remote response exceeded maximum buffer limit".to_string(),
                                ));
                            }
                            buf.extend_from_slice(&chunk[..n]);
                            total_read += n as u64;
                        }
                        StreamTarget::File {
                            file,
                            max_bytes,
                            fallback_total,
                            on_progress,
                            ..
                        } => {
                            if total_read.saturating_add(n as u64) > *max_bytes {
                                return Err(CoreError::SafetyBlocked(
                                    "Downloaded update exceeded maximum file size limit"
                                        .to_string(),
                                ));
                            }
                            file.write_all(&chunk[..n])?;
                            total_read += n as u64;

                            let total_hint = if content_length > 0 {
                                content_length
                            } else {
                                *fallback_total
                            };
                            if last_emit.elapsed() >= Duration::from_millis(80)
                                || (total_hint > 0 && total_read >= total_hint)
                            {
                                on_progress(total_read, total_hint);
                                last_emit = Instant::now();
                            }
                        }
                    }
                }

                if let StreamTarget::File {
                    file,
                    fallback_total,
                    on_progress,
                    ..
                } = &mut target
                {
                    file.flush()?;
                    let total_hint = if content_length > 0 {
                        content_length
                    } else {
                        (*fallback_total).max(total_read)
                    };
                    on_progress(total_read, total_hint);
                }

                Ok(total_read)
            })();

            unsafe {
                let _ = WinHttpCloseHandle(request);
                let _ = WinHttpCloseHandle(connect);
            }
            return read_res;
        }

        Err(CoreError::WinApi(
            "Too many HTTP redirects while fetching update".to_string(),
        ))
    })();

    unsafe {
        let _ = WinHttpCloseHandle(session);
    }
    result
}

#[cfg(any(windows, target_os = "macos"))]
fn should_retry_with_next_proxy(err: &CoreError) -> bool {
    match err {
        CoreError::WinApi(msg) => {
            !msg.contains(UPDATE_CANCELLED_CODE) && !msg.starts_with("GitHub returned HTTP ")
        }
        _ => false,
    }
}

#[cfg(windows)]
fn winhttp_get_bytes(
    url: &str,
    app_version: &str,
    accept_github_json: bool,
    max_bytes: usize,
) -> CoreResult<Vec<u8>> {
    let mut last_err: Option<CoreError> = None;
    for mode in build_proxy_candidates() {
        let mut buf = Vec::new();
        match winhttp_execute_stream(
            url,
            app_version,
            accept_github_json,
            &mode,
            15_000,
            StreamTarget::Memory {
                buf: &mut buf,
                max_bytes,
            },
        ) {
            Ok(_) => return Ok(buf),
            Err(e) => {
                let retry = should_retry_with_next_proxy(&e);
                last_err = Some(e);
                if !retry {
                    break;
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| CoreError::WinApi("Network request failed".to_string())))
}

#[cfg(windows)]
fn winhttp_download_to_file<F>(
    url: &str,
    app_version: &str,
    dest_path: &Path,
    expected_total: u64,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> CoreResult<u64>
where
    F: FnMut(u64, u64),
{
    let mut last_err: Option<CoreError> = None;
    for mode in build_proxy_candidates() {
        if cancel_flag.load(AtomicOrdering::SeqCst) {
            return Err(CoreError::WinApi(UPDATE_CANCELLED_CODE.to_string()));
        }
        let mut file = File::create(dest_path)?;
        match winhttp_execute_stream(
            url,
            app_version,
            false,
            &mode,
            45_000,
            StreamTarget::File {
                file: &mut file,
                max_bytes: MAX_EXE_DOWNLOAD_BYTES,
                fallback_total: expected_total,
                cancel_flag,
                on_progress: &mut on_progress,
            },
        ) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => {
                drop(file);
                let _ = fs::remove_file(dest_path);
                let retry = should_retry_with_next_proxy(&e);
                last_err = Some(e);
                if !retry {
                    break;
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| CoreError::WinApi("Download failed".to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write_synthetic_pe_with_machine(path: &Path, fill_byte: u8, machine: u16, opt_magic: u16) -> String {
        let mut buf = vec![fill_byte; (MIN_PE_EXE_BYTES as usize) + 1024];
        buf[0] = b'M';
        buf[1] = b'Z';
        let pe_offset: u32 = 0x80;
        buf[60..64].copy_from_slice(&pe_offset.to_le_bytes());
        buf[0x80..0x84].copy_from_slice(b"PE\0\0");
        buf[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        buf[0x98..0x9A].copy_from_slice(&opt_magic.to_le_bytes());
        fs::write(path, &buf).unwrap();
        compute_file_sha256(path).unwrap()
    }

    fn write_synthetic_pe(path: &Path, fill_byte: u8) -> String {
        write_synthetic_pe_with_machine(
            path,
            fill_byte,
            IMAGE_FILE_MACHINE_AMD64,
            PE32_PLUS_OPTIONAL_MAGIC,
        )
    }

    #[test]
    fn test_semver_comparison_including_prerelease() {
        assert!(is_newer_version("0.3.0", "v0.4.0"));
        assert!(is_newer_version("0.4.0", "0.4.1"));
        assert!(is_newer_version("0.4.0", "1.0.0"));
        assert!(is_newer_version("0.6.0-beta.1", "0.6.0"));
        assert!(is_newer_version("0.6.0-beta.1", "0.6.0-beta.2"));
        assert!(!is_newer_version("0.6.0", "0.6.0-rc.1"));
        assert!(!is_newer_version("0.4.0", "v0.4.0"));
        assert!(!is_newer_version("0.4.0", "0.3.9"));
        assert!(!is_newer_version("0.4.0", "invalid"));
    }

    #[test]
    fn test_release_url_and_host_allowlist() {
        assert!(is_safe_release_url(
            "https://github.com/Nexusyyan/unbind/releases/tag/v0.6.0"
        ));
        assert!(is_safe_release_url(
            "https://github.com/Nexusyyan/unbind/releases/download/v0.6.0/unbind-v0.6.0-x86_64-windows.exe"
        ));
        assert!(!is_safe_release_url(
            "https://github.com/Nexusyyan/unbind-evil/releases/tag/v0.6.0"
        ));
        assert!(!is_safe_release_url("https://evil.example.com/unbind.exe"));
        assert!(!is_safe_release_url("http://github.com/Nexusyyan/unbind"));
        assert!(!is_safe_release_url(
            "https://github.com/Nexusyyan/unbind/releases/tag/v0.6.0&calc.exe"
        ));
        assert!(!is_safe_release_url(
            "https://github.com/Nexusyyan/unbind/releases/tag/v0.6.0;rm"
        ));
        assert!(!is_safe_release_url(
            "https://user:pass@github.com/Nexusyyan/unbind/releases"
        ));
        assert!(!is_safe_release_url(
            "https://github.com/Nexusyyan/unbind/../other/releases"
        ));

        assert!(is_allowed_download_host("api.github.com"));
        assert!(is_allowed_download_host("github.com"));
        assert!(is_allowed_download_host("objects.githubusercontent.com"));
        assert!(is_allowed_download_host("release-assets.githubusercontent.com"));
        assert!(!is_allowed_download_host("evil-githubusercontent.com"));
        assert!(!is_allowed_download_host("example.com"));
    }

    #[test]
    fn test_parse_github_release_json_extracts_verified_assets() {
        let json = r####"{
            "tag_name": "v0.6.0",
            "html_url": "https://github.com/Nexusyyan/unbind/releases/tag/v0.6.0",
            "published_at": "2026-11-26T08:00:00Z",
            "body": "### Highlights\n- In-app self-updater",
            "assets": [
                {
                    "name": "unbind-v0.6.0-x86_64-windows-portable.zip",
                    "browser_download_url": "https://github.com/Nexusyyan/unbind/releases/download/v0.6.0/unbind-v0.6.0-x86_64-windows-portable.zip",
                    "size": 3100000
                },
                {
                    "name": "unbind-v0.6.0-x86_64-windows.exe",
                    "browser_download_url": "https://github.com/Nexusyyan/unbind/releases/download/v0.6.0/unbind-v0.6.0-x86_64-windows.exe",
                    "size": 7200000
                },
                {
                    "name": "unbind-v0.6.0-aarch64-macos.app.tar.gz",
                    "browser_download_url": "https://github.com/Nexusyyan/unbind/releases/download/v0.6.0/unbind-v0.6.0-aarch64-macos.app.tar.gz",
                    "size": 8400000
                },
                {
                    "name": "unbind-v0.6.0-x86_64-macos.app.tar.gz",
                    "browser_download_url": "https://github.com/Nexusyyan/unbind/releases/download/v0.6.0/unbind-v0.6.0-x86_64-macos.app.tar.gz",
                    "size": 8600000
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/Nexusyyan/unbind/releases/download/v0.6.0/SHA256SUMS.txt",
                    "size": 256
                }
            ]
        }"####;

        let win = parse_github_release_json_for_target("0.5.0", json, "windows", "x86_64").unwrap();
        assert!(win.has_update);
        assert_eq!(win.latest_version, "0.6.0");
        assert_eq!(win.latest_tag, "v0.6.0");
        assert_eq!(
            win.exe_asset_name.as_deref(),
            Some("unbind-v0.6.0-x86_64-windows.exe")
        );
        assert_eq!(win.exe_asset_size, Some(7_200_000));
        assert!(win.checksums_url.is_some());

        let mac_arm =
            parse_github_release_json_for_target("0.5.0", json, "macos", "aarch64").unwrap();
        assert_eq!(
            mac_arm.exe_asset_name.as_deref(),
            Some("unbind-v0.6.0-aarch64-macos.app.tar.gz")
        );
        assert_eq!(mac_arm.exe_asset_size, Some(8_400_000));

        let mac_x64 =
            parse_github_release_json_for_target("0.5.0", json, "macos", "x86_64").unwrap();
        assert_eq!(
            mac_x64.exe_asset_name.as_deref(),
            Some("unbind-v0.6.0-x86_64-macos.app.tar.gz")
        );
    }

    #[test]
    fn test_parse_github_release_json_rejects_untrusted_urls() {
        let json = r#"{
            "tag_name": "v0.6.0",
            "html_url": "https://phishing.example.com/unbind",
            "assets": [
                {
                    "name": "unbind-v0.6.0-x86_64-windows.exe",
                    "browser_download_url": "https://phishing.example.com/unbind.exe",
                    "size": 5000000
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://phishing.example.com/SHA256SUMS.txt",
                    "size": 128
                }
            ]
        }"#;

        let res = parse_github_release_json("0.5.0", json).unwrap();
        assert_eq!(res.release_url, RELEASES_FALLBACK_URL);
        assert!(res.exe_asset_url.is_none());
        assert!(res.checksums_url.is_none());
    }

    #[test]
    fn test_parse_sha256sums() {
        let hash_zip = "a".repeat(64);
        let hash_exe = "b".repeat(64);
        let content = format!(
            "# comment\n{}  unbind-v0.6.0-x86_64-windows-portable.zip\n{} *dist/unbind-v0.6.0-x86_64-windows.exe\ninvalid-line\n",
            hash_zip, hash_exe
        );
        let parsed = parse_sha256sums(&content);
        assert_eq!(
            parsed.get("unbind-v0.6.0-x86_64-windows-portable.zip"),
            Some(&hash_zip)
        );
        assert_eq!(
            parsed.get("unbind-v0.6.0-x86_64-windows.exe"),
            Some(&hash_exe)
        );
        assert_eq!(parsed.len(), 2);
    }

    #[test]
    fn test_pe_validation_and_atomic_swap() {
        let tmp = tempdir().unwrap();
        let target_exe = tmp.path().join("unbind.exe");
        let staged_exe = tmp.path().join("staged-unbind.exe");
        let bad_exe = tmp.path().join("not-pe.exe");

        let old_hash = write_synthetic_pe(&target_exe, 0x11);
        let new_hash = write_synthetic_pe(&staged_exe, 0x22);
        fs::write(&bad_exe, vec![0x00; (MIN_PE_EXE_BYTES as usize) + 64]).unwrap();

        assert!(verify_pe_executable(&bad_exe).is_err());

        // Mismatched checksum must be rejected and leave target untouched.
        assert!(apply_staged_binary_swap(&staged_exe, &target_exe, &"0".repeat(64)).is_err());
        assert_eq!(compute_file_sha256(&target_exe).unwrap(), old_hash);

        // Valid swap replaces target and preserves backup .old file.
        apply_staged_binary_swap(&staged_exe, &target_exe, &new_hash).unwrap();
        assert_eq!(compute_file_sha256(&target_exe).unwrap(), new_hash);
        let backup = backup_path_for_exe(&target_exe);
        assert!(backup.exists());
        assert_eq!(compute_file_sha256(&backup).unwrap(), old_hash);

        cleanup_stale_update_artifacts(&target_exe);
        assert!(!backup.exists());

        // Architecture mismatch must be rejected.
        let arm_pe = tmp.path().join("arm64-unbind.exe");
        write_synthetic_pe_with_machine(
            &arm_pe,
            0x33,
            IMAGE_FILE_MACHINE_ARM64,
            PE32_PLUS_OPTIONAL_MAGIC,
        );
        assert!(verify_pe_executable_for_arch(&arm_pe, Some("aarch64")).is_ok());
        assert!(verify_pe_executable_for_arch(&arm_pe, Some("x86_64")).is_err());
    }

    #[test]
    fn test_pe_atomic_swap_rolls_back_on_failure() {
        let tmp = tempdir().unwrap();
        let target_exe = tmp.path().join("unbind.exe");
        let staged_exe = tmp.path().join("staged-unbind.exe");

        let old_hash = write_synthetic_pe(&target_exe, 0x41);
        let new_hash = write_synthetic_pe(&staged_exe, 0x42);

        let err = apply_staged_binary_swap_with_hook(&staged_exe, &target_exe, &new_hash, || {
            Err(std::io::Error::other("simulated rename failure"))
        })
        .unwrap_err();
        assert!(err.to_string().contains("simulated rename failure"));
        assert!(target_exe.exists(), "target must be restored on rollback");
        assert_eq!(compute_file_sha256(&target_exe).unwrap(), old_hash);
        assert!(
            !backup_path_for_exe(&target_exe).exists(),
            "backup should be moved back to target during rollback"
        );
    }

    #[test]
    fn test_no_release_yet_404_and_translocation_preflight() {
        let res = build_no_release_yet_result("0.6.2");
        assert!(!res.has_update);
        assert!(res.no_release_yet);
        assert_eq!(res.current_version, "0.6.2");
        assert_eq!(res.latest_version, "0.6.2");
        assert_eq!(res.release_url, RELEASES_FALLBACK_URL);

        assert!(is_macos_translocated_path(Path::new(
            "/private/var/folders/xx/yy/T/AppTranslocation/1234-ABCD/d/Unbind.app/Contents/MacOS/unbind"
        )));
        assert!(!is_macos_translocated_path(Path::new(
            "/Applications/Unbind.app/Contents/MacOS/unbind"
        )));
        let (supported, reason) = detect_macos_update_preflight_for_path(Path::new(
            "/private/var/folders/xx/T/AppTranslocation/ABCD/d/Unbind.app/Contents/MacOS/unbind",
        ));
        assert!(!supported);
        assert_eq!(reason.as_deref(), Some("app_translocated"));
    }

    #[test]
    fn test_tar_gz_safe_extraction_caps_traversal_and_symlink_rejection() {
        use flate2::write::GzEncoder;
        use flate2::Compression;

        let tmp = tempdir().unwrap();

        let make_tar_gz = |name: &str, build: &dyn Fn(&mut tar::Builder<GzEncoder<File>>)| {
            let p = tmp.path().join(name);
            let f = File::create(&p).unwrap();
            let enc = GzEncoder::new(f, Compression::fast());
            let mut builder = tar::Builder::new(enc);
            build(&mut builder);
            let enc = builder.into_inner().unwrap();
            enc.finish().unwrap();
            p
        };

        // 1. Valid archive extracts cleanly.
        let good = make_tar_gz("good.tar.gz", &|b| {
            let data = b"hello unbind";
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, "Unbind.app/Contents/Info.plist", &data[..])
                .unwrap();
        });
        let good_out = tmp.path().join("good-out");
        extract_tar_gz_safely(&good, &good_out, 32, 4096).unwrap();
        assert_eq!(
            fs::read(good_out.join("Unbind.app/Contents/Info.plist")).unwrap(),
            b"hello unbind"
        );

        // 2. Entry-count bomb rejected.
        let many_entries = make_tar_gz("many.tar.gz", &|b| {
            for i in 0..5 {
                let data = b"x";
                let mut h = tar::Header::new_gnu();
                h.set_size(1);
                h.set_mode(0o644);
                h.set_cksum();
                b.append_data(&mut h, format!("f{}.txt", i), &data[..])
                    .unwrap();
            }
        });
        assert!(extract_tar_gz_safely(&many_entries, &tmp.path().join("many-out"), 3, 4096).is_err());

        // 3. Unpacked byte-size bomb rejected.
        let big = make_tar_gz("big.tar.gz", &|b| {
            let data = vec![b'A'; 4096];
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, "payload.bin", &data[..]).unwrap();
        });
        assert!(extract_tar_gz_safely(&big, &tmp.path().join("big-out"), 16, 1024).is_err());

        // 4. Symlink entry rejected.
        let sym = make_tar_gz("sym.tar.gz", &|b| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_mode(0o777);
            h.set_cksum();
            b.append_link(&mut h, "Unbind.app/link", "/etc/passwd")
                .unwrap();
        });
        assert!(extract_tar_gz_safely(&sym, &tmp.path().join("sym-out"), 16, 4096).is_err());
    }

    #[cfg(target_os = "macos")]
    fn write_synthetic_macos_bundle(app_dir: &Path, bundle_id: &str, fill_byte: u8) {
        let macos_dir = app_dir.join("Contents").join("MacOS");
        fs::create_dir_all(&macos_dir).unwrap();
        let plist_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>{}</string>
  <key>CFBundleExecutable</key><string>unbind</string>
  <key>CFBundleShortVersionString</key><string>0.6.0</string>
</dict></plist>"#,
            bundle_id
        );
        fs::write(app_dir.join("Contents").join("Info.plist"), plist_xml).unwrap();
        let mut macho = vec![fill_byte; (MIN_MACHO_EXE_BYTES as usize) + 1024];
        macho[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes());
        macho[4..8].copy_from_slice(&0x0100_000Ci32.to_le_bytes()); // CPU_TYPE_ARM64
        fs::write(macos_dir.join("unbind"), &macho).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_scutil_proxy_and_app_bundle_swap() {
        let scutil_sample = r#"
<dictionary> {
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7890
  HTTPSProxy : 127.0.0.1
}
"#;
        assert_eq!(
            parse_scutil_proxy_output(scutil_sample).as_deref(),
            Some("http://127.0.0.1:7890")
        );

        let socks_sample = "<dictionary> {\n  SOCKSEnable : 1\n  SOCKSProxy : 127.0.0.1\n  SOCKSPort : 1080\n}\n";
        assert_eq!(
            parse_scutil_proxy_output(socks_sample).as_deref(),
            Some("socks5://127.0.0.1:1080")
        );

        let tmp = tempdir().unwrap();
        let target_app = tmp.path().join("Unbind.app");
        let staged_app = tmp.path().join("staged").join("Unbind.app");
        let evil_app = tmp.path().join("evil").join("Unbind.app");

        write_synthetic_macos_bundle(&target_app, "com.unbind.desktop", 0x11);
        write_synthetic_macos_bundle(&staged_app, "com.unbind.desktop", 0x22);
        write_synthetic_macos_bundle(&evil_app, "com.evil.impostor", 0x33);

        assert!(verify_macos_app_bundle_for_arch(&staged_app, "aarch64", false).is_ok());
        assert!(verify_macos_app_bundle_for_arch(&staged_app, "x86_64", false).is_err());
        assert!(verify_macos_app_bundle_for_arch(&evil_app, "aarch64", false).is_err());

        let old_exe_hash = compute_file_sha256(&target_app.join("Contents/MacOS/unbind")).unwrap();
        let new_exe_hash = compute_file_sha256(&staged_app.join("Contents/MacOS/unbind")).unwrap();

        apply_staged_macos_app_swap_with_options(&staged_app, &target_app, false, || Ok(()))
            .unwrap();
        assert_eq!(
            compute_file_sha256(&target_app.join("Contents/MacOS/unbind")).unwrap(),
            new_exe_hash
        );

        let backup_app = backup_path_for_exe(&target_app);
        assert!(backup_app.is_dir());
        assert_eq!(
            compute_file_sha256(&backup_app.join("Contents/MacOS/unbind")).unwrap(),
            old_exe_hash
        );

        cleanup_stale_update_artifacts(&target_app.join("Contents/MacOS/unbind"));
        assert!(!backup_app.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_app_bundle_codesign_verify_and_rollback_on_failure() {
        let tmp = tempdir().unwrap();
        let target_app = tmp.path().join("Unbind.app");
        let staged_app = tmp.path().join("staged").join("Unbind.app");

        // Build two genuine ad-hoc signed macOS bundles using the current test binary (real Mach-O).
        let self_bin = std::env::current_exe().unwrap();
        for (bundle_dir, ver) in [(&target_app, "0.6.1"), (&staged_app, "0.6.2")] {
            let macos_dir = bundle_dir.join("Contents").join("MacOS");
            fs::create_dir_all(&macos_dir).unwrap();
            let plist_xml = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.unbind.desktop</string>
  <key>CFBundleExecutable</key><string>unbind</string>
  <key>CFBundleShortVersionString</key><string>{}</string>
</dict></plist>"#,
                ver
            );
            fs::write(bundle_dir.join("Contents").join("Info.plist"), plist_xml).unwrap();
            fs::copy(&self_bin, macos_dir.join("unbind")).unwrap();

            let sign_out = std::process::Command::new("/usr/bin/codesign")
                .args(["--force", "--deep", "--sign", "-"])
                .arg(bundle_dir)
                .output()
                .unwrap();
            assert!(
                sign_out.status.success(),
                "codesign failed: {}",
                String::from_utf8_lossy(&sign_out.stderr)
            );
        }

        // Valid signed bundle passes full verification (arch + codesign --verify --deep --strict).
        assert!(verify_macos_app_bundle(&staged_app).is_ok());

        // Simulated swap failure rolls back target_app cleanly to version 0.6.1.
        let err = apply_staged_macos_app_swap_with_options(&staged_app, &target_app, true, || {
            Err(std::io::Error::other("simulated bundle swap failure"))
        })
        .unwrap_err();
        assert!(err.to_string().contains("simulated bundle swap failure"));
        let restored_plist = fs::read_to_string(target_app.join("Contents/Info.plist")).unwrap();
        assert!(restored_plist.contains("<string>0.6.1</string>"));
        assert!(!backup_path_for_exe(&target_app).exists());

        // Tampering with signed bundle causes codesign verification to reject it.
        fs::write(staged_app.join("Contents/tampered.txt"), b"evil").unwrap();
        assert!(verify_macos_app_bundle(&staged_app).is_err());
    }
}
