//! Adjustable high-verbosity JSONL trace logger for `rsysdsl` (`RSYSDSL_TRACE=0..3`).
//!
//! Designed to share a single chronological JSONL file with `docmem` (`DOCMEM_TRACE_LOG`) and
//! `tools/trace_watch.py` (`--log`), tagged with `"tool": "rsysdsl"`.
//!
//! Levels:
//! - `0`: off (default, zero overhead)
//! - `1`: `cmd_start` / `cmd_end` (command, argv, cwd, exit_code, duration_ms) + `agent_note`
//! - `2`: structured internal events (`check.result` diagnostics, stage reached)
//! - `3`: full emitted JSON/markdown output captured into `cmd.output`
//!
//! Observability is strictly best-effort and never alters a command's exit code or `stdout`.

use serde_json::{json, Map, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
struct TraceConfig {
    level: u8,
    log_path: Option<PathBuf>,
    to_stderr: bool,
    run_id: String,
}

static CONFIG: OnceLock<TraceConfig> = OnceLock::new();

fn parse_level_str(raw: &str) -> u8 {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "0" | "off" | "none" | "false" => 0,
        "1" | "basic" | "info" => 1,
        "2" | "detailed" | "debug" => 2,
        "3" | "full" | "all" => 3,
        other => other.parse::<u8>().unwrap_or(0).min(3),
    }
}

fn default_log_path() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("rsysdsl")
                .join("trace.jsonl");
        }
    }
    std::env::temp_dir().join("rsysdsl_trace.jsonl")
}

/// Format current UTC wall-clock time as ISO-8601 (`YYYY-MM-DDTHH:MM:SS.mmm+00:00`) using stdlib only.
fn now_iso_utc() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = dur.as_secs() as i64;
    let millis = dur.subsec_millis();

    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil_from_days algorithm (exact Gregorian UTC date, zero external crates).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}+00:00")
}

fn make_run_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id() as u128;
    format!("{:012x}", (nanos ^ (pid << 24)) & 0xffff_ffff_ffff)
}

/// Initialize the global trace logger from CLI overrides + `RSYSDSL_TRACE*` environment variables.
pub fn init(cli_level: Option<u8>, cli_log: Option<PathBuf>, cli_stderr: bool) {
    let env_level = std::env::var("RSYSDSL_TRACE")
        .or_else(|_| std::env::var("RSYSDSL_LOG_LEVEL"))
        .map(|v| parse_level_str(&v))
        .unwrap_or(0);
    let level = cli_level.unwrap_or(env_level).min(3);

    let env_log = std::env::var("RSYSDSL_TRACE_LOG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let explicit_log = cli_log.or(env_log);
    let log_path = if level > 0 {
        Some(explicit_log.unwrap_or_else(default_log_path))
    } else {
        explicit_log
    };

    let env_stderr = std::env::var("RSYSDSL_TRACE_STDERR")
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false);

    let _ = CONFIG.set(TraceConfig {
        level,
        log_path,
        to_stderr: cli_stderr || env_stderr,
        run_id: make_run_id(),
    });
}

pub fn level() -> u8 {
    CONFIG.get().map(|c| c.level).unwrap_or(0)
}

pub fn enabled(min_level: u8) -> bool {
    level() >= min_level
}

pub fn resolved_log_path() -> PathBuf {
    CONFIG
        .get()
        .and_then(|c| c.log_path.clone())
        .unwrap_or_else(default_log_path)
}

fn write_record(path: &Path, rec: &Value, to_stderr: bool, min_level: u8, event: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let is_new = !path.exists();
    if let Ok(line) = serde_json::to_string(rec) {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{line}");
            #[cfg(unix)]
            if is_new {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
            }
        }
    }
    if to_stderr {
        eprintln!("[rsysdsl:trace L{min_level} {event}]");
    }
}

/// Emit a structured trace event if `level() >= min_level` (no-op when disabled).
pub fn emit(event: &str, min_level: u8, fields: Map<String, Value>) {
    let Some(cfg) = CONFIG.get() else {
        return;
    };
    if cfg.level < min_level {
        return;
    }
    let Some(path) = cfg.log_path.as_deref() else {
        return;
    };
    let mut obj = Map::new();
    obj.insert("ts".into(), json!(now_iso_utc()));
    obj.insert("tool".into(), json!("rsysdsl"));
    obj.insert("run_id".into(), json!(cfg.run_id));
    obj.insert("pid".into(), json!(std::process::id()));
    obj.insert("level".into(), json!(min_level));
    obj.insert("event".into(), json!(event));
    for (k, v) in fields {
        obj.insert(k, v);
    }
    write_record(path, &Value::Object(obj), cfg.to_stderr, min_level, event);
}

/// Emit an explicit `agent_note` record (writes even when `RSYSDSL_TRACE=0` so `rsysdsl note`
/// always persists to `RSYSDSL_TRACE_LOG` or the default trace path). Returns the log path written.
pub fn emit_agent_note(intent: &str, phase: Option<&str>, model: Option<&str>) -> PathBuf {
    let path = resolved_log_path();
    let cfg = CONFIG.get();
    let run_id = cfg.map(|c| c.run_id.clone()).unwrap_or_else(make_run_id);
    let to_stderr = cfg.map(|c| c.to_stderr).unwrap_or(false);

    let mut obj = Map::new();
    obj.insert("ts".into(), json!(now_iso_utc()));
    obj.insert("tool".into(), json!("rsysdsl"));
    obj.insert("run_id".into(), json!(run_id));
    obj.insert("pid".into(), json!(std::process::id()));
    obj.insert("level".into(), json!(1));
    obj.insert("event".into(), json!("agent_note"));
    obj.insert("intent".into(), json!(intent));
    if let Some(p) = phase {
        obj.insert("phase".into(), json!(p));
    }
    if let Some(m) = model {
        obj.insert("model".into(), json!(m));
    }
    if let Ok(cwd) = std::env::current_dir() {
        obj.insert("cwd".into(), json!(cwd.display().to_string()));
    }
    write_record(&path, &Value::Object(obj), to_stderr, 1, "agent_note");
    path
}

/// Record emitted stdout text at trace level 3.
pub fn emit_output(kind: &str, text: &str) {
    if !enabled(3) {
        return;
    }
    let mut fields = Map::new();
    fields.insert("kind".into(), json!(kind));
    fields.insert("bytes".into(), json!(text.len()));
    fields.insert("output".into(), json!(text));
    emit("cmd.output", 3, fields);
}

pub struct CmdGuard {
    cmd: String,
    argv: Vec<String>,
    started: Instant,
}

impl CmdGuard {
    pub fn start(cmd: &str, argv: Vec<String>) -> Self {
        let started = Instant::now();
        if enabled(1) {
            let mut fields = Map::new();
            fields.insert("cmd".into(), json!(cmd));
            fields.insert("argv".into(), json!(argv));
            if let Ok(cwd) = std::env::current_dir() {
                fields.insert("cwd".into(), json!(cwd.display().to_string()));
            }
            fields.insert("trace_level".into(), json!(level()));
            if let Some(cfg) = CONFIG.get() {
                if let Some(p) = &cfg.log_path {
                    fields.insert("log_path".into(), json!(p.display().to_string()));
                }
            }
            emit("cmd_start", 1, fields);
        }
        Self {
            cmd: cmd.to_string(),
            argv,
            started,
        }
    }

    pub fn finish(self, exit_code: u8) {
        if enabled(1) {
            let dur_ms = (self.started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
            let mut fields = Map::new();
            fields.insert("cmd".into(), json!(self.cmd));
            fields.insert("argv".into(), json!(self.argv));
            fields.insert("exit_code".into(), json!(exit_code));
            fields.insert("duration_ms".into(), json!(dur_ms));
            emit("cmd_end", 1, fields);
        }
    }
}
