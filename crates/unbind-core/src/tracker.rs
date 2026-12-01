use crate::models::{
    ActiveTrackSession, CapturedRegValueData, ConfidenceLevel, CoreError, CoreResult,
    EtwCaptureResult, InstallTrace, LeftoverItem, LeftoverKind, RegValueChangeKind, TrackMode,
    TrackProvenance, TrackedPathEntry, TrackedRegValue,
};
#[cfg(windows)]
use crate::models::RegistryCleanupAction;
#[cfg(windows)]
use crate::safety::{capture_reg_value_data, open_predef_hive};
use crate::safety::{
    is_protected_path, is_protected_registry_key, normalize_fs_path, split_registry_path,
};
#[cfg(windows)]
use crate::startup::enumerate_third_party_scheduled_tasks;
use crate::uninstaller::leftover::{compute_dir_size_bounded, path_likely_needs_elevation};
use chrono::Utc;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;
#[cfg(windows)]
use winreg::enums::*;
#[cfg(windows)]
use winreg::RegKey;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRegValue {
    pub key_path: String,
    pub value_name: String,
    pub data: CapturedRegValueData,
}

#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    pub dirs: HashSet<String>,
    pub files: HashSet<String>,
    pub reg_keys: HashSet<String>,
    /// Normalized lowercase `(key_path, value_name)` -> original key/name + captured value data.
    pub reg_values: HashMap<(String, String), SnapshotRegValue>,
    /// Lowercase registry key paths whose values were completely enumerated during snapshot.
    pub snapshotted_reg_value_keys: HashSet<String>,
    pub services: HashSet<String>,
    pub scheduled_tasks: HashSet<String>,
}

#[derive(Debug, Clone)]
struct RunningTrackSession {
    meta: ActiveTrackSession,
    baseline: SystemSnapshot,
    pending_trace: Option<InstallTrace>,
}

pub type InstallerExitCallback = Box<dyn FnOnce(String, Option<i32>) + Send + 'static>;

/// Manages active hybrid Install Tracker sessions in memory and persists completed traces.
#[derive(Default)]
pub struct TrackerManager {
    sessions: Arc<Mutex<HashMap<String, RunningTrackSession>>>,
}

impl TrackerManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Capture a fast parallel pre-install snapshot (including custom watched roots, Windows
    /// services, scheduled tasks, and shell context menus) and optionally launch + monitor the installer.
    pub fn start_session(
        &self,
        app_name: &str,
        installer_path: &str,
        launch_installer: bool,
        extra_roots: &[String],
        on_installer_exit: Option<InstallerExitCallback>,
    ) -> CoreResult<ActiveTrackSession> {
        self.start_session_with_mode(
            None,
            app_name,
            installer_path,
            launch_installer,
            extra_roots,
            TrackMode::HybridSnapshot,
            false,
            on_installer_exit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_session_with_mode(
        &self,
        preset_session_id: Option<String>,
        app_name: &str,
        installer_path: &str,
        launch_installer: bool,
        extra_roots: &[String],
        track_mode: TrackMode,
        etw_active: bool,
        on_installer_exit: Option<InstallerExitCallback>,
    ) -> CoreResult<ActiveTrackSession> {
        let clean_name = app_name.trim();
        if clean_name.is_empty() {
            return Err(CoreError::InvalidInput(
                "Application name cannot be empty".to_string(),
            ));
        }

        let valid_roots: Vec<String> = extra_roots
            .iter()
            .map(|r| r.trim().to_string())
            .filter(|r| {
                let p = Path::new(r);
                !r.is_empty() && p.is_dir() && !is_protected_path(p)
            })
            .collect();

        let baseline = capture_system_snapshot(&valid_roots);
        let session_id = preset_session_id.unwrap_or_else(|| Uuid::new_v4().to_string());

        let watched_proc = if launch_installer && !installer_path.trim().is_empty() {
            launch_installer_monitored(Path::new(installer_path.trim()))?
        } else {
            None
        };

        let installer_pid = watched_proc.as_ref().map(|w| w.pid);

        let meta = ActiveTrackSession {
            session_id: session_id.clone(),
            app_name: clean_name.to_string(),
            installer_path: installer_path.trim().to_string(),
            started_at: Utc::now().to_rfc3339(),
            baseline_dir_count: baseline.dirs.len(),
            baseline_file_count: baseline.files.len(),
            baseline_reg_count: baseline.reg_keys.len()
                + baseline.reg_values.len()
                + baseline.services.len()
                + baseline.scheduled_tasks.len(),
            watched_roots: valid_roots,
            installer_pid,
            installer_exited: false,
            track_mode,
            etw_active,
            tracked_pid_count: usize::from(installer_pid.is_some()),
            captured_file_count: 0,
            captured_reg_count: 0,
            pending_save: false,
        };

        {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| CoreError::WinApi("Tracker lock poisoned".to_string()))?;
            guard.insert(
                session_id.clone(),
                RunningTrackSession {
                    meta: meta.clone(),
                    baseline,
                    pending_trace: None,
                },
            );
        }

        // Spawn background thread watching installer process handle until exit.
        if let Some(proc_watch) = watched_proc {
            let sessions_arc = Arc::clone(&self.sessions);
            let sid = session_id.clone();
            std::thread::spawn(move || {
                let exit_code = proc_watch.wait_and_close();
                if let Ok(mut guard) = sessions_arc.lock() {
                    if let Some(sess) = guard.get_mut(&sid) {
                        sess.meta.installer_exited = true;
                    } else {
                        return;
                    }
                }
                if let Some(cb) = on_installer_exit {
                    cb(sid, exit_code);
                }
            });
        }

        Ok(meta)
    }

    pub fn update_etw_stats(
        &self,
        session_id: &str,
        etw_active: bool,
        tracked_pid_count: usize,
        captured_file_count: usize,
        captured_reg_count: usize,
    ) {
        if let Ok(mut guard) = self.sessions.lock() {
            if let Some(sess) = guard.get_mut(session_id) {
                sess.meta.etw_active = etw_active;
                sess.meta.tracked_pid_count = tracked_pid_count;
                sess.meta.captured_file_count = captured_file_count;
                sess.meta.captured_reg_count = captured_reg_count;
            }
        }
    }

    pub fn session_uses_etw(&self, session_id: &str) -> bool {
        self.sessions
            .lock()
            .ok()
            .and_then(|g| g.get(session_id).map(|s| s.meta.etw_active))
            .unwrap_or(false)
    }

    pub fn has_pending_trace(&self, session_id: &str) -> bool {
        self.sessions
            .lock()
            .ok()
            .and_then(|g| g.get(session_id).map(|s| s.pending_trace.is_some()))
            .unwrap_or(false)
    }

    pub fn active_sessions(&self) -> Vec<ActiveTrackSession> {
        self.sessions
            .lock()
            .map(|g| g.values().map(|s| s.meta.clone()).collect())
            .unwrap_or_default()
    }

    pub fn cancel_session(&self, session_id: &str) -> bool {
        self.sessions
            .lock()
            .map(|mut g| g.remove(session_id).is_some())
            .unwrap_or(false)
    }

    /// Capture post-install snapshot, compute clean diff against baseline, and persist trace JSON.
    pub fn finish_session(
        &self,
        session_id: &str,
        traces_dir: &Path,
    ) -> CoreResult<InstallTrace> {
        self.finish_session_with_etw(session_id, traces_dir, None)
    }

    /// Finalize a session by fusing optional real-time ETW captures with the before/after system
    /// snapshot diff, pruning self-deleted transient files and atomically persisting the trace JSON.
    ///
    /// If saving fails, the computed pending trace and session remain retained in memory so the
    /// caller can retry saving without re-running the installer. The session is only removed after
    /// the atomic write succeeds.
    pub fn finish_session_with_etw(
        &self,
        session_id: &str,
        traces_dir: &Path,
        etw_capture: Option<EtwCaptureResult>,
    ) -> CoreResult<InstallTrace> {
        self.finish_session_with_hooks(
            session_id,
            traces_dir,
            etw_capture,
            capture_system_snapshot,
            save_trace,
        )
    }

    pub fn finish_session_with_hooks<FSnap, FSave>(
        &self,
        session_id: &str,
        traces_dir: &Path,
        etw_capture: Option<EtwCaptureResult>,
        mut snapshot_fn: FSnap,
        mut save_fn: FSave,
    ) -> CoreResult<InstallTrace>
    where
        FSnap: FnMut(&[String]) -> SystemSnapshot,
        FSave: FnMut(&InstallTrace, &Path) -> CoreResult<PathBuf>,
    {
        let (existing_pending, meta_and_baseline) = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| CoreError::WinApi("Tracker lock poisoned".to_string()))?;
            let sess = guard.get(session_id).ok_or_else(|| {
                CoreError::NotFound(format!("Track session '{}' not found", session_id))
            })?;
            if let Some(ref pending) = sess.pending_trace {
                (Some(pending.clone()), None)
            } else {
                (None, Some((sess.meta.clone(), sess.baseline.clone())))
            }
        };

        let trace = if let Some(pending) = existing_pending {
            pending
        } else {
            let (meta, baseline) = meta_and_baseline.expect("session metadata present");
            let after = snapshot_fn(&meta.watched_roots);
            let computed = compute_trace_diff_fused(&meta, &baseline, &after, etw_capture.as_ref());

            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| CoreError::WinApi("Tracker lock poisoned".to_string()))?;
            let sess = guard.get_mut(session_id).ok_or_else(|| {
                CoreError::NotFound(format!("Track session '{}' not found", session_id))
            })?;
            sess.pending_trace = Some(computed.clone());
            sess.meta.pending_save = true;
            sess.meta.etw_active = false;
            computed
        };

        save_fn(&trace, traces_dir)?;

        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| CoreError::WinApi("Tracker lock poisoned".to_string()))?;
        guard.remove(session_id);
        Ok(trace)
    }
}

/// Compute an InstallTrace from before/after snapshots, collapsing nested files under added dirs
/// and filtering transient OS/browser noise.
pub fn compute_trace_diff(
    meta: &ActiveTrackSession,
    before: &SystemSnapshot,
    after: &SystemSnapshot,
) -> InstallTrace {
    compute_trace_diff_fused(meta, before, after, None)
}

/// Compute a fused InstallTrace combining real-time ETW PID-tree captures with before/after
/// system snapshots. Records provenance per candidate (ETW installer process tree vs snapshot-only
/// diff) and distinguishes Created, Modified (with preserved previous value), and Unknown registry
/// value writes.
pub fn compute_trace_diff_fused(
    meta: &ActiveTrackSession,
    before: &SystemSnapshot,
    after: &SystemSnapshot,
    etw: Option<&EtwCaptureResult>,
) -> InstallTrace {
    let watched_roots_norm: Vec<String> = meta
        .watched_roots
        .iter()
        .map(|r| normalize_fs_path(Path::new(r)))
        .filter(|r| !r.is_empty())
        .collect();

    let before_dirs_norm: HashSet<String> = before
        .dirs
        .iter()
        .map(|d| normalize_fs_path(Path::new(d)))
        .collect();
    let before_files_norm: HashSet<String> = before
        .files
        .iter()
        .map(|f| normalize_fs_path(Path::new(f)))
        .collect();
    let before_reg_keys_lower: HashSet<String> = before
        .reg_keys
        .iter()
        .map(|k| k.to_lowercase())
        .collect();

    let mut dir_candidates: HashMap<String, (String, TrackProvenance)> = HashMap::new();
    for d in &after.dirs {
        let norm = normalize_fs_path(Path::new(d));
        if before_dirs_norm.contains(&norm)
            || is_tracker_noise_path_with_roots(d, &watched_roots_norm)
            || is_protected_path(Path::new(d))
        {
            continue;
        }
        dir_candidates
            .entry(norm)
            .or_insert_with(|| (d.clone(), TrackProvenance::SnapshotDiff));
    }

    let mut file_candidates: HashMap<String, (String, TrackProvenance)> = HashMap::new();
    for f in &after.files {
        let norm = normalize_fs_path(Path::new(f));
        if before_files_norm.contains(&norm)
            || is_tracker_noise_path_with_roots(f, &watched_roots_norm)
            || is_protected_path(Path::new(f))
        {
            continue;
        }
        file_candidates
            .entry(norm)
            .or_insert_with(|| (f.clone(), TrackProvenance::SnapshotDiff));
    }

    let mut reg_key_candidates: HashMap<String, (String, TrackProvenance)> = HashMap::new();
    for k in &after.reg_keys {
        let lower = k.to_lowercase();
        if before_reg_keys_lower.contains(&lower) || is_tracker_noise_reg(k) {
            continue;
        }
        let allowed = split_registry_path(k)
            .map(|(h, s)| !is_protected_registry_key(&h, &s))
            .unwrap_or(false);
        if allowed {
            reg_key_candidates
                .entry(lower)
                .or_insert_with(|| (k.clone(), TrackProvenance::SnapshotDiff));
        }
    }

    let mut reg_val_candidates: HashMap<(String, String), TrackedRegValue> = HashMap::new();
    for (map_key, after_val) in &after.reg_values {
        if is_tracker_noise_reg(&after_val.key_path) {
            continue;
        }
        match before.reg_values.get(map_key) {
            None => {
                let change_kind = if before.snapshotted_reg_value_keys.contains(&map_key.0) {
                    RegValueChangeKind::Created
                } else {
                    RegValueChangeKind::Unknown
                };
                reg_val_candidates.insert(
                    map_key.clone(),
                    TrackedRegValue {
                        key_path: after_val.key_path.clone(),
                        value_name: after_val.value_name.clone(),
                        provenance: TrackProvenance::SnapshotDiff,
                        change_kind,
                        previous_value: None,
                    },
                );
            }
            Some(before_val) => {
                if before_val.data.value_type != after_val.data.value_type
                    || before_val.data.data_base64 != after_val.data.data_base64
                {
                    reg_val_candidates.insert(
                        map_key.clone(),
                        TrackedRegValue {
                            key_path: after_val.key_path.clone(),
                            value_name: after_val.value_name.clone(),
                            provenance: TrackProvenance::SnapshotDiff,
                            change_kind: RegValueChangeKind::Modified,
                            previous_value: Some(before_val.data.clone()),
                        },
                    );
                }
            }
        }
    }

    let mut etw_event_count = 0u64;
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut etw_created_reg_keys_lower: HashSet<String> = HashSet::new();
    if let Some(cap) = etw {
        etw_event_count = cap.total_events;
        for d in &cap.added_dirs {
            let p = Path::new(d);
            let norm = normalize_fs_path(p);
            if p.is_dir()
                && !before_dirs_norm.contains(&norm)
                && !is_tracker_noise_path_with_roots(d, &watched_roots_norm)
                && !is_protected_path(p)
            {
                dir_candidates
                    .entry(norm)
                    .and_modify(|(_, prov)| *prov = prov.merge(TrackProvenance::EtwProcessTree))
                    .or_insert_with(|| (d.clone(), TrackProvenance::EtwProcessTree));
            }
        }
        for f in &cap.added_files {
            let p = Path::new(f);
            let norm = normalize_fs_path(p);
            // Critical post-stop filter: drop any temp/extracted file already removed by installer.
            if p.is_file()
                && !before_files_norm.contains(&norm)
                && !is_tracker_noise_path_with_roots(f, &watched_roots_norm)
                && !is_protected_path(p)
            {
                file_candidates
                    .entry(norm)
                    .and_modify(|(_, prov)| *prov = prov.merge(TrackProvenance::EtwProcessTree))
                    .or_insert_with(|| (f.clone(), TrackProvenance::EtwProcessTree));
            }
        }
        #[cfg(windows)]
        {
            for k in &cap.added_registry_keys {
                let lower = k.to_lowercase();
                if !before_reg_keys_lower.contains(&lower) && !is_tracker_noise_reg(k) {
                    if let Some((hive, sub)) = split_registry_path(k) {
                        if !is_protected_registry_key(&hive, &sub)
                            && open_predef_hive(&hive)
                                .and_then(|root| {
                                    root.open_subkey_with_flags(&sub, KEY_READ)
                                        .map_err(CoreError::Io)
                                })
                                .is_ok()
                        {
                            etw_created_reg_keys_lower.insert(lower.clone());
                            reg_key_candidates
                                .entry(lower)
                                .and_modify(|(_, prov)| {
                                    *prov = prov.merge(TrackProvenance::EtwProcessTree)
                                })
                                .or_insert_with(|| (k.clone(), TrackProvenance::EtwProcessTree));
                        }
                    }
                }
            }

            let confirmed_new_keys_lower: HashSet<String> =
                reg_key_candidates.keys().cloned().collect();

            for rv in &cap.added_registry_values {
                if is_tracker_noise_reg(&rv.key_path) {
                    continue;
                }
                let Some((hive, sub)) = split_registry_path(&rv.key_path) else {
                    continue;
                };
                if is_blocked_reg_value_key(&hive, &sub) {
                    continue;
                }
                let Ok(root) = open_predef_hive(&hive) else {
                    continue;
                };
                let Ok(k) = root
                    .open_subkey_with_flags(&sub, KEY_READ | KEY_WOW64_64KEY)
                    .or_else(|_| root.open_subkey_with_flags(&sub, KEY_READ | KEY_WOW64_32KEY))
                else {
                    continue;
                };
                let Ok(current_raw) = k.get_raw_value(&rv.value_name) else {
                    continue;
                };

                let map_key = (rv.key_path.to_lowercase(), rv.value_name.to_lowercase());
                if let Some(existing) = reg_val_candidates.get_mut(&map_key) {
                    existing.provenance = existing.provenance.merge(TrackProvenance::EtwProcessTree);
                    continue;
                }

                let key_is_confirmed_new = confirmed_new_keys_lower.contains(&map_key.0)
                    || confirmed_new_keys_lower
                        .iter()
                        .any(|p| map_key.0.starts_with(&format!("{}\\", p)));

                if key_is_confirmed_new {
                    reg_val_candidates.insert(
                        map_key,
                        TrackedRegValue {
                            key_path: rv.key_path.clone(),
                            value_name: rv.value_name.clone(),
                            provenance: TrackProvenance::EtwProcessTree,
                            change_kind: RegValueChangeKind::Created,
                            previous_value: None,
                        },
                    );
                } else if before.snapshotted_reg_value_keys.contains(&map_key.0) {
                    if let Some(before_val) = before.reg_values.get(&map_key) {
                        let current_data = capture_reg_value_data(&current_raw);
                        if before_val.data.value_type != current_data.value_type
                            || before_val.data.data_base64 != current_data.data_base64
                        {
                            reg_val_candidates.insert(
                                map_key,
                                TrackedRegValue {
                                    key_path: rv.key_path.clone(),
                                    value_name: rv.value_name.clone(),
                                    provenance: TrackProvenance::EtwProcessTree,
                                    change_kind: RegValueChangeKind::Modified,
                                    previous_value: Some(before_val.data.clone()),
                                },
                            );
                        }
                    } else {
                        reg_val_candidates.insert(
                            map_key,
                            TrackedRegValue {
                                key_path: rv.key_path.clone(),
                                value_name: rv.value_name.clone(),
                                provenance: TrackProvenance::EtwProcessTree,
                                change_kind: RegValueChangeKind::Created,
                                previous_value: None,
                            },
                        );
                    }
                } else {
                    // Pre-existing key whose values were not snapshotted before installation:
                    // ETW SetValue cannot prove whether this value existed previously.
                    reg_val_candidates.insert(
                        map_key,
                        TrackedRegValue {
                            key_path: rv.key_path.clone(),
                            value_name: rv.value_name.clone(),
                            provenance: TrackProvenance::EtwProcessTree,
                            change_kind: RegValueChangeKind::Unknown,
                            previous_value: None,
                        },
                    );
                }
            }
        }
    }

    let mut raw_dirs: Vec<(String, String, TrackProvenance)> = dir_candidates
        .into_iter()
        .map(|(norm, (display, prov))| (norm, display, prov))
        .collect();
    raw_dirs.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut dir_entries: Vec<TrackedPathEntry> = Vec::new();
    let mut kept_dirs_norm: Vec<(String, TrackProvenance)> = Vec::new();
    for (norm, display, prov) in raw_dirs {
        let covered = kept_dirs_norm.iter().any(|(parent_norm, parent_prov)| {
            (norm.starts_with(&format!("{}\\", parent_norm))
                || norm.starts_with(&format!("{}/", parent_norm)))
                && (!prov.is_confirmed_installer_attributed()
                    || parent_prov.is_confirmed_installer_attributed())
        });
        if !covered {
            kept_dirs_norm.push((norm, prov));
            dir_entries.push(TrackedPathEntry {
                path: display,
                provenance: prov,
            });
        }
    }
    let added_dirs: Vec<String> = dir_entries.iter().map(|e| e.path.clone()).collect();

    let mut file_entries: Vec<TrackedPathEntry> = file_candidates
        .into_iter()
        .filter(|(norm, (_, prov))| {
            !kept_dirs_norm.iter().any(|(parent_norm, parent_prov)| {
                (norm.starts_with(&format!("{}\\", parent_norm))
                    || norm.starts_with(&format!("{}/", parent_norm)))
                    && (!prov.is_confirmed_installer_attributed()
                        || parent_prov.is_confirmed_installer_attributed())
            })
        })
        .map(|(_, (display, prov))| TrackedPathEntry {
            path: display,
            provenance: prov,
        })
        .collect();
    file_entries.sort_by(|a, b| a.path.cmp(&b.path));
    let added_files: Vec<String> = file_entries.iter().map(|e| e.path.clone()).collect();

    let mut raw_keys: Vec<(String, String, TrackProvenance)> = reg_key_candidates
        .into_iter()
        .map(|(lower, (display, prov))| (lower, display, prov))
        .collect();
    raw_keys.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut registry_key_entries: Vec<TrackedPathEntry> = Vec::new();
    let mut kept_keys_lower: Vec<(String, TrackProvenance)> = Vec::new();
    for (lower, display, prov) in raw_keys {
        let covered = kept_keys_lower.iter().any(|(parent_lower, parent_prov)| {
            lower.starts_with(&format!("{}\\", parent_lower))
                && (!prov.is_confirmed_installer_attributed()
                    || parent_prov.is_confirmed_installer_attributed())
        });
        if !covered {
            kept_keys_lower.push((lower, prov));
            registry_key_entries.push(TrackedPathEntry {
                path: display,
                provenance: prov,
            });
        }
    }
    let added_registry_keys: Vec<String> = registry_key_entries
        .iter()
        .map(|e| e.path.clone())
        .collect();

    let mut added_registry_values: Vec<TrackedRegValue> = reg_val_candidates
        .into_values()
        .filter(|v| {
            if v.change_kind != RegValueChangeKind::Created {
                return true;
            }
            let lower = v.key_path.to_lowercase();
            !kept_keys_lower.iter().any(|(pl, parent_prov)| {
                (lower == *pl || lower.starts_with(&format!("{}\\", pl)))
                    && (!v.provenance.is_confirmed_installer_attributed()
                        || parent_prov.is_confirmed_installer_attributed())
            })
        })
        .collect();
    added_registry_values.sort_by(|a, b| {
        a.key_path
            .to_lowercase()
            .cmp(&b.key_path.to_lowercase())
            .then_with(|| a.value_name.to_lowercase().cmp(&b.value_name.to_lowercase()))
    });

    let mut service_entries: Vec<TrackedPathEntry> = after
        .services
        .difference(&before.services)
        .map(|svc| {
            let prov = if etw_created_reg_keys_lower.contains(&svc.to_lowercase()) {
                TrackProvenance::Both
            } else {
                TrackProvenance::SnapshotDiff
            };
            TrackedPathEntry {
                path: svc.clone(),
                provenance: prov,
            }
        })
        .collect();
    service_entries.sort_by(|a, b| a.path.cmp(&b.path));
    let added_services: Vec<String> = service_entries.iter().map(|e| e.path.clone()).collect();

    let mut scheduled_task_entries: Vec<TrackedPathEntry> = after
        .scheduled_tasks
        .difference(&before.scheduled_tasks)
        .map(|task| TrackedPathEntry {
            path: task.clone(),
            provenance: TrackProvenance::SnapshotDiff,
        })
        .collect();
    scheduled_task_entries.sort_by(|a, b| a.path.cmp(&b.path));
    let added_scheduled_tasks: Vec<String> = scheduled_task_entries
        .iter()
        .map(|e| e.path.clone())
        .collect();

    let mut total_size_bytes = 0u64;
    for d in &added_dirs {
        total_size_bytes =
            total_size_bytes.saturating_add(compute_dir_size_bounded(Path::new(d), 4000));
    }
    for f in &added_files {
        if let Ok(m) = fs::metadata(f) {
            total_size_bytes = total_size_bytes.saturating_add(m.len());
        }
    }

    InstallTrace {
        id: Uuid::new_v4().to_string(),
        app_name: meta.app_name.clone(),
        installer_path: meta.installer_path.clone(),
        started_at: meta.started_at.clone(),
        completed_at: Utc::now().to_rfc3339(),
        added_dirs,
        added_files,
        added_registry_keys,
        added_registry_values,
        added_services,
        added_scheduled_tasks,
        dir_entries,
        file_entries,
        registry_key_entries,
        service_entries,
        scheduled_task_entries,
        watched_roots: meta.watched_roots.clone(),
        total_size_bytes,
        track_mode: if etw.is_some() {
            TrackMode::EtwRealtime
        } else {
            meta.track_mode
        },
        etw_event_count,
    }
}

#[cfg(windows)]
fn is_blocked_reg_value_key(hive: &str, subkey: &str) -> bool {
    let sub = subkey.trim().trim_matches('\\').to_lowercase();
    if sub.is_empty() {
        return true;
    }
    hive.eq_ignore_ascii_case("HKLM")
        && (sub == "sam"
            || sub.starts_with("sam\\")
            || sub == "security"
            || sub.starts_with("security\\")
            || sub == "hardware"
            || sub.starts_with("hardware\\")
            || sub == "bcd00000000"
            || sub.starts_with("bcd00000000\\"))
}

/// Capture a fast bounded snapshot across key installation directories, custom watched roots,
/// and platform metadata (Windows registry/services/tasks or macOS Applications/Library trees).
#[cfg(windows)]
pub fn capture_system_snapshot(extra_roots: &[String]) -> SystemSnapshot {
    let (((dirs, files), (reg_keys, reg_values, snapshotted_reg_value_keys)), (services, scheduled_tasks)) =
        rayon::join(
            || {
                rayon::join(
                    || snapshot_filesystem(extra_roots),
                    || snapshot_registry_with_extra_value_keys(&[]),
                )
            },
            || rayon::join(snapshot_services, snapshot_scheduled_tasks),
        );
    SystemSnapshot {
        dirs,
        files,
        reg_keys,
        reg_values,
        snapshotted_reg_value_keys,
        services,
        scheduled_tasks,
    }
}

#[cfg(target_os = "macos")]
pub fn capture_system_snapshot(extra_roots: &[String]) -> SystemSnapshot {
    capture_macos_snapshot(extra_roots)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn capture_system_snapshot(_extra_roots: &[String]) -> SystemSnapshot {
    SystemSnapshot::default()
}

/// Capture a fast parallel macOS filesystem snapshot covering `/Applications`, `~/Applications`,
/// `~/Library/*`, `/Library/*`, and user-selected `extra_roots` (never descending inside `*.app`
/// bundles or touching TCC user document folders).
#[cfg(target_os = "macos")]
pub fn capture_macos_snapshot(extra_roots: &[String]) -> SystemSnapshot {
    let mut roots: Vec<(PathBuf, usize)> = vec![(PathBuf::from("/Applications"), 2)];

    if let Ok(home) = std::env::var("HOME") {
        let base = PathBuf::from(home.trim());
        let user_apps = base.join("Applications");
        if user_apps.is_dir() {
            roots.push((user_apps, 2));
        }
        let user_lib = base.join("Library");
        for (sub, depth) in [
            ("Application Support", 2usize),
            ("Preferences", 1usize),
            ("Preferences/ByHost", 1usize),
            ("Caches", 1usize),
            ("LaunchAgents", 1usize),
            ("Containers", 1usize),
            ("Group Containers", 1usize),
            ("Application Scripts", 1usize),
            ("Saved Application State", 1usize),
        ] {
            let p = user_lib.join(sub);
            if p.is_dir() {
                roots.push((p, depth));
            }
        }
    }

    let sys_lib = PathBuf::from("/Library");
    for (sub, depth) in [
        ("Application Support", 2usize),
        ("Preferences", 1usize),
        ("LaunchAgents", 1usize),
        ("LaunchDaemons", 1usize),
        ("PrivilegedHelperTools", 1usize),
    ] {
        let p = sys_lib.join(sub);
        if p.is_dir() {
            roots.push((p, depth));
        }
    }

    for custom in extra_roots {
        let p = PathBuf::from(custom);
        if p.is_dir() && !is_protected_path(&p) {
            roots.push((p, 2));
        }
    }

    let partial: Vec<(Vec<String>, Vec<String>)> = roots
        .par_iter()
        .map(|(root, max_depth)| snapshot_macos_root_bounded(root, *max_depth))
        .collect();

    let mut dirs = HashSet::new();
    let mut files = HashSet::new();
    for (d, f) in partial {
        dirs.extend(d);
        files.extend(f);
    }

    SystemSnapshot {
        dirs,
        files,
        ..SystemSnapshot::default()
    }
}

#[cfg(target_os = "macos")]
fn snapshot_macos_root_bounded(root: &Path, max_depth: usize) -> (Vec<String>, Vec<String>) {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];

    while let Some((cur, depth)) = stack.pop() {
        if depth >= max_depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let norm = crate::safety::normalize_fs_path(&path);
            if ft.is_dir() {
                dirs.push(norm);
                // Never recurse inside `.app` or `.savedState` bundles during snapshots.
                let lower = name.to_ascii_lowercase();
                if depth + 1 < max_depth
                    && !lower.ends_with(".app")
                    && !lower.ends_with(".savedstate")
                    && !lower.ends_with(".framework")
                {
                    stack.push((path, depth + 1));
                }
            } else {
                files.push(norm);
            }
        }
    }

    (dirs, files)
}

#[cfg(windows)]
fn snapshot_filesystem(extra_roots: &[String]) -> (HashSet<String>, HashSet<String>) {
    let mut roots: Vec<(PathBuf, usize)> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "APPDATA", "LOCALAPPDATA"] {
        if let Ok(v) = std::env::var(var) {
            let p = PathBuf::from(v);
            if p.is_dir() {
                roots.push((p, 2));
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(profile);
        for (sub, depth) in [
            ("AppData\\Local\\Programs", 2),
            ("AppData\\LocalLow", 2),
            ("Desktop", 1),
            ("AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs", 3),
        ] {
            let p = base.join(sub);
            if p.is_dir() {
                roots.push((p, depth));
            }
        }
    }
    if let Ok(pub_dir) = std::env::var("PUBLIC") {
        let p = PathBuf::from(pub_dir).join("Desktop");
        if p.is_dir() {
            roots.push((p, 1));
        }
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        let p = PathBuf::from(pd).join("Microsoft\\Windows\\Start Menu\\Programs");
        if p.is_dir() {
            roots.push((p, 3));
        }
    }

    for custom in extra_roots {
        let p = PathBuf::from(custom);
        if p.is_dir() && !is_protected_path(&p) {
            roots.push((p, 3));
        }
    }

    let partial: Vec<(Vec<String>, Vec<String>)> = roots
        .par_iter()
        .map(|(root, max_depth)| {
            let mut d = Vec::new();
            let mut f = Vec::new();
            for entry in walkdir::WalkDir::new(root)
                .min_depth(1)
                .max_depth(*max_depth)
                .into_iter()
                .flatten()
            {
                let p = entry.path().to_string_lossy().to_string();
                if entry.file_type().is_dir() {
                    d.push(p);
                } else {
                    f.push(p);
                }
            }
            (d, f)
        })
        .collect();

    let mut dirs = HashSet::new();
    let mut files = HashSet::new();
    for (d, f) in partial {
        dirs.extend(d);
        files.extend(f);
    }
    (dirs, files)
}

#[cfg(windows)]
type RegistrySnapshotTuple = (
    HashSet<String>,
    HashMap<(String, String), SnapshotRegValue>,
    HashSet<String>,
);

#[cfg(windows)]
pub fn snapshot_reg_values_for_key(
    full_key_path: &str,
    values_out: &mut HashMap<(String, String), SnapshotRegValue>,
    snapshotted_keys_out: &mut HashSet<String>,
) {
    let Some((hive, subkey)) = split_registry_path(full_key_path) else {
        return;
    };
    let Ok(root) = open_predef_hive(&hive) else {
        return;
    };
    let Ok(k) = root
        .open_subkey_with_flags(&subkey, KEY_READ | KEY_WOW64_64KEY)
        .or_else(|_| root.open_subkey_with_flags(&subkey, KEY_READ | KEY_WOW64_32KEY))
    else {
        return;
    };
    let canonical_key = format!("{}\\{}", hive, subkey);
    let key_lower = canonical_key.to_lowercase();
    snapshotted_keys_out.insert(key_lower.clone());
    for (vname, raw_val) in k.enum_values().flatten() {
        let map_key = (key_lower.clone(), vname.to_lowercase());
        values_out.insert(
            map_key,
            SnapshotRegValue {
                key_path: canonical_key.clone(),
                value_name: vname,
                data: capture_reg_value_data(&raw_val),
            },
        );
    }
}

#[cfg(windows)]
fn snapshot_registry_with_extra_value_keys(extra_value_keys: &[String]) -> RegistrySnapshotTuple {
    let mut keys = HashSet::new();
    let mut values = HashMap::new();
    let mut snapshotted_value_keys = HashSet::new();

    let targets = [
        ("HKCU", HKEY_CURRENT_USER, "Software", KEY_READ | KEY_WOW64_64KEY, 2usize),
        ("HKLM", HKEY_LOCAL_MACHINE, "SOFTWARE", KEY_READ | KEY_WOW64_64KEY, 2usize),
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\WOW6432Node",
            KEY_READ | KEY_WOW64_64KEY,
            2usize,
        ),
        (
            "HKCU",
            HKEY_CURRENT_USER,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            KEY_READ | KEY_WOW64_64KEY,
            1usize,
        ),
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            KEY_READ | KEY_WOW64_64KEY,
            1usize,
        ),
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            KEY_READ | KEY_WOW64_64KEY,
            1usize,
        ),
        ("HKCU", HKEY_CURRENT_USER, "Software\\Classes\\*\\shell", KEY_READ, 1usize),
        ("HKCU", HKEY_CURRENT_USER, "Software\\Classes\\Directory\\shell", KEY_READ, 1usize),
        ("HKLM", HKEY_LOCAL_MACHINE, "SOFTWARE\\Classes\\*\\shell", KEY_READ, 1usize),
        ("HKLM", HKEY_LOCAL_MACHINE, "SOFTWARE\\Classes\\Directory\\shell", KEY_READ, 1usize),
    ];

    for (hive, hkey, subkey, flags, depth) in targets {
        let root = RegKey::predef(hkey);
        if let Ok(k) = root.open_subkey_with_flags(subkey, flags) {
            walk_reg_depth(&k, hive, subkey, flags, depth, &mut keys);
        }
    }

    for full_key in [
        "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
        "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce",
        "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run",
        "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\RunOnce",
        "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run",
        "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\RunOnce",
        "HKCU\\Environment",
        "HKLM\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment",
    ] {
        snapshot_reg_values_for_key(full_key, &mut values, &mut snapshotted_value_keys);
    }

    for extra_key in extra_value_keys {
        snapshot_reg_values_for_key(extra_key, &mut values, &mut snapshotted_value_keys);
    }

    (keys, values, snapshotted_value_keys)
}

#[cfg(windows)]
fn snapshot_services() -> HashSet<String> {
    let mut set = HashSet::new();
    let base_sub = "SYSTEM\\CurrentControlSet\\Services";
    let root = RegKey::predef(HKEY_LOCAL_MACHINE);
    if let Ok(key) = root.open_subkey_with_flags(base_sub, KEY_READ) {
        for svc in key.enum_keys().flatten() {
            set.insert(format!("HKLM\\{}\\{}", base_sub, svc));
        }
    }
    set
}

#[cfg(windows)]
fn snapshot_scheduled_tasks() -> HashSet<String> {
    enumerate_third_party_scheduled_tasks()
        .into_iter()
        .map(|t| t.task_path)
        .collect()
}

#[cfg(windows)]
fn walk_reg_depth(
    key: &RegKey,
    hive: &str,
    prefix: &str,
    flags: u32,
    depth: usize,
    out: &mut HashSet<String>,
) {
    if depth == 0 {
        return;
    }
    for sub in key.enum_keys().flatten() {
        let next_sub = format!("{}\\{}", prefix, sub);
        out.insert(format!("{}\\{}", hive, next_sub));
        if depth > 1 {
            if let Ok(child) = key.open_subkey_with_flags(&sub, flags) {
                walk_reg_depth(&child, hive, &next_sub, flags, depth - 1, out);
            }
        }
    }
}

fn is_tracker_noise_path_with_roots(path: &str, watched_roots_norm: &[String]) -> bool {
    let norm = normalize_fs_path(Path::new(path));
    for root in watched_roots_norm {
        let prefix_win = format!("{}\\", root);
        let prefix_unix = format!("{}/", root);
        if norm.starts_with(&prefix_win) || norm.starts_with(&prefix_unix) {
            let rel = &norm[root.len()..];
            return is_tracker_noise_path(rel);
        }
    }
    is_tracker_noise_path(path)
}

fn is_tracker_noise_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("\\temp\\")
        || lower.ends_with("\\temp")
        || lower.contains("\\ebwebview")
        || lower.contains("\\unbind")
        || lower.contains("\\unbind-data")
        || lower.contains("\\crashdumps")
        || lower.contains("\\d3dscache")
        || lower.contains("\\microsoft\\edge\\user data")
        || lower.contains("\\google\\chrome\\user data")
        || lower.contains("\\windows\\caches")
        || lower.contains("com.unbind.desktop")
        || lower.contains("/application support/unbind")
        || lower.contains("/caches/com.apple.")
        || lower.ends_with("/.ds_store")
        || lower.contains("/private/var/folders/")
}

fn is_tracker_noise_reg(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("\\unbind")
        || lower.contains("\\microsoft\\windows\\currentversion\\explorer\\")
        || lower.contains("\\microsoft\\windows\\shell\\")
}

struct WatchedProcess {
    pid: u32,
    #[cfg(windows)]
    raw_handle: usize,
    #[cfg(target_os = "macos")]
    child: std::process::Child,
}

impl WatchedProcess {
    #[cfg(windows)]
    fn wait_and_close(self) -> Option<i32> {
        use std::ffi::c_void;
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, WaitForSingleObject, INFINITE,
        };
        let handle = HANDLE(self.raw_handle as *mut c_void);
        unsafe {
            let _ = WaitForSingleObject(handle, INFINITE);
            let mut code: u32 = 0;
            let exit_code = if GetExitCodeProcess(handle, &mut code).is_ok() {
                Some(code as i32)
            } else {
                None
            };
            let _ = CloseHandle(handle);
            exit_code
        }
    }

    #[cfg(target_os = "macos")]
    fn wait_and_close(mut self) -> Option<i32> {
        self.child.wait().ok().and_then(|s| s.code())
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    fn wait_and_close(self) -> Option<i32> {
        let _ = self.pid;
        Some(0)
    }
}

#[cfg(windows)]
fn launch_installer_monitored(path: &Path) -> CoreResult<Option<WatchedProcess>> {
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Threading::GetProcessId;
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    if !path.exists() {
        return Err(CoreError::NotFound(format!(
            "Installer not found: {}",
            path.display()
        )));
    }

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("open"),
            lpFile: PCWSTR(wide.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };

        ShellExecuteExW(&mut sei).map_err(|e| {
            CoreError::WinApi(format!("ShellExecuteExW failed to launch installer: {}", e))
        })?;

        if !sei.hProcess.is_invalid() {
            let pid = GetProcessId(sei.hProcess);
            Ok(Some(WatchedProcess {
                pid,
                raw_handle: sei.hProcess.0 as usize,
            }))
        } else {
            Ok(None)
        }
    }
}

#[cfg(target_os = "macos")]
fn launch_installer_monitored(path: &Path) -> CoreResult<Option<WatchedProcess>> {
    if !path.exists() {
        return Err(CoreError::NotFound(format!(
            "Installer not found: {}",
            path.display()
        )));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut cmd = std::process::Command::new("/usr/bin/open");
    if ext == "pkg" || ext == "app" {
        cmd.arg("-W");
    }
    cmd.arg(path);
    let child = cmd.spawn()?;
    let pid = child.id();
    Ok(Some(WatchedProcess { pid, child }))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn launch_installer_monitored(_path: &Path) -> CoreResult<Option<WatchedProcess>> {
    Ok(None)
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
        .unwrap_or("trace");
    let tmp_path = parent.join(format!(".{}.{}.tmp", stem, Uuid::new_v4().simple()));

    let write_res: CoreResult<()> = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        atomic_replace_file(&tmp_path, dest_path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

pub fn save_trace(trace: &InstallTrace, traces_dir: &Path) -> CoreResult<PathBuf> {
    fs::create_dir_all(traces_dir)?;
    let path = traces_dir.join(format!("{}.ubtrace.json", trace.id));
    let json = serde_json::to_string_pretty(trace)?;
    atomic_write_bytes(&path, json.as_bytes())?;
    Ok(path)
}

pub fn load_all_traces(traces_dir: &Path) -> Vec<InstallTrace> {
    let Ok(entries) = fs::read_dir(traces_dir) else {
        return Vec::new();
    };
    let mut traces = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.ends_with(".ubtrace.json"))
            .unwrap_or(false)
        {
            continue;
        }
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(trace) = serde_json::from_str::<InstallTrace>(&content) {
                traces.push(trace);
            }
        }
    }
    traces.sort_by(|a, b| b.completed_at.cmp(&a.completed_at));
    traces
}

pub fn load_trace_by_id(traces_dir: &Path, trace_id: &str) -> Option<InstallTrace> {
    let path = traces_dir.join(format!("{}.ubtrace.json", trace_id));
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

pub fn delete_trace_file(traces_dir: &Path, trace_id: &str) -> CoreResult<()> {
    let path = traces_dir.join(format!("{}.ubtrace.json", trace_id));
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Export an existing InstallTrace to a user-selected `.ubtrace.json` file.
pub fn export_trace_to_file(
    traces_dir: &Path,
    trace_id: &str,
    output_path: &Path,
) -> CoreResult<()> {
    let trace = load_trace_by_id(traces_dir, trace_id)
        .ok_or_else(|| CoreError::NotFound(format!("Trace '{}' not found", trace_id)))?;
    let json = serde_json::to_string_pretty(&trace)?;
    fs::write(output_path, json)?;
    Ok(())
}

/// Import and validate an external `.ubtrace.json` trace file into `traces_dir`.
pub fn import_trace_from_file(input_path: &Path, traces_dir: &Path) -> CoreResult<InstallTrace> {
    let content = fs::read_to_string(input_path)?;
    let mut trace: InstallTrace = serde_json::from_str(&content)
        .map_err(|e| CoreError::InvalidInput(format!("Invalid .ubtrace.json format: {}", e)))?;
    if trace.app_name.trim().is_empty() {
        return Err(CoreError::InvalidInput(
            "Trace file is missing appName".to_string(),
        ));
    }
    // Always assign a fresh safe UUID if missing or colliding with an existing trace.
    let target_exists = !trace.id.trim().is_empty()
        && traces_dir
            .join(format!("{}.ubtrace.json", trace.id))
            .exists();
    if trace.id.trim().is_empty()
        || target_exists
        || trace.id.contains(['/', '\\', '.', ':'])
    {
        trace.id = Uuid::new_v4().to_string();
    }
    save_trace(&trace, traces_dir)?;
    Ok(trace)
}

fn resolve_path_entries<'a>(
    entries: &'a [TrackedPathEntry],
    legacy_paths: &'a [String],
) -> Vec<(&'a str, TrackProvenance)> {
    if !entries.is_empty() {
        entries
            .iter()
            .map(|e| (e.path.as_str(), e.provenance))
            .collect()
    } else {
        legacy_paths
            .iter()
            .map(|p| (p.as_str(), TrackProvenance::SnapshotDiff))
            .collect()
    }
}

/// Convert an InstallTrace into concrete still-existing LeftoverItems for rollback.
///
/// Only items with confirmed installer process attribution (ETW) and newly created registry items
/// are pre-selected by default. Snapshot-only diffs, modified pre-existing registry values, and
/// unknown-provenance registry writes are never pre-selected for deletion.
pub fn trace_to_leftover_items(trace: &InstallTrace) -> Vec<LeftoverItem> {
    let mut items = Vec::new();
    for (dir, provenance) in resolve_path_entries(&trace.dir_entries, &trace.added_dirs) {
        let p = Path::new(dir);
        if p.exists() && !is_protected_path(p) {
            let attributed = provenance.is_confirmed_installer_attributed();
            items.push(LeftoverItem {
                id: Uuid::new_v4().to_string(),
                kind: LeftoverKind::Directory,
                path: dir.to_string(),
                value_name: None,
                size_bytes: compute_dir_size_bounded(p, 3000),
                confidence: if attributed {
                    ConfidenceLevel::High
                } else {
                    ConfidenceLevel::Medium
                },
                reason: if attributed {
                    "Directory created by monitored installer process".to_string()
                } else {
                    "Directory appeared in snapshot diff (unconfirmed source)".to_string()
                },
                reason_code: if attributed {
                    "tracked_install_etw".to_string()
                } else {
                    "tracked_snapshot_diff".to_string()
                },
                reason_param: None,
                selected_by_default: attributed,
                requires_elevation: path_likely_needs_elevation(p),
                provenance: Some(provenance),
                reg_action: None,
                previous_reg_value: None,
            });
        }
    }
    for (file, provenance) in resolve_path_entries(&trace.file_entries, &trace.added_files) {
        let p = Path::new(file);
        if p.exists() && p.is_file() && !is_protected_path(p) {
            #[cfg(target_os = "macos")]
            let kind = crate::uninstaller::macos_leftover::classify_macos_file_kind(p);
            #[cfg(not(target_os = "macos"))]
            let kind = LeftoverKind::File;
            let attributed = provenance.is_confirmed_installer_attributed();
            items.push(LeftoverItem {
                id: Uuid::new_v4().to_string(),
                kind,
                path: file.to_string(),
                value_name: None,
                size_bytes: fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                confidence: if attributed {
                    ConfidenceLevel::High
                } else {
                    ConfidenceLevel::Medium
                },
                reason: if attributed {
                    "File created by monitored installer process".to_string()
                } else {
                    "File appeared in snapshot diff (unconfirmed source)".to_string()
                },
                reason_code: if attributed {
                    "tracked_install_etw".to_string()
                } else {
                    "tracked_snapshot_diff".to_string()
                },
                reason_param: None,
                selected_by_default: attributed,
                requires_elevation: path_likely_needs_elevation(p),
                provenance: Some(provenance),
                reg_action: None,
                previous_reg_value: None,
            });
        }
    }
    #[cfg(windows)]
    {
        for (reg_key, provenance) in
            resolve_path_entries(&trace.registry_key_entries, &trace.added_registry_keys)
        {
            if let Some((hive, sub)) = split_registry_path(reg_key) {
                if !is_protected_registry_key(&hive, &sub) {
                    if let Ok(root) = open_predef_hive(&hive) {
                        if root.open_subkey_with_flags(&sub, KEY_READ).is_ok() {
                            let attributed = provenance.is_confirmed_installer_attributed();
                            items.push(LeftoverItem {
                                id: Uuid::new_v4().to_string(),
                                kind: LeftoverKind::RegistryKey,
                                path: reg_key.to_string(),
                                value_name: None,
                                size_bytes: 0,
                                confidence: if attributed {
                                    ConfidenceLevel::High
                                } else {
                                    ConfidenceLevel::Medium
                                },
                                reason: if attributed {
                                    "Registry key created by monitored installer process"
                                        .to_string()
                                } else {
                                    "Registry key appeared in snapshot diff (unconfirmed source)"
                                        .to_string()
                                },
                                reason_code: if attributed {
                                    "tracked_install_etw".to_string()
                                } else {
                                    "tracked_snapshot_diff".to_string()
                                },
                                reason_param: None,
                                selected_by_default: attributed,
                                requires_elevation: hive.eq_ignore_ascii_case("HKLM"),
                                provenance: Some(provenance),
                                reg_action: Some(RegistryCleanupAction::Delete),
                                previous_reg_value: None,
                            });
                        }
                    }
                }
            }
        }
        for rv in &trace.added_registry_values {
            if let Some((hive, sub)) = split_registry_path(&rv.key_path) {
                if let Ok(root) = open_predef_hive(&hive) {
                    if let Ok(k) = root
                        .open_subkey_with_flags(&sub, KEY_READ | KEY_WOW64_64KEY)
                        .or_else(|_| root.open_subkey_with_flags(&sub, KEY_READ | KEY_WOW64_32KEY))
                    {
                        if k.get_raw_value(&rv.value_name).is_ok() {
                            let (
                                confidence,
                                selected_by_default,
                                reason,
                                reason_code,
                                reason_param,
                                reg_action,
                                previous_reg_value,
                            ) = match rv.change_kind {
                                RegValueChangeKind::Created => {
                                    let attributed = rv.provenance.is_confirmed_installer_attributed();
                                    (
                                        if attributed {
                                            ConfidenceLevel::High
                                        } else {
                                            ConfidenceLevel::Medium
                                        },
                                        attributed,
                                        if attributed {
                                            "Registry value created by monitored installer process"
                                                .to_string()
                                        } else {
                                            "Registry value appeared in snapshot diff (unconfirmed source)"
                                                .to_string()
                                        },
                                        if attributed {
                                            "tracked_install_etw".to_string()
                                        } else {
                                            "tracked_snapshot_diff".to_string()
                                        },
                                        None,
                                        Some(RegistryCleanupAction::Delete),
                                        None,
                                    )
                                }
                                RegValueChangeKind::Modified => (
                                    ConfidenceLevel::Medium,
                                    false,
                                    "Pre-existing registry value modified during installation (restore previous value instead of deleting)"
                                        .to_string(),
                                    "tracked_reg_value_modified".to_string(),
                                    rv.previous_value.as_ref().map(|p| p.display_preview.clone()),
                                    Some(RegistryCleanupAction::RestorePreviousValue),
                                    rv.previous_value.clone(),
                                ),
                                RegValueChangeKind::Unknown => (
                                    ConfidenceLevel::Medium,
                                    false,
                                    "Registry value written in pre-existing key without baseline (may overwrite an existing setting)"
                                        .to_string(),
                                    "tracked_reg_value_unknown".to_string(),
                                    None,
                                    Some(RegistryCleanupAction::Delete),
                                    None,
                                ),
                            };

                            items.push(LeftoverItem {
                                id: Uuid::new_v4().to_string(),
                                kind: LeftoverKind::RegistryValue,
                                path: rv.key_path.clone(),
                                value_name: Some(rv.value_name.clone()),
                                size_bytes: 0,
                                confidence,
                                reason,
                                reason_code,
                                reason_param,
                                selected_by_default,
                                requires_elevation: hive.eq_ignore_ascii_case("HKLM"),
                                provenance: Some(rv.provenance),
                                reg_action,
                                previous_reg_value,
                            });
                        }
                    }
                }
            }
        }
        for (svc, provenance) in resolve_path_entries(&trace.service_entries, &trace.added_services)
        {
            if let Some((hive, sub)) = split_registry_path(svc) {
                if let Ok(root) = open_predef_hive(&hive) {
                    if root.open_subkey_with_flags(&sub, KEY_READ).is_ok() {
                        let attributed = provenance.is_confirmed_installer_attributed();
                        items.push(LeftoverItem {
                            id: Uuid::new_v4().to_string(),
                            kind: LeftoverKind::Service,
                            path: svc.to_string(),
                            value_name: None,
                            size_bytes: 0,
                            confidence: if attributed {
                                ConfidenceLevel::High
                            } else {
                                ConfidenceLevel::Medium
                            },
                            reason: if attributed {
                                "Service created by monitored installer process".to_string()
                            } else {
                                "Service appeared in snapshot diff (unconfirmed source)".to_string()
                            },
                            reason_code: if attributed {
                                "tracked_service".to_string()
                            } else {
                                "tracked_snapshot_diff".to_string()
                            },
                            reason_param: None,
                            selected_by_default: attributed,
                            requires_elevation: true,
                            provenance: Some(provenance),
                            reg_action: None,
                            previous_reg_value: None,
                        });
                    }
                }
            }
        }
        for (task, provenance) in
            resolve_path_entries(&trace.scheduled_task_entries, &trace.added_scheduled_tasks)
        {
            let attributed = provenance.is_confirmed_installer_attributed();
            items.push(LeftoverItem {
                id: Uuid::new_v4().to_string(),
                kind: LeftoverKind::ScheduledTask,
                path: task.to_string(),
                value_name: None,
                size_bytes: 0,
                confidence: if attributed {
                    ConfidenceLevel::High
                } else {
                    ConfidenceLevel::Medium
                },
                reason: if attributed {
                    "Scheduled task created by monitored installer process".to_string()
                } else {
                    "Scheduled task appeared in snapshot diff (unconfirmed source)".to_string()
                },
                reason_code: if attributed {
                    "tracked_task".to_string()
                } else {
                    "tracked_snapshot_diff".to_string()
                },
                reason_param: None,
                selected_by_default: attributed,
                requires_elevation: true,
                provenance: Some(provenance),
                reg_action: None,
                previous_reg_value: None,
            });
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[cfg(windows)]
    #[test]
    fn test_trace_diff_persistence_and_import_export() {
        let dir = tempdir().unwrap();
        let run_key = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
        let before = SystemSnapshot {
            dirs: HashSet::from(["C:\\Program Files\\Existing".to_string()]),
            files: HashSet::new(),
            reg_keys: HashSet::from(["HKCU\\Software\\Existing".to_string()]),
            reg_values: HashMap::new(),
            snapshotted_reg_value_keys: HashSet::from([run_key.to_lowercase()]),
            services: HashSet::from(["HKLM\\SYSTEM\\CurrentControlSet\\Services\\OldSvc".to_string()]),
            scheduled_tasks: HashSet::new(),
        };
        let mut after_reg_values = HashMap::new();
        after_reg_values.insert(
            (run_key.to_lowercase(), "newtrackedapp".to_string()),
            SnapshotRegValue {
                key_path: run_key.to_string(),
                value_name: "NewTrackedApp".to_string(),
                data: CapturedRegValueData {
                    value_type: 1,
                    data_base64: "QQAA".to_string(),
                    display_preview: "A".to_string(),
                },
            },
        );
        let after = SystemSnapshot {
            dirs: HashSet::from([
                "C:\\Program Files\\Existing".to_string(),
                "C:\\Program Files\\NewTrackedApp".to_string(),
                "C:\\Program Files\\NewTrackedApp\\sub".to_string(),
            ]),
            files: HashSet::from([
                "C:\\Program Files\\NewTrackedApp\\app.exe".to_string(),
                "C:\\Users\\Test\\Desktop\\NewTrackedApp.lnk".to_string(),
            ]),
            reg_keys: HashSet::from([
                "HKCU\\Software\\Existing".to_string(),
                "HKCU\\Software\\NewTrackedApp".to_string(),
                "HKCU\\Software\\NewTrackedApp\\Settings".to_string(),
            ]),
            reg_values: after_reg_values,
            snapshotted_reg_value_keys: HashSet::from([run_key.to_lowercase()]),
            services: HashSet::from([
                "HKLM\\SYSTEM\\CurrentControlSet\\Services\\OldSvc".to_string(),
                "HKLM\\SYSTEM\\CurrentControlSet\\Services\\NewTrackedSvc".to_string(),
            ]),
            scheduled_tasks: HashSet::from(["\\NewTrackedUpdater".to_string()]),
        };

        let meta = ActiveTrackSession {
            session_id: "s1".into(),
            app_name: "NewTrackedApp".into(),
            installer_path: "C:\\Downloads\\setup.exe".into(),
            started_at: Utc::now().to_rfc3339(),
            baseline_dir_count: 1,
            baseline_file_count: 0,
            baseline_reg_count: 1,
            watched_roots: vec!["D:\\CustomApps".into()],
            installer_pid: None,
            installer_exited: false,
            track_mode: TrackMode::HybridSnapshot,
            etw_active: false,
            tracked_pid_count: 0,
            captured_file_count: 0,
            captured_reg_count: 0,
            pending_save: false,
        };

        let trace = compute_trace_diff(&meta, &before, &after);
        assert_eq!(trace.added_dirs, vec!["C:\\Program Files\\NewTrackedApp"]);
        assert_eq!(
            trace.added_files,
            vec!["C:\\Users\\Test\\Desktop\\NewTrackedApp.lnk"]
        );
        assert_eq!(trace.added_registry_keys, vec!["HKCU\\Software\\NewTrackedApp"]);
        assert_eq!(trace.added_registry_values.len(), 1);
        assert_eq!(
            trace.added_registry_values[0].change_kind,
            RegValueChangeKind::Created
        );
        assert_eq!(
            trace.added_services,
            vec!["HKLM\\SYSTEM\\CurrentControlSet\\Services\\NewTrackedSvc"]
        );
        assert_eq!(trace.added_scheduled_tasks, vec!["\\NewTrackedUpdater"]);

        save_trace(&trace, dir.path()).unwrap();
        let loaded = load_all_traces(dir.path());
        assert_eq!(loaded.len(), 1);

        // Verify export & import assign non-colliding ID
        let exported = dir.path().join("shared.ubtrace.json");
        export_trace_to_file(dir.path(), &trace.id, &exported).unwrap();
        assert!(exported.exists());

        let imported = import_trace_from_file(&exported, dir.path()).unwrap();
        assert_ne!(imported.id, trace.id);
        assert_eq!(imported.app_name, "NewTrackedApp");
    }

    #[test]
    fn test_etw_fusion_prunes_self_deleted_temp_files_and_keeps_persisted() {
        let dir = tempdir().unwrap();
        let kept_file = dir.path().join("kept_app_file.bin");
        fs::write(&kept_file, b"persisted-payload").unwrap();
        let vanished_file = dir.path().join("self_deleted_setup.tmp");
        // Never created (simulates installer self-deleting extracted temp payload before finish).

        let empty = SystemSnapshot::default();
        let meta = ActiveTrackSession {
            session_id: "etw-s1".into(),
            app_name: "EtwDemo".into(),
            installer_path: "C:\\Downloads\\etw_setup.exe".into(),
            started_at: Utc::now().to_rfc3339(),
            baseline_dir_count: 0,
            baseline_file_count: 0,
            baseline_reg_count: 0,
            watched_roots: vec![dir.path().to_string_lossy().to_string()],
            installer_pid: Some(4321),
            installer_exited: true,
            track_mode: TrackMode::EtwRealtime,
            etw_active: true,
            tracked_pid_count: 2,
            captured_file_count: 2,
            captured_reg_count: 0,
            pending_save: false,
        };

        let etw = EtwCaptureResult {
            added_files: vec![
                kept_file.to_string_lossy().to_string(),
                vanished_file.to_string_lossy().to_string(),
            ],
            added_dirs: Vec::new(),
            added_registry_keys: Vec::new(),
            added_registry_values: Vec::new(),
            tracked_pids: vec![4321, 4322],
            total_events: 42,
        };

        let trace = compute_trace_diff_fused(&meta, &empty, &empty, Some(&etw));
        assert_eq!(trace.track_mode, TrackMode::EtwRealtime);
        assert_eq!(trace.etw_event_count, 42);
        assert!(trace
            .added_files
            .iter()
            .any(|f| f.contains("kept_app_file.bin")));
        assert!(!trace
            .added_files
            .iter()
            .any(|f| f.contains("self_deleted_setup.tmp")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_snapshot_diff_and_leftover_classification() {
        let dir = tempdir().unwrap();
        let app_dir = dir.path().join("TrackedMacApp.app");
        let agent_dir = dir.path().join("LaunchAgents");
        let daemon_dir = dir.path().join("LaunchDaemons");
        let prefs_dir = dir.path().join("Preferences");
        fs::create_dir_all(app_dir.join("Contents")).unwrap();
        fs::create_dir_all(&agent_dir).unwrap();
        fs::create_dir_all(&daemon_dir).unwrap();
        fs::create_dir_all(&prefs_dir).unwrap();

        let agent_plist = agent_dir.join("com.example.tracked.agent.plist");
        let daemon_plist = daemon_dir.join("com.example.tracked.daemon.plist");
        let pref_plist = prefs_dir.join("com.example.tracked.plist");
        fs::write(&agent_plist, b"<plist/>").unwrap();
        fs::write(&daemon_plist, b"<plist/>").unwrap();
        fs::write(&pref_plist, b"<plist/>").unwrap();

        let before = SystemSnapshot::default();
        let after = SystemSnapshot {
            dirs: HashSet::from([
                app_dir.to_string_lossy().to_string(),
                app_dir.join("Contents").to_string_lossy().to_string(),
            ]),
            files: HashSet::from([
                agent_plist.to_string_lossy().to_string(),
                daemon_plist.to_string_lossy().to_string(),
                pref_plist.to_string_lossy().to_string(),
            ]),
            ..SystemSnapshot::default()
        };

        let meta = ActiveTrackSession {
            session_id: "mac-s1".into(),
            app_name: "TrackedMacApp".into(),
            installer_path: "/tmp/TrackedMacApp.dmg".into(),
            started_at: Utc::now().to_rfc3339(),
            baseline_dir_count: 0,
            baseline_file_count: 0,
            baseline_reg_count: 0,
            watched_roots: Vec::new(),
            installer_pid: None,
            installer_exited: false,
            track_mode: TrackMode::HybridSnapshot,
            etw_active: false,
            tracked_pid_count: 0,
            captured_file_count: 0,
            captured_reg_count: 0,
            pending_save: false,
        };

        let trace = compute_trace_diff(&meta, &before, &after);
        // Nested Contents dir collapses into TrackedMacApp.app.
        assert_eq!(trace.added_dirs.len(), 1);
        assert_eq!(trace.added_files.len(), 3);

        let leftovers = trace_to_leftover_items(&trace);
        assert!(leftovers.iter().any(|i| i.kind == LeftoverKind::Directory));
        assert!(leftovers.iter().any(|i| i.kind == LeftoverKind::LaunchAgent));
        assert!(leftovers.iter().any(|i| i.kind == LeftoverKind::LaunchDaemon));
        assert!(leftovers.iter().any(|i| i.kind == LeftoverKind::PreferencePlist));
    }

    #[test]
    fn test_install_rollback_only_preselects_installer_attributed_files() {
        let sandbox = tempdir().unwrap();
        let desktop_dir = sandbox.path().join("Desktop");
        let app_dir = sandbox.path().join("ProgramFiles").join("DemoTool");
        let unrelated_dir = sandbox.path().join("ProgramFiles").join("OtherApp");
        fs::create_dir_all(&desktop_dir).unwrap();
        fs::create_dir_all(sandbox.path().join("ProgramFiles")).unwrap();

        let before = SystemSnapshot {
            dirs: HashSet::from([
                desktop_dir.to_string_lossy().to_string(),
                sandbox.path().join("ProgramFiles").to_string_lossy().to_string(),
            ]),
            ..SystemSnapshot::default()
        };

        // Installer creates AppDir\demo.exe and Desktop\DemoTool.lnk (attributed via ETW).
        fs::create_dir_all(&app_dir).unwrap();
        let installer_exe = app_dir.join("demo.exe");
        fs::write(&installer_exe, b"installer-binary").unwrap();
        let installer_shortcut = desktop_dir.join("DemoTool.lnk");
        fs::write(&installer_shortcut, b"installer-shortcut").unwrap();

        // Another unrelated process creates Desktop\UserNotes.docx and OtherApp\doc.txt during the same window.
        let unrelated_doc = desktop_dir.join("UserNotes.docx");
        fs::write(&unrelated_doc, b"my-important-document").unwrap();
        fs::create_dir_all(&unrelated_dir).unwrap();
        let unrelated_app_file = unrelated_dir.join("doc.txt");
        fs::write(&unrelated_app_file, b"unrelated-data").unwrap();

        let after = SystemSnapshot {
            dirs: HashSet::from([
                desktop_dir.to_string_lossy().to_string(),
                sandbox.path().join("ProgramFiles").to_string_lossy().to_string(),
                app_dir.to_string_lossy().to_string(),
                unrelated_dir.to_string_lossy().to_string(),
            ]),
            files: HashSet::from([
                installer_exe.to_string_lossy().to_string(),
                installer_shortcut.to_string_lossy().to_string(),
                unrelated_doc.to_string_lossy().to_string(),
                unrelated_app_file.to_string_lossy().to_string(),
            ]),
            ..SystemSnapshot::default()
        };

        let meta = ActiveTrackSession {
            session_id: "prov-s1".into(),
            app_name: "DemoTool".into(),
            installer_path: "C:\\Downloads\\demo_setup.exe".into(),
            started_at: Utc::now().to_rfc3339(),
            baseline_dir_count: 2,
            baseline_file_count: 0,
            baseline_reg_count: 0,
            watched_roots: vec![sandbox.path().to_string_lossy().to_string()],
            installer_pid: Some(5000),
            installer_exited: true,
            track_mode: TrackMode::EtwRealtime,
            etw_active: true,
            tracked_pid_count: 1,
            captured_file_count: 3,
            captured_reg_count: 0,
            pending_save: false,
        };

        let etw = EtwCaptureResult {
            added_dirs: vec![app_dir.to_string_lossy().to_string()],
            added_files: vec![
                installer_exe.to_string_lossy().to_string(),
                installer_shortcut.to_string_lossy().to_string(),
            ],
            added_registry_keys: Vec::new(),
            added_registry_values: Vec::new(),
            tracked_pids: vec![5000],
            total_events: 15,
        };

        let trace = compute_trace_diff_fused(&meta, &before, &after, Some(&etw));
        let leftovers = trace_to_leftover_items(&trace);

        let inst_dir_item = leftovers
            .iter()
            .find(|i| i.path.eq_ignore_ascii_case(&app_dir.to_string_lossy()))
            .expect("Installer directory must be present");
        assert_eq!(inst_dir_item.provenance, Some(TrackProvenance::Both));
        assert_eq!(inst_dir_item.confidence, ConfidenceLevel::High);
        assert!(inst_dir_item.selected_by_default);

        let inst_lnk_item = leftovers
            .iter()
            .find(|i| i.path.eq_ignore_ascii_case(&installer_shortcut.to_string_lossy()))
            .expect("Installer shortcut must be present");
        assert_eq!(inst_lnk_item.provenance, Some(TrackProvenance::Both));
        assert_eq!(inst_lnk_item.confidence, ConfidenceLevel::High);
        assert!(inst_lnk_item.selected_by_default);

        let unrelated_doc_item = leftovers
            .iter()
            .find(|i| i.path.eq_ignore_ascii_case(&unrelated_doc.to_string_lossy()))
            .expect("Unrelated desktop file should still be visible for review");
        assert_eq!(unrelated_doc_item.provenance, Some(TrackProvenance::SnapshotDiff));
        assert_eq!(unrelated_doc_item.confidence, ConfidenceLevel::Medium);
        assert!(
            !unrelated_doc_item.selected_by_default,
            "Unrelated file created during install window must NOT be pre-selected"
        );

        let unrelated_dir_item = leftovers
            .iter()
            .find(|i| i.path.eq_ignore_ascii_case(&unrelated_dir.to_string_lossy()))
            .expect("Unrelated dir should be visible for review");
        assert_eq!(unrelated_dir_item.provenance, Some(TrackProvenance::SnapshotDiff));
        assert!(!unrelated_dir_item.selected_by_default);

        // Snapshot-only mode (no ETW attribution) must never auto-select unattributed files either.
        let snap_trace = compute_trace_diff(&meta, &before, &after);
        let snap_leftovers = trace_to_leftover_items(&snap_trace);
        assert!(
            snap_leftovers.iter().all(|i| !i.selected_by_default),
            "Snapshot-only diff items without process attribution must not be pre-selected"
        );
    }

    #[cfg(windows)]
    #[test]
    fn test_install_rollback_preserves_updated_preexisting_reg_value_and_deletes_created_value() {
        struct RegCleanupGuard(String);
        impl Drop for RegCleanupGuard {
            fn drop(&mut self) {
                let hkcu = RegKey::predef(HKEY_CURRENT_USER);
                let _ = hkcu.delete_subkey_all(&self.0);
            }
        }

        let backup_dir = tempdir().unwrap();
        let snap_subkey = format!("Software\\UbTrackerSnap_{}", Uuid::new_v4().simple());
        let unsnap_subkey = format!("Software\\UbTrackerUnsnap_{}", Uuid::new_v4().simple());
        let _guard1 = RegCleanupGuard(snap_subkey.clone());
        let _guard2 = RegCleanupGuard(unsnap_subkey.clone());

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (sk, _) = hkcu.create_subkey(&snap_subkey).unwrap();
        sk.set_value("ExistingTheme", &"OriginalLight").unwrap();
        sk.set_value("ExistingTimeout", &15u32).unwrap();
        drop(sk);

        let (uk, _) = hkcu.create_subkey(&unsnap_subkey).unwrap();
        uk.set_value("SharedPref", &"KeepMe").unwrap();
        drop(uk);

        let snap_full = format!("HKCU\\{}", snap_subkey);
        let unsnap_full = format!("HKCU\\{}", unsnap_subkey);

        // Capture BEFORE snapshot covering snap_full (like Run/Environment), while unsnap_full is NOT snapshotted.
        let mut before = SystemSnapshot::default();
        before.reg_keys.insert(snap_full.clone());
        before.reg_keys.insert(unsnap_full.clone());
        snapshot_reg_values_for_key(
            &snap_full,
            &mut before.reg_values,
            &mut before.snapshotted_reg_value_keys,
        );

        // Simulate installer actions:
        // 1. Overwrites pre-existing values in snap_full
        // 2. Creates a brand-new value in snap_full
        // 3. Overwrites pre-existing value in unsnap_full (ETW sees SetValueKey only)
        let sk_mut = hkcu.open_subkey_with_flags(&snap_subkey, KEY_WRITE).unwrap();
        sk_mut.set_value("ExistingTheme", &"InstallerDark").unwrap();
        sk_mut.set_value("ExistingTimeout", &99u32).unwrap();
        sk_mut.set_value("TrulyNewValue", &"C:\\Demo\\app.exe").unwrap();
        drop(sk_mut);

        let uk_mut = hkcu.open_subkey_with_flags(&unsnap_subkey, KEY_WRITE).unwrap();
        uk_mut.set_value("SharedPref", &"InstallerChanged").unwrap();
        drop(uk_mut);

        let mut after = SystemSnapshot::default();
        after.reg_keys.insert(snap_full.clone());
        after.reg_keys.insert(unsnap_full.clone());
        snapshot_reg_values_for_key(
            &snap_full,
            &mut after.reg_values,
            &mut after.snapshotted_reg_value_keys,
        );

        let meta = ActiveTrackSession {
            session_id: "reg-s1".into(),
            app_name: "RegDemo".into(),
            installer_path: "C:\\Downloads\\regdemo.exe".into(),
            started_at: Utc::now().to_rfc3339(),
            baseline_dir_count: 0,
            baseline_file_count: 0,
            baseline_reg_count: 2,
            watched_roots: Vec::new(),
            installer_pid: Some(7777),
            installer_exited: true,
            track_mode: TrackMode::EtwRealtime,
            etw_active: true,
            tracked_pid_count: 1,
            captured_file_count: 0,
            captured_reg_count: 4,
            pending_save: false,
        };

        let etw = EtwCaptureResult {
            added_dirs: Vec::new(),
            added_files: Vec::new(),
            added_registry_keys: Vec::new(),
            added_registry_values: vec![
                TrackedRegValue {
                    key_path: snap_full.clone(),
                    value_name: "ExistingTheme".into(),
                    provenance: TrackProvenance::EtwProcessTree,
                    change_kind: RegValueChangeKind::Unknown,
                    previous_value: None,
                },
                TrackedRegValue {
                    key_path: snap_full.clone(),
                    value_name: "ExistingTimeout".into(),
                    provenance: TrackProvenance::EtwProcessTree,
                    change_kind: RegValueChangeKind::Unknown,
                    previous_value: None,
                },
                TrackedRegValue {
                    key_path: snap_full.clone(),
                    value_name: "TrulyNewValue".into(),
                    provenance: TrackProvenance::EtwProcessTree,
                    change_kind: RegValueChangeKind::Unknown,
                    previous_value: None,
                },
                TrackedRegValue {
                    key_path: unsnap_full.clone(),
                    value_name: "SharedPref".into(),
                    provenance: TrackProvenance::EtwProcessTree,
                    change_kind: RegValueChangeKind::Unknown,
                    previous_value: None,
                },
            ],
            tracked_pids: vec![7777],
            total_events: 10,
        };

        let trace = compute_trace_diff_fused(&meta, &before, &after, Some(&etw));

        let theme_rv = trace
            .added_registry_values
            .iter()
            .find(|v| v.value_name == "ExistingTheme")
            .unwrap();
        assert_eq!(theme_rv.change_kind, RegValueChangeKind::Modified);
        assert!(theme_rv.previous_value.is_some());

        let new_rv = trace
            .added_registry_values
            .iter()
            .find(|v| v.value_name == "TrulyNewValue")
            .unwrap();
        assert_eq!(new_rv.change_kind, RegValueChangeKind::Created);
        assert_eq!(new_rv.provenance, TrackProvenance::Both);

        let unsnap_rv = trace
            .added_registry_values
            .iter()
            .find(|v| v.value_name == "SharedPref")
            .unwrap();
        assert_eq!(unsnap_rv.change_kind, RegValueChangeKind::Unknown);
        assert!(unsnap_rv.previous_value.is_none());

        let leftovers = trace_to_leftover_items(&trace);
        let new_item = leftovers
            .iter()
            .find(|i| i.value_name.as_deref() == Some("TrulyNewValue"))
            .unwrap();
        assert!(new_item.selected_by_default);
        assert_eq!(new_item.confidence, ConfidenceLevel::High);
        assert_eq!(new_item.reg_action, Some(RegistryCleanupAction::Delete));

        let theme_item = leftovers
            .iter()
            .find(|i| i.value_name.as_deref() == Some("ExistingTheme"))
            .unwrap();
        assert!(!theme_item.selected_by_default);
        assert_eq!(
            theme_item.reg_action,
            Some(RegistryCleanupAction::RestorePreviousValue)
        );
        assert!(theme_item.previous_reg_value.is_some());

        let timeout_item = leftovers
            .iter()
            .find(|i| i.value_name.as_deref() == Some("ExistingTimeout"))
            .unwrap();
        assert!(!timeout_item.selected_by_default);
        assert_eq!(
            timeout_item.reg_action,
            Some(RegistryCleanupAction::RestorePreviousValue)
        );

        let unsnap_item = leftovers
            .iter()
            .find(|i| i.value_name.as_deref() == Some("SharedPref"))
            .unwrap();
        assert!(
            !unsnap_item.selected_by_default,
            "Unknown-provenance registry write must never be default-deleted"
        );

        // Step 1: Running rollback with default selection deletes ONLY TrulyNewValue.
        let default_chosen: Vec<LeftoverItem> = leftovers
            .iter()
            .filter(|i| i.selected_by_default)
            .cloned()
            .collect();
        assert_eq!(default_chosen.len(), 1);
        let opts = crate::models::CleanupOptions {
            use_recycle_bin: false,
            backup_registry: true,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };
        let default_report = crate::uninstaller::execute_cleanup(
            "RegDemo",
            &default_chosen,
            &opts,
            backup_dir.path(),
        )
        .unwrap();
        assert_eq!(default_report.succeeded, 1);

        let sk_read = hkcu.open_subkey(&snap_subkey).unwrap();
        assert!(sk_read.get_raw_value("TrulyNewValue").is_err());
        assert_eq!(
            sk_read.get_value::<String, _>("ExistingTheme").unwrap(),
            "InstallerDark"
        );
        let uk_read = hkcu.open_subkey(&unsnap_subkey).unwrap();
        assert_eq!(
            uk_read.get_value::<String, _>("SharedPref").unwrap(),
            "InstallerChanged"
        );

        // Step 2: Explicitly rolling back the Modified items restores their exact original values!
        let restore_chosen = vec![theme_item.clone(), timeout_item.clone()];
        let restore_report = crate::uninstaller::execute_cleanup(
            "RegDemoRestore",
            &restore_chosen,
            &opts,
            backup_dir.path(),
        )
        .unwrap();
        assert_eq!(restore_report.succeeded, 2);
        assert_eq!(restore_report.failed, 0);
        assert_eq!(
            sk_read.get_value::<String, _>("ExistingTheme").unwrap(),
            "OriginalLight"
        );
        assert_eq!(sk_read.get_value::<u32, _>("ExistingTimeout").unwrap(), 15u32);
    }

    #[test]
    fn test_tracker_save_failure_retains_pending_result_and_succeeds_on_retry() {
        let sandbox = tempdir().unwrap();
        let watched = sandbox.path().join("WatchedApps");
        fs::create_dir_all(&watched).unwrap();

        let mgr = TrackerManager::new();
        let sess = mgr
            .start_session_with_mode(
                Some("retry-sess-1".to_string()),
                "RetryDemoApp",
                "",
                false,
                &[watched.to_string_lossy().to_string()],
                TrackMode::HybridSnapshot,
                false,
                None,
            )
            .unwrap();

        // Simulate installer creating a file inside watched dir.
        let installed_dir = watched.join("RetryDemoApp");
        fs::create_dir_all(&installed_dir).unwrap();
        let installed_file = installed_dir.join("main.exe");
        fs::write(&installed_file, b"payload-123").unwrap();

        let after_snap = SystemSnapshot {
            dirs: HashSet::from([installed_dir.to_string_lossy().to_string()]),
            files: HashSet::from([installed_file.to_string_lossy().to_string()]),
            ..SystemSnapshot::default()
        };

        // Block traces_dir by placing a regular file at that exact path (simulating disk/write error).
        let traces_path = sandbox.path().join("traces_blocked");
        fs::write(&traces_path, b"blocking-file").unwrap();

        let mut snap_calls = 0usize;
        let first_attempt = mgr.finish_session_with_hooks(
            &sess.session_id,
            &traces_path,
            None,
            |_| {
                snap_calls += 1;
                after_snap.clone()
            },
            save_trace,
        );
        assert!(
            first_attempt.is_err(),
            "First save attempt must fail while traces path is blocked"
        );
        assert_eq!(snap_calls, 1);

        // Session and computed pending trace must still be retained!
        assert!(mgr.has_pending_trace(&sess.session_id));
        let active = mgr.active_sessions();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].session_id, sess.session_id);
        assert!(active[0].pending_save);

        // Even if installer directory is modified/removed before retry, retry must reuse the retained pending trace.
        fs::remove_dir_all(&installed_dir).unwrap();

        // Resolve disk error (remove blocking file so traces_path can be created as a directory).
        fs::remove_file(&traces_path).unwrap();

        let retry_trace = mgr
            .finish_session_with_hooks(
                &sess.session_id,
                &traces_path,
                None,
                |_| {
                    snap_calls += 1;
                    SystemSnapshot::default()
                },
                save_trace,
            )
            .expect("Retry save must succeed without re-running installer");

        // Snapshot should NOT have been re-captured on retry; retained trace was persisted directly!
        assert_eq!(snap_calls, 1);
        assert_eq!(retry_trace.app_name, "RetryDemoApp");
        assert!(retry_trace
            .added_dirs
            .iter()
            .any(|d| d.eq_ignore_ascii_case(&installed_dir.to_string_lossy())));

        // Atomic write succeeded -> file is readable and session is now released.
        let loaded = load_trace_by_id(&traces_path, &retry_trace.id)
            .expect("Saved trace JSON must exist and parse cleanly");
        assert_eq!(loaded.id, retry_trace.id);
        assert!(mgr.active_sessions().is_empty());
        assert!(!mgr.has_pending_trace(&sess.session_id));

        // Verify no leftover .tmp files exist in traces_path.
        let leftover_tmps: Vec<_> = fs::read_dir(&traces_path)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty());
    }
}
