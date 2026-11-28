use crate::dev_cache::{
    format_display_path, is_nested_under, is_path_blocked_for_dev_cache, is_symlink_or_reparse,
    measure_dir_stats_bounded, mtime_secs, mtime_to_days_ago, normalize_compare_key, now_unix_secs,
    path_requires_elevation, stable_path_hash,
};
use crate::models::{
    DevCacheCategory, DevCacheItem, DevCacheSafety, DevCacheScanProgress, DevCacheSource,
};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

pub const MAX_WORKSPACE_DEPTH: usize = 6;
pub const ACTIVE_PROJECT_DAYS: u32 = 7;
pub const STALE_SAFE_DAYS: u32 = 30;

const WORKSPACE_MAX_ENTRIES: usize = 250_000;
const WORKSPACE_BUDGET_MS: u64 = 3_500;
const SRC_MTIME_SAMPLE_LIMIT: usize = 128;

struct EcosystemRule {
    ecosystem: &'static str,
    exact_markers: &'static [&'static str],
    ext_markers: &'static [&'static str],
    artifacts: &'static [&'static str],
}

const ECOSYSTEM_RULES: &[EcosystemRule] = &[
    EcosystemRule {
        ecosystem: "Rust",
        exact_markers: &["cargo.toml"],
        ext_markers: &[],
        artifacts: &["target"],
    },
    EcosystemRule {
        ecosystem: "Node",
        exact_markers: &["package.json"],
        ext_markers: &[],
        artifacts: &[
            "node_modules",
            ".next",
            ".nuxt",
            ".turbo",
            ".svelte-kit",
            ".parcel-cache",
            ".vite",
        ],
    },
    EcosystemRule {
        ecosystem: "Python",
        exact_markers: &["pyproject.toml", "requirements.txt", "setup.py"],
        ext_markers: &[],
        artifacts: &[
            ".venv",
            "venv",
            "__pycache__",
            ".pytest_cache",
            ".mypy_cache",
            ".ruff_cache",
        ],
    },
    EcosystemRule {
        ecosystem: "Swift",
        exact_markers: &["package.swift"],
        ext_markers: &[],
        artifacts: &[".build"],
    },
    EcosystemRule {
        ecosystem: "Gradle",
        exact_markers: &["build.gradle", "build.gradle.kts"],
        ext_markers: &[],
        artifacts: &["build", ".gradle"],
    },
    EcosystemRule {
        ecosystem: "Maven",
        exact_markers: &["pom.xml"],
        ext_markers: &[],
        artifacts: &["target"],
    },
    EcosystemRule {
        ecosystem: "Flutter",
        exact_markers: &["pubspec.yaml"],
        ext_markers: &[],
        artifacts: &["build", ".dart_tool"],
    },
    EcosystemRule {
        ecosystem: "CMake",
        exact_markers: &["cmakelists.txt"],
        ext_markers: &[],
        artifacts: &["build", "cmake-build-debug", "cmake-build-release"],
    },
    EcosystemRule {
        ecosystem: ".NET",
        exact_markers: &[],
        ext_markers: &[".csproj", ".sln"],
        artifacts: &["bin", "obj"],
    },
];

const ALWAYS_SKIP_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".next",
    ".nuxt",
    ".turbo",
    ".svelte-kit",
    ".parcel-cache",
    ".vite",
    ".dart_tool",
    ".gradle",
    ".tox",
    ".nox",
    ".trash",
    "deriveddata",
];

const BUNDLE_SKIP_SUFFIXES: &[&str] = &[
    ".app",
    ".framework",
    ".xcodeproj",
    ".xcworkspace",
    ".bundle",
    ".kext",
    ".plugin",
];

const PROJECT_ACTIVITY_LOCKFILES: &[&str] = &[
    "cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lockb",
    "bun.lock",
    "uv.lock",
    "poetry.lock",
    "package.resolved",
    "pubspec.lock",
    "go.sum",
];

struct CandidateArtifact {
    project_dir: PathBuf,
    project_name: String,
    ecosystem: &'static str,
    artifact_name: String,
    artifact_path: PathBuf,
}

fn expand_user_root(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    #[cfg(not(windows))]
    {
        if trimmed == "~" {
            if let Ok(home) = std::env::var("HOME") {
                if !home.trim().is_empty() {
                    return PathBuf::from(home);
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("~/") {
            if let Ok(home) = std::env::var("HOME") {
                if !home.trim().is_empty() {
                    return PathBuf::from(home).join(rest);
                }
            }
        }
    }
    PathBuf::from(trimmed)
}

/// Validate and deduplicate overlapping workspace roots so nested roots are scanned once.
pub(crate) fn deduplicate_workspace_roots(workspace_roots: &[String]) -> Vec<PathBuf> {
    let mut valid: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for raw in workspace_roots {
        if raw.trim().is_empty() {
            continue;
        }
        let expanded = expand_user_root(raw);
        let Ok(meta) = fs::symlink_metadata(&expanded) else {
            continue;
        };
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            continue;
        }
        if is_path_blocked_for_dev_cache(&expanded) {
            continue;
        }
        let resolved = fs::canonicalize(&expanded).unwrap_or(expanded);
        if is_path_blocked_for_dev_cache(&resolved) {
            continue;
        }
        let key = normalize_compare_key(&resolved);
        if seen.insert(key.clone()) {
            valid.push((key, resolved));
        }
    }

    valid.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut deduped: Vec<(String, PathBuf)> = Vec::with_capacity(valid.len());
    for (key, path) in valid {
        let nested = deduped
            .iter()
            .any(|(parent_key, _)| is_nested_under(&key, parent_key));
        if !nested {
            deduped.push((key, path));
        }
    }

    deduped.into_iter().map(|(_, p)| p).collect()
}

fn rule_matches_files(rule: &EcosystemRule, lower_files: &HashSet<String>) -> bool {
    if rule
        .exact_markers
        .iter()
        .any(|marker| lower_files.contains(*marker))
    {
        return true;
    }
    if !rule.ext_markers.is_empty() {
        return lower_files.iter().any(|name| {
            rule.ext_markers
                .iter()
                .any(|ext| name.ends_with(ext) && name.len() > ext.len())
        });
    }
    false
}

fn is_marker_or_lockfile(lower_name: &str) -> bool {
    if PROJECT_ACTIVITY_LOCKFILES.contains(&lower_name) {
        return true;
    }
    for rule in ECOSYSTEM_RULES {
        if rule.exact_markers.contains(&lower_name) {
            return true;
        }
        if rule
            .ext_markers
            .iter()
            .any(|ext| lower_name.ends_with(ext) && lower_name.len() > ext.len())
        {
            return true;
        }
    }
    false
}

fn should_skip_walk_dir(lower_name: &str) -> bool {
    if ALWAYS_SKIP_DIRS.contains(&lower_name) {
        return true;
    }
    BUNDLE_SKIP_SUFFIXES
        .iter()
        .any(|suffix| lower_name.ends_with(suffix))
}

/// Compute true project activity timestamp (in Unix seconds) from marker files,
/// `.git/HEAD`, `.git/index`, and immediate `src/` source files, strictly ignoring
/// build artifact directory mtimes and the project root inode mtime.
fn compute_project_activity_mtime_secs(project_dir: &Path) -> Option<u64> {
    let mut latest: Option<u64> = None;
    let mut update_max = |ts: Option<u64>| {
        if let Some(t) = ts {
            latest = Some(match latest {
                Some(prev) => prev.max(t),
                None => t,
            });
        }
    };

    // 1. Marker files & lockfiles directly in project_dir.
    if let Ok(entries) = fs::read_dir(project_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !is_marker_or_lockfile(&name) {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if !is_symlink_or_reparse(&meta) && meta.is_file() {
                    update_max(mtime_secs(&meta));
                }
            }
        }
    }

    // 2. Git activity indicators (.git/HEAD and .git/index).
    for git_leaf in ["HEAD", "index"] {
        let p = project_dir.join(".git").join(git_leaf);
        if let Ok(meta) = fs::symlink_metadata(&p) {
            if !is_symlink_or_reparse(&meta) && meta.is_file() {
                update_max(mtime_secs(&meta));
            }
        }
    }

    // 3. Immediate src/ source files (bounded depth <= 2) or src/ dir mtime if empty.
    let src_dir = project_dir.join("src");
    if let Ok(src_meta) = fs::symlink_metadata(&src_dir) {
        if !is_symlink_or_reparse(&src_meta) && src_meta.is_dir() {
            let mut sampled_files = 0usize;
            let mut stack: Vec<(PathBuf, usize)> = vec![(src_dir, 0)];
            while let Some((dir, depth)) = stack.pop() {
                if sampled_files >= SRC_MTIME_SAMPLE_LIMIT {
                    break;
                }
                let Ok(read_dir) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in read_dir.flatten() {
                    if sampled_files >= SRC_MTIME_SAMPLE_LIMIT {
                        break;
                    }
                    let Ok(meta) = entry.metadata() else {
                        continue;
                    };
                    if is_symlink_or_reparse(&meta) {
                        continue;
                    }
                    if meta.is_file() {
                        update_max(mtime_secs(&meta));
                        sampled_files += 1;
                    } else if meta.is_dir() && depth < 1 {
                        stack.push((entry.path(), depth + 1));
                    }
                }
            }
            if sampled_files == 0 {
                update_max(mtime_secs(&src_meta));
            }
        }
    }

    latest
}

fn discover_candidates_in_root(
    root: &Path,
    cancel_flag: &AtomicBool,
) -> Vec<CandidateArtifact> {
    let mut candidates = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        if cancel_flag.load(Ordering::Relaxed) {
            break;
        }
        if depth > MAX_WORKSPACE_DEPTH || is_path_blocked_for_dev_cache(&dir) {
            continue;
        }

        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };

        let mut lower_files: HashSet<String> = HashSet::new();
        let mut subdirs: Vec<(String, String, PathBuf)> = Vec::new();

        for entry in read_dir.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if is_symlink_or_reparse(&meta) {
                continue;
            }
            let raw_name = entry.file_name().to_string_lossy().to_string();
            let lower_name = raw_name.to_ascii_lowercase();
            if meta.is_file() {
                lower_files.insert(lower_name);
            } else if meta.is_dir() {
                subdirs.push((raw_name, lower_name, entry.path()));
            }
        }

        let mut matched_artifact_dirs: HashSet<String> = HashSet::new();
        let project_name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("workspace")
            .to_string();

        for rule in ECOSYSTEM_RULES {
            if !rule_matches_files(rule, &lower_files) {
                continue;
            }
            for &artifact_name in rule.artifacts {
                let artifact_lower = artifact_name.to_ascii_lowercase();
                if matched_artifact_dirs.contains(&artifact_lower) {
                    continue;
                }
                if let Some((actual_name, _, artifact_path)) = subdirs
                    .iter()
                    .find(|(_, lower, _)| *lower == artifact_lower)
                {
                    if !is_path_blocked_for_dev_cache(artifact_path) {
                        matched_artifact_dirs.insert(artifact_lower);
                        candidates.push(CandidateArtifact {
                            project_dir: dir.clone(),
                            project_name: project_name.clone(),
                            ecosystem: rule.ecosystem,
                            artifact_name: actual_name.clone(),
                            artifact_path: artifact_path.clone(),
                        });
                    }
                }
            }
        }

        if depth < MAX_WORKSPACE_DEPTH {
            for (_, lower_name, sub_path) in subdirs {
                if matched_artifact_dirs.contains(&lower_name) {
                    continue;
                }
                if should_skip_walk_dir(&lower_name) {
                    continue;
                }
                stack.push((sub_path, depth + 1));
            }
        }
    }

    candidates
}

pub(crate) fn scan_workspace_artifacts_internal<F>(
    workspace_roots: &[String],
    cancel_flag: &AtomicBool,
    scanned_count: &AtomicUsize,
    total_reclaimable_bytes: &AtomicU64,
    progress_cb: &Mutex<F>,
) -> Vec<DevCacheItem>
where
    F: FnMut(DevCacheScanProgress) + Send,
{
    if cancel_flag.load(Ordering::Relaxed) || workspace_roots.is_empty() {
        return Vec::new();
    }

    let roots = deduplicate_workspace_roots(workspace_roots);
    if roots.is_empty() {
        return Vec::new();
    }

    let raw_candidates: Vec<CandidateArtifact> = roots
        .par_iter()
        .flat_map(|root| discover_candidates_in_root(root, cancel_flag))
        .collect();

    if cancel_flag.load(Ordering::Relaxed) || raw_candidates.is_empty() {
        return Vec::new();
    }

    // Deduplicate discovered artifacts by normalized path.
    let mut seen_artifacts: HashSet<String> = HashSet::new();
    let mut candidates: Vec<CandidateArtifact> = Vec::with_capacity(raw_candidates.len());
    for cand in raw_candidates {
        let key = normalize_compare_key(&cand.artifact_path);
        if seen_artifacts.insert(key) {
            candidates.push(cand);
        }
    }

    let now_secs = now_unix_secs();

    // Compute true project activity age once per unique project directory.
    let mut unique_project_dirs: Vec<PathBuf> = Vec::new();
    let mut seen_projects: HashSet<String> = HashSet::new();
    for cand in &candidates {
        let key = normalize_compare_key(&cand.project_dir);
        if seen_projects.insert(key) {
            unique_project_dirs.push(cand.project_dir.clone());
        }
    }

    let project_days_map: HashMap<String, Option<u32>> = unique_project_dirs
        .par_iter()
        .map(|pdir| {
            let key = normalize_compare_key(pdir);
            let mtime = compute_project_activity_mtime_secs(pdir);
            let days = mtime_to_days_ago(mtime, now_secs);
            (key, days)
        })
        .collect();

    let mut items: Vec<DevCacheItem> = candidates
        .par_iter()
        .filter_map(|cand| {
            if cancel_flag.load(Ordering::Relaxed) {
                return None;
            }
            let display_name = format!("{} / {}", cand.project_name, cand.artifact_name);
            if let Ok(mut cb) = progress_cb.lock() {
                cb(DevCacheScanProgress {
                    phase: "workspace".to_string(),
                    scanned_count: scanned_count.load(Ordering::Relaxed),
                    total_reclaimable_bytes: total_reclaimable_bytes.load(Ordering::Relaxed),
                    current_label: display_name.clone(),
                });
            }

            let stats = measure_dir_stats_bounded(
                &cand.artifact_path,
                WORKSPACE_MAX_ENTRIES,
                WORKSPACE_BUDGET_MS,
                cancel_flag,
            );
            if stats.size_bytes == 0 {
                return None;
            }

            let proj_key = normalize_compare_key(&cand.project_dir);
            let last_modified_days = project_days_map.get(&proj_key).copied().flatten();
            let is_active_project = last_modified_days
                .map(|d| d < ACTIVE_PROJECT_DAYS)
                .unwrap_or(false);

            let safety = if is_active_project {
                DevCacheSafety::Review
            } else if last_modified_days.is_some_and(|d| d >= STALE_SAFE_DAYS) {
                DevCacheSafety::Safe
            } else {
                DevCacheSafety::Review
            };

            let description_code = if is_active_project {
                "workspace_active_artifact"
            } else {
                "workspace_artifact"
            };

            let artifact_key = normalize_compare_key(&cand.artifact_path);
            let id = format!("ws:{:016x}", stable_path_hash(&artifact_key));

            let next_count = scanned_count.fetch_add(1, Ordering::Relaxed) + 1;
            let next_bytes =
                total_reclaimable_bytes.fetch_add(stats.size_bytes, Ordering::Relaxed)
                    + stats.size_bytes;

            if let Ok(mut cb) = progress_cb.lock() {
                cb(DevCacheScanProgress {
                    phase: "workspace".to_string(),
                    scanned_count: next_count,
                    total_reclaimable_bytes: next_bytes,
                    current_label: display_name.clone(),
                });
            }

            Some(DevCacheItem {
                id,
                name: display_name,
                ecosystem: cand.ecosystem.to_string(),
                category: DevCacheCategory::WorkspaceArtifacts,
                source: DevCacheSource::Workspace,
                safety,
                path: format_display_path(&cand.artifact_path),
                project_root: Some(format_display_path(&cand.project_dir)),
                project_name: Some(cand.project_name.clone()),
                artifact_kind: Some(cand.artifact_name.clone()),
                size_bytes: stats.size_bytes,
                item_count: stats.item_count,
                last_modified_days,
                is_active_project,
                description_code: description_code.to_string(),
                advisory_command: None,
                children: Vec::new(),
                selected_by_default: false,
                requires_elevation: path_requires_elevation(&cand.artifact_path),
            })
        })
        .collect();

    items.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes).then_with(|| a.name.cmp(&b.name)));
    items
}

/// Scan user-configured workspace roots in parallel for project build artifacts.
pub fn scan_workspace_artifacts<F>(
    workspace_roots: &[String],
    cancel_flag: &AtomicBool,
    on_progress: F,
) -> Vec<DevCacheItem>
where
    F: FnMut(DevCacheScanProgress) + Send,
{
    let progress_cb = Mutex::new(on_progress);
    let scanned_count = AtomicUsize::new(0);
    let total_reclaimable_bytes = AtomicU64::new(0);
    scan_workspace_artifacts_internal(
        workspace_roots,
        cancel_flag,
        &scanned_count,
        &total_reclaimable_bytes,
        &progress_cb,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};
    use tempfile::tempdir;

    fn write_bytes(path: &Path, len: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, vec![0x61u8; len]).unwrap();
    }

    fn backdate_file_days(path: &Path, days: u64) {
        let target = SystemTime::now() - Duration::from_secs(days * 86_400);
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(target).unwrap();
    }

    #[test]
    fn test_workspace_detects_supported_ecosystems_and_skips_nested_artifacts() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        // Rust
        write_bytes(&root.join("rust-app/Cargo.toml"), 64);
        write_bytes(&root.join("rust-app/target/debug/app.o"), 4096);
        // Nested package.json inside target must NOT be scanned.
        write_bytes(&root.join("rust-app/target/nested/package.json"), 16);
        write_bytes(
            &root.join("rust-app/target/nested/node_modules/pkg/index.js"),
            1024,
        );

        // Node
        write_bytes(&root.join("web-app/package.json"), 64);
        write_bytes(&root.join("web-app/node_modules/react/index.js"), 3000);
        write_bytes(&root.join("web-app/.next/cache/chunk.js"), 1500);
        // Nested package inside node_modules must NOT be scanned.
        write_bytes(&root.join("web-app/node_modules/sub/package.json"), 32);
        write_bytes(
            &root.join("web-app/node_modules/sub/node_modules/x/a.js"),
            512,
        );

        // Python
        write_bytes(&root.join("py-tool/pyproject.toml"), 64);
        write_bytes(&root.join("py-tool/.venv/lib/site.py"), 2500);
        write_bytes(&root.join("py-tool/.pytest_cache/v/cache"), 500);

        // Swift
        write_bytes(&root.join("swift-pkg/Package.swift"), 64);
        write_bytes(&root.join("swift-pkg/.build/debug/pkg.o"), 1800);

        // Gradle
        write_bytes(&root.join("android-app/build.gradle.kts"), 64);
        write_bytes(&root.join("android-app/build/out.apk"), 2200);

        // Maven
        write_bytes(&root.join("java-svc/pom.xml"), 64);
        write_bytes(&root.join("java-svc/target/svc.jar"), 1700);

        // Flutter
        write_bytes(&root.join("flutter-app/pubspec.yaml"), 64);
        write_bytes(&root.join("flutter-app/.dart_tool/package_config.json"), 900);

        // CMake
        write_bytes(&root.join("cpp-lib/CMakeLists.txt"), 64);
        write_bytes(&root.join("cpp-lib/cmake-build-debug/lib.a"), 1600);

        // .NET
        write_bytes(&root.join("dotnet-api/Api.csproj"), 64);
        write_bytes(&root.join("dotnet-api/obj/Debug/Api.dll"), 1100);

        let cancel = AtomicBool::new(false);
        let mut progress_count = 0usize;
        let items = scan_workspace_artifacts(
            &[root.to_string_lossy().to_string()],
            &cancel,
            |p| {
                assert_eq!(p.phase, "workspace");
                progress_count += 1;
            },
        );

        assert!(progress_count > 0);
        assert_eq!(items.len(), 11);

        let find = |proj: &str, art: &str| {
            items
                .iter()
                .find(|i| i.project_name.as_deref() == Some(proj) && i.artifact_kind.as_deref() == Some(art))
        };

        assert_eq!(find("rust-app", "target").unwrap().ecosystem, "Rust");
        assert_eq!(find("web-app", "node_modules").unwrap().ecosystem, "Node");
        assert_eq!(find("web-app", ".next").unwrap().ecosystem, "Node");
        assert_eq!(find("py-tool", ".venv").unwrap().ecosystem, "Python");
        assert_eq!(find("py-tool", ".pytest_cache").unwrap().ecosystem, "Python");
        assert_eq!(find("swift-pkg", ".build").unwrap().ecosystem, "Swift");
        assert_eq!(find("android-app", "build").unwrap().ecosystem, "Gradle");
        assert_eq!(find("java-svc", "target").unwrap().ecosystem, "Maven");
        assert_eq!(find("flutter-app", ".dart_tool").unwrap().ecosystem, "Flutter");
        assert_eq!(
            find("cpp-lib", "cmake-build-debug").unwrap().ecosystem,
            "CMake"
        );
        assert_eq!(find("dotnet-api", "obj").unwrap().ecosystem, ".NET");

        // Workspace artifacts are never auto-selected by default.
        assert!(items.iter().all(|i| !i.selected_by_default));
    }

    #[test]
    fn test_workspace_activity_age_ignores_artifact_mtime_and_grades_safety() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        // Stale project: Cargo.toml and src/main.rs modified 60 days ago,
        // while target/ has freshly written files today.
        let stale_proj = root.join("stale-rust");
        let stale_toml = stale_proj.join("Cargo.toml");
        let stale_src = stale_proj.join("src/main.rs");
        write_bytes(&stale_toml, 64);
        write_bytes(&stale_src, 128);
        backdate_file_days(&stale_toml, 60);
        backdate_file_days(&stale_src, 60);
        write_bytes(&stale_proj.join("target/debug/fresh_artifact.o"), 4096);

        // Mid-age project (15 days old): not active (<7d) and not stale (>=30d) -> Review.
        let mid_proj = root.join("mid-node");
        let mid_pkg = mid_proj.join("package.json");
        write_bytes(&mid_pkg, 64);
        backdate_file_days(&mid_pkg, 15);
        write_bytes(&mid_proj.join("node_modules/pkg/a.js"), 2048);

        // Active project: Cargo.toml old, but src/main.rs edited today -> Active + Review.
        let active_proj = root.join("active-rust");
        let active_toml = active_proj.join("Cargo.toml");
        let active_src = active_proj.join("src/main.rs");
        write_bytes(&active_toml, 64);
        backdate_file_days(&active_toml, 90);
        write_bytes(&active_src, 128);
        write_bytes(&active_proj.join("target/debug/bin.o"), 3072);

        let cancel = AtomicBool::new(false);
        let items = scan_workspace_artifacts(&[root.to_string_lossy().to_string()], &cancel, |_| {});

        let stale = items
            .iter()
            .find(|i| i.project_name.as_deref() == Some("stale-rust"))
            .expect("stale project");
        assert!(!stale.is_active_project);
        assert!(stale.last_modified_days.unwrap_or(0) >= 59);
        assert_eq!(stale.safety, DevCacheSafety::Safe);
        assert_eq!(stale.description_code, "workspace_artifact");
        assert!(!stale.selected_by_default);

        let mid = items
            .iter()
            .find(|i| i.project_name.as_deref() == Some("mid-node"))
            .expect("mid project");
        assert!(!mid.is_active_project);
        assert!((14..=16).contains(&mid.last_modified_days.unwrap_or(0)));
        assert_eq!(mid.safety, DevCacheSafety::Review);
        assert_eq!(mid.description_code, "workspace_artifact");
        assert!(!mid.selected_by_default);

        let active = items
            .iter()
            .find(|i| i.project_name.as_deref() == Some("active-rust"))
            .expect("active project");
        assert!(active.is_active_project);
        assert_eq!(active.last_modified_days, Some(0));
        assert_eq!(active.safety, DevCacheSafety::Review);
        assert_eq!(active.description_code, "workspace_active_artifact");
        assert!(!active.selected_by_default);
    }

    #[test]
    fn test_workspace_deduplicates_roots_respects_depth_and_skips_protected_and_symlinks() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("dev");
        let nested_proj = root.join("org/repo");
        write_bytes(&nested_proj.join("Cargo.toml"), 32);
        write_bytes(&nested_proj.join("target/out.o"), 2048);

        // Project at depth 7 (> MAX_WORKSPACE_DEPTH = 6) must not be scanned.
        let too_deep = root.join("d1/d2/d3/d4/d5/d6/d7");
        write_bytes(&too_deep.join("Cargo.toml"), 32);
        write_bytes(&too_deep.join("target/deep.o"), 2048);

        // Symlinked artifact directory must be skipped.
        let symlink_proj = root.join("sym-proj");
        let outside_target = dir.path().join("outside_target");
        write_bytes(&symlink_proj.join("Cargo.toml"), 32);
        write_bytes(&outside_target.join("real.o"), 4096);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside_target, symlink_proj.join("target")).unwrap();
        }

        let protected_root = if cfg!(windows) {
            "C:\\Windows".to_string()
        } else {
            "/System".to_string()
        };

        let roots = vec![
            root.to_string_lossy().to_string(),
            nested_proj.to_string_lossy().to_string(),
            protected_root,
        ];

        let cancel = AtomicBool::new(false);
        let items = scan_workspace_artifacts(&roots, &cancel, |_| {});

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].project_name.as_deref(), Some("repo"));
    }

    #[test]
    fn test_workspace_honors_cancel_flag() {
        let dir = tempdir().unwrap();
        write_bytes(&dir.path().join("app/Cargo.toml"), 32);
        write_bytes(&dir.path().join("app/target/a.o"), 1024);

        let cancel = AtomicBool::new(true);
        let items =
            scan_workspace_artifacts(&[dir.path().to_string_lossy().to_string()], &cancel, |_| {});
        assert!(items.is_empty());
    }
}
