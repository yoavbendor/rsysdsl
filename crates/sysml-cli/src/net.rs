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

#[derive(Clone, Copy, ValueEnum)]
pub enum CliCaptureTimebase {
    Elapsed,
    Port,
    Host,
}

impl From<CliCaptureTimebase> for sysml_net::capture::CaptureTimebase {
    fn from(value: CliCaptureTimebase) -> Self {
        match value {
            CliCaptureTimebase::Elapsed => Self::Elapsed,
            CliCaptureTimebase::Port => Self::Port,
            CliCaptureTimebase::Host => Self::Host,
        }
    }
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
    /// PCAPNG timestamp clock: simulation elapsed time, port TAI, or native host UTC.
    #[arg(long, value_enum, default_value = "elapsed", requires = "pcapng")]
    capture_timebase: CliCaptureTimebase,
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
    /// How far out of order the packets of the feed may be (milliseconds of capture time). The
    /// simulation stays this far behind the feed; a packet that is later still is moved to a
    /// later time, and counted.
    #[arg(long, value_name = "MS", default_value_t = 1.0)]
    feed_reorder_ms: f64,
    /// Replay speed multiplier (0 = as fast as possible, 1.0 = real time, 0.1 = 0.1x real time).
    #[arg(long, default_value_t = 0.0)]
    speed: f64,
    /// JSON-lines AI-agent control/orchestration endpoint: `stdio`, `unix:<PATH>`, or `tcp:<HOST:PORT>`.
    #[arg(long, value_name = "ENDPOINT")]
    control: Option<String>,
    /// Start paused when `--control` is enabled so a controller can inspect/patch before resuming.
    #[arg(long, requires = "control")]
    start_paused: bool,
    /// Write each command of `--control` that changes the run to this file, with its simulation
    /// time: `--replay` with the same model, options and feed then gives the same run.
    #[arg(long, value_name = "FILE")]
    control_log: Option<PathBuf>,
    /// Do the commands of a `--control-log` file again, each at its own simulation time.
    #[arg(long, value_name = "FILE")]
    replay: Option<PathBuf>,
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

/// Model files (`.sysml`, or `.net` and `.msysml` with a `net Name { ... }`) plus the bundled
/// SysmlStdNet when none of them defines it.
pub fn net_units(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut units = Vec::new();
    for f in files {
        let raw =
            fs::read_to_string(f).map_err(|e| format!("failed to read '{}': {e}", f.display()))?;
        let in_file = |e| format!("'{}': {e}", f.display());
        let text = if f.extension().is_some_and(|e| e == "net") {
            network_sysml(&raw).map_err(in_file)?
        } else if crate::source::is_msysml(f) {
            let (_, net) = sysml_micro::split_net(&raw);
            let net = net.ok_or_else(|| in_file("there is no `net Name { ... }`".into()))?;
            network_sysml(&net).map_err(in_file)?
        } else {
            raw
        };
        units.push((f.display().to_string(), text));
    }
    if !units.iter().any(|(_, t)| t.contains("package SysmlStdNet")) {
        units.push((
            "<SysmlStdNet>".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ));
    }
    Ok(units)
}

/// The SysML of a `net Name { ... }`, or of a network's spec as JSON.
pub(crate) fn network_sysml(text: &str) -> Result<String, String> {
    let net = if text.trim_start().starts_with('{') {
        let spec = serde_json::from_str(text).map_err(|e| e.to_string())?;
        sysml_net::net::Network::from_spec(&spec)?
    } else {
        sysml_net::net::text::parse(text)?
    };
    net.to_sysml()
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
    match net_sim(&a, pretty) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the simulation. Returns whether the result is good enough for `--strict`.
fn net_sim(a: &NetSimArgs, pretty: bool) -> Result<bool, String> {
    let spec = sim_spec(a)?;
    if a.spec {
        crate::output::print_json(&spec, pretty);
        return Ok(true);
    }
    for w in &spec.warnings {
        eprintln!("warning: {w}");
    }
    // The simulator runs a faulty configuration too (that is how a mixup is studied); errors
    // are reported, and `net-check` is the gate.
    let (findings, bounds) = sysml_net::check::check_all(&spec);
    print_findings(&findings, false);
    print_code_defaults(&spec);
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
    let stream = a.out.as_deref().zip(table_format(a)?);
    if stream.is_some() {
        bound_heap_growth();
    }
    let capture = a
        .pcapng
        .as_deref()
        .map(|p| capture_to(p, &a.capture, a.capture_timebase.into()));
    let capture = capture.transpose()?;
    let shown = spec.warnings.clone();
    let (summary, mut obs, captured) = match interactive_options(a)? {
        Some(options) => {
            crate::net_control::run_interactive_net_sim(spec, stream, capture, options)?
        }
        None => sysml_net::sim::simulate_with_capture(spec, stream, capture)?,
    };
    // Warnings the simulator adds when it builds the network (routes, multicast tables).
    for w in summary.warnings.iter().filter(|w| !shown.contains(w)) {
        eprintln!("warning: {w}");
    }
    if let (Some(p), Some(c)) = (&a.pcapng, &captured) {
        let (path, ports) = (p.display(), c.ports.len());
        eprintln!("wrote {path} ({} frames at {ports} ports)", c.records);
        header["captures"] = serde_json::json!([{
            "path": path.to_string(),
            "ports": c.ports,
            "format": "pcapng",
        }]);
    }
    let out = a.out.as_deref();
    write_run(&mut obs, out, stream.is_some(), &header, &summary)?;
    explain_failures(&summary, out);
    if !a.controls_by_stdio() && !is_stdio(&a.feed_out) {
        crate::output::print_json(&summary, pretty);
    }
    // The program ends now: to free every event one by one takes longer than to print the summary.
    std::mem::forget(std::mem::take(&mut obs.events));
    Ok(!a.strict || !summary.status.is_problem())
}

/// The page of `net-view` for a run of the network in `file`.
pub(crate) fn page_of_run(file: &Path, title: &str) -> Result<String, String> {
    let units = net_units(&[file.to_path_buf()])?;
    let spec = through_model(elaborate_units(&units, &ElaborateOptions::default())?);
    let name = format!("rsysdsl-paint-{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let html = run_into(&dir, spec, title);
    // Only this function writes there. What is left of it harms nothing.
    let _ = fs::remove_dir_all(&dir);
    html
}

fn run_into(dir: &Path, spec: sysml_net::spec::NetSpec, title: &str) -> Result<String, String> {
    let header = serde_json::json!({
        "system": spec.system,
        "duration_s": spec.sim.duration_s,
        "spec": serde_json::to_value(&spec).unwrap_or_default(),
    });
    let format = Some((dir, RunFormat::best()));
    let (summary, mut obs, _) = sysml_net::sim::simulate_with_capture(spec, format, None)?;
    explain_failures(&summary, None);
    let extra = serde_json::to_value(&summary).unwrap_or_default();
    let written = obs.finish_run(&header, &extra);
    let bundle = written.and_then(|_| sysml_net::view::extract(dir, sysml_net::view::BUCKETS));
    let mut bundle =
        bundle.map_err(|e| format!("failed to keep the run in '{}': {e}", dir.display()))?;
    bundle.system = title.to_string();
    Ok(sysml_net::view::html(&bundle))
}

/// The network to simulate, with the values of `--set`.
fn sim_spec(a: &NetSimArgs) -> Result<sysml_net::spec::NetSpec, String> {
    let units = net_units(&a.files)?;
    let overrides = a.set.iter().map(|s| s.parse::<Override>());
    let options = ElaborateOptions {
        root: a.root.clone(),
        overrides: overrides.collect::<Result<_, _>>()?,
    };
    Ok(through_model(elaborate_units(&units, &options)?))
}

fn print_code_defaults(spec: &sysml_net::spec::NetSpec) {
    if spec.code_defaults.is_empty() {
        return;
    }
    eprintln!(
        "warning: {} value(s) are not in the model or its library; the simulator used:",
        spec.code_defaults.len()
    );
    for d in &spec.code_defaults {
        eprintln!("  {d}");
    }
}

/// The format of the tables when the run goes to a directory, and not to one JSONL file.
fn table_format(a: &NetSimArgs) -> Result<Option<RunFormat>, String> {
    let is_file = |out: &Path| {
        let ending = out.extension().and_then(|e| e.to_str());
        matches!(ending, Some("jsonl" | "json" | "ndjson"))
    };
    match (a.out.as_deref(), a.format.as_deref()) {
        (None, Some(_)) => Err("--format needs --out".to_string()),
        (None, None) | (Some(_), Some("jsonl")) => Ok(None),
        (Some(_), Some(format)) => Ok(Some(format.parse()?)),
        (Some(out), None) => Ok((!is_file(out)).then(RunFormat::best)),
    }
}

fn capture_to(
    file: &Path,
    ports: &[String],
    timebase: sysml_net::capture::CaptureTimebase,
) -> Result<sysml_net::sim::CaptureRequest, String> {
    let writer = fs::File::create(file)
        .map(std::io::BufWriter::new)
        .and_then(|w| sysml_net::capture::PcapNgWriter::with_timebase(w, timebase));
    let writer = writer.map_err(|e| format!("failed to create '{}': {e}", file.display()))?;
    Ok(sysml_net::sim::CaptureRequest {
        ports: ports.to_vec(),
        sink: Box::new(writer),
    })
}

/// Whether a path is `-`: standard input or output.
fn is_stdio(path: &Option<PathBuf>) -> bool {
    path.as_deref().is_some_and(|p| p.as_os_str() == "-")
}

impl NetSimArgs {
    fn controls_by_stdio(&self) -> bool {
        self.control.as_deref().map(str::trim) == Some("stdio")
    }
}

/// What a run with a feed, a control connection or a pace needs; `None` for a plain run.
fn interactive_options(
    a: &NetSimArgs,
) -> Result<Option<crate::net_control::InteractiveOptions>, String> {
    use crate::net_control::ControlEndpoint;
    let control = a.control.as_deref().map(ControlEndpoint::parse);
    let control = control.transpose()?;
    if !a.speed.is_finite() || a.speed < 0.0 {
        return Err(format!(
            "`--speed` must be finite and >= 0, got {}",
            a.speed
        ));
    }
    if !a.feed_scale.is_finite() || a.feed_scale <= 0.0 {
        let scale = a.feed_scale;
        return Err(format!(
            "`--feed-scale` must be finite and > 0, got {scale}"
        ));
    }
    if !a.feed_reorder_ms.is_finite() || a.feed_reorder_ms < 0.0 {
        let ms = a.feed_reorder_ms;
        return Err(format!(
            "`--feed-reorder-ms` must be finite and >= 0, got {ms}"
        ));
    }
    if a.controls_by_stdio() && (is_stdio(&a.feed) || is_stdio(&a.feed_out)) {
        return Err(
            "`--control stdio` cannot be combined with `--feed -` or `--feed-out -`".into(),
        );
    }
    if a.feed.is_some() && a.feed_map.is_empty() {
        return Err("`--feed` requires at least one `--feed-map <IF=NODE.PORT>`".into());
    }
    let feed_config = feed_config(a)?;
    let has_streams = a.feed.is_some() || a.feed_out.is_some() || control.is_some();
    let has_log = a.control_log.is_some() || a.replay.is_some();
    let is_plain = !has_streams && !has_log && a.speed == 0.0;
    Ok((!is_plain).then(|| crate::net_control::InteractiveOptions {
        feed_in: a.feed.clone(),
        feed_out: a.feed_out.clone(),
        feed_config,
        speed: a.speed,
        control,
        start_paused: a.start_paused,
        control_log: a.control_log.clone(),
        replay: a.replay.clone(),
    }))
}

fn feed_config(a: &NetSimArgs) -> Result<Option<sysml_net::feed::FeedConfig>, String> {
    use sysml_net::feed::{ExternalPtpMode, FeedConfig, FeedMode};
    let mode = match a.feed_mode {
        CliFeedMode::Replace => FeedMode::Replace,
        CliFeedMode::Overlay => FeedMode::Overlay,
    };
    let ptp = match a.feed_ptp {
        CliFeedPtp::Channel => ExternalPtpMode::Channel,
        CliFeedPtp::PassAsData => ExternalPtpMode::PassAsData,
        CliFeedPtp::Ignore => ExternalPtpMode::Ignore,
    };
    let ports = a.feed_map.iter();
    let ports = ports.map(|raw| crate::net_control::parse_feed_map(raw, mode, ptp));
    let ports = ports.collect::<Result<Vec<_>, _>>()?;
    Ok((!ports.is_empty()).then(|| FeedConfig {
        ports,
        feed_scale: a.feed_scale,
        reorder_window_ns: (a.feed_reorder_ms * 1e6).round() as u64,
        ..FeedConfig::default()
    }))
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
