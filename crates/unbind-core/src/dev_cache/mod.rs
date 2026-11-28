pub mod global;
pub mod workspace;

use crate::models::{
    CoreError, DevCacheCleanItemResult, DevCacheCleanOptions, DevCacheCleanReport,
    DevCacheCleanTarget, DevCacheItem, DevCacheSafety, DevCacheScanProgress, DevCacheScanResult,
    DevCacheSource,
};
use crate::safety::{delete_fs_item, is_protected_path, normalize_fs_path};
use chrono::Utc;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

pub use global::scan_global_dev_caches;
pub use workspace::scan_workspace_artifacts;

pub const DEFAULT_MAX_DIR_ENTRIES: usize = 250_000;
pub const DEFAULT_DIR_BUDGET_MS: u64 = 4_000;

/// Aggregate size, file count, and latest modification timestamp for a measured directory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirStats {
    pub size_bytes: u64,
    pub item_count: u64,
    pub latest_mtime_secs: Option<u64>,
    pub truncated: bool,
}

/// Return true if metadata represents a symlink or Windows reparse point.
pub(crate) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Return file disk consumption in bytes.
/// On Unix/macOS, large sparse files (>= 64 MiB logical size) such as VM disk images
/// use allocated 512-byte blocks when smaller than logical length so sparse images do
/// not over-report disk usage.
pub(crate) fn file_disk_bytes(meta: &fs::Metadata) -> u64 {
    let logical = meta.len();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        const SPARSE_THRESHOLD_BYTES: u64 = 64 * 1024 * 1024;
        if logical >= SPARSE_THRESHOLD_BYTES {
            let allocated = meta.blocks().saturating_mul(512);
            if allocated > 0 && allocated < logical {
                return allocated;
            }
        }
    }
    logical
}

pub(crate) fn mtime_secs(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

pub(crate) fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn mtime_to_days_ago(mtime: Option<u64>, now_secs: u64) -> Option<u32> {
    let ts = mtime?;
    if ts >= now_secs {
        Some(0)
    } else {
        Some(((now_secs - ts) / 86_400).min(u32::MAX as u64) as u32)
    }
}

/// Deterministic 64-bit FNV-1a hash used to produce collision-resistant item IDs.
pub(crate) fn stable_path_hash(input: &str) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// Normalize a path for case-appropriate equality and nesting checks.
pub(crate) fn normalize_compare_key(path: &Path) -> String {
    let norm = normalize_fs_path(path);
    #[cfg(any(windows, target_os = "macos"))]
    {
        norm.to_ascii_lowercase()
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        norm
    }
}

/// Format a path cleanly for UI display while preserving original case on Unix.
pub(crate) fn format_display_path(path: &Path) -> String {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy().replace('/', "\\");
        let trimmed = raw.trim();
        let stripped = trimmed.strip_prefix("\\\\?\\").unwrap_or(trimmed);
        if stripped.len() > 3 && stripped.ends_with('\\') {
            stripped.trim_end_matches('\\').to_string()
        } else {
            stripped.to_string()
        }
    }
    #[cfg(not(windows))]
    {
        normalize_fs_path(path)
    }
}

/// Return true if `child_key` is strictly inside `parent_key` on a path separator boundary.
pub(crate) fn is_nested_under(child_key: &str, parent_key: &str) -> bool {
    if child_key.len() <= parent_key.len() || parent_key.is_empty() {
        return false;
    }
    if !child_key.starts_with(parent_key) {
        return false;
    }
    let sep = if cfg!(windows) { b'\\' } else { b'/' };
    if parent_key.as_bytes().last() == Some(&sep) {
        true
    } else {
        child_key.as_bytes().get(parent_key.len()) == Some(&sep)
    }
}

/// Estimate whether deleting `path` is likely to require administrator privileges.
pub(crate) fn path_requires_elevation(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;

        let lower = normalize_fs_path(path).to_ascii_lowercase();
        if lower.starts_with("/library/")
            || lower.starts_with("/system/")
            || lower.starts_with("/usr/")
            || ((lower.starts_with("/var/") || lower.starts_with("/private/var/"))
                && !lower.starts_with("/var/folders/")
                && !lower.starts_with("/private/var/folders/"))
        {
            return true;
        }
        if !crate::safety::is_process_elevated() {
            let check_path = path.parent().unwrap_or(path);
            if let Ok(meta) = fs::symlink_metadata(check_path) {
                let world_writable = (meta.mode() & 0o002) != 0;
                if meta.uid() == 0 && !world_writable {
                    return true;
                }
            }
        }
        false
    }
    #[cfg(windows)]
    {
        let lower = normalize_fs_path(path);
        for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
            if let Ok(base) = std::env::var(var) {
                let base_norm = normalize_fs_path(Path::new(&base));
                if !base_norm.is_empty()
                    && (lower == base_norm || is_nested_under(&lower, &base_norm))
                {
                    return true;
                }
            }
        }
        false
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = path;
        false
    }
}

/// Return true if `path` points to developer credentials, installed tool binaries,
/// IDE settings/extensions, or shared parent containers that must never be deleted.
pub(crate) fn is_sensitive_dev_path(path: &Path) -> bool {
    let raw = normalize_fs_path(path);
    if raw.is_empty() {
        return true;
    }
    let slash_lower = raw.replace('\\', "/").to_ascii_lowercase();
    let segments: Vec<&str> = slash_lower
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    if segments.is_empty() {
        return true;
    }

    // Never touch credential stores, private keys, or package manager auth configs.
    for seg in &segments {
        if matches!(
            *seg,
            ".ssh"
                | ".gnupg"
                | ".aws"
                | ".kube"
                | ".npmrc"
                | ".pypirc"
                | ".netrc"
                | ".git-credentials"
        ) {
            return true;
        }
    }

    // Protect Cargo binaries, credentials, and config files.
    for idx in 0..segments.len() {
        if segments[idx] == ".cargo" {
            if let Some(next) = segments.get(idx + 1) {
                if *next == "bin"
                    || next.starts_with("credentials")
                    || next.starts_with("config")
                {
                    return true;
                }
            }
        }
    }

    // Protect VS Code / Cursor user settings, storage, extensions, and top-level app data roots.
    for editor in ["code", "cursor"] {
        for idx in 0..segments.len() {
            if segments[idx] == editor {
                let is_appdata_parent = idx > 0
                    && matches!(
                        segments[idx - 1],
                        "application support" | "roaming" | ".config"
                    );
                if is_appdata_parent {
                    match segments.get(idx + 1) {
                        None => return true,
                        Some(next)
                            if matches!(
                                *next,
                                "user"
                                    | "extensions"
                                    | "globalstorage"
                                    | "workspacestorage"
                                    | "backups"
                                    | "local storage"
                                    | "session storage"
                            ) =>
                        {
                            return true;
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    // Protect ~/.vscode and ~/.cursor extensions/config directories.
    for dot_editor in [".vscode", ".cursor"] {
        if let Some(pos) = segments.iter().position(|s| *s == dot_editor) {
            if pos + 1 >= segments.len()
                || matches!(
                    segments.get(pos + 1).copied(),
                    Some("extensions") | Some("argv.json")
                )
            {
                return true;
            }
        }
    }

    // Protect shared vendor cache containers (Google holds Chrome, JetBrains Toolbox holds IDEs).
    let last = segments[segments.len() - 1];
    let prev = segments.len().checked_sub(2).map(|i| segments[i]);
    if last == "google" && matches!(prev, Some("caches") | Some("local")) {
        return true;
    }
    for idx in 0..segments.len() {
        if segments[idx] == "jetbrains"
            && segments
                .get(idx + 1)
                .is_some_and(|next| next.starts_with("toolbox"))
        {
            return true;
        }
    }

    false
}

/// Combined safety check enforcing both global OS protection and dev-cache guardrails.
pub(crate) fn is_path_blocked_for_dev_cache(path: &Path) -> bool {
    is_protected_path(path) || is_sensitive_dev_path(path)
}

/// Safely measure directory bytes, file count, and latest mtime while skipping symlinks
/// and reparse points and enforcing entry count, time budget, and cancellation bounds.
pub fn measure_dir_stats_bounded(
    path: &Path,
    max_entries: usize,
    budget_ms: u64,
    cancel_flag: &AtomicBool,
) -> DirStats {
    if cancel_flag.load(Ordering::Relaxed) {
        return DirStats::default();
    }

    let Ok(root_meta) = fs::symlink_metadata(path) else {
        return DirStats::default();
    };
    if is_symlink_or_reparse(&root_meta) {
        return DirStats::default();
    }
    if root_meta.is_file() {
        return DirStats {
            size_bytes: file_disk_bytes(&root_meta),
            item_count: 1,
            latest_mtime_secs: mtime_secs(&root_meta),
            truncated: false,
        };
    }
    if !root_meta.is_dir() {
        return DirStats::default();
    }

    let deadline = Instant::now() + Duration::from_millis(budget_ms);
    let mut stats = DirStats {
        size_bytes: 0,
        item_count: 0,
        latest_mtime_secs: mtime_secs(&root_meta),
        truncated: false,
    };
    let mut visited = 0usize;
    let mut stack: Vec<PathBuf> = vec![path.to_path_buf()];

    while let Some(current) = stack.pop() {
        if cancel_flag.load(Ordering::Relaxed) || Instant::now() >= deadline || visited >= max_entries
        {
            stats.truncated = true;
            break;
        }
        let Ok(read_dir) = fs::read_dir(&current) else {
            continue;
        };
        for entry in read_dir.flatten() {
            if visited >= max_entries {
                stats.truncated = true;
                break;
            }
            if (visited & 0x7F) == 0
                && (cancel_flag.load(Ordering::Relaxed) || Instant::now() >= deadline)
            {
                stats.truncated = true;
                break;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if is_symlink_or_reparse(&meta) {
                continue;
            }
            if let Some(ts) = mtime_secs(&meta) {
                stats.latest_mtime_secs = Some(match stats.latest_mtime_secs {
                    Some(prev) => prev.max(ts),
                    None => ts,
                });
            }
            visited += 1;
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                stats.size_bytes = stats.size_bytes.saturating_add(file_disk_bytes(&meta));
                stats.item_count = stats.item_count.saturating_add(1);
            }
        }
    }

    stats
}

pub(crate) fn summarize_scan_result(items: Vec<DevCacheItem>, cancelled: bool) -> DevCacheScanResult {
    let mut sorted = items;
    sorted.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes).then_with(|| a.name.cmp(&b.name)));

    let mut total_bytes = 0u64;
    let mut safe_bytes = 0u64;
    let mut review_bytes = 0u64;
    let mut workspace_bytes = 0u64;

    for item in &sorted {
        total_bytes = total_bytes.saturating_add(item.size_bytes);
        if item.safety == DevCacheSafety::Safe && !item.is_active_project {
            safe_bytes = safe_bytes.saturating_add(item.size_bytes);
        } else if item.safety == DevCacheSafety::Review || item.is_active_project {
            review_bytes = review_bytes.saturating_add(item.size_bytes);
        }
        if item.source == DevCacheSource::Workspace {
            workspace_bytes = workspace_bytes.saturating_add(item.size_bytes);
        }
    }

    DevCacheScanResult {
        items: sorted,
        total_bytes,
        safe_bytes,
        review_bytes,
        workspace_bytes,
        scanned_at: Utc::now().to_rfc3339(),
        cancelled,
    }
}

/// Unified cross-platform scan across global developer caches and optional workspace roots.
pub fn scan_dev_caches<F>(
    include_workspace: bool,
    workspace_roots: &[String],
    cancel_flag: &AtomicBool,
    on_progress: F,
) -> DevCacheScanResult
where
    F: FnMut(DevCacheScanProgress) + Send,
{
    let progress_cb = Mutex::new(on_progress);
    let scanned_count = AtomicUsize::new(0);
    let total_reclaimable_bytes = AtomicU64::new(0);

    if cancel_flag.load(Ordering::Relaxed) {
        if let Ok(mut cb) = progress_cb.lock() {
            cb(DevCacheScanProgress {
                phase: "cancelled".to_string(),
                scanned_count: 0,
                total_reclaimable_bytes: 0,
                current_label: String::new(),
            });
        }
        return summarize_scan_result(Vec::new(), true);
    }

    let mut all_items = global::scan_global_dev_caches_internal(
        &global::EnvContext::from_process(),
        cancel_flag,
        &scanned_count,
        &total_reclaimable_bytes,
        &progress_cb,
    );

    if include_workspace && !workspace_roots.is_empty() && !cancel_flag.load(Ordering::Relaxed) {
        let ws_items = workspace::scan_workspace_artifacts_internal(
            workspace_roots,
            cancel_flag,
            &scanned_count,
            &total_reclaimable_bytes,
            &progress_cb,
        );
        all_items.extend(ws_items);
    }

    let cancelled = cancel_flag.load(Ordering::Relaxed);
    let result = summarize_scan_result(all_items, cancelled);

    if let Ok(mut cb) = progress_cb.lock() {
        cb(DevCacheScanProgress {
            phase: if cancelled {
                "cancelled".to_string()
            } else {
                "done".to_string()
            },
            scanned_count: result.items.len(),
            total_reclaimable_bytes: result.total_bytes,
            current_label: String::new(),
        });
    }

    result
}

/// Safely delete selected developer cache targets after validating every path against
/// OS and credential/settings guardrails, refusing symlinks, and deduplicating overlapping
/// parent/child targets to avoid redundant deletes or double-counted freed bytes.
pub fn clean_dev_caches(
    targets: &[DevCacheCleanTarget],
    options: &DevCacheCleanOptions,
) -> DevCacheCleanReport {
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut freed_bytes = 0u64;
    let mut details: Vec<DevCacheCleanItemResult> = Vec::with_capacity(targets.len());

    let mut valid_candidates: Vec<(String, &DevCacheCleanTarget)> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

    for target in targets {
        let trimmed = target.path.trim();
        let path = Path::new(trimmed);
        if trimmed.is_empty() || is_protected_path(path) {
            failed += 1;
            details.push(DevCacheCleanItemResult {
                item_id: target.id.clone(),
                path: target.path.clone(),
                success: false,
                freed_bytes: 0,
                error: Some(
                    CoreError::SafetyBlocked(format!(
                        "Protected system path cannot be cleaned: {}",
                        target.path
                    ))
                    .to_string(),
                ),
            });
            continue;
        }
        if is_sensitive_dev_path(path) {
            failed += 1;
            details.push(DevCacheCleanItemResult {
                item_id: target.id.clone(),
                path: target.path.clone(),
                success: false,
                freed_bytes: 0,
                error: Some(
                    CoreError::SafetyBlocked(format!(
                        "Sensitive developer path cannot be cleaned: {}",
                        target.path
                    ))
                    .to_string(),
                ),
            });
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(path) {
            if is_symlink_or_reparse(&meta) {
                failed += 1;
                details.push(DevCacheCleanItemResult {
                    item_id: target.id.clone(),
                    path: target.path.clone(),
                    success: false,
                    freed_bytes: 0,
                    error: Some(
                        CoreError::SafetyBlocked(format!(
                            "Refusing to clean symlink or reparse point: {}",
                            target.path
                        ))
                        .to_string(),
                    ),
                });
                continue;
            }
        }

        let norm_key = normalize_compare_key(path);
        if seen_keys.insert(norm_key.clone()) {
            valid_candidates.push((norm_key, target));
        }
    }

    // Sort shallower paths first so nested children are skipped when their parent is already targeted.
    valid_candidates.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut disjoint: Vec<(String, &DevCacheCleanTarget)> = Vec::with_capacity(valid_candidates.len());
    for (key, target) in valid_candidates {
        let covered_by_parent = disjoint
            .iter()
            .any(|(parent_key, _)| is_nested_under(&key, parent_key));
        if !covered_by_parent {
            disjoint.push((key, target));
        }
    }

    // Delete deeper remaining disjoint paths first for clean deterministic execution.
    disjoint.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

    for (_, target) in disjoint {
        let path = Path::new(target.path.trim());
        let existed = fs::symlink_metadata(path).is_ok();
        match delete_fs_item(path, options.use_recycle_bin, false) {
            Ok(_) => {
                succeeded += 1;
                let item_freed = if existed { target.size_bytes } else { 0 };
                freed_bytes = freed_bytes.saturating_add(item_freed);
                details.push(DevCacheCleanItemResult {
                    item_id: target.id.clone(),
                    path: target.path.clone(),
                    success: true,
                    freed_bytes: item_freed,
                    error: None,
                });
            }
            Err(err) => {
                failed += 1;
                details.push(DevCacheCleanItemResult {
                    item_id: target.id.clone(),
                    path: target.path.clone(),
                    success: false,
                    freed_bytes: 0,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    DevCacheCleanReport {
        succeeded,
        failed,
        freed_bytes,
        details,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_measure_dir_stats_bounded_counts_files_and_skips_symlinks() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("cache_dir");
        let nested = root.join("sub");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(&outside).unwrap();

        fs::write(root.join("a.bin"), vec![1u8; 1024]).unwrap();
        fs::write(nested.join("b.bin"), vec![2u8; 2048]).unwrap();
        fs::write(outside.join("big.bin"), vec![3u8; 100_000]).unwrap();

        #[cfg(unix)]
        {
            let _ = std::os::unix::fs::symlink(&outside, root.join("link_outside"));
        }

        let cancel = AtomicBool::new(false);
        let stats = measure_dir_stats_bounded(&root, 1000, 5000, &cancel);
        assert_eq!(stats.size_bytes, 3072);
        assert_eq!(stats.item_count, 2);
        assert!(stats.latest_mtime_secs.is_some());
        assert!(!stats.truncated);
    }

    #[test]
    fn test_measure_dir_stats_respects_cancel_flag() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("file.bin"), vec![0u8; 512]).unwrap();
        let cancel = AtomicBool::new(true);
        let stats = measure_dir_stats_bounded(dir.path(), 1000, 5000, &cancel);
        assert_eq!(stats.size_bytes, 0);
        assert_eq!(stats.item_count, 0);
    }

    #[test]
    fn test_clean_dev_caches_deduplicates_nested_targets_and_deletes() {
        let dir = tempdir().unwrap();
        let parent = dir.path().join("DerivedData");
        let child = parent.join("MyApp-1234");
        let sibling = dir.path().join("other_cache");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir_all(&sibling).unwrap();
        fs::write(child.join("build.o"), vec![0u8; 4096]).unwrap();
        fs::write(sibling.join("pkg.tgz"), vec![0u8; 2048]).unwrap();

        let targets = vec![
            DevCacheCleanTarget {
                id: "child".to_string(),
                path: child.to_string_lossy().to_string(),
                size_bytes: 4096,
                requires_elevation: false,
            },
            DevCacheCleanTarget {
                id: "parent".to_string(),
                path: parent.to_string_lossy().to_string(),
                size_bytes: 4096,
                requires_elevation: false,
            },
            DevCacheCleanTarget {
                id: "parent-dup".to_string(),
                path: parent.to_string_lossy().to_string(),
                size_bytes: 4096,
                requires_elevation: false,
            },
            DevCacheCleanTarget {
                id: "sibling".to_string(),
                path: sibling.to_string_lossy().to_string(),
                size_bytes: 2048,
                requires_elevation: false,
            },
        ];

        let report = clean_dev_caches(
            &targets,
            &DevCacheCleanOptions {
                use_recycle_bin: false,
            },
        );
        assert_eq!(report.succeeded, 2);
        assert_eq!(report.failed, 0);
        assert_eq!(report.freed_bytes, 6144);
        assert!(!parent.exists());
        assert!(!sibling.exists());
    }

    #[test]
    fn test_clean_dev_caches_rejects_protected_and_sensitive_paths() {
        let dir = tempdir().unwrap();
        let cargo_bin = dir.path().join(".cargo").join("bin");
        let cargo_creds = dir.path().join(".cargo").join("credentials.toml");
        let vscode_user = dir
            .path()
            .join("Application Support")
            .join("Code")
            .join("User");
        let ssh_dir = dir.path().join(".ssh");
        fs::create_dir_all(&cargo_bin).unwrap();
        fs::write(&cargo_creds, b"token = \"secret\"").unwrap();
        fs::create_dir_all(&vscode_user).unwrap();
        fs::create_dir_all(&ssh_dir).unwrap();

        let os_protected = if cfg!(windows) {
            "C:\\Windows\\System32".to_string()
        } else {
            "/System/Library".to_string()
        };

        let targets = vec![
            DevCacheCleanTarget {
                id: "os".to_string(),
                path: os_protected,
                size_bytes: 100,
                requires_elevation: false,
            },
            DevCacheCleanTarget {
                id: "cargo-bin".to_string(),
                path: cargo_bin.to_string_lossy().to_string(),
                size_bytes: 100,
                requires_elevation: false,
            },
            DevCacheCleanTarget {
                id: "cargo-creds".to_string(),
                path: cargo_creds.to_string_lossy().to_string(),
                size_bytes: 100,
                requires_elevation: false,
            },
            DevCacheCleanTarget {
                id: "vscode-user".to_string(),
                path: vscode_user.to_string_lossy().to_string(),
                size_bytes: 100,
                requires_elevation: false,
            },
            DevCacheCleanTarget {
                id: "ssh".to_string(),
                path: ssh_dir.to_string_lossy().to_string(),
                size_bytes: 100,
                requires_elevation: false,
            },
        ];

        let report = clean_dev_caches(
            &targets,
            &DevCacheCleanOptions {
                use_recycle_bin: false,
            },
        );
        assert_eq!(report.succeeded, 0);
        assert_eq!(report.failed, 5);
        assert_eq!(report.freed_bytes, 0);
        assert!(cargo_bin.exists());
        assert!(cargo_creds.exists());
        assert!(vscode_user.exists());
        assert!(ssh_dir.exists());
    }

    #[cfg(unix)]
    #[test]
    fn test_clean_dev_caches_refuses_symlinks() {
        let dir = tempdir().unwrap();
        let real_target = dir.path().join("real_data");
        fs::create_dir_all(&real_target).unwrap();
        fs::write(real_target.join("keep.txt"), b"important").unwrap();
        let link_path = dir.path().join("symlink_cache");
        std::os::unix::fs::symlink(&real_target, &link_path).unwrap();

        let report = clean_dev_caches(
            &[DevCacheCleanTarget {
                id: "sym".to_string(),
                path: link_path.to_string_lossy().to_string(),
                size_bytes: 9,
                requires_elevation: false,
            }],
            &DevCacheCleanOptions {
                use_recycle_bin: false,
            },
        );
        assert_eq!(report.succeeded, 0);
        assert_eq!(report.failed, 1);
        assert!(real_target.join("keep.txt").exists());
    }

    #[test]
    fn test_scan_dev_caches_short_circuits_when_cancelled() {
        let cancel = AtomicBool::new(true);
        let mut phases = Vec::new();
        let res = scan_dev_caches(true, &[], &cancel, |p| phases.push(p.phase));
        assert!(res.cancelled);
        assert!(res.items.is_empty());
        assert_eq!(res.total_bytes, 0);
        assert!(phases.iter().any(|p| p == "cancelled"));
    }
}
