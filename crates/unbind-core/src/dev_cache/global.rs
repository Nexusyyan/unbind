use crate::dev_cache::{
    format_display_path, is_path_blocked_for_dev_cache, is_symlink_or_reparse,
    measure_dir_stats_bounded, mtime_to_days_ago, normalize_compare_key, now_unix_secs,
    path_requires_elevation, stable_path_hash, DEFAULT_DIR_BUDGET_MS, DEFAULT_MAX_DIR_ENTRIES,
};
use crate::models::{
    DevCacheCategory, DevCacheChild, DevCacheItem, DevCacheSafety, DevCacheScanProgress,
    DevCacheSource,
};
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

const CHILD_MAX_ENTRIES: usize = 120_000;
const CHILD_BUDGET_MS: u64 = 2_000;

/// Environment variables and base user directories used to resolve global developer caches.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub(crate) struct EnvContext {
    pub home: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub app_data: Option<PathBuf>,
    pub cargo_home: Option<PathBuf>,
    pub gopath: Option<PathBuf>,
    pub gomodcache: Option<PathBuf>,
    pub gocache: Option<PathBuf>,
    pub npm_config_cache: Option<PathBuf>,
    pub pnpm_home: Option<PathBuf>,
    pub yarn_cache_folder: Option<PathBuf>,
    pub bun_install_cache_dir: Option<PathBuf>,
    pub uv_cache_dir: Option<PathBuf>,
    pub pip_cache_dir: Option<PathBuf>,
    pub poetry_cache_dir: Option<PathBuf>,
    pub gradle_user_home: Option<PathBuf>,
    pub nuget_packages: Option<PathBuf>,
    pub homebrew_cache: Option<PathBuf>,
    pub playwright_browsers_path: Option<PathBuf>,
    pub hf_hub_cache: Option<PathBuf>,
    pub hf_home: Option<PathBuf>,
    pub ollama_models: Option<PathBuf>,
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

impl EnvContext {
    pub fn from_process() -> Self {
        let home = env_path("HOME").or_else(|| env_path("USERPROFILE"));
        Self {
            home,
            local_app_data: env_path("LOCALAPPDATA"),
            app_data: env_path("APPDATA"),
            cargo_home: env_path("CARGO_HOME"),
            gopath: env_path("GOPATH"),
            gomodcache: env_path("GOMODCACHE"),
            gocache: env_path("GOCACHE"),
            npm_config_cache: env_path("NPM_CONFIG_CACHE"),
            pnpm_home: env_path("PNPM_HOME"),
            yarn_cache_folder: env_path("YARN_CACHE_FOLDER"),
            bun_install_cache_dir: env_path("BUN_INSTALL_CACHE_DIR"),
            uv_cache_dir: env_path("UV_CACHE_DIR"),
            pip_cache_dir: env_path("PIP_CACHE_DIR"),
            poetry_cache_dir: env_path("POETRY_CACHE_DIR"),
            gradle_user_home: env_path("GRADLE_USER_HOME"),
            nuget_packages: env_path("NUGET_PACKAGES"),
            homebrew_cache: env_path("HOMEBREW_CACHE"),
            playwright_browsers_path: env_path("PLAYWRIGHT_BROWSERS_PATH"),
            hf_hub_cache: env_path("HF_HUB_CACHE"),
            hf_home: env_path("HF_HOME"),
            ollama_models: env_path("OLLAMA_MODELS"),
        }
    }

    fn home_join(&self, parts: &[&str]) -> Option<PathBuf> {
        let mut p = self.home.clone()?;
        for part in parts {
            p.push(part);
        }
        Some(p)
    }

    #[allow(dead_code)]
    fn local_app_data_join(&self, parts: &[&str]) -> Option<PathBuf> {
        let mut p = self
            .local_app_data
            .clone()
            .or_else(|| self.home_join(&["AppData", "Local"]))?;
        for part in parts {
            p.push(part);
        }
        Some(p)
    }

    #[allow(dead_code)]
    fn app_data_join(&self, parts: &[&str]) -> Option<PathBuf> {
        let mut p = self
            .app_data
            .clone()
            .or_else(|| self.home_join(&["AppData", "Roaming"]))?;
        for part in parts {
            p.push(part);
        }
        Some(p)
    }
}

#[derive(Debug, Clone, Copy)]
enum ExpandMode {
    /// Measure directory directly without exposing expandable children.
    None,
    /// Expose immediate non-hidden subdirectories as selectable children.
    AllSubdirs,
    /// Expose immediate subdirectories except lowercase-excluded names.
    SubdirsExcluding(&'static [&'static str]),
    /// Expose ONLY immediate subdirectories whose lowercase name starts with the prefix.
    /// Never falls back to deleting the parent directory.
    SubdirsWithPrefix(&'static str),
    /// Expose ONLY explicitly allowlisted subdirectory names inside a sensitive container.
    /// Never falls back to deleting the parent directory.
    AllowlistedSubdirs(&'static [&'static str]),
}

struct GlobalCacheSpec {
    id: &'static str,
    name: &'static str,
    ecosystem: &'static str,
    category: DevCacheCategory,
    safety: DevCacheSafety,
    description_code: &'static str,
    advisory_command: Option<&'static str>,
    expand: ExpandMode,
    path: PathBuf,
}

fn first_existing(candidates: Vec<Option<PathBuf>>) -> Option<PathBuf> {
    let mut fallback: Option<PathBuf> = None;
    for cand in candidates.into_iter().flatten() {
        if fallback.is_none() {
            fallback = Some(cand.clone());
        }
        if fs::symlink_metadata(&cand).is_ok() {
            return Some(cand);
        }
    }
    fallback
}

fn build_global_catalog(env: &EnvContext) -> Vec<GlobalCacheSpec> {
    let mut specs = Vec::new();

    let mut push_if = |opt_path: Option<PathBuf>,
                       id: &'static str,
                       name: &'static str,
                       ecosystem: &'static str,
                       category: DevCacheCategory,
                       safety: DevCacheSafety,
                       description_code: &'static str,
                       advisory_command: Option<&'static str>,
                       expand: ExpandMode| {
        if let Some(path) = opt_path {
            specs.push(GlobalCacheSpec {
                id,
                name,
                ecosystem,
                category,
                safety,
                description_code,
                advisory_command,
                expand,
                path,
            });
        }
    };

    // --- 1. Apple & Xcode (macOS) ---
    #[cfg(target_os = "macos")]
    {
        push_if(
            env.home_join(&["Library", "Developer", "Xcode", "DerivedData"]),
            "global:xcode-derived-data",
            "Xcode DerivedData",
            "Xcode",
            DevCacheCategory::AppleXcode,
            DevCacheSafety::Safe,
            "xcode_derived_data",
            None,
            ExpandMode::AllSubdirs,
        );
        push_if(
            env.home_join(&["Library", "Developer", "Xcode", "Archives"]),
            "global:xcode-archives",
            "Xcode Archives",
            "Xcode",
            DevCacheCategory::AppleXcode,
            DevCacheSafety::Review,
            "xcode_archives",
            None,
            ExpandMode::AllSubdirs,
        );
        push_if(
            env.home_join(&["Library", "Developer", "Xcode", "iOS DeviceSupport"]),
            "global:xcode-ios-device-support",
            "Xcode iOS DeviceSupport",
            "Xcode",
            DevCacheCategory::AppleXcode,
            DevCacheSafety::Review,
            "xcode_device_support",
            None,
            ExpandMode::AllSubdirs,
        );
        push_if(
            env.home_join(&["Library", "Developer", "Xcode", "watchOS DeviceSupport"]),
            "global:xcode-watchos-device-support",
            "Xcode watchOS DeviceSupport",
            "Xcode",
            DevCacheCategory::AppleXcode,
            DevCacheSafety::Review,
            "xcode_device_support",
            None,
            ExpandMode::AllSubdirs,
        );
        push_if(
            env.home_join(&["Library", "Developer", "CoreSimulator", "Caches"]),
            "global:core-simulator-caches",
            "CoreSimulator Caches",
            "Xcode",
            DevCacheCategory::AppleXcode,
            DevCacheSafety::Safe,
            "core_simulator_caches",
            None,
            ExpandMode::None,
        );
        push_if(
            env.home_join(&["Library", "Caches", "com.apple.dt.Xcode"]),
            "global:xcode-cache",
            "Xcode App Cache",
            "Xcode",
            DevCacheCategory::AppleXcode,
            DevCacheSafety::Safe,
            "xcode_cache",
            None,
            ExpandMode::None,
        );
        push_if(
            env.home_join(&["Library", "Caches", "CocoaPods"]),
            "global:cocoapods-cache",
            "CocoaPods Cache",
            "CocoaPods",
            DevCacheCategory::AppleXcode,
            DevCacheSafety::Safe,
            "cocoapods_cache",
            None,
            ExpandMode::None,
        );
        push_if(
            env.home_join(&["Library", "Caches", "org.swift.swiftpm"]),
            "global:swiftpm-cache",
            "Swift Package Manager Cache",
            "Swift",
            DevCacheCategory::AppleXcode,
            DevCacheSafety::Safe,
            "swiftpm_cache",
            None,
            ExpandMode::None,
        );
    }

    // --- 2. Package Managers ---
    #[cfg(target_os = "macos")]
    {
        let brew_cache = env
            .homebrew_cache
            .clone()
            .or_else(|| env.home_join(&["Library", "Caches", "Homebrew"]));
        push_if(
            brew_cache,
            "global:homebrew-cache",
            "Homebrew Downloads Cache",
            "Homebrew",
            DevCacheCategory::PackageManagers,
            DevCacheSafety::Safe,
            "homebrew_cache",
            None,
            ExpandMode::None,
        );
    }

    let cargo_home = env
        .cargo_home
        .clone()
        .or_else(|| env.home_join(&[".cargo"]));
    if let Some(ref ch) = cargo_home {
        push_if(
            Some(ch.join("registry").join("cache")),
            "global:cargo-registry-cache",
            "Cargo Registry Cache",
            "Rust",
            DevCacheCategory::PackageManagers,
            DevCacheSafety::Safe,
            "cargo_registry_cache",
            None,
            ExpandMode::None,
        );
        push_if(
            Some(ch.join("registry").join("src")),
            "global:cargo-registry-src",
            "Cargo Extracted Crate Sources",
            "Rust",
            DevCacheCategory::PackageManagers,
            DevCacheSafety::Safe,
            "cargo_registry_src",
            None,
            ExpandMode::None,
        );
        push_if(
            Some(ch.join("git").join("checkouts")),
            "global:cargo-git-checkouts",
            "Cargo Git Checkouts",
            "Rust",
            DevCacheCategory::PackageManagers,
            DevCacheSafety::Safe,
            "cargo_git_checkouts",
            None,
            ExpandMode::None,
        );
    }

    let npm_cache = if let Some(ref configured) = env.npm_config_cache {
        let cacache = configured.join("_cacache");
        if fs::symlink_metadata(&cacache).is_ok() {
            Some(cacache)
        } else {
            Some(configured.clone())
        }
    } else {
        #[cfg(windows)]
        {
            first_existing(vec![
                env.local_app_data_join(&["npm-cache"]),
                env.app_data_join(&["npm-cache"]),
                env.home_join(&[".npm", "_cacache"]),
            ])
        }
        #[cfg(not(windows))]
        {
            env.home_join(&[".npm", "_cacache"])
        }
    };
    push_if(
        npm_cache,
        "global:npm-cache",
        "npm Package Cache",
        "Node",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Safe,
        "npm_cache",
        None,
        ExpandMode::None,
    );

    let pnpm_store = {
        let env_store = env.pnpm_home.as_ref().map(|p| p.join("store"));
        #[cfg(target_os = "macos")]
        {
            first_existing(vec![
                env_store,
                env.home_join(&["Library", "pnpm", "store"]),
                env.home_join(&[".local", "share", "pnpm", "store"]),
            ])
        }
        #[cfg(windows)]
        {
            first_existing(vec![
                env_store,
                env.local_app_data_join(&["pnpm", "store"]),
            ])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            first_existing(vec![
                env_store,
                env.home_join(&[".local", "share", "pnpm", "store"]),
            ])
        }
    };
    push_if(
        pnpm_store,
        "global:pnpm-store",
        "pnpm Content Store",
        "Node",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Review,
        "pnpm_store",
        None,
        ExpandMode::None,
    );

    let yarn_cache = env.yarn_cache_folder.clone().or_else(|| {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Caches", "Yarn"])
        }
        #[cfg(windows)]
        {
            env.local_app_data_join(&["Yarn", "Cache"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".cache", "yarn"])
        }
    });
    push_if(
        yarn_cache,
        "global:yarn-cache",
        "Yarn Cache",
        "Node",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Safe,
        "yarn_cache",
        None,
        ExpandMode::None,
    );

    let bun_cache = env
        .bun_install_cache_dir
        .clone()
        .or_else(|| env.home_join(&[".bun", "install", "cache"]));
    push_if(
        bun_cache,
        "global:bun-cache",
        "Bun Install Cache",
        "Bun",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Safe,
        "bun_cache",
        None,
        ExpandMode::None,
    );

    let uv_cache = env.uv_cache_dir.clone().or_else(|| {
        #[cfg(windows)]
        {
            env.local_app_data_join(&["uv", "cache"])
        }
        #[cfg(not(windows))]
        {
            env.home_join(&[".cache", "uv"])
        }
    });
    push_if(
        uv_cache,
        "global:uv-cache",
        "uv Python Package Cache",
        "Python",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Safe,
        "uv_cache",
        None,
        ExpandMode::None,
    );

    let pip_cache = env.pip_cache_dir.clone().or_else(|| {
        #[cfg(target_os = "macos")]
        {
            first_existing(vec![
                env.home_join(&["Library", "Caches", "pip"]),
                env.home_join(&[".cache", "pip"]),
            ])
        }
        #[cfg(windows)]
        {
            env.local_app_data_join(&["pip", "Cache"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".cache", "pip"])
        }
    });
    push_if(
        pip_cache,
        "global:pip-cache",
        "pip Package Cache",
        "Python",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Safe,
        "pip_cache",
        None,
        ExpandMode::None,
    );

    let poetry_cache = env.poetry_cache_dir.clone().or_else(|| {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Caches", "pypoetry", "cache"])
        }
        #[cfg(windows)]
        {
            env.local_app_data_join(&["pypoetry", "Cache"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".cache", "pypoetry"])
        }
    });
    push_if(
        poetry_cache,
        "global:poetry-cache",
        "Poetry Cache",
        "Python",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Safe,
        "poetry_cache",
        None,
        ExpandMode::None,
    );

    let go_build_cache = env.gocache.clone().or_else(|| {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Caches", "go-build"])
        }
        #[cfg(windows)]
        {
            env.local_app_data_join(&["go-build"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".cache", "go-build"])
        }
    });
    push_if(
        go_build_cache,
        "global:go-build-cache",
        "Go Build Cache",
        "Go",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Safe,
        "go_build_cache",
        None,
        ExpandMode::None,
    );

    let go_mod_cache = env
        .gomodcache
        .as_ref()
        .map(|p| p.join("cache"))
        .or_else(|| env.gopath.as_ref().map(|p| p.join("pkg").join("mod").join("cache")))
        .or_else(|| env.home_join(&["go", "pkg", "mod", "cache"]));
    push_if(
        go_mod_cache,
        "global:go-mod-cache",
        "Go Module Download Cache",
        "Go",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Safe,
        "go_mod_cache",
        None,
        ExpandMode::None,
    );

    let gradle_caches = env
        .gradle_user_home
        .as_ref()
        .map(|p| p.join("caches"))
        .or_else(|| env.home_join(&[".gradle", "caches"]));
    push_if(
        gradle_caches,
        "global:gradle-caches",
        "Gradle Caches",
        "Gradle",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Review,
        "gradle_caches",
        None,
        ExpandMode::None,
    );

    push_if(
        env.home_join(&[".m2", "repository"]),
        "global:maven-repository",
        "Maven Local Repository",
        "Maven",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Review,
        "maven_repository",
        None,
        ExpandMode::None,
    );

    let nuget_packages = env
        .nuget_packages
        .clone()
        .or_else(|| env.home_join(&[".nuget", "packages"]));
    push_if(
        nuget_packages,
        "global:nuget-packages",
        "NuGet Package Cache",
        ".NET",
        DevCacheCategory::PackageManagers,
        DevCacheSafety::Review,
        "nuget_packages",
        None,
        ExpandMode::None,
    );

    // --- 3. IDEs & Editors ---
    let jetbrains_root = {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Caches", "JetBrains"])
        }
        #[cfg(windows)]
        {
            env.local_app_data_join(&["JetBrains"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".cache", "JetBrains"])
        }
    };
    push_if(
        jetbrains_root,
        "global:jetbrains-caches",
        "JetBrains IDE Caches",
        "JetBrains",
        DevCacheCategory::IdeAndEditors,
        DevCacheSafety::Safe,
        "jetbrains_caches",
        None,
        ExpandMode::SubdirsExcluding(&["toolbox", "consentoptions", "bl", "crl"]),
    );

    let google_caches_root = {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Caches", "Google"])
        }
        #[cfg(windows)]
        {
            env.local_app_data_join(&["Google"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".cache", "Google"])
        }
    };
    push_if(
        google_caches_root,
        "global:android-studio-caches",
        "Android Studio Caches",
        "Android Studio",
        DevCacheCategory::IdeAndEditors,
        DevCacheSafety::Safe,
        "android_studio_caches",
        None,
        ExpandMode::SubdirsWithPrefix("androidstudio"),
    );

    let vscode_root = {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Application Support", "Code"])
        }
        #[cfg(windows)]
        {
            env.app_data_join(&["Code"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".config", "Code"])
        }
    };
    push_if(
        vscode_root,
        "global:vscode-cache",
        "VS Code Cache",
        "VS Code",
        DevCacheCategory::IdeAndEditors,
        DevCacheSafety::Safe,
        "vscode_cache",
        None,
        ExpandMode::AllowlistedSubdirs(&["Cache", "CachedData", "Code Cache", "GPUCache"]),
    );

    let cursor_root = {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Application Support", "Cursor"])
        }
        #[cfg(windows)]
        {
            env.app_data_join(&["Cursor"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".config", "Cursor"])
        }
    };
    push_if(
        cursor_root,
        "global:cursor-cache",
        "Cursor Cache",
        "Cursor",
        DevCacheCategory::IdeAndEditors,
        DevCacheSafety::Safe,
        "cursor_cache",
        None,
        ExpandMode::AllowlistedSubdirs(&["Cache", "CachedData", "Code Cache", "GPUCache"]),
    );

    let playwright_dir = env.playwright_browsers_path.clone().or_else(|| {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Caches", "ms-playwright"])
        }
        #[cfg(windows)]
        {
            env.local_app_data_join(&["ms-playwright"])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            env.home_join(&[".cache", "ms-playwright"])
        }
    });
    push_if(
        playwright_dir,
        "global:playwright-browsers",
        "Playwright Browsers",
        "Playwright",
        DevCacheCategory::IdeAndEditors,
        DevCacheSafety::Review,
        "playwright_browsers",
        None,
        ExpandMode::AllSubdirs,
    );

    // --- 4. Containers & AI ---
    let hf_hub = env
        .hf_hub_cache
        .clone()
        .or_else(|| env.hf_home.as_ref().map(|p| p.join("hub")))
        .or_else(|| env.home_join(&[".cache", "huggingface", "hub"]));
    push_if(
        hf_hub,
        "global:huggingface-hub",
        "HuggingFace Hub Models",
        "AI / ML",
        DevCacheCategory::ContainersAndAi,
        DevCacheSafety::Review,
        "huggingface_hub",
        None,
        ExpandMode::SubdirsExcluding(&[".locks"]),
    );

    let ollama_models = env
        .ollama_models
        .clone()
        .or_else(|| env.home_join(&[".ollama", "models"]));
    push_if(
        ollama_models,
        "global:ollama-models",
        "Ollama Local Models",
        "Ollama",
        DevCacheCategory::ContainersAndAi,
        DevCacheSafety::Review,
        "ollama_models",
        None,
        ExpandMode::None,
    );

    let docker_vm = {
        #[cfg(target_os = "macos")]
        {
            env.home_join(&["Library", "Containers", "com.docker.docker", "Data", "vms"])
        }
        #[cfg(windows)]
        {
            first_existing(vec![
                env.local_app_data_join(&["Docker", "wsl", "disk"]),
                env.local_app_data_join(&["Docker", "wsl", "data"]),
            ])
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            None
        }
    };
    push_if(
        docker_vm,
        "global:docker-vm-disk",
        "Docker Desktop VM Disk",
        "Docker",
        DevCacheCategory::ContainersAndAi,
        DevCacheSafety::Advisory,
        "docker_vm_disk",
        Some("docker system prune -af"),
        ExpandMode::None,
    );

    #[cfg(target_os = "macos")]
    {
        push_if(
            env.home_join(&["Library", "Caches", "dev.kdrag0n.MacVirt"]),
            "global:orbstack-cache",
            "OrbStack Cache",
            "OrbStack",
            DevCacheCategory::ContainersAndAi,
            DevCacheSafety::Safe,
            "orbstack_cache",
            None,
            ExpandMode::None,
        );
    }

    specs
}

fn collect_expandable_children(
    spec: &GlobalCacheSpec,
    now_secs: u64,
    cancel_flag: &AtomicBool,
) -> (Vec<DevCacheChild>, u64, u64, Option<u32>) {
    let mut candidate_dirs: Vec<(String, PathBuf)> = Vec::new();

    match spec.expand {
        ExpandMode::None => return (Vec::new(), 0, 0, None),
        ExpandMode::AllowlistedSubdirs(allowed) => {
            for &sub in allowed {
                let p = spec.path.join(sub);
                if let Ok(meta) = fs::symlink_metadata(&p) {
                    if !is_symlink_or_reparse(&meta)
                        && meta.is_dir()
                        && !is_path_blocked_for_dev_cache(&p)
                    {
                        candidate_dirs.push((sub.to_string(), p));
                    }
                }
            }
        }
        ExpandMode::AllSubdirs
        | ExpandMode::SubdirsExcluding(_)
        | ExpandMode::SubdirsWithPrefix(_) => {
            let Ok(read_dir) = fs::read_dir(&spec.path) else {
                return (Vec::new(), 0, 0, None);
            };
            for entry in read_dir.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let lower = name.to_ascii_lowercase();
                if lower == ".ds_store" {
                    continue;
                }
                match spec.expand {
                    ExpandMode::AllSubdirs => {
                        if name.starts_with('.') {
                            continue;
                        }
                    }
                    ExpandMode::SubdirsExcluding(excluded) => {
                        if excluded
                            .iter()
                            .any(|ex| lower == *ex || (ex.len() >= 4 && lower.starts_with(ex)))
                        {
                            continue;
                        }
                    }
                    ExpandMode::SubdirsWithPrefix(prefix) => {
                        if !lower.starts_with(prefix) {
                            continue;
                        }
                    }
                    ExpandMode::None | ExpandMode::AllowlistedSubdirs(_) => {}
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                    continue;
                }
                let child_path = entry.path();
                if is_path_blocked_for_dev_cache(&child_path) {
                    continue;
                }
                candidate_dirs.push((name, child_path));
            }
        }
    }

    let mut children: Vec<DevCacheChild> = Vec::new();
    let mut total_bytes = 0u64;
    let mut total_items = 0u64;
    let mut most_recent_days: Option<u32> = None;

    for (name, child_path) in candidate_dirs {
        if cancel_flag.load(Ordering::Relaxed) {
            break;
        }
        let stats = measure_dir_stats_bounded(
            &child_path,
            CHILD_MAX_ENTRIES,
            CHILD_BUDGET_MS,
            cancel_flag,
        );
        if stats.size_bytes == 0 {
            continue;
        }
        let days = mtime_to_days_ago(stats.latest_mtime_secs, now_secs);
        if let Some(d) = days {
            most_recent_days = Some(match most_recent_days {
                Some(prev) => prev.min(d),
                None => d,
            });
        }
        total_bytes = total_bytes.saturating_add(stats.size_bytes);
        total_items = total_items.saturating_add(stats.item_count);
        let child_key = normalize_compare_key(&child_path);
        let child_id = format!("{}:{:016x}", spec.id, stable_path_hash(&child_key));
        children.push(DevCacheChild {
            id: child_id,
            name,
            path: format_display_path(&child_path),
            size_bytes: stats.size_bytes,
            last_modified_days: days,
        });
    }

    children.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes).then_with(|| a.name.cmp(&b.name)));
    (children, total_bytes, total_items, most_recent_days)
}

fn scan_single_spec(
    spec: &GlobalCacheSpec,
    now_secs: u64,
    cancel_flag: &AtomicBool,
) -> Option<DevCacheItem> {
    if cancel_flag.load(Ordering::Relaxed) {
        return None;
    }

    let root_meta = fs::symlink_metadata(&spec.path).ok()?;
    if is_symlink_or_reparse(&root_meta) || !root_meta.is_dir() {
        return None;
    }

    // Strict OS protection check on the root path itself.
    if crate::safety::is_protected_path(&spec.path) {
        return None;
    }

    let is_strict_filtered_container = matches!(
        spec.expand,
        ExpandMode::SubdirsWithPrefix(_) | ExpandMode::AllowlistedSubdirs(_)
    );
    if !is_strict_filtered_container && is_path_blocked_for_dev_cache(&spec.path) {
        return None;
    }

    let (children, size_bytes, item_count, last_modified_days) = match spec.expand {
        ExpandMode::None => {
            let stats = measure_dir_stats_bounded(
                &spec.path,
                DEFAULT_MAX_DIR_ENTRIES,
                DEFAULT_DIR_BUDGET_MS,
                cancel_flag,
            );
            (
                Vec::new(),
                stats.size_bytes,
                stats.item_count,
                mtime_to_days_ago(stats.latest_mtime_secs, now_secs),
            )
        }
        ExpandMode::SubdirsWithPrefix(_) | ExpandMode::AllowlistedSubdirs(_) => {
            let (children, bytes, count, days) =
                collect_expandable_children(spec, now_secs, cancel_flag);
            if children.is_empty() || bytes == 0 {
                return None;
            }
            (children, bytes, count, days)
        }
        ExpandMode::AllSubdirs | ExpandMode::SubdirsExcluding(_) => {
            let (children, bytes, count, days) =
                collect_expandable_children(spec, now_secs, cancel_flag);
            if !children.is_empty() && bytes > 0 {
                (children, bytes, count, days)
            } else {
                // If an open cache dir contains only top-level files (no subdirs), measure directly
                // unless it excludes protected subdirs (like JetBrains Toolbox on Windows).
                if matches!(spec.expand, ExpandMode::SubdirsExcluding(_)) {
                    return None;
                }
                let stats = measure_dir_stats_bounded(
                    &spec.path,
                    DEFAULT_MAX_DIR_ENTRIES,
                    DEFAULT_DIR_BUDGET_MS,
                    cancel_flag,
                );
                (
                    Vec::new(),
                    stats.size_bytes,
                    stats.item_count,
                    mtime_to_days_ago(stats.latest_mtime_secs, now_secs),
                )
            }
        }
    };

    if size_bytes == 0 {
        return None;
    }

    let selected_by_default = spec.safety == DevCacheSafety::Safe && size_bytes > 0;
    let requires_elevation = if !children.is_empty() {
        children
            .iter()
            .any(|c| path_requires_elevation(Path::new(&c.path)))
    } else {
        path_requires_elevation(&spec.path)
    };

    Some(DevCacheItem {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        ecosystem: spec.ecosystem.to_string(),
        category: spec.category,
        source: DevCacheSource::Global,
        safety: spec.safety,
        path: format_display_path(&spec.path),
        project_root: None,
        project_name: None,
        artifact_kind: None,
        size_bytes,
        item_count,
        last_modified_days,
        is_active_project: false,
        description_code: spec.description_code.to_string(),
        advisory_command: spec.advisory_command.map(str::to_string),
        children,
        selected_by_default,
        requires_elevation,
    })
}

pub(crate) fn scan_global_dev_caches_internal<F>(
    env: &EnvContext,
    cancel_flag: &AtomicBool,
    scanned_count: &AtomicUsize,
    total_reclaimable_bytes: &AtomicU64,
    progress_cb: &Mutex<F>,
) -> Vec<DevCacheItem>
where
    F: FnMut(DevCacheScanProgress) + Send,
{
    if cancel_flag.load(Ordering::Relaxed) {
        return Vec::new();
    }

    let raw_specs = build_global_catalog(env);
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut specs: Vec<GlobalCacheSpec> = Vec::with_capacity(raw_specs.len());
    for spec in raw_specs {
        let key = format!("{}:{}", spec.id, normalize_compare_key(&spec.path));
        if seen_keys.insert(key) {
            specs.push(spec);
        }
    }

    let now_secs = now_unix_secs();

    let mut items: Vec<DevCacheItem> = specs
        .par_iter()
        .filter_map(|spec| {
            if cancel_flag.load(Ordering::Relaxed) {
                return None;
            }
            if let Ok(mut cb) = progress_cb.lock() {
                cb(DevCacheScanProgress {
                    phase: "global".to_string(),
                    scanned_count: scanned_count.load(Ordering::Relaxed),
                    total_reclaimable_bytes: total_reclaimable_bytes.load(Ordering::Relaxed),
                    current_label: spec.name.to_string(),
                });
            }

            let item = scan_single_spec(spec, now_secs, cancel_flag)?;
            let next_count = scanned_count.fetch_add(1, Ordering::Relaxed) + 1;
            let next_bytes =
                total_reclaimable_bytes.fetch_add(item.size_bytes, Ordering::Relaxed)
                    + item.size_bytes;

            if let Ok(mut cb) = progress_cb.lock() {
                cb(DevCacheScanProgress {
                    phase: "global".to_string(),
                    scanned_count: next_count,
                    total_reclaimable_bytes: next_bytes,
                    current_label: item.name.clone(),
                });
            }
            Some(item)
        })
        .collect();

    items.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes).then_with(|| a.name.cmp(&b.name)));
    items
}

/// Scan all known cross-platform global toolchain, IDE, container, and AI model caches.
pub fn scan_global_dev_caches<F>(cancel_flag: &AtomicBool, on_progress: F) -> Vec<DevCacheItem>
where
    F: FnMut(DevCacheScanProgress) + Send,
{
    let progress_cb = Mutex::new(on_progress);
    let scanned_count = AtomicUsize::new(0);
    let total_reclaimable_bytes = AtomicU64::new(0);
    scan_global_dev_caches_internal(
        &EnvContext::from_process(),
        cancel_flag,
        &scanned_count,
        &total_reclaimable_bytes,
        &progress_cb,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write_bytes(path: &Path, len: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, vec![0x42u8; len]).unwrap();
    }

    #[test]
    fn test_global_scan_env_overrides_and_safety_defaults() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let custom_cargo = dir.path().join("custom_cargo");
        let custom_gocache = dir.path().join("custom_gocache");
        let custom_gopath = dir.path().join("custom_gopath");
        let custom_npm = dir.path().join("custom_npm");
        let custom_uv = dir.path().join("custom_uv");
        let custom_pip = dir.path().join("custom_pip");
        let custom_gradle = dir.path().join("custom_gradle");
        let custom_brew = dir.path().join("custom_brew");

        write_bytes(&custom_cargo.join("registry/cache/crate-1.crate"), 4096);
        write_bytes(&custom_cargo.join("registry/src/crate-1/lib.rs"), 1024);
        write_bytes(&custom_cargo.join("git/checkouts/repo/mod.rs"), 512);
        // Credentials and bin must never be scanned as caches.
        write_bytes(&custom_cargo.join("bin/cargo-tool"), 8192);
        write_bytes(&custom_cargo.join("credentials.toml"), 64);

        write_bytes(&custom_gocache.join("00/obj"), 2048);
        write_bytes(&custom_gopath.join("pkg/mod/cache/download/mod.zip"), 3072);
        write_bytes(&custom_npm.join("_cacache/content-v2/blob"), 1500);
        write_bytes(&custom_uv.join("wheels/pkg.whl"), 2500);
        write_bytes(&custom_pip.join("http/resp"), 1200);
        write_bytes(&custom_gradle.join("caches/modules-2/dep.jar"), 6000);
        // Empty maven repo dir should be skipped.
        fs::create_dir_all(home.join(".m2/repository")).unwrap();

        #[cfg(target_os = "macos")]
        {
            write_bytes(&custom_brew.join("downloads/pkg.bottle.tar.gz"), 9000);
        }

        let env = EnvContext {
            home: Some(home),
            cargo_home: Some(custom_cargo),
            gocache: Some(custom_gocache),
            gopath: Some(custom_gopath),
            npm_config_cache: Some(custom_npm),
            uv_cache_dir: Some(custom_uv),
            pip_cache_dir: Some(custom_pip),
            gradle_user_home: Some(custom_gradle),
            homebrew_cache: Some(custom_brew),
            ..EnvContext::default()
        };

        let cancel = AtomicBool::new(false);
        let count = AtomicUsize::new(0);
        let bytes = AtomicU64::new(0);
        let cb = Mutex::new(|_: DevCacheScanProgress| {});

        let items = scan_global_dev_caches_internal(&env, &cancel, &count, &bytes, &cb);

        let by_id = |id: &str| items.iter().find(|i| i.id == id);

        let cargo_cache = by_id("global:cargo-registry-cache").expect("cargo cache");
        assert_eq!(cargo_cache.size_bytes, 4096);
        assert_eq!(cargo_cache.safety, DevCacheSafety::Safe);
        assert!(cargo_cache.selected_by_default);
        assert_eq!(cargo_cache.description_code, "cargo_registry_cache");

        assert!(by_id("global:cargo-registry-src").is_some());
        assert!(by_id("global:cargo-git-checkouts").is_some());
        assert!(by_id("global:go-build-cache").is_some());
        assert!(by_id("global:go-mod-cache").is_some());
        assert!(by_id("global:npm-cache").is_some());
        assert!(by_id("global:uv-cache").is_some());
        assert!(by_id("global:pip-cache").is_some());

        let gradle = by_id("global:gradle-caches").expect("gradle");
        assert_eq!(gradle.safety, DevCacheSafety::Review);
        assert!(!gradle.selected_by_default);
        assert_eq!(gradle.description_code, "gradle_caches");

        // Zero-byte Maven directory must be skipped.
        assert!(by_id("global:maven-repository").is_none());

        #[cfg(target_os = "macos")]
        {
            let brew = by_id("global:homebrew-cache").expect("homebrew");
            assert_eq!(brew.size_bytes, 9000);
            assert!(brew.selected_by_default);
            assert_eq!(brew.description_code, "homebrew_cache");
        }
    }

    #[test]
    fn test_global_expandable_children_and_strict_exclusions() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");

        // HuggingFace Hub with two models and internal .locks folder.
        write_bytes(
            &home.join(".cache/huggingface/hub/models--Qwen--Demo/weights.safetensors"),
            5000,
        );
        write_bytes(
            &home.join(".cache/huggingface/hub/models--BAAI--Small/model.bin"),
            2000,
        );
        write_bytes(&home.join(".cache/huggingface/hub/.locks/lock"), 999);

        // VS Code with safe caches + sensitive User settings and extensions.
        #[cfg(target_os = "macos")]
        let vscode_base = home.join("Library/Application Support/Code");
        #[cfg(windows)]
        let vscode_base = home.join("AppData/Roaming/Code");
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let vscode_base = home.join(".config/Code");

        write_bytes(&vscode_base.join("Cache/data_0"), 1200);
        write_bytes(&vscode_base.join("CachedData/abc/code.jsc"), 1800);
        write_bytes(&vscode_base.join("User/settings.json"), 9999);
        write_bytes(&vscode_base.join("extensions/ext/index.js"), 9999);

        // Google caches with AndroidStudio + Chrome (Chrome must be ignored).
        #[cfg(target_os = "macos")]
        let google_base = home.join("Library/Caches/Google");
        #[cfg(windows)]
        let google_base = home.join("AppData/Local/Google");
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let google_base = home.join(".cache/Google");

        write_bytes(&google_base.join("AndroidStudio2025.1/caches/idx"), 3500);
        write_bytes(&google_base.join("Chrome/Default/Cache/big"), 99999);

        // JetBrains caches with IDE + Toolbox (Toolbox must be excluded).
        #[cfg(target_os = "macos")]
        let jb_base = home.join("Library/Caches/JetBrains");
        #[cfg(windows)]
        let jb_base = home.join("AppData/Local/JetBrains");
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let jb_base = home.join(".cache/JetBrains");

        write_bytes(&jb_base.join("RustRover2026.2/caches/index.dat"), 4200);
        write_bytes(&jb_base.join("Toolbox/apps/ide.bin"), 88888);

        // macOS-specific Xcode DerivedData + Docker Advisory.
        #[cfg(target_os = "macos")]
        {
            write_bytes(
                &home.join("Library/Developer/Xcode/DerivedData/Unbind-aaa/build.o"),
                7000,
            );
            write_bytes(
                &home.join("Library/Developer/Xcode/DerivedData/OldApp-bbb/build.o"),
                3000,
            );
            write_bytes(
                &home.join("Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw"),
                12000,
            );
        }

        let env = EnvContext {
            home: Some(home.clone()),
            local_app_data: Some(home.join("AppData/Local")),
            app_data: Some(home.join("AppData/Roaming")),
            ..EnvContext::default()
        };

        let cancel = AtomicBool::new(false);
        let count = AtomicUsize::new(0);
        let bytes = AtomicU64::new(0);
        let cb = Mutex::new(|_: DevCacheScanProgress| {});

        let items = scan_global_dev_caches_internal(&env, &cancel, &count, &bytes, &cb);
        let by_id = |id: &str| items.iter().find(|i| i.id == id);

        let hf = by_id("global:huggingface-hub").expect("huggingface");
        assert_eq!(hf.safety, DevCacheSafety::Review);
        assert!(!hf.selected_by_default);
        assert_eq!(hf.children.len(), 2);
        assert_eq!(hf.size_bytes, 7000);
        assert!(hf.children.iter().all(|c| !c.name.starts_with('.')));

        let vscode = by_id("global:vscode-cache").expect("vscode");
        assert_eq!(vscode.safety, DevCacheSafety::Safe);
        assert!(vscode.selected_by_default);
        assert_eq!(vscode.size_bytes, 3000);
        assert_eq!(vscode.children.len(), 2);
        assert!(vscode
            .children
            .iter()
            .all(|c| c.name == "Cache" || c.name == "CachedData"));

        let android = by_id("global:android-studio-caches").expect("android studio");
        assert_eq!(android.size_bytes, 3500);
        assert_eq!(android.children.len(), 1);
        assert_eq!(android.children[0].name, "AndroidStudio2025.1");

        let jb = by_id("global:jetbrains-caches").expect("jetbrains");
        assert_eq!(jb.size_bytes, 4200);
        assert_eq!(jb.children.len(), 1);
        assert_eq!(jb.children[0].name, "RustRover2026.2");

        #[cfg(target_os = "macos")]
        {
            let derived = by_id("global:xcode-derived-data").expect("xcode derived data");
            assert_eq!(derived.safety, DevCacheSafety::Safe);
            assert!(derived.selected_by_default);
            assert_eq!(derived.children.len(), 2);
            assert_eq!(derived.size_bytes, 10000);

            let docker = by_id("global:docker-vm-disk").expect("docker vm");
            assert_eq!(docker.safety, DevCacheSafety::Advisory);
            assert!(!docker.selected_by_default);
            assert_eq!(
                docker.advisory_command.as_deref(),
                Some("docker system prune -af")
            );
            assert_eq!(docker.description_code, "docker_vm_disk");
        }
    }
}
