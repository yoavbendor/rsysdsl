//! `rsysdsl net-watch` end to end, with fake check and report commands (no cargo runs here).

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use sysml_net::net::reference::baseline8;
use sysml_net::watch::{report, WatchReport, REPORT_PREFIX};

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rsysdsl"))
}

/// A fresh scratch directory for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rsysdsl-nw-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes `r` as a report file: a noise line, then the report line, as a model binary prints.
fn report_file(dir: &Path, name: &str, r: &WatchReport) -> PathBuf {
    let path = dir.join(name);
    let json = serde_json::to_string(r).unwrap();
    fs::write(&path, format!("compiling...\n{REPORT_PREFIX}{json}\n")).unwrap();
    path
}

fn report_a() -> WatchReport {
    report(&baseline8(), 0.3)
}

fn report_b() -> WatchReport {
    let mut net = baseline8();
    let trunk = net.links.iter_mut().find(|l| l.name == "trunk").unwrap();
    trunk.bit_error_rate = 1e-5;
    report(&net, 0.3)
}

fn once(model: &Path, state: &Path, report_cmd: &str) -> Output {
    Command::new(bin_path())
        .args(["net-watch", "--once", "--dir"])
        .arg(model)
        .args(["--check-cmd", "true", "--report-cmd", report_cmd, "--state"])
        .arg(state)
        .output()
        .expect("run rsysdsl net-watch --once")
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn once_prints_first_report_then_the_diff() {
    let dir = scratch("first-then-diff");
    let state = dir.join("state").join("last.json");
    let a = report_file(&dir, "report_a.txt", &report_a());
    let b = report_file(&dir, "report_b.txt", &report_b());

    let first = once(&dir, &state, &format!("cat '{}'", a.display()));
    let first_out = stdout_of(&first);
    assert!(first_out.contains("first report"), "{first_out}");
    assert!(
        first_out.lines().any(|l| l.starts_with("baseline8: ")),
        "{first_out}"
    );
    assert!(state.exists(), "the state file is written");

    let second = once(&dir, &state, &format!("cat '{}'", b.display()));
    let second_out = stdout_of(&second);
    assert!(
        second_out.contains("changed since the last save:"),
        "{second_out}"
    );
    assert!(
        second_out
            .lines()
            .any(|l| l.contains("links[trunk].bit_error_rate")),
        "{second_out}"
    );
    assert_eq!(second.status.code(), Some(0), "{second_out}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn same_report_twice_says_no_change() {
    let dir = scratch("same-twice");
    let state = dir.join("last.json");
    let a = report_file(&dir, "report_a.txt", &report_a());
    let cmd = format!("cat '{}'", a.display());

    once(&dir, &state, &cmd);
    let second = once(&dir, &state, &cmd);
    let out = stdout_of(&second);
    assert!(out.contains("no change since the last save"), "{out}");
    assert_eq!(second.status.code(), Some(0), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_failing_check_skips_the_report() {
    let dir = scratch("failing-check");
    let state = dir.join("last.json");
    let out = Command::new(bin_path())
        .args(["net-watch", "--once", "--dir"])
        .arg(&dir)
        .args([
            "--check-cmd",
            "echo 'error[E0308]: mismatched types' >&2; exit 101",
            "--report-cmd",
            "echo unused",
            "--state",
        ])
        .arg(&state)
        .output()
        .expect("run rsysdsl net-watch");
    let text = stdout_of(&out);
    assert!(text.contains("check failed:"), "{text}");
    assert!(text.contains("E0308"), "{text}");
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(!state.exists(), "no state is written after a failed check");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_report_without_the_line_is_a_report_failure() {
    let dir = scratch("no-report-line");
    let state = dir.join("last.json");
    let out = once(&dir, &state, "echo hello");
    let text = stdout_of(&out);
    assert!(text.contains("report failed:"), "{text}");
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(!state.exists(), "no state is written after a failed report");
    let _ = fs::remove_dir_all(&dir);
}

/// Reads the child's stdout on a thread, so the test can wait for lines as they come.
fn lines_channel(
    stdout: std::process::ChildStdout,
) -> (mpsc::Receiver<String>, thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    (rx, reader)
}

#[test]
fn the_loop_reruns_when_a_source_file_changes() {
    let dir = scratch("loop");
    fs::create_dir_all(dir.join("src")).unwrap();
    let lib = dir.join("src").join("lib.rs");
    fs::write(&lib, "pub fn a() {}\n").unwrap();
    let a = report_file(&dir, "report_a.txt", &report_a());
    let state = dir.join("last.json");

    let mut child = Command::new(bin_path())
        .args(["net-watch", "--rounds", "2", "--interval-ms", "50", "--dir"])
        .arg(&dir)
        .args(["--check-cmd", "true", "--report-cmd"])
        .arg(format!("cat '{}'", a.display()))
        .arg("--state")
        .arg(&state)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn rsysdsl net-watch");
    let (rx, reader) = lines_channel(child.stdout.take().unwrap());
    let mut seen = Vec::new();

    // Wait for the first round, then save a changed source file.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let line = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("the first round shows up");
        let round_shown = line.starts_with("== ");
        seen.push(line);
        if round_shown {
            break;
        }
    }
    thread::sleep(Duration::from_millis(1100));
    fs::write(&lib, "pub fn a() {}\npub fn b() {}\n").unwrap();

    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("net-watch did not exit within 30 s");
        }
        thread::sleep(Duration::from_millis(20));
    };
    reader.join().unwrap();
    seen.extend(rx.try_iter());
    assert!(status.success(), "{seen:?}");
    let rounds = seen.iter().filter(|l| l.starts_with("== ")).count();
    assert_eq!(rounds, 2, "{seen:?}");
    let _ = fs::remove_dir_all(&dir);
}
