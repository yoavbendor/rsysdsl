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
use sysml_net::feed::{FeedConfig, FeedMode, PortFeedConfig};

const FEED_CHUNK_BYTES: usize = 64 * 1024;
const MAX_STEPS: usize = 200_000;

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
    #[arg(long, default_value_t = 1.0)]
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
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::from(2)
        }
    }
}

struct CaptureHandle {
    writer: Box<dyn Write>,
    ports: Vec<String>,
}

fn run_net_wasm(args: &NetWasmArgs) -> Result<Value, String> {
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
    let ports = res["ports"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut writer: Box<dyn Write> = if path == "-" {
        Box::new(BufWriter::new(io::stdout().lock()))
    } else {
        let f = File::create(path).map_err(|e| format!("failed to create `{path}`: {e}"))?;
        Box::new(BufWriter::new(f))
    };
    let _ = drain_capture(runner, &mut writer, "net_capture_drain")?;
    Ok(Some(CaptureHandle { writer, ports }))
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

fn pump_feed_chunk(
    runner: &mut WasmRunner,
    reader: &mut dyn Read,
    chunk: &mut [u8],
    eof_sent: &mut bool,
) -> Result<(), String> {
    if *eof_sent {
        return Ok(());
    }
    let n = reader
        .read(chunk)
        .map_err(|e| format!("feed read error: {e}"))?;
    if n == 0 {
        let _ = wasm_call_noarg_json(runner, "net_feed_eof")?;
        *eof_sent = true;
    } else {
        let res = wasm_call_json(runner, "net_feed_push", &chunk[..n])?;
        if let Some(err) = res.get("error").and_then(Value::as_str) {
            return Err(format!("net_feed_push failed: {err}"));
        }
    }
    Ok(())
}

fn drive_loop(
    runner: &mut WasmRunner,
    args: &NetWasmArgs,
    feed_reader: &mut Option<Box<dyn Read>>,
    capture: &mut Option<CaptureHandle>,
) -> Result<Value, String> {
    let mut now_s = 0.0f64;
    let mut feed_injected = 0u64;
    let mut captured_bytes = 0usize;
    let mut verdicts = Value::Array(Vec::new());
    let mut feed_eof_sent = false;
    let mut chunk = vec![0u8; FEED_CHUNK_BYTES];

    for _ in 0..MAX_STEPS {
        runner.refuel()?;
        if let Some(reader) = feed_reader.as_mut() {
            pump_feed_chunk(runner, reader.as_mut(), &mut chunk, &mut feed_eof_sent)?;
        }
        let step = wasm_call_step(runner, 1)?;
        now_s = step["now_s"].as_f64().unwrap_or(now_s);
        feed_injected += step["feed_injected"].as_u64().unwrap_or(0);
        if let Some(v) = step.get("verdicts") {
            verdicts = v.clone();
        }
        if let Some(cap) = capture.as_mut() {
            captured_bytes += drain_capture(runner, &mut cap.writer, "net_capture_drain")?;
        }
        if now_s >= args.duration {
            break;
        }
    }
    let cap_ports = if let Some(cap) = capture.as_mut() {
        runner.refuel()?;
        captured_bytes += drain_capture(runner, &mut cap.writer, "net_capture_finish")?;
        cap.writer
            .flush()
            .map_err(|e| format!("capture flush error: {e}"))?;
        cap.ports.clone()
    } else {
        Vec::new()
    };
    Ok(json!({
        "now_s": now_s,
        "feed_injected": feed_injected,
        "captured_bytes": captured_bytes,
        "capture_ports": cap_ports,
        "verdicts": verdicts,
        "fuel_consumed": runner.fuel_consumed(),
    }))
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
        let (if_name, target) = spec
            .split_once('=')
            .ok_or_else(|| format!("invalid --feed-map `{spec}`: expected IF_NAME=NODE.PORT"))?;
        let (node, port) = target
            .split_once('.')
            .ok_or_else(|| format!("invalid --feed-map `{spec}`: expected NODE.PORT after `=`"))?;
        if if_name.is_empty() || node.is_empty() || port.is_empty() {
            return Err(format!(
                "invalid --feed-map `{spec}`: interface, node, and port must be non-empty"
            ));
        }
        ports.push(PortFeedConfig {
            if_name: if_name.to_string(),
            node: node.to_string(),
            port: port.to_string(),
            mode,
            ptp: Default::default(),
            rewrite: None,
            default_pcp: 0,
        });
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
    fn rejects_malformed_feed_maps() {
        assert!(build_feed_config(&["noequals".into()], FeedMode::Replace, 1.0).is_err());
        assert!(build_feed_config(&["cam=nodot".into()], FeedMode::Replace, 1.0).is_err());
        assert!(build_feed_config(&["=node.eth".into()], FeedMode::Replace, 1.0).is_err());
        assert!(build_feed_config(&["cam=.eth".into()], FeedMode::Replace, 1.0).is_err());
    }
}
