//! Real-binary MCP contract test: spawns `unbind --profile <tmp> mcp` and speaks
//! newline-delimited JSON-RPC over stdio, verifying serverInfo, tool annotations,
//! destructive `CONFIRMATION_REQUIRED` enforcement, audit logs, and zero stdout noise.
#![cfg(feature = "mcp")]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

#[test]
fn mcp_initialize_tools_list_calls_and_destructive_confirmation_guard() {
    let profile = tempfile::tempdir().expect("temp profile");
    let fixture = tempfile::tempdir().expect("temp fixture");
    let target_file = fixture.path().join("mcp-fixture-leftover.tmp");
    fs::write(&target_file, b"mcp fixture bytes").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_unbind"))
        .args(["--profile", profile.path().to_str().unwrap(), "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn unbind mcp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut send = |msg: Value| {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    };
    let mut recv = || -> Value {
        let mut line = String::new();
        let n = stdout.read_line(&mut line).expect("read json-rpc line");
        assert!(n > 0, "unexpected EOF on MCP stdout");
        serde_json::from_str(&line).expect("stdout must contain only valid JSON-RPC frames")
    };

    // 1. Initialize handshake & verify serverInfo + instructions.
    send(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "unbind-contract-test", "version": "0.1" }
        }
    }));
    let init = recv();
    assert_eq!(init["result"]["serverInfo"]["name"], "unbind", "{init}");
    assert_eq!(
        init["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION"),
        "{init}"
    );
    assert!(
        init["result"]["instructions"]
            .as_str()
            .is_some_and(|s| s.contains("doctor") && s.contains("confirm")),
        "missing server instructions: {init}"
    );

    send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));

    // 2. tools/list: verify all required tools and honest annotations.
    send(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
    let list = recv();
    let tools = list["result"]["tools"].as_array().expect("tools array");
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for expected in [
        "doctor",
        "status",
        "tail_logs",
        "create_debug_bundle",
        "list_apps",
        "scan_leftovers",
        "list_history",
        "list_backups",
        "scan_dev_caches",
        "update_settings",
        "uninstall_target",
        "clean_paths",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}: {names:?}");
    }

    let doctor_tool = tools.iter().find(|t| t["name"] == "doctor").unwrap();
    assert_eq!(doctor_tool["annotations"]["readOnlyHint"], true);

    let uninst_tool = tools.iter().find(|t| t["name"] == "uninstall_target").unwrap();
    assert_eq!(uninst_tool["annotations"]["readOnlyHint"], false);
    assert_eq!(uninst_tool["annotations"]["destructiveHint"], true);
    assert!(uninst_tool["inputSchema"]["properties"]["dry_run"].is_object());
    assert!(uninst_tool["inputSchema"]["properties"]["confirm"].is_object());

    // 3. Read-only calls: doctor, status, list_backups, list_history, scan_leftovers.
    send(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "doctor", "arguments": {} }
    }));
    let doc = recv();
    assert_eq!(doc["result"]["structuredContent"]["ok"], true, "{doc}");
    assert_eq!(doc["result"]["structuredContent"]["data"]["healthy"], true);

    send(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": { "name": "status", "arguments": {} }
    }));
    let st = recv();
    assert_eq!(st["result"]["structuredContent"]["ok"], true, "{st}");
    assert_eq!(st["result"]["structuredContent"]["data"]["customProfile"], true);

    send(json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": { "name": "scan_leftovers", "arguments": { "target": target_file.to_str().unwrap() } }
    }));
    let scan = recv();
    assert_eq!(scan["result"]["structuredContent"]["ok"], true, "{scan}");

    // 4. Non-destructive mutation: dry_run then real update_settings.
    send(json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": { "name": "update_settings", "arguments": { "theme": "light", "dry_run": true } }
    }));
    let dry_cfg = recv();
    assert_eq!(dry_cfg["result"]["structuredContent"]["data"]["dryRun"], true);
    assert!(!profile.path().join("settings.json").exists());

    send(json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": { "name": "update_settings", "arguments": { "theme": "light" } }
    }));
    let real_cfg = recv();
    assert_eq!(real_cfg["result"]["structuredContent"]["ok"], true);
    assert!(profile.path().join("settings.json").exists());

    // 5. Destructive uninstall_target: dry_run -> preview; omitted confirm -> CONFIRMATION_REQUIRED;
    // confirm: false -> CONFIRMATION_REQUIRED; confirm: true -> deletes ONLY temp fixture.
    send(json!({
        "jsonrpc": "2.0",
        "id": 8,
        "method": "tools/call",
        "params": {
            "name": "uninstall_target",
            "arguments": {
                "target": target_file.to_str().unwrap(),
                "dry_run": true,
                "permanent": true
            }
        }
    }));
    let dry_del = recv();
    assert_eq!(dry_del["result"]["structuredContent"]["ok"], true);
    assert_eq!(dry_del["result"]["structuredContent"]["data"]["dryRun"], true);
    assert!(target_file.exists());

    send(json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {
            "name": "uninstall_target",
            "arguments": {
                "target": target_file.to_str().unwrap(),
                "permanent": true
            }
        }
    }));
    let no_confirm = recv();
    assert_eq!(no_confirm["result"]["isError"], true, "{no_confirm}");
    assert_eq!(
        no_confirm["result"]["structuredContent"]["error"]["code"],
        "CONFIRMATION_REQUIRED"
    );
    assert!(no_confirm["result"]["structuredContent"]["error"]["hint"].is_string());
    assert!(target_file.exists());

    send(json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/call",
        "params": {
            "name": "uninstall_target",
            "arguments": {
                "target": target_file.to_str().unwrap(),
                "confirm": false,
                "permanent": true
            }
        }
    }));
    let false_confirm = recv();
    assert_eq!(false_confirm["result"]["isError"], true, "{false_confirm}");
    assert_eq!(
        false_confirm["result"]["structuredContent"]["error"]["code"],
        "CONFIRMATION_REQUIRED"
    );
    assert!(target_file.exists());

    send(json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": {
            "name": "uninstall_target",
            "arguments": {
                "target": target_file.to_str().unwrap(),
                "confirm": true,
                "permanent": true
            }
        }
    }));
    let real_del = recv();
    assert_eq!(real_del["result"]["structuredContent"]["ok"], true, "{real_del}");
    assert_eq!(real_del["result"]["structuredContent"]["data"]["report"]["succeeded"], 1);
    assert!(!target_file.exists());

    // 6. Verify remaining read-only & guarded tools so every exposed MCP tool is called live.
    send(json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": { "name": "list_backups", "arguments": {} }
    }));
    assert_eq!(recv()["result"]["structuredContent"]["ok"], true);

    send(json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "tools/call",
        "params": { "name": "list_history", "arguments": { "lines": 10 } }
    }));
    assert_eq!(recv()["result"]["structuredContent"]["ok"], true);

    send(json!({
        "jsonrpc": "2.0",
        "id": 14,
        "method": "tools/call",
        "params": { "name": "list_apps", "arguments": { "limit": 5 } }
    }));
    assert_eq!(recv()["result"]["structuredContent"]["ok"], true);

    send(json!({
        "jsonrpc": "2.0",
        "id": 15,
        "method": "tools/call",
        "params": { "name": "scan_dev_caches", "arguments": { "skip_global": true, "workspace_roots": [] } }
    }));
    assert_eq!(recv()["result"]["structuredContent"]["ok"], true);

    let bundle_zip = profile.path().join("mcp-debug.zip");
    send(json!({
        "jsonrpc": "2.0",
        "id": 16,
        "method": "tools/call",
        "params": { "name": "create_debug_bundle", "arguments": { "out": bundle_zip.to_str().unwrap(), "lines": 20 } }
    }));
    assert_eq!(recv()["result"]["structuredContent"]["ok"], true);
    assert!(bundle_zip.is_file());

    let clean_fixture = fixture.path().join("mcp-clean-path.tmp");
    fs::write(&clean_fixture, b"clean me").unwrap();
    send(json!({
        "jsonrpc": "2.0",
        "id": 17,
        "method": "tools/call",
        "params": {
            "name": "clean_paths",
            "arguments": { "paths": [clean_fixture.to_str().unwrap()], "permanent": true }
        }
    }));
    let clean_denied = recv();
    assert_eq!(clean_denied["result"]["isError"], true);
    assert_eq!(
        clean_denied["result"]["structuredContent"]["error"]["code"],
        "CONFIRMATION_REQUIRED"
    );
    assert!(clean_fixture.exists());

    send(json!({
        "jsonrpc": "2.0",
        "id": 18,
        "method": "tools/call",
        "params": {
            "name": "clean_paths",
            "arguments": {
                "paths": [clean_fixture.to_str().unwrap()],
                "confirm": true,
                "permanent": true
            }
        }
    }));
    assert_eq!(recv()["result"]["structuredContent"]["ok"], true);
    assert!(!clean_fixture.exists());

    // 7. tail_logs verifies MCP audit events were recorded without polluting stdout.
    send(json!({
        "jsonrpc": "2.0",
        "id": 19,
        "method": "tools/call",
        "params": { "name": "tail_logs", "arguments": { "lines": 30 } }
    }));
    let logs = recv();
    assert_eq!(logs["result"]["structuredContent"]["ok"], true);
    let lines = logs["result"]["structuredContent"]["data"]["lines"]
        .as_array()
        .expect("lines array");
    let has_mcp_audit = lines.iter().any(|l| {
        l["target"] == "audit"
            && l["fields"]["source"] == "mcp"
            && l["fields"]["action"] == "uninstall_target"
    });
    assert!(has_mcp_audit, "missing MCP audit log entry: {logs}");

    drop(stdin);
    let status = child.wait().expect("wait mcp exit");
    assert!(status.success(), "mcp server should exit cleanly on EOF");
}
