//! Integration tests for `RSYSDSL_TRACE=0..3`, `RSYSDSL_TRACE_LOG`, and `rsysdsl note`.

use serde_json::Value;
use std::fs;
use std::process::Command;

fn rsysdsl_bin() -> &'static str {
    env!("CARGO_BIN_EXE_rsysdsl")
}

#[test]
fn trace_off_writes_no_file() {
    let td = tempfile::tempdir().unwrap();
    let log_path = td.path().join("trace.jsonl");
    let out = Command::new(rsysdsl_bin())
        .args(["verify", "--list"])
        .env_remove("RSYSDSL_TRACE")
        .env_remove("RSYSDSL_LOG_LEVEL")
        .env("RSYSDSL_TRACE_LOG", &log_path)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!log_path.exists());
}

#[test]
fn trace_level_3_captures_cmd_start_output_and_cmd_end() {
    let td = tempfile::tempdir().unwrap();
    let log_path = td.path().join("session_trace.jsonl");
    let out = Command::new(rsysdsl_bin())
        .args(["emit", "tests/fixtures/lamp.sysml"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("RSYSDSL_TRACE", "3")
        .env("RSYSDSL_TRACE_LOG", &log_path)
        .output()
        .unwrap();
    assert!(out.status.success());

    let raw = fs::read_to_string(&log_path).unwrap();
    let recs: Vec<Value> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let events: Vec<&str> = recs.iter().map(|r| r["event"].as_str().unwrap()).collect();
    assert_eq!(events, vec!["cmd_start", "cmd.output", "cmd_end"]);
    assert_eq!(recs[0]["tool"], "rsysdsl");
    assert_eq!(recs[0]["cmd"], "emit");
    assert_eq!(recs[2]["exit_code"], 0);
    assert!(recs[2]["argv"].is_array());
    assert!(recs[1]["output"].as_str().unwrap().contains("Lamp"));
}

#[test]
fn note_subcommand_records_agent_intent_even_when_trace_off() {
    let td = tempfile::tempdir().unwrap();
    let log_path = td.path().join("session_trace.jsonl");
    let out = Command::new(rsysdsl_bin())
        .args([
            "note",
            "Wiring CAN bus ports between PDU and ECU",
            "--phase",
            "phase-2",
            "--model",
            "vehicle_arch",
        ])
        .env_remove("RSYSDSL_TRACE")
        .env("RSYSDSL_TRACE_LOG", &log_path)
        .output()
        .unwrap();
    assert!(out.status.success());

    let raw = fs::read_to_string(&log_path).unwrap();
    let recs: Vec<Value> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0]["tool"], "rsysdsl");
    assert_eq!(recs[0]["event"], "agent_note");
    assert_eq!(recs[0]["phase"], "phase-2");
    assert_eq!(recs[0]["model"], "vehicle_arch");
    assert_eq!(
        recs[0]["intent"],
        "Wiring CAN bus ports between PDU and ECU"
    );
}
