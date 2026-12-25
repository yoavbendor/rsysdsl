//! A failed requirement of a network run names a state and a time, and `net-query` shows it.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// Runs the tool; what it prints to the output and to the error stream.
fn run(args: &[&str], dir: &Path) -> (String, String) {
    let tool = env!("CARGO_BIN_EXE_rsysdsl");
    let out = Command::new(tool).args(args).current_dir(dir).output();
    let out = out.unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (text(out.stdout), text(out.stderr))
}

/// Runs the reference network with limits it cannot meet, then the command that the failure of
/// `id` gives. Returns the verdict and the state that the command shows.
fn follow(id: &str) -> (Value, Value) {
    let dir = tempfile::tempdir().unwrap();
    let net = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sysml-net/sysml/NetSensorsRef.sysml"
    );
    let net = std::fs::read_to_string(net).unwrap();
    let net = net
        .replace("maxOffset = 1.0E-6 [s]", "maxOffset = 1.0E-9 [s]")
        .replace("settleTime = 2.0 [s]", "settleTime = 0.5 [s]")
        .replace("deadline = 0.001 [s]", "deadline = 0.00001 [s]");
    std::fs::write(dir.path().join("net.sysml"), net).unwrap();
    let short = ["--set", "sim.duration=0.7", "--set", "sim.warmup=0.1"];
    let args = [&["net-sim", "net.sysml", "--out", "run"][..], &short].concat();
    let (summary, err) = run(&args, dir.path());
    let summary: Value = serde_json::from_str(&summary).unwrap();
    let mut verdicts = summary["requirements"].as_array().unwrap().iter();
    let verdict = verdicts.find(|v| v["id"] == id).unwrap();

    let start = format!("fail: {id}: ");
    let mut lines = err.lines().skip_while(|l| !l.starts_with(&start));
    let hint = lines.nth(1).unwrap_or_else(|| panic!("no hint in\n{err}"));
    let command = hint.strip_prefix("more: rsysdsl ").expect(hint);
    let args: Vec<_> = command.split(' ').map(|a| a.trim_matches('\'')).collect();
    let (states, err) = run(&args, dir.path());
    let states: Value = serde_json::from_str(&states).expect(&err);
    (verdict.clone(), states[0].clone())
}

/// The clock and the moment of the offset that the verdict reports.
#[test]
fn a_clock_that_is_off() {
    let (verdict, state) = follow("SyncWithin1us");
    assert_eq!(verdict["state"], state["path"]);
    let offset = format!("= {:.1} ns", state["value"].as_f64().unwrap().abs() * 1e9);
    assert!(
        verdict["measured"].as_str().unwrap().contains(&offset),
        "{offset}: {verdict}"
    );
}

/// The stream and the moment of its first late frame.
#[test]
fn a_late_frame() {
    let (verdict, state) = follow("ControlStreamsOnTime");
    assert_eq!(verdict["state"], state["path"]);
    assert_eq!(state["path"], "baseline8.cmd.deadlineMisses");
    assert_eq!(state["value"], 1.0);
    assert_eq!(state["t_ns"], state["since_ns"]);
}
