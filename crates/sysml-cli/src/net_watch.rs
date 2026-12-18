//! `net-watch`: model as you simulate. On every save of a Rust model crate it runs the check,
//! then the model's report binary, and prints the report and what changed since the last save.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use clap::Args;
use sysml_net::watch::{diff, parse_output, summary, WatchReport};

/// Lines of command output shown after a failed check or report.
const MAX_OUTPUT_LINES: usize = 40;

#[derive(Args)]
pub struct NetWatchArgs {
    /// Model crate directory to watch.
    #[arg(long, default_value = ".")]
    dir: PathBuf,
    /// Check run with `sh -c` in `--dir` on every save.
    #[arg(long, default_value = "cargo check --quiet --message-format short")]
    check_cmd: String,
    /// Command that prints the model's report line (run with `sh -c` in `--dir`, with
    /// `RSYSDSL_NET_WATCH_SHORT_S` set to `--short`).
    #[arg(long, default_value = "cargo run --quiet --bin net-watch-report")]
    report_cmd: String,
    /// Length of the short simulated run, in seconds.
    #[arg(long, default_value_t = 1.0)]
    short: f64,
    /// Run one round and exit: 0 when the report has no error and no error finding, else 1.
    #[arg(long)]
    once: bool,
    /// How often the watched files are checked for a change, in milliseconds.
    #[arg(long, default_value_t = 500)]
    interval_ms: u64,
    /// Where the last report is kept between rounds and runs
    /// (default: `<dir>/target/net-watch/last.json`).
    #[arg(long)]
    state: Option<PathBuf>,
    /// Most model values listed in one diff.
    #[arg(long, default_value_t = 20)]
    max_model_lines: usize,
    /// Stop after this many rounds (for tests).
    #[arg(long, hide = true, value_parser = clap::value_parser!(u32).range(1..))]
    rounds: Option<u32>,
}

/// One watched file: its path under the crate, modification time and length.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Stamp {
    path: String,
    modified: Option<SystemTime>,
    len: u64,
}

/// The `.rs` and `Cargo.toml` files under `dir`, skipping `target` and dot directories,
/// sorted by path. Two equal fingerprints mean no watched file was saved in between.
fn fingerprint(dir: &Path) -> Vec<Stamp> {
    let mut out = Vec::new();
    collect_stamps(dir, dir, &mut out);
    out.sort();
    out
}

fn collect_stamps(root: &Path, dir: &Path, out: &mut Vec<Stamp>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if name != "target" && !name.starts_with('.') {
                collect_stamps(root, &path, out);
            }
        } else if name.ends_with(".rs") || name == "Cargo.toml" {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let meta = entry.metadata().ok();
            out.push(Stamp {
                path: rel.to_string_lossy().into_owned(),
                modified: meta.as_ref().and_then(|m| m.modified().ok()),
                len: meta.map_or(0, |m| m.len()),
            });
        }
    }
}

/// Holds what each round needs: the arguments, the previous report and the clock.
struct Watcher {
    a: NetWatchArgs,
    state: PathBuf,
    prev: Option<WatchReport>,
    start: Instant,
    count: u32,
}

pub fn cmd_net_watch(a: NetWatchArgs) -> ExitCode {
    let state = a
        .state
        .clone()
        .unwrap_or_else(|| a.dir.join("target/net-watch/last.json"));
    let prev = load_state(&state);
    let mut w = Watcher {
        a,
        state,
        prev,
        start: Instant::now(),
        count: 0,
    };
    if w.a.once {
        let ok = w.round().is_some_and(|r| healthy(&r));
        return if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    w.watch_loop();
    ExitCode::SUCCESS
}

impl Watcher {
    /// One round now, then a round after every change to the watched files.
    fn watch_loop(&mut self) {
        let max = self.a.rounds.unwrap_or(u32::MAX);
        let interval = Duration::from_millis(self.a.interval_ms);
        let mut seen = fingerprint(&self.a.dir);
        self.round();
        while self.count < max {
            thread::sleep(interval);
            let now = fingerprint(&self.a.dir);
            if now != seen {
                seen = now;
                self.round();
            }
        }
    }

    /// Check, report, print, save. Returns the report when the round produced one.
    fn round(&mut self) -> Option<WatchReport> {
        self.count += 1;
        say(&format!(
            "== round {} at {:.1} s ==",
            self.count,
            self.start.elapsed().as_secs_f64()
        ));
        let report = match self.check().and_then(|()| self.model_report()) {
            Ok(r) => r,
            Err(lines) => {
                lines.iter().for_each(|l| say(l));
                return None;
            }
        };
        summary(&report).iter().for_each(|l| say(l));
        match &self.prev {
            None => say("first report"),
            Some(prev) => print_diff(prev, &report, self.a.max_model_lines),
        }
        if let Err(e) = save_state(&self.state, &report) {
            say(&format!("cannot save {}: {e}", self.state.display()));
        }
        self.prev = Some(report.clone());
        Some(report)
    }

    fn check(&self) -> Result<(), Vec<String>> {
        match run(&self.a.check_cmd, &self.a.dir, &[]) {
            Err(e) => Err(vec![format!("check failed: {e}")]),
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(block("check failed:", &combined_lines(&o))),
        }
    }

    fn model_report(&self) -> Result<WatchReport, Vec<String>> {
        let env = [("RSYSDSL_NET_WATCH_SHORT_S", self.a.short.to_string())];
        let o = run(&self.a.report_cmd, &self.a.dir, &env)
            .map_err(|e| vec![format!("report failed: {e}")])?;
        if !o.status.success() {
            let head = format!("report failed: {}", o.status);
            return Err(block(&head, &stderr_lines(&o)));
        }
        parse_output(&String::from_utf8_lossy(&o.stdout))
            .map_err(|e| block(&format!("report failed: {e}"), &stderr_lines(&o)))
    }
}

/// Runs `cmd` with `sh -c` in `dir`, with extra environment variables.
fn run(cmd: &str, dir: &Path, env: &[(&str, String)]) -> Result<Output, String> {
    let envs = env.iter().map(|(k, v)| (*k, v.as_str()));
    Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(dir)
        .envs(envs)
        .output()
        .map_err(|e| format!("cannot run `{cmd}`: {e}"))
}

/// A header line followed by up to [`MAX_OUTPUT_LINES`] lines of output.
fn block(head: &str, lines: &[String]) -> Vec<String> {
    std::iter::once(head.to_string())
        .chain(lines.iter().cloned())
        .collect()
}

/// Stderr then stdout, trimmed, first [`MAX_OUTPUT_LINES`] lines.
fn combined_lines(o: &Output) -> Vec<String> {
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&o.stderr),
        String::from_utf8_lossy(&o.stdout)
    );
    first_lines(text.trim())
}

fn stderr_lines(o: &Output) -> Vec<String> {
    first_lines(String::from_utf8_lossy(&o.stderr).trim())
}

fn first_lines(text: &str) -> Vec<String> {
    text.lines()
        .take(MAX_OUTPUT_LINES)
        .map(|l| l.trim_end().to_string())
        .collect()
}

fn print_diff(prev: &WatchReport, now: &WatchReport, max_model_lines: usize) {
    let lines = diff(prev, now, max_model_lines);
    if lines.is_empty() {
        say("no change since the last save");
        return;
    }
    say("changed since the last save:");
    for l in &lines {
        say(&format!("  {l}"));
    }
}

/// Clean enough to be the new baseline: lowers, and no error finding.
fn healthy(r: &WatchReport) -> bool {
    r.error.is_none() && !r.findings.iter().any(|f| f.starts_with("error"))
}

fn load_state(path: &Path) -> Option<WatchReport> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_state(path: &Path, r: &WatchReport) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(r).map_err(std::io::Error::other)?;
    fs::write(path, text)
}

/// One human line on stdout, flushed at once.
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_skips_target_and_dot_dirs() {
        let root = std::env::temp_dir().join(format!("nw-fp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["src", "target/debug", ".git", ".hidden"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in [
            "Cargo.toml",
            "src/lib.rs",
            "src/notes.txt",
            "target/debug/x.rs",
            ".git/y.rs",
            ".hidden/z.rs",
        ] {
            fs::write(root.join(f), "x").unwrap();
        }
        let paths: Vec<String> = fingerprint(&root).into_iter().map(|s| s.path).collect();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(paths, ["Cargo.toml", "src/lib.rs"]);
    }
}
