use crate::models::{
    AppKind, Arch, BaselineAppRecord, BaselineDiffReport, BaselineFileInspection,
    BaselineScanScope, BaselineSummary, BaselineVersionChange, CoreError, CoreResult,
    InstallScope, InstalledApp, InventoryBaseline, VersionChangeDirection,
    BASELINE_FORMAT_VERSION,
};
use crate::safety::{is_generic_token, normalize_fs_path};
use crate::uninstaller::leftover::strip_version_and_noise;
use chrono::{Local, Utc};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const BASELINE_FILE_SUFFIX: &str = ".ubbaseline.json";

/// Compute a canonical stable identity key for an installed application.
///
/// Guarantees that same-name applications across architectures (`x86` vs `x64`), install scopes
/// (`User` vs `Machine`), and installation sources (`Win32` vs `MSI` vs `StoreApp`) receive
/// distinct keys, while upgraded AppX packages preserve the same key via `PackageFamilyName`.
#[allow(clippy::too_many_arguments)]
pub fn compute_stable_app_key(
    kind: AppKind,
    scope: InstallScope,
    arch: Arch,
    name: &str,
    publisher: &str,
    install_location: &str,
    registry_key: &str,
    product_code: &str,
    package_family_name: &str,
    package_full_name: &str,
    bundle_id: &str,
) -> String {
    let kind_tag = match kind {
        AppKind::Win32 => "win32",
        AppKind::Msi => "msi",
        AppKind::StoreApp => "store",
        AppKind::MacApp => "macapp",
    };
    let scope_tag = match scope {
        InstallScope::Machine => "machine",
        InstallScope::User => "user",
    };
    let arch_tag = match arch {
        Arch::X64 => "x64",
        Arch::X86 => "x86",
        Arch::Arm64 => "arm64",
        Arch::Universal => "universal",
        Arch::Neutral => "neutral",
    };

    match kind {
        AppKind::StoreApp => {
            let pfn = package_family_name.trim().to_lowercase();
            if !pfn.is_empty() {
                return format!("{}|{}|{}|pfn:{}", kind_tag, scope_tag, arch_tag, pfn);
            }
            if let Some(derived) = derive_appx_family_from_full_name(package_full_name) {
                return format!("{}|{}|{}|pfn:{}", kind_tag, scope_tag, arch_tag, derived);
            }
            let bid = bundle_id.trim().to_lowercase();
            if !bid.is_empty() {
                return format!("{}|{}|{}|bundle:{}", kind_tag, scope_tag, arch_tag, bid);
            }
            format!(
                "{}|{}|{}|name:{}|pub:{}",
                kind_tag,
                scope_tag,
                arch_tag,
                normalize_text(name),
                normalize_text(publisher)
            )
        }
        AppKind::MacApp => {
            let bid = bundle_id.trim().to_lowercase();
            if !bid.is_empty() {
                return format!("{}|{}|{}|bundle:{}", kind_tag, scope_tag, arch_tag, bid);
            }
            let loc = normalize_fs_path(Path::new(install_location));
            format!(
                "{}|{}|{}|name:{}|pub:{}|loc:{}",
                kind_tag,
                scope_tag,
                arch_tag,
                normalize_text(name),
                normalize_text(publisher),
                loc
            )
        }
        AppKind::Msi | AppKind::Win32 => {
            let reg = normalize_reg_key(registry_key);
            if !reg.is_empty() {
                return format!("{}|{}|{}|reg:{}", kind_tag, scope_tag, arch_tag, reg);
            }
            let code = product_code.trim().to_lowercase();
            if !code.is_empty() {
                return format!("{}|{}|{}|msi:{}", kind_tag, scope_tag, arch_tag, code);
            }
            let loc = normalize_fs_path(Path::new(install_location));
            format!(
                "{}|{}|{}|name:{}|pub:{}|loc:{}",
                kind_tag,
                scope_tag,
                arch_tag,
                normalize_text(name),
                normalize_text(publisher),
                loc
            )
        }
    }
}

fn derive_appx_family_from_full_name(full_name: &str) -> Option<String> {
    let trimmed = full_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('_').collect();
    if parts.len() >= 2 {
        let name = parts.first()?.trim().to_lowercase();
        let pub_id = parts.last()?.trim().to_lowercase();
        if !name.is_empty() && !pub_id.is_empty() {
            return Some(format!("{}_{}", name, pub_id));
        }
    }
    Some(trimmed.to_lowercase())
}

fn normalize_text(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn normalize_reg_key(raw: &str) -> String {
    raw.trim().trim_matches('\\').to_lowercase()
}

pub fn app_to_baseline_record(app: &InstalledApp) -> BaselineAppRecord {
    let stable_key = compute_stable_app_key(
        app.kind,
        app.scope,
        app.arch,
        &app.name,
        &app.publisher,
        &app.install_location,
        &app.registry_key,
        &app.product_code,
        &app.package_family_name,
        &app.package_full_name,
        &app.bundle_id,
    );
    BaselineAppRecord {
        stable_key,
        name: app.name.clone(),
        publisher: app.publisher.clone(),
        version: app.version.clone(),
        kind: app.kind,
        scope: app.scope,
        arch: app.arch,
        install_date: app.install_date.clone(),
        estimated_size_kb: app.estimated_size_kb,
        install_location: app.install_location.clone(),
        registry_key: app.registry_key.clone(),
        registry_hive: app.registry_hive.clone(),
        registry_view: app.registry_view.clone(),
        product_code: app.product_code.clone(),
        package_family_name: app.package_family_name.clone(),
        package_full_name: app.package_full_name.clone(),
        bundle_id: app.bundle_id.clone(),
        is_system_component: app.is_system_component,
        is_windows_update: app.is_windows_update,
        package_manager: app.package_manager,
    }
}

fn normalize_record_key(rec: &BaselineAppRecord) -> String {
    if !rec.stable_key.trim().is_empty() {
        rec.stable_key.trim().to_lowercase()
    } else {
        compute_stable_app_key(
            rec.kind,
            rec.scope,
            rec.arch,
            &rec.name,
            &rec.publisher,
            &rec.install_location,
            &rec.registry_key,
            &rec.product_code,
            &rec.package_family_name,
            &rec.package_full_name,
            &rec.bundle_id,
        )
    }
}

/// Build a complete baseline snapshot from a full (unfiltered) application inventory, applying
/// only the explicit `scan_scope`.
pub fn create_inventory_baseline(
    full_apps: &[InstalledApp],
    label: Option<&str>,
    scan_scope: BaselineScanScope,
) -> InventoryBaseline {
    let clean_label = label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Baseline {}", Local::now().format("%Y-%m-%d %H:%M")));

    let mut records: Vec<BaselineAppRecord> = full_apps
        .iter()
        .filter(|app| scan_scope.matches_app(app))
        .map(app_to_baseline_record)
        .collect();

    records.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.stable_key.cmp(&b.stable_key))
    });

    let app_count = records.len();
    InventoryBaseline {
        format_version: BASELINE_FORMAT_VERSION,
        id: Uuid::new_v4().to_string(),
        label: clean_label,
        created_at: Utc::now().to_rfc3339(),
        scan_scope,
        app_count,
        apps: records,
    }
}

#[cfg(windows)]
fn atomic_replace_file(tmp_path: &Path, dest_path: &Path) -> CoreResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let src_wide: Vec<u16> = tmp_path.as_os_str().encode_wide().chain(Some(0)).collect();
    let dst_wide: Vec<u16> = dest_path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        MoveFileExW(
            PCWSTR(src_wide.as_ptr()),
            PCWSTR(dst_wide.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
        .map_err(|e| CoreError::Io(std::io::Error::other(format!("MoveFileExW failed: {}", e))))
    }
}

#[cfg(not(windows))]
fn atomic_replace_file(tmp_path: &Path, dest_path: &Path) -> CoreResult<()> {
    fs::rename(tmp_path, dest_path)?;
    Ok(())
}

fn atomic_write_bytes(dest_path: &Path, bytes: &[u8]) -> CoreResult<()> {
    let parent = dest_path.parent().ok_or_else(|| {
        CoreError::InvalidInput(format!("Destination has no parent: {}", dest_path.display()))
    })?;
    let stem = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("baseline");
    let tmp_path = parent.join(format!(".{}.{}.tmp", stem, Uuid::new_v4().simple()));

    let res: CoreResult<()> = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        atomic_replace_file(&tmp_path, dest_path)?;
        Ok(())
    })();

    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res
}

fn sanitize_baseline_id(id: &str) -> CoreResult<&str> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.contains(['/', '\\', '.', ':'])
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(CoreError::InvalidInput(format!(
            "Invalid baseline ID: {}",
            id
        )));
    }
    Ok(trimmed)
}

/// Atomically persist an `InventoryBaseline` inside `baselines_dir`.
pub fn save_baseline(
    baseline: &InventoryBaseline,
    baselines_dir: &Path,
) -> CoreResult<PathBuf> {
    let safe_id = sanitize_baseline_id(&baseline.id)?;
    fs::create_dir_all(baselines_dir)?;
    let path = baselines_dir.join(format!("{}{}", safe_id, BASELINE_FILE_SUFFIX));
    let json = serde_json::to_string_pretty(baseline)?;
    atomic_write_bytes(&path, json.as_bytes())?;
    Ok(path)
}

/// Save an `InventoryBaseline` atomically to a user-selected file path.
pub fn export_baseline_to_file(
    baseline: &InventoryBaseline,
    output_path: &Path,
) -> CoreResult<()> {
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_string_pretty(baseline)?;
    atomic_write_bytes(output_path, json.as_bytes())
}

pub fn list_baselines(baselines_dir: &Path) -> Vec<BaselineSummary> {
    let Ok(entries) = fs::read_dir(baselines_dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.ends_with(BASELINE_FILE_SUFFIX))
            .unwrap_or(false)
        {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(baseline) = serde_json::from_str::<InventoryBaseline>(&content) else {
            continue;
        };
        items.push(BaselineSummary {
            id: baseline.id,
            label: baseline.label,
            created_at: baseline.created_at,
            format_version: baseline.format_version,
            scan_scope: baseline.scan_scope,
            app_count: baseline.apps.len(),
            path: path.to_string_lossy().to_string(),
        });
    }
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    items
}

pub fn load_baseline_by_id(baselines_dir: &Path, baseline_id: &str) -> CoreResult<InventoryBaseline> {
    let safe_id = sanitize_baseline_id(baseline_id)?;
    let path = baselines_dir.join(format!("{}{}", safe_id, BASELINE_FILE_SUFFIX));
    if !path.exists() {
        return Err(CoreError::NotFound(format!(
            "Baseline '{}' not found",
            baseline_id
        )));
    }
    let content = fs::read_to_string(&path)?;
    let baseline: InventoryBaseline = serde_json::from_str(&content)
        .map_err(|e| CoreError::InvalidInput(format!("Corrupted baseline JSON: {}", e)))?;
    validate_baseline_format(&baseline)?;
    Ok(baseline)
}

pub fn delete_baseline(baselines_dir: &Path, baseline_id: &str) -> CoreResult<()> {
    let safe_id = sanitize_baseline_id(baseline_id)?;
    let path = baselines_dir.join(format!("{}{}", safe_id, BASELINE_FILE_SUFFIX));
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn validate_baseline_format(baseline: &InventoryBaseline) -> CoreResult<()> {
    if baseline.format_version == 0 || baseline.format_version > BASELINE_FORMAT_VERSION {
        return Err(CoreError::InvalidInput(format!(
            "Unsupported baseline format version {} (supported: 1..={})",
            baseline.format_version, BASELINE_FORMAT_VERSION
        )));
    }
    Ok(())
}

fn inspect_legacy_records(
    source_path: &Path,
    records: &[BaselineAppRecord],
) -> BaselineFileInspection {
    let has_win32 = records.iter().any(|r| r.kind == AppKind::Win32);
    let has_msi = records.iter().any(|r| r.kind == AppKind::Msi);
    let has_store_apps = records.iter().any(|r| r.kind == AppKind::StoreApp);
    let has_mac_apps = records.iter().any(|r| r.kind == AppKind::MacApp);
    let has_system_components = records.iter().any(|r| r.is_system_component);
    let has_windows_updates = records.iter().any(|r| r.is_windows_update);

    // Suggest a scope reflecting what is present in the legacy export; fall back to desktop apps if empty.
    let suggested_scope = if records.is_empty() {
        BaselineScanScope {
            include_win32: true,
            include_msi: true,
            include_store_apps: false,
            include_mac_apps: true,
            include_system_components: false,
            include_windows_updates: false,
        }
    } else {
        BaselineScanScope {
            include_win32: has_win32,
            include_msi: has_msi,
            include_store_apps: has_store_apps,
            include_mac_apps: has_mac_apps,
            include_system_components: has_system_components,
            include_windows_updates: has_windows_updates,
        }
    };

    BaselineFileInspection::LegacyScopeRequired {
        source_path: source_path.to_string_lossy().to_string(),
        app_count: records.len(),
        has_win32,
        has_msi,
        has_store_apps,
        has_system_components,
        has_windows_updates,
        suggested_scope,
        warning: "This file is a legacy software export without scan-scope metadata and may have been filtered when exported. Specify the matching scan scope before running a diff."
            .to_string(),
    }
}

fn parse_legacy_records_from_value(val: &Value) -> CoreResult<Vec<BaselineAppRecord>> {
    let arr = if let Some(a) = val.as_array() {
        a
    } else if let Some(a) = val.get("apps").and_then(|v| v.as_array()) {
        a
    } else {
        return Err(CoreError::InvalidInput(
            "File is neither an Unbind baseline snapshot nor a legacy JSON app export".to_string(),
        ));
    };

    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        if let Ok(app) = serde_json::from_value::<InstalledApp>(entry.clone()) {
            out.push(app_to_baseline_record(&app));
        } else if let Ok(mut rec) = serde_json::from_value::<BaselineAppRecord>(entry.clone()) {
            if rec.stable_key.trim().is_empty() {
                rec.stable_key = normalize_record_key(&rec);
            }
            out.push(rec);
        } else {
            return Err(CoreError::InvalidInput(
                "Legacy export JSON contains an unrecognized application entry".to_string(),
            ));
        }
    }
    Ok(out)
}

/// Inspect an external JSON file to determine whether it is a valid versioned `InventoryBaseline`
/// with explicit `scanScope`, or a legacy export lacking scan-scope metadata.
pub fn inspect_baseline_file(path: &Path) -> CoreResult<BaselineFileInspection> {
    if !path.exists() {
        return Err(CoreError::NotFound(format!(
            "Baseline file not found: {}",
            path.display()
        )));
    }
    let content = fs::read_to_string(path)?;
    let raw: Value = serde_json::from_str(&content)
        .map_err(|e| CoreError::InvalidInput(format!("Invalid JSON baseline file: {}", e)))?;

    if raw.is_object() && raw.get("formatVersion").is_some() && raw.get("scanScope").is_some() {
        let mut baseline: InventoryBaseline = serde_json::from_value(raw).map_err(|e| {
            CoreError::InvalidInput(format!("Invalid baseline snapshot schema: {}", e))
        })?;
        validate_baseline_format(&baseline)?;
        for rec in &mut baseline.apps {
            if rec.stable_key.trim().is_empty() {
                rec.stable_key = normalize_record_key(rec);
            }
        }
        baseline.app_count = baseline.apps.len();
        return Ok(BaselineFileInspection::Ready {
            source_path: path.to_string_lossy().to_string(),
            baseline,
        });
    }

    let legacy_records = parse_legacy_records_from_value(&raw)?;
    Ok(inspect_legacy_records(path, &legacy_records))
}

/// Load a baseline file for diffing. Legacy exports lacking `scanScope` are explicitly rejected
/// unless `legacy_scope_override` is supplied by the user.
pub fn load_baseline_file_for_diff(
    path: &Path,
    legacy_scope_override: Option<BaselineScanScope>,
) -> CoreResult<(InventoryBaseline, bool, Option<String>)> {
    match inspect_baseline_file(path)? {
        BaselineFileInspection::Ready { baseline, .. } => Ok((baseline, false, None)),
        BaselineFileInspection::LegacyScopeRequired { warning, .. } => {
            let Some(scope) = legacy_scope_override else {
                return Err(CoreError::InvalidInput(format!(
                    "LEGACY_SCOPE_REQUIRED: {}",
                    warning
                )));
            };
            let content = fs::read_to_string(path)?;
            let raw: Value = serde_json::from_str(&content)?;
            let records = parse_legacy_records_from_value(&raw)?;
            let label = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Legacy Export")
                .to_string();
            let baseline = InventoryBaseline {
                format_version: 0,
                id: format!("legacy:{}", Uuid::new_v4().simple()),
                label,
                created_at: String::new(),
                scan_scope: scope,
                app_count: records.len(),
                apps: records,
            };
            Ok((
                baseline,
                true,
                Some(
                    "Compared against a legacy export using user-specified scope; items excluded when the legacy file was originally filtered may still appear as Added."
                        .to_string(),
                ),
            ))
        }
    }
}

fn dedup_key_slots(records: Vec<BaselineAppRecord>) -> HashMap<String, BaselineAppRecord> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut map = HashMap::with_capacity(records.len());
    for mut rec in records {
        let base_key = normalize_record_key(&rec);
        let idx = counts.entry(base_key.clone()).or_insert(0);
        *idx += 1;
        let slot_key = if *idx == 1 {
            base_key
        } else {
            format!("{}#{}", base_key, *idx)
        };
        rec.stable_key = slot_key.clone();
        map.insert(slot_key, rec);
    }
    map
}

fn secondary_upgrade_key(rec: &BaselineAppRecord) -> Option<String> {
    let kind_tag = match rec.kind {
        AppKind::Win32 => "win32",
        AppKind::Msi => "msi",
        AppKind::StoreApp => "store",
        AppKind::MacApp => "macapp",
    };
    let scope_tag = match rec.scope {
        InstallScope::Machine => "machine",
        InstallScope::User => "user",
    };
    let arch_tag = match rec.arch {
        Arch::X64 => "x64",
        Arch::X86 => "x86",
        Arch::Arm64 => "arm64",
        Arch::Universal => "universal",
        Arch::Neutral => "neutral",
    };
    let base_name = normalize_text(&strip_version_and_noise(&rec.name));
    if base_name.len() < 3 || is_generic_token(&base_name) {
        return None;
    }
    let pub_norm = normalize_text(&rec.publisher);
    if pub_norm.is_empty() {
        let loc_norm = normalize_fs_path(Path::new(&rec.install_location));
        if loc_norm.is_empty() {
            return None;
        }
        return Some(format!(
            "{}|{}|{}|name:{}|loc:{}",
            kind_tag, scope_tag, arch_tag, base_name, loc_norm
        ));
    }
    Some(format!(
        "{}|{}|{}|name:{}|pub:{}",
        kind_tag, scope_tag, arch_tag, base_name, pub_norm
    ))
}

fn parse_numeric_version(ver: &str) -> Option<Vec<u64>> {
    let trimmed = ver.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let core = trimmed.split(['-', '+', ' ']).next().unwrap_or(trimmed);
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() {
        return None;
    }
    let mut nums = Vec::with_capacity(parts.len());
    for p in parts {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        nums.push(p.parse::<u64>().ok()?);
    }
    Some(nums)
}

pub fn classify_version_change(previous: &str, current: &str) -> VersionChangeDirection {
    if let (Some(a), Some(b)) = (
        parse_numeric_version(previous),
        parse_numeric_version(current),
    ) {
        let len = a.len().max(b.len());
        for i in 0..len {
            let av = *a.get(i).unwrap_or(&0);
            let bv = *b.get(i).unwrap_or(&0);
            match av.cmp(&bv) {
                Ordering::Less => return VersionChangeDirection::Upgraded,
                Ordering::Greater => return VersionChangeDirection::Downgraded,
                Ordering::Equal => {}
            }
        }
    }
    VersionChangeDirection::Changed
}

/// Compute a read-only diff between a saved baseline and the current **full unfiltered** inventory.
///
/// Both baseline entries and current inventory entries are filtered symmetrically by
/// `baseline.scan_scope`, ensuring UI search filters or view tabs never falsely report hidden
/// installed apps as removed.
pub fn compute_baseline_diff(
    baseline: &InventoryBaseline,
    current_full_apps: &[InstalledApp],
    used_legacy_scope_override: bool,
    warning: Option<String>,
) -> BaselineDiffReport {
    let scope = &baseline.scan_scope;

    let baseline_records: Vec<BaselineAppRecord> = baseline
        .apps
        .iter()
        .filter(|r| scope.matches_record(r))
        .cloned()
        .collect();
    let baseline_scoped_count = baseline_records.len();

    let current_records: Vec<BaselineAppRecord> = current_full_apps
        .iter()
        .filter(|a| scope.matches_app(a))
        .map(app_to_baseline_record)
        .collect();
    let current_scoped_count = current_records.len();

    let before_map = dedup_key_slots(baseline_records);
    let mut after_map = dedup_key_slots(current_records);

    let mut unmatched_removed: Vec<BaselineAppRecord> = Vec::new();
    let mut version_changed: Vec<BaselineVersionChange> = Vec::new();
    let mut unchanged: Vec<BaselineAppRecord> = Vec::new();

    // Tier 1: Exact stable identity match (preserving arch/scope/kind boundaries).
    for (key, before_rec) in before_map {
        if let Some(after_rec) = after_map.remove(&key) {
            if before_rec.version.trim() != after_rec.version.trim() {
                let direction = classify_version_change(&before_rec.version, &after_rec.version);
                version_changed.push(BaselineVersionChange {
                    stable_key: key,
                    previous_version: before_rec.version.clone(),
                    current_version: after_rec.version.clone(),
                    direction,
                    before: before_rec,
                    after: after_rec,
                });
            } else {
                unchanged.push(after_rec);
            }
        } else {
            unmatched_removed.push(before_rec);
        }
    }

    let unmatched_added: Vec<BaselineAppRecord> = after_map.into_values().collect();

    // Tier 2: Reconcile 1-to-1 upgrades that changed MSI ProductCode GUID / uninstall key
    // strictly within the same (kind, scope, arch) partition.
    let mut removed_by_sec: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, rec) in unmatched_removed.iter().enumerate() {
        if let Some(sec) = secondary_upgrade_key(rec) {
            removed_by_sec.entry(sec).or_default().push(idx);
        }
    }
    let mut added_by_sec: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, rec) in unmatched_added.iter().enumerate() {
        if let Some(sec) = secondary_upgrade_key(rec) {
            added_by_sec.entry(sec).or_default().push(idx);
        }
    }

    let mut paired_removed = vec![false; unmatched_removed.len()];
    let mut paired_added = vec![false; unmatched_added.len()];

    for (sec, rem_indices) in &removed_by_sec {
        if rem_indices.len() == 1 {
            if let Some(add_indices) = added_by_sec.get(sec) {
                if add_indices.len() == 1 {
                    let ri = rem_indices[0];
                    let ai = add_indices[0];
                    paired_removed[ri] = true;
                    paired_added[ai] = true;
                    let before_rec = unmatched_removed[ri].clone();
                    let after_rec = unmatched_added[ai].clone();
                    if before_rec.version.trim() != after_rec.version.trim() {
                        let direction =
                            classify_version_change(&before_rec.version, &after_rec.version);
                        version_changed.push(BaselineVersionChange {
                            stable_key: after_rec.stable_key.clone(),
                            previous_version: before_rec.version.clone(),
                            current_version: after_rec.version.clone(),
                            direction,
                            before: before_rec,
                            after: after_rec,
                        });
                    } else {
                        unchanged.push(after_rec);
                    }
                }
            }
        }
    }

    let mut removed: Vec<BaselineAppRecord> = unmatched_removed
        .into_iter()
        .enumerate()
        .filter_map(|(idx, rec)| (!paired_removed[idx]).then_some(rec))
        .collect();
    let mut added: Vec<BaselineAppRecord> = unmatched_added
        .into_iter()
        .enumerate()
        .filter_map(|(idx, rec)| (!paired_added[idx]).then_some(rec))
        .collect();

    added.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.stable_key.cmp(&b.stable_key))
    });
    removed.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.stable_key.cmp(&b.stable_key))
    });
    version_changed.sort_by(|a, b| {
        a.after
            .name
            .to_lowercase()
            .cmp(&b.after.name.to_lowercase())
            .then_with(|| a.stable_key.cmp(&b.stable_key))
    });
    unchanged.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.stable_key.cmp(&b.stable_key))
    });

    let unchanged_count = unchanged.len();

    BaselineDiffReport {
        baseline_id: baseline.id.clone(),
        baseline_label: baseline.label.clone(),
        baseline_created_at: baseline.created_at.clone(),
        baseline_format_version: baseline.format_version,
        compared_at: Utc::now().to_rfc3339(),
        effective_scope: baseline.scan_scope.clone(),
        baseline_scoped_count,
        current_scoped_count,
        added,
        removed,
        version_changed,
        unchanged,
        unchanged_count,
        used_legacy_scope_override,
        warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::export_apps_list;
    use crate::models::{ExportFormat, PackageManagerKind};
    use tempfile::tempdir;

    #[allow(clippy::too_many_arguments)]
    fn make_app(
        id: &str,
        name: &str,
        publisher: &str,
        version: &str,
        kind: AppKind,
        scope: InstallScope,
        arch: Arch,
        registry_key: &str,
        product_code: &str,
        pfn: &str,
        full_name: &str,
    ) -> InstalledApp {
        InstalledApp {
            id: id.into(),
            name: name.into(),
            publisher: publisher.into(),
            version: version.into(),
            install_date: "2026-12-01".into(),
            estimated_size_kb: 2048,
            install_location: format!("C:\\Apps\\{}", name),
            uninstall_string: String::new(),
            quiet_uninstall_string: String::new(),
            display_icon: String::new(),
            url_info_about: String::new(),
            registry_key: registry_key.into(),
            registry_hive: if scope == InstallScope::Machine {
                "HKLM".into()
            } else {
                "HKCU".into()
            },
            registry_view: if arch == Arch::X86 { "32".into() } else { "64".into() },
            product_code: product_code.into(),
            package_full_name: full_name.into(),
            package_family_name: pfn.into(),
            kind,
            scope,
            arch,
            is_system_component: false,
            is_windows_update: false,
            is_valid_entry: true,
            has_uninstaller: true,
            tracked_trace_id: None,
            package_manager: PackageManagerKind::None,
            size_measured: false,
            bundle_id: String::new(),
            cask_token: String::new(),
        }
    }

    #[test]
    fn test_baseline_diff_distinguishes_same_name_x86_x64_upgraded_appx_and_removed_app() {
        let dir = tempdir().unwrap();

        let zip_x64_v1 = make_app(
            "hklm64:7zip",
            "7-Zip",
            "Igor Pavlov",
            "24.08",
            AppKind::Win32,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\7-Zip",
            "",
            "",
            "",
        );
        let zip_x86_v1 = make_app(
            "hklm32:7zip",
            "7-Zip",
            "Igor Pavlov",
            "24.08",
            AppKind::Win32,
            InstallScope::Machine,
            Arch::X86,
            "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\7-Zip",
            "",
            "",
            "",
        );
        let vscode_user = make_app(
            "hkcu64:vscode",
            "Visual Studio Code",
            "Microsoft Corporation",
            "1.95.0",
            AppKind::Win32,
            InstallScope::User,
            Arch::X64,
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\VSCode",
            "",
            "",
            "",
        );
        let vscode_machine = make_app(
            "hklm64:vscode",
            "Visual Studio Code",
            "Microsoft Corporation",
            "1.95.0",
            AppKind::Win32,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\VSCode",
            "",
            "",
            "",
        );
        let terminal_v1 = make_app(
            "appx:Microsoft.WindowsTerminal_1.21.2911.0_x64__8wekyb3d8bbwe",
            "Windows Terminal",
            "Microsoft Corporation",
            "1.21.2911.0",
            AppKind::StoreApp,
            InstallScope::User,
            Arch::X64,
            "",
            "",
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
            "Microsoft.WindowsTerminal_1.21.2911.0_x64__8wekyb3d8bbwe",
        );
        let removed_app = make_app(
            "hklm64:oldtool",
            "Old Utility",
            "LegacySoft",
            "3.1.0",
            AppKind::Msi,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{11111111-1111-1111-1111-111111111111}",
            "{11111111-1111-1111-1111-111111111111}",
            "",
            "",
        );

        let before_apps = vec![
            zip_x64_v1.clone(),
            zip_x86_v1.clone(),
            vscode_user.clone(),
            vscode_machine.clone(),
            terminal_v1,
            removed_app,
        ];

        let baseline =
            create_inventory_baseline(&before_apps, Some("Clean Snapshot"), BaselineScanScope::full());
        assert_eq!(baseline.format_version, BASELINE_FORMAT_VERSION);
        assert_eq!(baseline.app_count, 6);

        let saved_path = save_baseline(&baseline, dir.path()).unwrap();
        assert!(saved_path.exists());
        let listed = list_baselines(dir.path());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].label, "Clean Snapshot");

        let reloaded = load_baseline_by_id(dir.path(), &baseline.id).unwrap();

        // Current full scan:
        // - 7-Zip x64 stays 24.08 (Unchanged)
        // - 7-Zip x86 upgrades to 24.09 (Version Changed, distinct from x64!)
        // - VS Code User & Machine stay unchanged (distinct by InstallScope!)
        // - Windows Terminal AppX upgrades to 1.22.10352.0 (PackageFullName changed, PackageFamilyName stable!)
        // - Old Utility is genuinely removed (Removed)
        // - Fresh Tool is newly installed (Added)
        let mut zip_x86_v2 = zip_x86_v1;
        zip_x86_v2.version = "24.09".into();

        let terminal_v2 = make_app(
            "appx:Microsoft.WindowsTerminal_1.22.10352.0_x64__8wekyb3d8bbwe",
            "Windows Terminal",
            "Microsoft Corporation",
            "1.22.10352.0",
            AppKind::StoreApp,
            InstallScope::User,
            Arch::X64,
            "",
            "",
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
            "Microsoft.WindowsTerminal_1.22.10352.0_x64__8wekyb3d8bbwe",
        );

        let added_app = make_app(
            "hkcu64:freshtool",
            "Fresh Tool",
            "IndieDev",
            "0.9.0",
            AppKind::Win32,
            InstallScope::User,
            Arch::X64,
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\FreshTool",
            "",
            "",
            "",
        );

        let current_apps = vec![
            zip_x64_v1,
            zip_x86_v2,
            vscode_user,
            vscode_machine,
            terminal_v2,
            added_app,
        ];

        let report = compute_baseline_diff(&reloaded, &current_apps, false, None);

        assert_eq!(report.added.len(), 1);
        assert_eq!(report.added[0].name, "Fresh Tool");

        assert_eq!(report.removed.len(), 1);
        assert_eq!(report.removed[0].name, "Old Utility");

        assert_eq!(report.version_changed.len(), 2);
        let zip_chg = report
            .version_changed
            .iter()
            .find(|c| c.after.name == "7-Zip")
            .expect("7-Zip x86 version change present");
        assert_eq!(zip_chg.after.arch, Arch::X86);
        assert_eq!(zip_chg.previous_version, "24.08");
        assert_eq!(zip_chg.current_version, "24.09");
        assert_eq!(zip_chg.direction, VersionChangeDirection::Upgraded);

        let term_chg = report
            .version_changed
            .iter()
            .find(|c| c.after.name == "Windows Terminal")
            .expect("Windows Terminal AppX upgrade must be matched as VersionChanged");
        assert_eq!(term_chg.after.kind, AppKind::StoreApp);
        assert_eq!(term_chg.previous_version, "1.21.2911.0");
        assert_eq!(term_chg.current_version, "1.22.10352.0");
        assert_eq!(term_chg.direction, VersionChangeDirection::Upgraded);

        // 7-Zip x64 + VS Code User + VS Code Machine = 3 unchanged
        assert_eq!(report.unchanged_count, 3);
        assert!(report
            .unchanged
            .iter()
            .any(|u| u.name == "7-Zip" && u.arch == Arch::X64));
    }

    #[test]
    fn test_legacy_export_without_scope_requires_explicit_scope_specification() {
        let dir = tempdir().unwrap();
        let legacy_file = dir.path().join("legacy_export.json");

        let app1 = make_app(
            "hklm64:demo",
            "DemoApp",
            "DemoCorp",
            "1.0.0",
            AppKind::Win32,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\DemoApp",
            "",
            "",
            "",
        );
        let store_app = make_app(
            "appx:Contoso.Notes_1.0.0.0_x64__abc",
            "Contoso Notes",
            "Contoso",
            "1.0.0.0",
            AppKind::StoreApp,
            InstallScope::User,
            Arch::X64,
            "",
            "",
            "Contoso.Notes_abc",
            "Contoso.Notes_1.0.0.0_x64__abc",
        );

        // Export using legacy JSON format (plain InstalledApp[] array without formatVersion/scanScope).
        export_apps_list(std::slice::from_ref(&app1), ExportFormat::Json, &legacy_file).unwrap();

        // Inspect must explicitly flag LegacyScopeRequired instead of silently treating as complete baseline.
        let inspection = inspect_baseline_file(&legacy_file).unwrap();
        match inspection {
            BaselineFileInspection::LegacyScopeRequired {
                app_count,
                has_win32,
                has_store_apps,
                suggested_scope,
                warning,
                ..
            } => {
                assert_eq!(app_count, 1);
                assert!(has_win32);
                assert!(!has_store_apps);
                assert!(suggested_scope.include_win32);
                assert!(!suggested_scope.include_store_apps);
                assert!(warning.contains("scan-scope"));
            }
            other => panic!("Expected LegacyScopeRequired, got {:?}", other),
        }

        // Loading without scope override must fail explicitly.
        let err = load_baseline_file_for_diff(&legacy_file, None).unwrap_err();
        assert!(err.to_string().contains("LEGACY_SCOPE_REQUIRED"));

        // Loading with explicit user-specified Win32-only scope succeeds and does not mark StoreApp as Added.
        let explicit_scope = BaselineScanScope {
            include_win32: true,
            include_msi: false,
            include_store_apps: false,
            include_mac_apps: false,
            include_system_components: false,
            include_windows_updates: false,
        };
        let (baseline, used_override, warning) =
            load_baseline_file_for_diff(&legacy_file, Some(explicit_scope)).unwrap();
        assert!(used_override);
        assert!(warning.is_some());

        let diff = compute_baseline_diff(&baseline, &[app1, store_app], used_override, warning);
        assert!(diff.used_legacy_scope_override);
        assert!(diff.added.is_empty());
        assert!(diff.removed.is_empty());
        assert_eq!(diff.unchanged_count, 1);
    }

    #[test]
    fn test_msi_major_upgrade_reconciles_within_same_scope_and_arch_only() {
        let msi_v1 = make_app(
            "hklm64:msi1",
            "SuperEditor",
            "EditorWorks Inc.",
            "2.0.0",
            AppKind::Msi,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{AAAA1111-0000-0000-0000-000000000001}",
            "{AAAA1111-0000-0000-0000-000000000001}",
            "",
            "",
        );
        let msi_v2_x64 = make_app(
            "hklm64:msi2",
            "SuperEditor",
            "EditorWorks Inc.",
            "3.0.0",
            AppKind::Msi,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{BBBB2222-0000-0000-0000-000000000002}",
            "{BBBB2222-0000-0000-0000-000000000002}",
            "",
            "",
        );
        let msi_v2_x86 = make_app(
            "hklm32:msi2",
            "SuperEditor",
            "EditorWorks Inc.",
            "3.0.0",
            AppKind::Msi,
            InstallScope::Machine,
            Arch::X86,
            "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{CCCC3333-0000-0000-0000-000000000003}",
            "{CCCC3333-0000-0000-0000-000000000003}",
            "",
            "",
        );

        let baseline =
            create_inventory_baseline(&[msi_v1], Some("MSI Base"), BaselineScanScope::full());

        // Same-arch x64 major upgrade -> VersionChanged; different-arch x86 -> Added (not cross-matched!).
        let report = compute_baseline_diff(&baseline, &[msi_v2_x64, msi_v2_x86], false, None);
        assert_eq!(report.removed.len(), 0);
        assert_eq!(report.version_changed.len(), 1);
        assert_eq!(report.version_changed[0].after.arch, Arch::X64);
        assert_eq!(report.version_changed[0].previous_version, "2.0.0");
        assert_eq!(report.version_changed[0].current_version, "3.0.0");
        assert_eq!(report.added.len(), 1);
        assert_eq!(report.added[0].arch, Arch::X86);
    }

    #[test]
    fn test_same_name_apps_across_win32_msi_store_and_user_machine_stay_distinct() {
        let win32_machine = make_app(
            "1",
            "Toolkit",
            "VendorA",
            "1.0",
            AppKind::Win32,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Toolkit",
            "",
            "",
            "",
        );
        let win32_user = make_app(
            "2",
            "Toolkit",
            "VendorA",
            "1.0",
            AppKind::Win32,
            InstallScope::User,
            Arch::X64,
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Toolkit",
            "",
            "",
            "",
        );
        let msi_x86 = make_app(
            "3",
            "Toolkit",
            "VendorA",
            "1.0",
            AppKind::Msi,
            InstallScope::Machine,
            Arch::X86,
            "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{11111111-2222-3333-4444-555555555555}",
            "{11111111-2222-3333-4444-555555555555}",
            "",
            "",
        );
        let store_user = make_app(
            "4",
            "Toolkit",
            "VendorA",
            "1.0.0.0",
            AppKind::StoreApp,
            InstallScope::User,
            Arch::X64,
            "",
            "",
            "VendorA.Toolkit_abc123",
            "VendorA.Toolkit_1.0.0.0_x64__abc123",
        );

        let before = vec![
            win32_machine.clone(),
            win32_user.clone(),
            msi_x86.clone(),
            store_user.clone(),
        ];
        let baseline = create_inventory_baseline(&before, Some("Four Same Name"), BaselineScanScope::full());
        assert_eq!(baseline.apps.len(), 4);

        // Upgrade ONLY StoreApp, remove ONLY Win32 User, leave Win32 Machine & MSI x86 untouched.
        let mut store_v2 = store_user;
        store_v2.version = "2.0.0.0".into();
        store_v2.package_full_name = "VendorA.Toolkit_2.0.0.0_x64__abc123".into();

        let report =
            compute_baseline_diff(&baseline, &[win32_machine, msi_x86, store_v2], false, None);
        assert!(report.added.is_empty());
        assert_eq!(report.removed.len(), 1);
        assert_eq!(report.removed[0].scope, InstallScope::User);
        assert_eq!(report.removed[0].kind, AppKind::Win32);
        assert_eq!(report.version_changed.len(), 1);
        assert_eq!(report.version_changed[0].after.kind, AppKind::StoreApp);
        assert_eq!(report.unchanged_count, 2);
    }

    #[test]
    fn test_baseline_scope_symmetry_export_inspect_and_delete() {
        let dir = tempdir().unwrap();
        let desktop_app = make_app(
            "hklm64:app",
            "MainApp",
            "MainCorp",
            "1.0",
            AppKind::Win32,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\MainApp",
            "",
            "",
            "",
        );
        let mut sys_comp = make_app(
            "hklm64:sys",
            "Runtime Component",
            "Microsoft",
            "14.0",
            AppKind::Msi,
            InstallScope::Machine,
            Arch::X64,
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{99999999-0000-0000-0000-000000000000}",
            "{99999999-0000-0000-0000-000000000000}",
            "",
            "",
        );
        sys_comp.is_system_component = true;

        let scope = BaselineScanScope {
            include_win32: true,
            include_msi: true,
            include_store_apps: true,
            include_mac_apps: true,
            include_system_components: false,
            include_windows_updates: false,
        };
        let baseline =
            create_inventory_baseline(&[desktop_app.clone(), sys_comp.clone()], Some("User Scope"), scope);
        assert_eq!(baseline.app_count, 1);

        let saved_path = save_baseline(&baseline, dir.path()).unwrap();
        assert!(saved_path.exists());

        let exported_file = dir.path().join("shared_baseline.json");
        export_baseline_to_file(&baseline, &exported_file).unwrap();
        let inspection = inspect_baseline_file(&exported_file).unwrap();
        assert!(matches!(inspection, BaselineFileInspection::Ready { .. }));

        // Diff against full scan (which includes sys_comp): sys_comp must NOT be reported as Added.
        let report =
            compute_baseline_diff(&baseline, &[desktop_app, sys_comp], false, None);
        assert!(report.added.is_empty());
        assert!(report.removed.is_empty());
        assert_eq!(report.unchanged_count, 1);

        delete_baseline(dir.path(), &baseline.id).unwrap();
        assert!(list_baselines(dir.path()).is_empty());
    }
}
