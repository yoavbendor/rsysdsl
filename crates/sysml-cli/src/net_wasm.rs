//! Run a `.msysml` network simulation inside `msysml_playground.wasm` via `wasmi`,
//! with streaming PCAPNG input (`--feed`, including `-` for `stdin`) and streaming
//! PCAPNG port capture (`--pcapng`, including `-` for `stdout`).

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, ValueEnum};
use serde_json::{json, Value};
use sysml_micro::WasmRunner;
use sysml_net::feed::{FeedConfig, FeedMode};

const FEED_CHUNK_BYTES: usize = 64 * 1024;
/// After so many steps in which neither the time nor the feed goes on, the run is stuck.
const MAX_IDLE_STEPS: usize = 1_000;

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum WasmFeedMode {
    #[default]
    Replace,
    Overlay,
}

impl From<WasmFeedMode> for FeedMode {
    fn from(mode: WasmFeedMode) -> Self {
        match mode {
            WasmFeedMode::Replace => FeedMode::Replace,
            WasmFeedMode::Overlay => FeedMode::Overlay,
        }
    }
}

#[derive(Args)]
pub struct NetWasmArgs {
    /// Path to the compiled `msysml_playground.wasm` module.
    #[arg(long)]
    pub wasm: PathBuf,

    /// Path to the `.msysml` model file containing a `net { ... }` block.
    #[arg(long)]
    pub model: PathBuf,

    /// Simulation duration in seconds.
    #[arg(long, default_value_t = 1.0, value_parser = positive_seconds)]
    pub duration: f64,

    /// Stream PCAPNG frames into mapped sensor ports (`-` reads from `stdin`).
    #[arg(long)]
    pub feed: Option<String>,

    /// Map a PCAPNG interface name to a modeled port (`IF_NAME=NODE.PORT`; repeatable).
    #[arg(long = "feed-map")]
    pub feed_map: Vec<String>,

    /// Whether fed frames replace or overlay synthetic streams on mapped ports.
    #[arg(long, value_enum, default_value_t = WasmFeedMode::Replace)]
    pub feed_mode: WasmFeedMode,

    /// Time-scale factor applied to PCAPNG capture timestamps.
    #[arg(long, default_value_t = 1.0)]
    pub feed_scale: f64,

    /// Write captured port frames as a streaming PCAPNG file (`-` writes to `stdout`).
    #[arg(long)]
    pub pcapng: Option<String>,

    /// Port glob(s) to capture (e.g. `*.swCore.*`; repeatable; default `*`).
    #[arg(long)]
    pub capture: Vec<String>,

    /// Per-call `wasmi` fuel budget (refueled before each step/push/drain).
    #[arg(long, default_value_t = 10_000_000_000)]
    pub fuel: u64,
}

fn positive_seconds(text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(s) if s.is_finite() && s > 0.0 => Ok(s),
        _ => Err("give a number of seconds above 0".into()),
    }
}

pub fn cmd_net_wasm(args: NetWasmArgs, pretty: bool) -> ExitCode {
    match run_net_wasm(&args) {
        Ok(summary) => {
            let text = if pretty {
                serde_json::to_string_pretty(&summary)
            } else {
                serde_json::to_string(&summary)
            }
            .unwrap_or_else(|_| "{}".into());
            if args.pcapng.as_deref() == Some("-") {
                eprintln!("{text}");
            } else {
                println!("{text}");
            }
            if has_failed_verdict(&summary["verdicts"]) {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::from(2)
        }
    }
}

pub(crate) fn has_failed_verdict(verdicts: &Value) -> bool {
    verdicts
        .as_array()
        .map(|arr| {
            arr.iter().any(|v| {
                matches!(
                    v.get("status").and_then(Value::as_str),
                    Some("fail" | "error")
                )
            })
        })
        .unwrap_or(false)
}

struct CaptureHandle {
    writer: Box<dyn Write>,
    ports: Vec<String>,
    initial_bytes: usize,
}

fn run_net_wasm(args: &NetWasmArgs) -> Result<Value, String> {
    if args.feed.is_some() && args.feed_map.is_empty() {
        return Err("`--feed` requires at least one `--feed-map <IF=NODE.PORT>`".into());
    }
    let wasm_bytes = std::fs::read(&args.wasm)
        .map_err(|e| format!("failed to read wasm `{}`: {e}", args.wasm.display()))?;
    let model_src = std::fs::read_to_string(&args.model)
        .map_err(|e| format!("failed to read model `{}`: {e}", args.model.display()))?;
    let mut runner = WasmRunner::new(&wasm_bytes, args.fuel)?;
    let compile_out = wasm_call_json(&mut runner, "compile", model_src.as_bytes())?;
    if !compile_out["ok"].as_bool().unwrap_or(false) {
        return Err(format!(
            "model `{}` failed to compile: {}",
            args.model.display(),
            compile_out["diagnostics"]
        ));
    }
    if !compile_out["has_network"].as_bool().unwrap_or(false) {
        return Err(format!(
            "model `{}` has no `net {{ ... }}` block",
            args.model.display()
        ));
    }
    let mut capture = setup_capture(&mut runner, args)?;
    let mut feed_reader = setup_feed(&mut runner, args)?;
    drive_loop(&mut runner, args, &mut feed_reader, &mut capture)
}

fn setup_capture(
    runner: &mut WasmRunner,
    args: &NetWasmArgs,
) -> Result<Option<CaptureHandle>, String> {
    let Some(path) = args.pcapng.as_deref() else {
        return Ok(None);
    };
    let globs: Vec<&str> = if args.capture.is_empty() {
        vec!["*"]
    } else {
        args.capture.iter().map(String::as_str).collect()
    };
    let globs_json = serde_json::to_vec(&globs).map_err(|e| format!("json error: {e}"))?;
    let res = wasm_call_json(runner, "net_capture_start", &globs_json)?;
    if let Some(err) = res.get("error").and_then(Value::as_str) {
        return Err(format!("net_capture_start failed: {err}"));
    }
    let ports: Vec<String> = res["ports"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    if ports.is_empty() {
        return Err(format!(
            "no port matches the capture globs `{}` (a port is named NET.NODE.PORT)",
            globs.join("`, `")
        ));
    }
    let mut writer: Box<dyn Write> = if path == "-" {
        Box::new(BufWriter::new(io::stdout().lock()))
    } else {
        let f = File::create(path).map_err(|e| format!("failed to create `{path}`: {e}"))?;
        Box::new(BufWriter::new(f))
    };
    let initial_bytes = drain_capture(runner, &mut writer, "net_capture_drain")?;
    Ok(Some(CaptureHandle {
        writer,
        ports,
        initial_bytes,
    }))
}

fn setup_feed(
    runner: &mut WasmRunner,
    args: &NetWasmArgs,
) -> Result<Option<Box<dyn Read>>, String> {
    let Some(path) = args.feed.as_deref() else {
        return Ok(None);
    };
    let cfg = build_feed_config(&args.feed_map, args.feed_mode.into(), args.feed_scale)?;
    let cfg_json = serde_json::to_vec(&cfg).map_err(|e| format!("json error: {e}"))?;
    let res = wasm_call_json(runner, "net_feed_configure", &cfg_json)?;
    if let Some(err) = res.get("error").and_then(Value::as_str) {
        return Err(format!("net_feed_configure failed: {err}"));
    }
    let reader: Box<dyn Read> = if path == "-" {
        Box::new(BufReader::new(io::stdin()))
    } else {
        let f = File::open(path).map_err(|e| format!("failed to open `{path}`: {e}"))?;
        Box::new(BufReader::new(f))
    };
    Ok(Some(reader))
}

fn should_pump_feed(last_stats: Option<&Value>, waiting: bool) -> bool {
    if waiting {
        return true;
    }
    let Some(stats) = last_stats else {
        return true;
    };
    let free_bytes = stats["free_bytes"].as_u64().unwrap_or(u64::MAX);
    let queued = stats["queued_frames"].as_u64().unwrap_or(0);
    queued == 0 || (free_bytes >= FEED_CHUNK_BYTES as u64 && queued < 2048)
}

fn pump_feed_chunk(
    runner: &mut WasmRunner,
    reader: &mut dyn Read,
    chunk: &mut [u8],
    eof_sent: &mut bool,
) -> Result<Option<Value>, String> {
    if *eof_sent {
        return Ok(None);
    }
    let n = reader
        .read(chunk)
        .map_err(|e| format!("feed read error: {e}"))?;
    if n == 0 {
        let res = wasm_call_noarg_json(runner, "net_feed_eof")?;
        *eof_sent = true;
        Ok(res.get("stats").cloned())
    } else {
        let res = wasm_call_json(runner, "net_feed_push", &chunk[..n])?;
        if let Some(err) = res.get("error").and_then(Value::as_str) {
            return Err(format!("net_feed_push failed: {err}"));
        }
        Ok(res.get("stats").cloned())
    }
}

fn drive_loop(
    runner: &mut WasmRunner,
    args: &NetWasmArgs,
    feed_reader: &mut Option<Box<dyn Read>>,
    capture: &mut Option<CaptureHandle>,
) -> Result<Value, String> {
    let mut now_s = 0.0f64;
    let mut feed_injected = 0u64;
    let mut captured_bytes = capture.as_ref().map_or(0, |c| c.initial_bytes);
    let mut verdicts = Value::Array(Vec::new());
    let mut feed_stats: Option<Value> = None;
    let mut feed_waiting = false;
    let mut feed_eof_sent = false;
    let mut chunk = vec![0u8; FEED_CHUNK_BYTES];
    let mut idle_steps = 0;

    while now_s < args.duration {
        count_idle_step(&mut idle_steps, now_s)?;
        runner.refuel()?;
        if let Some(reader) = feed_reader.as_mut() {
            if should_pump_feed(feed_stats.as_ref(), feed_waiting) {
                if let Some(st) =
                    pump_feed_chunk(runner, reader.as_mut(), &mut chunk, &mut feed_eof_sent)?
                {
                    feed_stats = Some(st);
                    idle_steps = 0;
                }
            }
        }
        let step = wasm_call_step(runner, 1)?;
        let then_s = step["now_s"].as_f64().ok_or("`net_step` tells no time")?;
        if then_s > now_s {
            (now_s, idle_steps) = (then_s, 0);
        }
        feed_injected += step["feed_injected"].as_u64().unwrap_or(0);
        feed_waiting = step["feed_waiting"].as_bool().unwrap_or(false);
        if let Some(st) = step.get("feed_stats").filter(|v| !v.is_null()) {
            feed_stats = Some(st.clone());
        }
        if let Some(v) = step.get("verdicts") {
            verdicts = v.clone();
        }
        if let Some(cap) = capture.as_mut() {
            captured_bytes += drain_capture(runner, &mut cap.writer, "net_capture_drain")?;
        }
    }
    let cap_ports = finish_capture(runner, capture, &mut captured_bytes)?;
    let (dropped_bp, dropped_unmapped) = feed_drop_counts(feed_stats.as_ref());
    Ok(json!({
        "now_s": now_s,
        "feed_injected": feed_injected,
        "feed_dropped_backpressure": dropped_bp,
        "feed_dropped_unmapped": dropped_unmapped,
        "captured_bytes": captured_bytes,
        "capture_ports": cap_ports,
        "verdicts": verdicts,
        "fuel_consumed": runner.fuel_consumed(),
    }))
}

fn count_idle_step(idle_steps: &mut usize, now_s: f64) -> Result<(), String> {
    *idle_steps += 1;
    match *idle_steps > MAX_IDLE_STEPS {
        true => Err(format!("the simulation is stuck at {now_s} s")),
        false => Ok(()),
    }
}

fn feed_drop_counts(stats: Option<&Value>) -> (u64, u64) {
    let bp = stats
        .and_then(|s| s["packets_dropped_backpressure"].as_u64())
        .unwrap_or(0);
    let unmapped = stats
        .and_then(|s| s["packets_dropped_unmapped"].as_u64())
        .unwrap_or(0);
    (bp, unmapped)
}

fn finish_capture(
    runner: &mut WasmRunner,
    capture: &mut Option<CaptureHandle>,
    captured_bytes: &mut usize,
) -> Result<Vec<String>, String> {
    let Some(cap) = capture.as_mut() else {
        return Ok(Vec::new());
    };
    runner.refuel()?;
    *captured_bytes += drain_capture(runner, &mut cap.writer, "net_capture_finish")?;
    cap.writer
        .flush()
        .map_err(|e| format!("capture flush error: {e}"))?;
    Ok(cap.ports.clone())
}

fn wasm_call_json(runner: &mut WasmRunner, name: &str, payload: &[u8]) -> Result<Value, String> {
    runner.refuel()?;
    let len = i32::try_from(payload.len()).map_err(|_| "payload exceeds i32 length".to_string())?;
    let ptr = runner.call_i32_i32("alloc", len)?;
    if !payload.is_empty() {
        runner.write_bytes(ptr as u32, payload)?;
    }
    let call_res = runner.call_i32_i32_i32(name, ptr, len);
    let _ = runner.call_i32_i32_void("dealloc", ptr, len);
    let _status = call_res?;
    read_output_json(runner)
}

fn wasm_call_noarg_json(runner: &mut WasmRunner, name: &str) -> Result<Value, String> {
    runner.refuel()?;
    let _status = runner.call_i32(name)?;
    read_output_json(runner)
}

fn wasm_call_step(runner: &mut WasmRunner, buckets: i32) -> Result<Value, String> {
    let status = runner.call_i32_i32("net_step", buckets)?;
    let val = read_output_json(runner)?;
    if status != 0 {
        let err = val["error"].as_str().unwrap_or("net_step failed");
        return Err(err.to_string());
    }
    Ok(val)
}

fn read_output_json(runner: &mut WasmRunner) -> Result<Value, String> {
    let ptr = runner.call_i32("output_ptr")? as u32;
    let len = runner.call_i32("output_len")? as usize;
    let bytes = runner.read_bytes(ptr, len)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON from wasm: {e}"))
}

fn drain_capture(
    runner: &mut WasmRunner,
    writer: &mut Box<dyn Write>,
    export: &str,
) -> Result<usize, String> {
    let len = runner.call_i32(export)? as usize;
    if len == 0 {
        return Ok(0);
    }
    let ptr = runner.call_i32("capture_ptr")? as u32;
    let bytes = runner.read_bytes(ptr, len)?;
    writer
        .write_all(&bytes)
        .map_err(|e| format!("capture write error: {e}"))?;
    Ok(bytes.len())
}

pub(crate) fn build_feed_config(
    maps: &[String],
    mode: FeedMode,
    feed_scale: f64,
) -> Result<FeedConfig, String> {
    let mut ports = Vec::with_capacity(maps.len());
    for spec in maps {
        ports.push(crate::net_control::parse_feed_map(
            spec,
            mode,
            Default::default(),
        )?);
    }
    Ok(FeedConfig {
        ports,
        feed_scale,
        ..FeedConfig::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_feed_maps() {
        let cfg = build_feed_config(
            &[
                "frontCamL=frontCamL.eth".into(),
                "radar=frontRadar.eth".into(),
            ],
            FeedMode::Overlay,
            0.5,
        )
        .expect("valid maps");
        assert_eq!(cfg.ports.len(), 2);
        assert_eq!(cfg.ports[0].if_name, "frontCamL");
        assert_eq!(cfg.ports[0].node, "frontCamL");
        assert_eq!(cfg.ports[0].port, "eth");
        assert_eq!(cfg.ports[0].mode, FeedMode::Overlay);
        assert!((cfg.feed_scale - 0.5).abs() < 1e-12);
    }

    #[test]
    fn a_duration_is_a_number_of_seconds_above_0() {
        assert_eq!(positive_seconds("0.2"), Ok(0.2));
        for wrong in ["nan", "inf", "0", "-1", "long"] {
            assert!(positive_seconds(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_run_that_is_stuck_ends_with_an_error() {
        let mut idle_steps = 0;
        for _ in 0..MAX_IDLE_STEPS {
            assert_eq!(count_idle_step(&mut idle_steps, 0.5), Ok(()));
        }
        let stuck = count_idle_step(&mut idle_steps, 0.5).unwrap_err();
        assert_eq!(stuck, "the simulation is stuck at 0.5 s");
    }

    #[test]
    fn rejects_malformed_feed_maps() {
        assert!(build_feed_config(&["noequals".into()], FeedMode::Replace, 1.0).is_err());
        assert!(build_feed_config(&["cam=nodot".into()], FeedMode::Replace, 1.0).is_err());
        assert!(build_feed_config(&["=node.eth".into()], FeedMode::Replace, 1.0).is_err());
        assert!(build_feed_config(&["cam=.eth".into()], FeedMode::Replace, 1.0).is_err());
    }

    #[test]
    fn detects_failed_verdicts_and_backpressure_throttling() {
        assert!(!has_failed_verdict(&json!([])));
        assert!(!has_failed_verdict(
            &json!([{ "id": "R1", "status": "pass" }, { "id": "R2", "status": "unknown" }])
        ));
        assert!(has_failed_verdict(
            &json!([{ "id": "R1", "status": "pass" }, { "id": "R2", "status": "fail" }])
        ));
        assert!(has_failed_verdict(
            &json!([{ "id": "R1", "status": "error" }])
        ));
        assert!(!should_pump_feed(
            Some(&json!({ "free_bytes": 1024, "queued_frames": 50 })),
            false
        ));
        assert!(should_pump_feed(
            Some(&json!({ "free_bytes": 1024, "queued_frames": 50 })),
            true
        ));
        assert!(should_pump_feed(
            Some(&json!({ "free_bytes": 1_000_000, "queued_frames": 10 })),
            false
        ));
    }
}
