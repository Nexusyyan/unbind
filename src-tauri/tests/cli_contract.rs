//! Real-binary CLI contract test: verifies `--json` envelopes, exit codes (0/1/2),
//! destructive `CONFIRMATION_REQUIRED` guard, audit JSONL logging, `debug-bundle`,
//! and zero stdout log noise inside an isolated temp `--profile`.

use std::fs;
use std::io::Read;
use std::process::Command;

use serde_json::Value;

#[test]
fn cli_json_envelopes_exit_codes_destructive_guards_and_audit_logs() {
    let profile = tempfile::tempdir().expect("temp profile");
    let fixture = tempfile::tempdir().expect("temp fixture");
    let target_file = fixture.path().join("mock-app-leftover.tmp");
    fs::write(&target_file, b"synthetic fixture payload").unwrap();

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_unbind"))
            .args(["--json", "--profile", profile.path().to_str().unwrap()])
            .args(args)
            .output()
            .expect("spawn unbind cli")
    };

    // 1. `doctor --json` -> exit 0, single JSON envelope on stdout, healthy == true.
    let doctor = run(&["doctor"]);
    assert!(
        doctor.status.success(),
        "doctor stderr: {}",
        String::from_utf8_lossy(&doctor.stderr)
    );
    let doc_stdout = String::from_utf8(doctor.stdout).expect("utf8 stdout");
    assert_eq!(
        doc_stdout.lines().count(),
        1,
        "stdout must carry a single JSON envelope without stray log lines: {doc_stdout}"
    );
    let doc: Value = serde_json::from_str(&doc_stdout).expect("valid doctor json");
    assert_eq!(doc["ok"], true);
    assert_eq!(doc["data"]["healthy"], true);
    assert_eq!(doc["data"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(!doc["data"]["checks"].as_array().unwrap().is_empty());

    // 2. `status --json` -> exit 0, isolated profile, redacted config, runtime state.
    let status = run(&["status"]);
    assert!(status.status.success());
    let st: Value = serde_json::from_slice(&status.stdout).expect("valid status json");
    assert_eq!(st["ok"], true);
    assert_eq!(st["data"]["customProfile"], true);
    assert_eq!(st["data"]["runtime"]["guiRunning"], false);
    assert!(st["data"]["config"].is_object());

    // 3. Usage error -> exit code 2 (clap).
    let usage_err = run(&["--unknown-flag-for-contract-test"]);
    assert_eq!(usage_err.status.code(), Some(2));

    // 4. Domain validation error -> exit code 1 with structured error envelope.
    let bad = run(&["settings", "set", "--theme", "neon-rainbow"]);
    assert_eq!(bad.status.code(), Some(1));
    let bad_json: Value = serde_json::from_slice(&bad.stdout).expect("valid error envelope");
    assert_eq!(bad_json["ok"], false);
    assert_eq!(bad_json["error"]["code"], "INVALID_ARGUMENT");
    assert!(bad_json["error"]["hint"].as_str().is_some_and(|h| !h.is_empty()));

    // 5. Non-destructive settings mutation: dry-run then real write -> audit log written.
    let dry_cfg = run(&["settings", "set", "--theme", "dark", "--dry-run"]);
    assert!(dry_cfg.status.success());
    let dry_cfg_v: Value = serde_json::from_slice(&dry_cfg.stdout).unwrap();
    assert_eq!(dry_cfg_v["data"]["dryRun"], true);
    assert!(!profile.path().join("settings.json").exists());

    let real_cfg = run(&["settings", "set", "--theme", "dark"]);
    assert!(real_cfg.status.success());
    assert!(profile.path().join("settings.json").exists());

    // 6. Destructive `uninstall`: dry-run previews, omitted `--confirm` returns CONFIRMATION_REQUIRED,
    // and explicit `--confirm --permanent` removes ONLY the isolated temp fixture file.
    let dry_uninst = run(&[
        "uninstall",
        "--target",
        target_file.to_str().unwrap(),
        "--dry-run",
        "--permanent",
    ]);
    assert!(dry_uninst.status.success());
    let dry_u: Value = serde_json::from_slice(&dry_uninst.stdout).unwrap();
    assert_eq!(dry_u["ok"], true);
    assert_eq!(dry_u["data"]["dryRun"], true);
    assert!(target_file.exists(), "dry-run must not delete fixture");

    let unconfirmed = run(&[
        "uninstall",
        "--target",
        target_file.to_str().unwrap(),
        "--permanent",
    ]);
    assert_eq!(unconfirmed.status.code(), Some(1));
    let unconf_v: Value = serde_json::from_slice(&unconfirmed.stdout).unwrap();
    assert_eq!(unconf_v["ok"], false);
    assert_eq!(unconf_v["error"]["code"], "CONFIRMATION_REQUIRED");
    assert!(
        target_file.exists(),
        "unconfirmed destructive call must not delete fixture"
    );

    let confirmed = run(&[
        "uninstall",
        "--target",
        target_file.to_str().unwrap(),
        "--confirm",
        "--permanent",
    ]);
    assert!(confirmed.status.success());
    let conf_v: Value = serde_json::from_slice(&confirmed.stdout).unwrap();
    assert_eq!(conf_v["ok"], true);
    assert_eq!(conf_v["data"]["report"]["succeeded"], 1);
    assert!(!target_file.exists(), "confirmed removal should delete fixture");

    // 7. `logs --lines 30 --json` contains audit events for CLI mutations.
    let logs = run(&["logs", "--lines", "30"]);
    assert!(logs.status.success());
    let logs_v: Value = serde_json::from_slice(&logs.stdout).unwrap();
    assert_eq!(logs_v["ok"], true);
    let lines = logs_v["data"]["lines"].as_array().expect("lines array");
    let has_settings_audit = lines.iter().any(|l| {
        l["target"] == "audit"
            && l["fields"]["source"] == "cli"
            && l["fields"]["action"] == "update_settings"
    });
    let has_uninstall_audit = lines.iter().any(|l| {
        l["target"] == "audit"
            && l["fields"]["source"] == "cli"
            && l["fields"]["action"] == "uninstall_target"
    });
    assert!(has_settings_audit, "missing update_settings audit line: {logs_v}");
    assert!(has_uninstall_audit, "missing uninstall_target audit line: {logs_v}");

    // 8. `debug-bundle --out <zip> --json` produces a valid redacted zip archive.
    let bundle_path = profile.path().join("diag-bundle.zip");
    let bundle = run(&["debug-bundle", "--out", bundle_path.to_str().unwrap()]);
    assert!(bundle.status.success());
    let bundle_v: Value = serde_json::from_slice(&bundle.stdout).unwrap();
    assert_eq!(bundle_v["ok"], true);
    assert!(bundle_path.is_file());

    let zf = fs::File::open(&bundle_path).unwrap();
    let mut archive = zip::ZipArchive::new(zf).unwrap();
    for expected in [
        "version.json",
        "doctor.json",
        "status.json",
        "config-redacted.json",
        "logs.jsonl",
        "operations.jsonl",
    ] {
        let mut entry = archive.by_name(expected).expect(expected);
        let mut body = String::new();
        entry.read_to_string(&mut body).unwrap();
        assert!(!body.is_empty() || expected == "operations.jsonl");
    }

    // 9. `mcp --print-config` prints valid JSON snippet pointing to current executable.
    #[cfg(feature = "mcp")]
    {
        let cfg_out = Command::new(env!("CARGO_BIN_EXE_unbind"))
            .args(["mcp", "--print-config"])
            .output()
            .unwrap();
        assert!(cfg_out.status.success());
        let cfg: Value = serde_json::from_slice(&cfg_out.stdout).unwrap();
        assert!(cfg["mcpServers"]["unbind"]["command"].is_string());
        assert_eq!(cfg["mcpServers"]["unbind"]["args"], serde_json::json!(["mcp"]));
    }
}
