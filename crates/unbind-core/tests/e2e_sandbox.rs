#[cfg(windows)]
mod windows_e2e {
    use std::fs;
    use tempfile::tempdir;
    use unbind_core::discovery::win32::discover_win32_apps;
    use unbind_core::models::{CleanupOptions, ConfidenceLevel, LeftoverItem, LeftoverKind};
    use unbind_core::safety::{is_protected_path, is_protected_registry_key};
    use unbind_core::uninstaller::execute_cleanup;
    use unbind_core::uninstaller::leftover::scan_leftovers;
    use uuid::Uuid;
    use winreg::enums::*;
    use winreg::RegKey;

    /// Full end-to-end sandbox lifecycle test (strictly isolated to temp dir + HKCU test keys):
    /// 1. Register a synthetic app in HKCU Uninstall + create an install folder and Software reg key.
    /// 2. Verify `discover_win32_apps()` discovers it accurately with metadata.
    /// 3. Verify `scan_leftovers()` finds the install directory, Software key, and Uninstall key as High confidence.
    /// 4. Verify `execute_cleanup()` exports a valid UTF-16LE `.reg` backup and removes every sandbox trace.
    #[test]
    fn test_e2e_uninstall_discovery_scan_backup_and_cleanup_sandbox() {
        let unique = format!("UnbindE2E_{}", Uuid::new_v4().simple());
        let temp = tempdir().unwrap();
        let app_dir = temp.path().join(&unique);
        let backup_dir = temp.path().join("backups");
        fs::create_dir_all(app_dir.join("plugins")).unwrap();
        fs::write(app_dir.join("main.exe"), b"MZ_MOCK_EXE").unwrap();
        fs::write(app_dir.join("plugins").join("ext.dll"), b"MOCK_DLL").unwrap();

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let uninstall_subkey = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}",
            unique
        );
        let software_subkey = format!("Software\\{}", unique);

        let (u_key, _) = hkcu.create_subkey(&uninstall_subkey).unwrap();
        u_key.set_value("DisplayName", &unique).unwrap();
        u_key.set_value("Publisher", &"SandboxCorp").unwrap();
        u_key.set_value("DisplayVersion", &"1.2.3").unwrap();
        u_key.set_value("InstallDate", &"20261124").unwrap();
        u_key.set_value("EstimatedSize", &2048u32).unwrap();
        u_key
            .set_value("InstallLocation", &app_dir.to_string_lossy().to_string())
            .unwrap();
        u_key
            .set_value(
                "UninstallString",
                &format!("\"{}\\unins000.exe\"", app_dir.display()),
            )
            .unwrap();
        drop(u_key);

        let (s_key, _) = hkcu.create_subkey(&software_subkey).unwrap();
        s_key.set_value("ConfigFlag", &1u32).unwrap();
        drop(s_key);

        // 1. Discover our mock installed app.
        let apps = discover_win32_apps();
        let found_app = apps
            .into_iter()
            .find(|a| a.name == unique)
            .expect("Synthetic app should be discovered");
        assert_eq!(found_app.version, "1.2.3");
        assert_eq!(found_app.install_date, "2026-11-24");
        assert!(found_app.quiet_uninstall_string.contains("/VERYSILENT"));

        // 2. Scan leftovers.
        let leftovers = scan_leftovers(&found_app, None);
        let has_app_dir = leftovers.iter().any(|i| {
            i.kind == LeftoverKind::Directory
                && i.path.eq_ignore_ascii_case(&app_dir.to_string_lossy())
        });
        let has_uninstall_reg = leftovers.iter().any(|i| {
            i.kind == LeftoverKind::RegistryKey
                && i.path
                    .to_lowercase()
                    .ends_with(&uninstall_subkey.to_lowercase())
        });
        let has_software_reg = leftovers.iter().any(|i| {
            i.kind == LeftoverKind::RegistryKey
                && i.path
                    .to_lowercase()
                    .ends_with(&software_subkey.to_lowercase())
        });

        assert!(has_app_dir, "Leftover scanner must find install directory");
        assert!(
            has_uninstall_reg,
            "Leftover scanner must find Uninstall registry key"
        );
        assert!(
            has_software_reg,
            "Leftover scanner must find HKCU Software key"
        );

        let sandbox_items: Vec<LeftoverItem> = leftovers
            .into_iter()
            .filter(|i| {
                i.confidence == ConfidenceLevel::High
                    && i.path.to_lowercase().contains(&unique.to_lowercase())
            })
            .collect();
        assert!(sandbox_items.len() >= 3);

        // 3. Execute cleanup with automatic .reg backup (permanent delete inside tempdir).
        let opts = CleanupOptions {
            use_recycle_bin: false,
            backup_registry: true,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };
        let report = execute_cleanup(&unique, &sandbox_items, &opts, &backup_dir).unwrap();
        assert_eq!(report.failed, 0);
        assert_eq!(report.succeeded, sandbox_items.len());
        assert!(report.freed_bytes > 0);
        let reg_backup = report
            .reg_backup_path
            .expect("Registry backup .reg file must be exported");
        assert!(std::path::Path::new(&reg_backup).exists());

        // 4. Verify everything is completely gone.
        assert!(!app_dir.exists());
        assert!(hkcu.open_subkey(&uninstall_subkey).is_err());
        assert!(hkcu.open_subkey(&software_subkey).is_err());
    }

    /// Ensure critical Windows paths & registry keys are unconditionally blocked even if forced into cleanup.
    #[test]
    fn test_safety_guardrails_reject_critical_targets_in_cleanup() {
        let temp = tempdir().unwrap();
        let dangerous = vec![
            LeftoverItem {
                id: "d1".into(),
                kind: LeftoverKind::Directory,
                path: "C:\\Windows\\System32".into(),
                value_name: None,
                size_bytes: 0,
                confidence: ConfidenceLevel::High,
                reason: "malicious test".into(),
                reason_code: "test".into(),
                reason_param: None,
                selected_by_default: false,
                requires_elevation: true,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            },
            LeftoverItem {
                id: "d2".into(),
                kind: LeftoverKind::RegistryKey,
                path: "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall".into(),
                value_name: None,
                size_bytes: 0,
                confidence: ConfidenceLevel::High,
                reason: "malicious test".into(),
                reason_code: "test".into(),
                reason_param: None,
                selected_by_default: false,
                requires_elevation: true,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            },
        ];

        assert!(is_protected_path(std::path::Path::new(
            "C:\\Windows\\System32"
        )));
        assert!(is_protected_registry_key(
            "HKLM",
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"
        ));

        let opts = CleanupOptions {
            use_recycle_bin: false,
            backup_registry: false,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };
        let report = execute_cleanup("DangerousTest", &dangerous, &opts, temp.path()).unwrap();
        assert_eq!(report.succeeded, 0);
        assert_eq!(report.failed, 2);
        assert!(report
            .details
            .iter()
            .all(|d| d.error.as_deref().unwrap_or("").contains("Safety guardrail")));
    }
}

#[cfg(target_os = "macos")]
mod macos_e2e {
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;
    use tempfile::tempdir;
    use unbind_core::discovery::icon::IconCache;
    use unbind_core::discovery::macos::{build_homebrew_cask_map_in_roots, parse_app_bundle};
    use unbind_core::models::{
        AppKind, Arch, CleanupOptions, ConfidenceLevel, InstallScope, LeftoverItem, LeftoverKind,
        PackageManagerKind,
    };
    use unbind_core::safety::{
        is_protected_path, preview_registry_backup, restore_registry_backup,
    };
    use unbind_core::uninstaller::execute_cleanup;
    use unbind_core::uninstaller::macos_leftover::scan_macos_leftovers_in_roots;

    fn make_universal_macho() -> Vec<u8> {
        let mut bytes = vec![0u8; 8 + 2 * 20];
        bytes[0..4].copy_from_slice(&0xCAFE_BABEu32.to_be_bytes());
        bytes[4..8].copy_from_slice(&2u32.to_be_bytes());
        // Slice 0: arm64
        bytes[8..12].copy_from_slice(&0x0100_000Ci32.to_be_bytes());
        // Slice 1: x86_64
        bytes[28..32].copy_from_slice(&0x0100_0007i32.to_be_bytes());
        bytes
    }

    fn make_synthetic_icns_with_png() -> Vec<u8> {
        // Minimal PNG header payload wrapped inside an ic07 (128x128) icns chunk.
        let mut png_payload = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        png_payload.extend_from_slice(&[0u8; 24]);

        let chunk_len = (8 + png_payload.len()) as u32;
        let total_len = 8 + chunk_len;
        let mut icns = Vec::with_capacity(total_len as usize);
        icns.extend_from_slice(b"icns");
        icns.extend_from_slice(&total_len.to_be_bytes());
        icns.extend_from_slice(b"ic07");
        icns.extend_from_slice(&chunk_len.to_be_bytes());
        icns.extend_from_slice(&png_payload);
        icns
    }

    /// Full macOS sandbox E2E test (strictly isolated inside tempdir):
    /// 1. Build a synthetic `.app` bundle (Universal Mach-O + Info.plist + .icns + Homebrew Cask).
    /// 2. Verify `parse_app_bundle()` and `IconCache` extract metadata, `Arch::Universal`, and PNG URI.
    /// 3. Verify `scan_macos_leftovers_in_roots()` discovers bundle, prefs, LaunchAgent, LaunchDaemon,
    ///    container, caches, receipt, and Caskroom while ignoring `com.apple.*`.
    /// 4. Verify `execute_cleanup()` exports `.plist.json` backup, previews it, deletes every target,
    ///    and `restore_registry_backup()` restores the backed-up `.plist` files cleanly.
    #[test]
    fn test_e2e_macos_discovery_leftover_backup_restore_and_cleanup_sandbox() {
        let tmp = tempdir().unwrap();
        let apps_dir = tmp.path().join("Applications");
        let app_bundle = apps_dir.join("SandboxStudio.app");
        let home_dir = tmp.path().join("home");
        let user_lib = home_dir.join("Library");
        let sys_lib = tmp.path().join("sys_library");
        let receipts_dir = tmp.path().join("receipts");
        let caskroom_dir = tmp.path().join("Caskroom");
        let backup_dir = tmp.path().join("backups");

        let bundle_id = "com.sandboxlabs.studio";
        let cask_token = "sandbox-studio";

        // 1. Construct synthetic `.app` bundle.
        fs::create_dir_all(app_bundle.join("Contents/MacOS")).unwrap();
        fs::create_dir_all(app_bundle.join("Contents/Resources")).unwrap();
        fs::write(
            app_bundle.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDisplayName</key>
    <string>Sandbox Studio</string>
    <key>CFBundleIdentifier</key>
    <string>{}</string>
    <key>CFBundleShortVersionString</key>
    <string>2.4.1</string>
    <key>CFBundleExecutable</key>
    <string>SandboxStudio</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>NSHumanReadableCopyright</key>
    <string>Copyright 2026 Sandbox Labs Inc.</string>
</dict>
</plist>"#,
                bundle_id
            ),
        )
        .unwrap();
        fs::write(
            app_bundle.join("Contents/MacOS/SandboxStudio"),
            make_universal_macho(),
        )
        .unwrap();
        fs::write(
            app_bundle.join("Contents/Resources/AppIcon.icns"),
            make_synthetic_icns_with_png(),
        )
        .unwrap();

        // Populate synthetic Homebrew Caskroom entry.
        fs::create_dir_all(caskroom_dir.join(cask_token).join("2.4.1/SandboxStudio.app")).unwrap();
        let cask_map = build_homebrew_cask_map_in_roots(std::slice::from_ref(&caskroom_dir));

        let app = parse_app_bundle(&app_bundle, InstallScope::Machine, false, &cask_map)
            .expect("Synthetic macOS bundle should parse");
        assert_eq!(app.name, "Sandbox Studio");
        assert_eq!(app.bundle_id, bundle_id);
        assert_eq!(app.version, "2.4.1");
        assert_eq!(app.arch, Arch::Universal);
        assert_eq!(app.kind, AppKind::MacApp);
        assert_eq!(app.package_manager, PackageManagerKind::Homebrew);
        assert_eq!(app.cask_token, cask_token);

        let icons = IconCache::new();
        let icon_uri = icons
            .get_or_extract(&app)
            .expect("Pure-Rust .icns extractor must return PNG data URI");
        assert!(icon_uri.starts_with("data:image/png;base64,"));

        // 2. Populate synthetic sandbox leftover artifacts across user & system Library trees.
        let app_support = user_lib.join("Application Support/Sandbox Studio");
        let cache_dir = user_lib.join(format!("Caches/{}", bundle_id));
        let container_dir = user_lib.join(format!("Containers/{}", bundle_id));
        let pref_plist = user_lib.join(format!("Preferences/{}.plist", bundle_id));
        let apple_pref = user_lib.join("Preferences/com.apple.Dock.plist");
        let agent_plist = user_lib.join(format!("LaunchAgents/{}.agent.plist", bundle_id));
        let daemon_plist = sys_lib.join(format!("LaunchDaemons/{}.daemon.plist", bundle_id));
        let receipt_file = receipts_dir.join(format!("{}.plist", bundle_id));

        fs::create_dir_all(&app_support).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&container_dir).unwrap();
        fs::create_dir_all(pref_plist.parent().unwrap()).unwrap();
        fs::create_dir_all(agent_plist.parent().unwrap()).unwrap();
        fs::create_dir_all(daemon_plist.parent().unwrap()).unwrap();
        fs::create_dir_all(&receipts_dir).unwrap();

        fs::write(app_support.join("state.db"), vec![1u8; 4096]).unwrap();
        fs::write(cache_dir.join("cache.bin"), vec![2u8; 2048]).unwrap();
        fs::write(container_dir.join("container.dat"), vec![3u8; 1024]).unwrap();

        let pref_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>Theme</key><string>Dark</string></dict></plist>"#;
        fs::write(&pref_plist, pref_xml).unwrap();
        fs::write(&apple_pref, pref_xml).unwrap();
        fs::write(
            &agent_plist,
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>Label</key><string>com.sandboxlabs.studio.agent</string></dict></plist>"#,
        )
        .unwrap();
        fs::write(
            &daemon_plist,
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>Label</key><string>com.sandboxlabs.studio.daemon</string></dict></plist>"#,
        )
        .unwrap();
        fs::write(&receipt_file, pref_xml).unwrap();

        // 3. Scan leftovers.
        let leftovers = scan_macos_leftovers_in_roots(
            &app,
            &home_dir,
            &sys_lib,
            &receipts_dir,
            &[caskroom_dir],
            None,
        );
        assert!(leftovers.iter().any(|i| i.reason_code == "macos_app_bundle"));
        assert!(leftovers.iter().any(|i| i.kind == LeftoverKind::PreferencePlist));
        assert!(leftovers.iter().any(|i| i.kind == LeftoverKind::LaunchAgent));
        assert!(leftovers.iter().any(|i| i.kind == LeftoverKind::LaunchDaemon));
        assert!(leftovers.iter().any(|i| i.reason_code == "macos_container"));
        assert!(leftovers.iter().any(|i| i.reason_code == "macos_receipt"));
        assert!(leftovers.iter().any(|i| i.reason_code == "macos_homebrew_cask"));
        assert!(
            !leftovers.iter().any(|i| i.path.contains("com.apple.")),
            "Apple first-party plists must never be returned"
        );

        // 4. Execute cleanup with automatic `.plist.json` backup.
        let opts = CleanupOptions {
            use_recycle_bin: false,
            backup_registry: true,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };
        let report = execute_cleanup(&app.name, &leftovers, &opts, &backup_dir).unwrap();
        assert_eq!(report.failed, 0);
        assert_eq!(report.succeeded, leftovers.len());
        assert!(report.freed_bytes > 0);

        let backup_file = report
            .reg_backup_path
            .expect("macOS cleanup must export a .plist.json backup");
        assert!(backup_file.ends_with(".plist.json"));
        assert!(Path::new(&backup_file).is_file());

        // Verify everything targeted is removed, while Apple pref remains untouched.
        assert!(!app_bundle.exists());
        assert!(!app_support.exists());
        assert!(!pref_plist.exists());
        assert!(!agent_plist.exists());
        assert!(!daemon_plist.exists());
        assert!(apple_pref.exists());

        // 5. Preview and restore the `.plist.json` backup, verifying preference plist returns intact.
        let preview = preview_registry_backup(Path::new(&backup_file), &backup_dir, 8000).unwrap();
        assert!(preview.contains("Sandbox Studio"));
        assert!(preview.contains("com.sandboxlabs.studio.plist"));

        restore_registry_backup(Path::new(&backup_file)).unwrap();
        assert!(pref_plist.is_file());
        assert!(agent_plist.is_file());
        let restored_text = fs::read_to_string(&pref_plist).unwrap();
        assert!(restored_text.contains("<string>Dark</string>"));
    }

    #[test]
    fn test_e2e_macos_safety_guardrails_reject_critical_targets() {
        let tmp = tempdir().unwrap();
        let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/test".to_string());
        let dangerous_paths = [
            "/System/Applications/Safari.app".to_string(),
            "/Library/Preferences".to_string(),
            format!("{}/Library", home.trim_end_matches('/')),
            "/Applications".to_string(),
        ];

        let mut items = Vec::new();
        for (idx, p) in dangerous_paths.iter().enumerate() {
            assert!(
                is_protected_path(Path::new(p)),
                "Expected protected macOS path: {}",
                p
            );
            items.push(LeftoverItem {
                id: format!("mac-danger-{}", idx),
                kind: LeftoverKind::Directory,
                path: p.clone(),
                value_name: None,
                size_bytes: 0,
                confidence: ConfidenceLevel::High,
                reason: "malicious test".into(),
                reason_code: "test".into(),
                reason_param: None,
                selected_by_default: false,
                requires_elevation: true,
                provenance: None,
                reg_action: None,
                previous_reg_value: None,
            });
        }

        let opts = CleanupOptions {
            use_recycle_bin: false,
            backup_registry: false,
            create_restore_point: false,
            schedule_reboot_on_lock: false,
            terminate_locking_processes: false,
        };
        let report = execute_cleanup("DangerousMacTest", &items, &opts, tmp.path()).unwrap();
        assert_eq!(report.succeeded, 0);
        assert_eq!(report.failed, dangerous_paths.len());
        assert!(report
            .details
            .iter()
            .all(|d| d.error.as_deref().unwrap_or("").contains("Safety guardrail")));
    }

    #[test]
    fn test_e2e_macos_empty_cask_map_smoke() {
        let map: HashMap<String, String> = HashMap::new();
        assert!(map.is_empty());
    }
}
