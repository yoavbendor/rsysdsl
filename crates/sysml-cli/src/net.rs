//! `net-config`, `net-sim` and `net-query`: the networked-sensor commands (sysml-net).

use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, ValueEnum};
use sysml_net::builder::{build, BuilderParams, IpMode, Phases, Topology};
use sysml_net::columnar::RunFormat;
use sysml_net::elaborate::{elaborate_units, parse_quantity, ElaborateOptions, Override};
use sysml_net::net::{BridgeKind, Seconds, SimulationConfig, TraceLevel, TxPattern};

#[derive(Clone, Copy, ValueEnum)]
pub enum CliTopology {
    Star,
    Line,
    Ring,
    Tree,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum CliIp {
    V4,
    V6,
    Mixed,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum CliPhases {
    Coherent,
    Staggered,
    Random,
}

#[derive(Args)]
pub struct NetConfigArgs {
    /// Number of sensors (target space: 8, 16, 24, 32).
    #[arg(long, default_value_t = 8)]
    sensors: u32,
    /// Class weights A:B:C:D (2 Mbit/s@10 fps : 8@20 : 32@30 control : 128@30).
    #[arg(long, default_value = "1:1:1:1")]
    mix: String,
    /// Number of switches (target space: 1, 2, 4, 6).
    #[arg(long, default_value_t = 2)]
    switches: u32,
    #[arg(long, value_enum, default_value = "line")]
    topology: CliTopology,
    /// Number of ECUs (target space: 1, 2, 4). ecu1 is the grandmaster.
    #[arg(long, default_value_t = 2)]
    ecus: u32,
    #[arg(long, value_enum, default_value = "mixed")]
    ip: CliIp,
    #[arg(long, value_enum, default_value = "coherent")]
    phases: CliPhases,
    /// paced | perLineBurst | singleBurst.
    #[arg(long, value_parser = named::<TxPattern>, default_value = "perLineBurst")]
    pattern: TxPattern,
    /// timeAware | transparent.
    #[arg(long, value_parser = named::<BridgeKind>, default_value = "timeAware")]
    bridges: BridgeKind,
    #[arg(long, default_value_t = 10.0)]
    duration: f64,
    #[arg(long, default_value_t = 2.0)]
    warmup: f64,
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Simulation trace level written into the model: off | summary | events | full.
    #[arg(long = "trace", value_parser = named::<TraceLevel>, default_value = "events")]
    trace: TraceLevel,
    /// Sampling interval (s) of continuous states such as the true clock offset.
    #[arg(long, default_value_t = 1.0e-3)]
    sample_interval: f64,
    #[arg(long, default_value = "NetSensorsGen")]
    package: String,
    #[arg(long, default_value = "net")]
    system: String,
    /// Output `.sysml` file (stdout when omitted).
    #[arg(short, long)]
    output: Option<PathBuf>,
}

/// A value of an enumeration of the network library, by its name in SysML.
fn named<T: serde::de::DeserializeOwned>(name: &str) -> Result<T, String> {
    serde_json::from_value(name.into()).map_err(|e| e.to_string())
}

pub fn cmd_net_config(a: NetConfigArgs) -> ExitCode {
    let mix: Vec<u32> = a
        .mix
        .split(':')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    if mix.len() != 4 {
        eprintln!("error: --mix expects four weights A:B:C:D, got `{}`", a.mix);
        return ExitCode::FAILURE;
    }
    let p = BuilderParams {
        package: a.package,
        system: a.system,
        sensors: a.sensors,
        mix: [mix[0], mix[1], mix[2], mix[3]],
        switches: a.switches,
        topology: match a.topology {
            CliTopology::Star => Topology::Star,
            CliTopology::Line => Topology::Line,
            CliTopology::Ring => Topology::Ring,
            CliTopology::Tree => Topology::Tree,
        },
        ecus: a.ecus,
        ip: match a.ip {
            CliIp::V4 => IpMode::V4,
            CliIp::V6 => IpMode::V6,
            CliIp::Mixed => IpMode::Mixed,
        },
        phases: match a.phases {
            CliPhases::Coherent => Phases::Coherent,
            CliPhases::Staggered => Phases::Staggered,
            CliPhases::Random => Phases::Random,
        },
        pattern: a.pattern,
        bridge_kind: a.bridges,
        sim: SimulationConfig {
            duration_s: Seconds(a.duration),
            warmup_s: Seconds(a.warmup),
            seed: a.seed,
            trace_level: a.trace,
            trace_sample_interval_s: Seconds(a.sample_interval),
        },
    };
    let text = match build(&p) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    match a.output {
        Some(out) => {
            if let Err(e) = fs::write(&out, &text) {
                eprintln!("error: failed to write '{}': {e}", out.display());
                return ExitCode::FAILURE;
            }
            eprintln!(
                "wrote {} ({} bytes); simulate with: rsysdsl net-sim {}",
                out.display(),
                text.len(),
                out.display()
            );
        }
        None => print!("{text}"),
    }
    ExitCode::SUCCESS
}

#[derive(Clone, Copy, ValueEnum)]
pub enum CliFeedMode {
    Replace,
    Overlay,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum CliFeedPtp {
    Channel,
    PassAsData,
    Ignore,
}

#[derive(Args)]
pub struct NetSimArgs {
    /// Model `.sysml` files. `SysmlStdNet` is added automatically when no file defines it.
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// System part to simulate (default: the top-level part that holds a GptpDomain).
    #[arg(long)]
    root: Option<String>,
    /// Override any model value: `--set sw*.kind=transparent`, `--set sim.duration=2`,
    /// `--set d1.release.phase="0.004 [s]"` (paths relative to the system part).
    #[arg(long = "set", value_name = "PATH=VALUE")]
    set: Vec<String>,
    /// Write the run (every state change, `full` events, summary). A path ending in `.jsonl`
    /// or `.json` gets one JSONL file; any other path is a run directory of tables
    /// (`run.json`, `states`, `changes`, `events`) streamed while the simulation runs.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Table format of a run directory: parquet (default when built with it) | arrows | jsonl.
    #[arg(long)]
    format: Option<String>,
    /// Print the elaborated network (NetSpec JSON) and exit without simulating.
    #[arg(long)]
    spec: bool,
    /// Exit with code 1 when a requirement verdict fails.
    #[arg(long)]
    strict: bool,
    /// Write every frame seen at the captured ports, as full Ethernet bytes (data as UDP/IP,
    /// gPTP as IEEE 802.1AS messages), to this PCAPNG file: one interface per port, both
    /// directions, nanosecond simulation timestamps.
    #[arg(long, value_name = "FILE")]
    pcapng: Option<PathBuf>,
    /// Ports to capture with `--pcapng`, as globs on `<system>.<node>.<port>`
    /// (`--capture '*.sw1.*'`); repeatable; default every port.
    #[arg(long, value_name = "GLOB", requires = "pcapng")]
    capture: Vec<String>,
    /// Stream external Ethernet/gPTP packets from a PCAPNG file, FIFO, or `-` (stdin).
    #[arg(long, value_name = "FILE|-")]
    feed: Option<PathBuf>,
    /// Write outbound channeled gPTP and SyncCredit PCAPNG blocks to a file, FIFO, or `-` (stdout).
    #[arg(long, value_name = "FILE|-")]
    feed_out: Option<PathBuf>,
    /// Map a PCAPNG interface name (or `*`) to a modeled port: `--feed-map cam1.eth=cam1.eth`.
    #[arg(long = "feed-map", value_name = "IF=NODE.PORT")]
    feed_map: Vec<String>,
    /// Whether external PCAPNG traffic replaces synthetic streams on mapped ports or overlays them.
    #[arg(long, value_enum, default_value = "replace")]
    feed_mode: CliFeedMode,
    /// How IEEE 802.1AS (`0x88f7`) frames on mapped feed ports are handled.
    #[arg(long, value_enum, default_value = "channel")]
    feed_ptp: CliFeedPtp,
    /// Scale factor applied to incoming PCAPNG packet timestamps (> 0, default 1.0).
    #[arg(long, default_value_t = 1.0)]
    feed_scale: f64,
    /// Replay speed multiplier (0 = as fast as possible, 1.0 = real time, 0.1 = 0.1x real time).
    #[arg(long, default_value_t = 0.0)]
    speed: f64,
    /// JSON-lines AI-agent control/orchestration endpoint: `stdio`, `unix:<PATH>`, or `tcp:<HOST:PORT>`.
    #[arg(long, value_name = "ENDPOINT")]
    control: Option<String>,
    /// Start paused when `--control` is enabled so a controller can inspect/patch before resuming.
    #[arg(long, requires = "control")]
    start_paused: bool,
}

#[derive(Args)]
pub struct NetCheckArgs {
    /// Model `.sysml` files. `SysmlStdNet` is added automatically when no file defines it.
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// System part to check (default: the top-level part that holds a GptpDomain).
    #[arg(long)]
    root: Option<String>,
    /// Override model values, as `net-sim --set`.
    #[arg(long = "set", value_name = "PATH=VALUE")]
    set: Vec<String>,
}

/// Configuration checks (MAC and IP clashes per broadcast domain, unprotected layer-2 loops)
/// and burst-alignment bounds (link overload, the backlog where streams converge, queue and
/// shared-buffer overflow). Exit code 1 when any finding is an error not allowed by the model.
pub fn cmd_net_check(a: NetCheckArgs, pretty: bool) -> ExitCode {
    let spec = match elaborate_cli(&a.files, a.root, &a.set) {
        Ok(s) => through_model(s),
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    for w in &spec.warnings {
        eprintln!("warning: {w}");
    }
    let (findings, bounds) = sysml_net::check::check_all(&spec);
    print_findings(&findings, true);
    if let Some(b) = &bounds {
        for n in &b.notes {
            eprintln!("note: {n}");
        }
    }
    let errors = findings.iter().filter(|f| f.is_error()).count();
    let allowed = findings.iter().filter(|f| f.allowed.is_some()).count();
    crate::output::print_json(
        &serde_json::json!({
            "system": spec.system,
            "errors": errors,
            "allowed": allowed,
            "findings": findings,
            "bounds": bounds,
        }),
        pretty,
    );
    if errors > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[derive(Args)]
pub struct NetImportArgs {
    /// Model `.sysml` files, as `net-check`. `SysmlStdNet` is added automatically when no file defines it.
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// System part to import (default: the top-level part that holds a GptpDomain).
    #[arg(long)]
    root: Option<String>,
    /// Override model values, as `net-sim --set`.
    #[arg(long = "set", value_name = "PATH=VALUE")]
    set: Vec<String>,
    /// Name of the generated function (default: the system part's name in snake_case).
    #[arg(long)]
    fn_name: Option<String>,
    /// Output `.rs` file (stdout when omitted).
    #[arg(short, long)]
    out: Option<PathBuf>,
}

/// The elaborated network as Rust model code (`sysml_net::net::codegen`): the model's source of
/// truth becomes code, and lowering the code gives back the same spec.
pub fn cmd_net_import(a: NetImportArgs) -> ExitCode {
    let spec = match elaborate_cli(&a.files, a.root, &a.set) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let net = match sysml_net::net::Network::from_spec(&spec) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let fn_name = a
        .fn_name
        .unwrap_or_else(|| sysml_net::net::codegen::fn_name_for(&spec.system));
    let source = a
        .files
        .iter()
        .map(|f| f.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let text = match sysml_net::net::codegen::rust_source(&net, &fn_name, &source) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    write_out(a.out, &text)
}

#[derive(Args)]
pub struct NetExportArgs {
    /// Model `.sysml` files, as `net-check`, or one `.json` file with a resolved network
    /// (`NetSpec`), such as a control session's `get_spec`.
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// System part to export (default: the top-level part that holds a GptpDomain).
    #[arg(long)]
    root: Option<String>,
    /// Override model values, as `net-sim --set`; the exported model has the new ones.
    #[arg(long = "set", value_name = "PATH=VALUE")]
    set: Vec<String>,
    /// Output `.sysml` file (stdout when omitted).
    #[arg(short, long)]
    out: Option<PathBuf>,
}

/// The network as one self-contained SysML package over `SysmlStdNet`. Fails, naming it, on a
/// value that has no SysML form.
pub fn cmd_net_export(a: NetExportArgs) -> ExitCode {
    let result = network_of(&a).and_then(|net| net.to_sysml());
    let text = match result {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    write_out(a.out, &text)
}

fn network_of(a: &NetExportArgs) -> Result<sysml_net::net::Network, String> {
    if let [one] = a.files.as_slice() {
        if one.extension().is_some_and(|e| e == "json") {
            if a.root.is_some() || !a.set.is_empty() {
                return Err("--root and --set are for SysML files".into());
            }
            let text = fs::read_to_string(one).map_err(|e| format!("{}: {e}", one.display()))?;
            let spec: sysml_net::spec::NetSpec =
                serde_json::from_str(&text).map_err(|e| format!("{}: {e}", one.display()))?;
            return sysml_net::net::Network::from_spec(&spec);
        }
    }
    let units = net_units(&a.files)?;
    let overrides = a
        .set
        .iter()
        .map(|s| s.parse::<Override>())
        .collect::<Result<Vec<_>, _>>()?;
    let opts = ElaborateOptions {
        root: a.root.clone(),
        overrides,
    };
    let read = sysml_net::elaborate::network_from_units(&units, &opts)?;
    for w in &read.warnings {
        eprintln!("warning: {w}");
    }
    for path in &read.unread {
        eprintln!("warning: {path} is not read by the simulator, so it is not exported");
    }
    Ok(read.network)
}

fn write_out(out: Option<PathBuf>, text: &str) -> ExitCode {
    match out {
        Some(out) => {
            if let Err(e) = fs::write(&out, text) {
                eprintln!("error: failed to write '{}': {e}", out.display());
                return ExitCode::FAILURE;
            }
            eprintln!("wrote {} ({} bytes)", out.display(), text.len());
        }
        None => print!("{text}"),
    }
    ExitCode::SUCCESS
}

fn elaborate_cli(
    files: &[PathBuf],
    root: Option<String>,
    set: &[String],
) -> Result<sysml_net::spec::NetSpec, String> {
    let units = net_units(files)?;
    let overrides = set
        .iter()
        .map(|s| s.parse::<Override>())
        .collect::<Result<Vec<_>, _>>()?;
    elaborate_units(&units, &ElaborateOptions { root, overrides })
}

/// Every network runs as a Rust model: the elaborated spec is imported into a
/// [`sysml_net::net::Network`] and lowered again. A spec the model cannot hold runs as it is,
/// with a note saying why.
fn through_model(spec: sysml_net::spec::NetSpec) -> sysml_net::spec::NetSpec {
    let (spec, route) = sysml_net::net::import::through_model(spec);
    if let sysml_net::net::import::Route::SpecOnly(why) = route {
        eprintln!("note: run from the spec, not a Rust model: {why}");
    }
    spec
}

/// Findings on stderr as `error[check]` / `warning[check]` / `info[check]` (infos only with
/// `info`), allowed ones as notes with their reason.
fn print_findings(findings: &[sysml_net::check::Finding], info: bool) {
    use sysml_net::check::Severity;
    for f in findings {
        match (&f.allowed, f.severity) {
            (Some(why), _) => eprintln!("note[{}]: allowed ({why}): {}", f.check, f.message),
            (None, Severity::Error) => eprintln!("error[{}]: {}", f.check, f.message),
            (None, Severity::Warning) => eprintln!("warning[{}]: {}", f.check, f.message),
            (None, Severity::Info) if info => eprintln!("info[{}]: {}", f.check, f.message),
            (None, Severity::Info) => {}
        }
    }
}

/// Model files plus the bundled SysmlStdNet when none of them defines it.
pub fn net_units(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut units = Vec::new();
    for f in files {
        let t =
            fs::read_to_string(f).map_err(|e| format!("failed to read '{}': {e}", f.display()))?;
        units.push((f.display().to_string(), t));
    }
    if !units.iter().any(|(_, t)| t.contains("package SysmlStdNet")) {
        units.push((
            "<SysmlStdNet>".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ));
    }
    Ok(units)
}

/// Streaming a run frees a chunk-sized buffer per column and per page on three threads. glibc
/// raises its mmap threshold after the first such free, then keeps the freed memory in its
/// per-thread heaps: on 32x6 at `full` the peak RSS reached 450 MB instead of 50 MB. A fixed
/// threshold returns those buffers to the system when they are freed.
fn bound_heap_growth() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
        }
        const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
        // SAFETY: mallopt only changes allocator tuning; it is called before the writer threads start.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 128 * 1024);
        }
    }
}

pub fn cmd_net_sim(a: NetSimArgs, pretty: bool) -> ExitCode {
    let units = match net_units(&a.files) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut overrides = Vec::new();
    for s in &a.set {
        match s.parse::<Override>() {
            Ok(o) => overrides.push(o),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    let opts = ElaborateOptions {
        root: a.root,
        overrides,
    };
    let spec = match elaborate_units(&units, &opts) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let spec = through_model(spec);
    if a.spec {
        crate::output::print_json(&spec, pretty);
        return ExitCode::SUCCESS;
    }
    for w in &spec.warnings {
        eprintln!("warning: {w}");
    }
    // The simulator runs a faulty configuration too (that is how a mixup is studied); errors
    // are reported, and `net-check` is the gate.
    let (findings, bounds) = sysml_net::check::check_all(&spec);
    print_findings(&findings, false);
    if !spec.code_defaults.is_empty() {
        eprintln!(
            "warning: {} value(s) are not in the model or its library; the simulator used:",
            spec.code_defaults.len()
        );
        for d in &spec.code_defaults {
            eprintln!("  {d}");
        }
    }
    let spec_warnings = spec.warnings.clone();
    let mut header = serde_json::json!({
        "system": spec.system,
        "files": a.files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>(),
        "overrides": a.set,
        "seed": spec.sim.seed,
        "duration_s": spec.sim.duration_s,
        "trace_level": spec.sim.trace_level,
        // Configuration and burst findings; allowed ones are the run's intentional faults.
        "findings": findings,
        // Static per-queue bounds, to compare with the run's queue peaks.
        "bounds": bounds.as_ref().map(|b| &b.queues),
        // The elaborated network, so a run directory is self-describing (`net-view`).
        "spec": serde_json::to_value(&spec).unwrap_or_default(),
    });
    // Where the run goes: one JSONL file, or a directory of streamed tables.
    let dir_format = match (a.out.as_deref(), a.format.as_deref()) {
        (None, Some(_)) => {
            eprintln!("error: --format needs --out");
            return ExitCode::FAILURE;
        }
        (None, None) | (Some(_), Some("jsonl")) => None,
        (Some(_), Some(f)) => match f.parse::<RunFormat>() {
            Ok(f) => Some(f),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        },
        (Some(p), None) => {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            (!matches!(ext, "jsonl" | "json" | "ndjson")).then(RunFormat::best)
        }
    };
    let stream = match (&a.out, dir_format) {
        (Some(dir), Some(fmt)) => Some((dir.as_path(), fmt)),
        _ => None,
    };
    if stream.is_some() {
        bound_heap_growth();
    }
    let capture = match &a.pcapng {
        None => None,
        Some(p) => {
            let w = fs::File::create(p)
                .map(std::io::BufWriter::new)
                .and_then(sysml_net::capture::PcapNgWriter::new);
            match w {
                Ok(w) => Some(sysml_net::sim::CaptureRequest {
                    ports: a.capture.clone(),
                    sink: Box::new(w),
                }),
                Err(e) => {
                    eprintln!("error: failed to create '{}': {e}", p.display());
                    return ExitCode::FAILURE;
                }
            }
        }
    };
    let control_ep = match &a.control {
        None => None,
        Some(raw) => match crate::net_control::ControlEndpoint::parse(raw) {
            Ok(ep) => Some(ep),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    if !a.speed.is_finite() || a.speed < 0.0 {
        eprintln!("error: `--speed` must be finite and >= 0, got {}", a.speed);
        return ExitCode::FAILURE;
    }
    if !a.feed_scale.is_finite() || a.feed_scale <= 0.0 {
        eprintln!(
            "error: `--feed-scale` must be finite and > 0, got {}",
            a.feed_scale
        );
        return ExitCode::FAILURE;
    }
    let feed_uses_stdin = a.feed.as_deref().is_some_and(|p| p.as_os_str() == "-");
    let feed_out_uses_stdout = a.feed_out.as_deref().is_some_and(|p| p.as_os_str() == "-");
    let control_uses_stdio = matches!(control_ep, Some(crate::net_control::ControlEndpoint::Stdio));
    if control_uses_stdio && (feed_uses_stdin || feed_out_uses_stdout) {
        eprintln!("error: `--control stdio` cannot be combined with `--feed -` or `--feed-out -`");
        return ExitCode::FAILURE;
    }
    if a.feed.is_some() && a.feed_map.is_empty() {
        eprintln!("error: `--feed` requires at least one `--feed-map <IF=NODE.PORT>`");
        return ExitCode::FAILURE;
    }
    let feed_mode = match a.feed_mode {
        CliFeedMode::Replace => sysml_net::feed::FeedMode::Replace,
        CliFeedMode::Overlay => sysml_net::feed::FeedMode::Overlay,
    };
    let feed_ptp = match a.feed_ptp {
        CliFeedPtp::Channel => sysml_net::feed::ExternalPtpMode::Channel,
        CliFeedPtp::PassAsData => sysml_net::feed::ExternalPtpMode::PassAsData,
        CliFeedPtp::Ignore => sysml_net::feed::ExternalPtpMode::Ignore,
    };
    let feed_config = if !a.feed_map.is_empty() {
        let mut ports = Vec::with_capacity(a.feed_map.len());
        for raw in &a.feed_map {
            match crate::net_control::parse_feed_map(raw, feed_mode, feed_ptp) {
                Ok(p) => ports.push(p),
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        Some(sysml_net::feed::FeedConfig {
            ports,
            feed_scale: a.feed_scale,
            ..sysml_net::feed::FeedConfig::default()
        })
    } else {
        None
    };

    let interactive =
        a.feed.is_some() || a.feed_out.is_some() || control_ep.is_some() || a.speed > 0.0;
    let sim_outcome = if interactive {
        crate::net_control::run_interactive_net_sim(
            spec,
            stream,
            capture,
            crate::net_control::InteractiveOptions {
                feed_in: a.feed.clone(),
                feed_out: a.feed_out.clone(),
                feed_config,
                speed: a.speed,
                control: control_ep,
                start_paused: a.start_paused,
            },
        )
    } else {
        sysml_net::sim::simulate_with_capture(spec, stream, capture)
    };
    let (summary, mut obs, captured) = match sim_outcome {
        Ok(x) => x,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Warnings the simulator adds when it builds the network (routes, multicast tables).
    for w in summary
        .warnings
        .iter()
        .filter(|w| !spec_warnings.contains(w))
    {
        eprintln!("warning: {w}");
    }
    if let (Some(p), Some(c)) = (&a.pcapng, &captured) {
        eprintln!(
            "wrote {} ({} frames at {} ports)",
            p.display(),
            c.records,
            c.ports.len()
        );
        header["captures"] = serde_json::json!([{
            "path": p.display().to_string(),
            "ports": c.ports,
            "format": "pcapng",
        }]);
    }
    if let Err(e) = write_run(
        &mut obs,
        a.out.as_deref(),
        stream.is_some(),
        &header,
        &summary,
    ) {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    explain_failures(&summary, a.out.as_deref());
    if !control_uses_stdio && !feed_out_uses_stdout {
        crate::output::print_json(&summary, pretty);
    }
    if a.strict && summary.status.is_problem() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// Finishes a run directory, or writes the run to one JSONL file.
fn write_run(
    obs: &mut sysml_net::observe::Observer,
    out: Option<&Path>,
    is_dir: bool,
    header: &serde_json::Value,
    summary: &sysml_net::sim::RunSummary,
) -> Result<(), String> {
    let Some(out) = out else {
        return Ok(());
    };
    let shown = out.display();
    let extra = serde_json::to_value(summary).unwrap_or_default();
    let failed = |e: std::io::Error| format!("failed to write '{shown}': {e}");
    if is_dir {
        let f = obs.finish_run(header, &extra).map_err(failed)?;
        let events = f.events.map(|n| format!(", {n} events"));
        eprintln!(
            "wrote {shown} ({} states, {} changes{}); \
             query with: rsysdsl net-query {shown} '<path or glob>' --at <seconds>, \
             view with: rsysdsl net-view {shown} -o run.html",
            f.states,
            f.changes,
            events.unwrap_or_default(),
        );
        return Ok(());
    }
    let file = fs::File::create(out).map_err(|e| format!("failed to create '{shown}': {e}"))?;
    let mut w = std::io::BufWriter::new(file);
    obs.write_jsonl(&mut w, header, &extra).map_err(failed)?;
    eprintln!(
        "wrote {shown} ({} states; query with: rsysdsl net-query {shown} '<path or glob>' --at <seconds>)",
        obs.paths().len(),
    );
    Ok(())
}

/// One line per requirement that did not pass: which, where and when; then the command that shows more.
fn explain_failures(summary: &sysml_net::sim::RunSummary, out: Option<&Path>) {
    let (run, first) = match out {
        Some(run) => (run.display().to_string(), ""),
        None => ("run".to_string(), "add `--out run`, then "),
    };
    for v in summary.requirements.iter().filter(|v| !v.status.is_pass()) {
        let (id, measured, limit) = (&v.id, &v.measured, &v.limit);
        eprintln!("{}: {id}: {measured}; limit {limit}", v.status.as_str());
        if let Some(f) = &v.failure {
            let (state, at) = (&f.state, f.at_s);
            eprintln!("more: {first}rsysdsl net-query {run} '{state}' --at {at}");
        }
    }
}

#[derive(Args)]
pub struct NetQueryArgs {
    /// Run written by `net-sim --out`: a JSONL file or a run directory.
    run: PathBuf,
    /// State path, or a glob with `*` (`'*.clock.servo.servoState'`, `'net.sw1.egress[*].queues[7].*'`).
    path: String,
    /// Simulation time: seconds (`2.5`) or with a unit (`'2500 [ms]'`).
    #[arg(long)]
    at: String,
}

pub fn cmd_net_query(a: NetQueryArgs, pretty: bool) -> ExitCode {
    let t = match parse_quantity(&a.at, None) {
        Ok(t) if t >= 0.0 => (t * 1e9).round() as u64,
        _ => {
            eprintln!("error: --at expects a time in seconds, e.g. 2.5 or '2500 [ms]'");
            return ExitCode::FAILURE;
        }
    };
    let answers = if a.run.is_dir() {
        sysml_net::columnar::query_run_dir(&a.run, &a.path, t)
    } else {
        match fs::File::open(Path::new(&a.run)) {
            Ok(f) => sysml_net::observe::query_jsonl(BufReader::new(f), &a.path, t),
            Err(e) => {
                eprintln!("error: failed to open '{}': {e}", a.run.display());
                return ExitCode::FAILURE;
            }
        }
    };
    match answers {
        Ok(answers) if answers.is_empty() => {
            eprintln!(
                "error: no state matches `{}` (or the run was written below the `events` trace level)",
                a.path
            );
            ExitCode::FAILURE
        }
        Ok(answers) => {
            crate::output::print_json(&answers, pretty);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Args)]
pub struct NetViewArgs {
    /// Run directory written by `net-sim --out <dir>` (trace level `events` or `full`).
    run: PathBuf,
    /// Output HTML file.
    #[arg(short, long)]
    out: PathBuf,
    /// Number of time buckets the run is folded into.
    #[arg(long, default_value_t = sysml_net::view::BUCKETS)]
    buckets: usize,
    /// Also write the extracted bundle as JSON to this file.
    #[arg(long)]
    extract: Option<PathBuf>,
}

pub fn cmd_net_view(a: NetViewArgs) -> ExitCode {
    if !a.run.is_dir() {
        eprintln!(
            "error: '{}' is not a run directory (write one with net-sim --out <dir>)",
            a.run.display()
        );
        return ExitCode::FAILURE;
    }
    if a.buckets == 0 || a.buckets > 100_000 {
        eprintln!("error: --buckets must be between 1 and 100000");
        return ExitCode::FAILURE;
    }
    let bundle = match sysml_net::view::extract(&a.run, a.buckets) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(p) = &a.extract {
        let json = serde_json::to_string(&bundle).unwrap_or_default();
        if let Err(e) = fs::write(p, json) {
            eprintln!("error: failed to write '{}': {e}", p.display());
            return ExitCode::FAILURE;
        }
    }
    let html = sysml_net::view::html(&bundle);
    if let Err(e) = fs::write(&a.out, &html) {
        eprintln!("error: failed to write '{}': {e}", a.out.display());
        return ExitCode::FAILURE;
    }
    eprintln!(
        "wrote {} ({} nodes, {} links, {} buckets, {} kB)",
        a.out.display(),
        bundle.nodes.len(),
        bundle.links.len(),
        bundle.buckets,
        html.len() / 1000
    );
    ExitCode::SUCCESS
}
