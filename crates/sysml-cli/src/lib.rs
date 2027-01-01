//! The commands of `rsysdsl` (inspired by `nomograph-ai/sysml`). `rsysdsl` itself has no model
//! built in; a program with models of its own calls [`run`] with them.
//!
//! Conventions:
//! - Compact JSON on `stdout` by default (`--pretty` for indented JSON).
//! - Human/tool diagnostics strictly on `stderr`.
//! - Exit codes: `0` = ok, `1` = validation/audit/roundtrip/verification failure, `2` = no answer: an input that cannot be read, or a wrong option.

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

use output::Outcome;
pub use tool::BuiltInModel;
use tool::Tool;

mod check;
mod cmd;
mod commands;
mod micro_cmd;
#[cfg(feature = "net")]
mod net;
#[cfg(feature = "net")]
mod net_control;
#[cfg(feature = "net")]
mod net_serve;
#[cfg(feature = "net")]
mod net_wasm;
#[cfg(feature = "net")]
mod net_watch;
mod output;
mod scaffold;
mod source;
mod tool;
mod trace_log;

#[derive(Parser)]
#[command(
    name = "rsysdsl",
    version,
    about = "Bidirectional Rust DSL <-> SysML v2 (System as Code) CLI",
    help_template = "{about}\n\n{usage-heading} {usage}{after-help}\n\nOptions:\n{options}"
)]
struct Cli {
    /// Pretty-print JSON output instead of compact single-line JSON.
    #[arg(long, global = true)]
    pretty: bool,

    /// Debug trace verbosity (0=off, 1=commands+notes, 2=+diagnostics, 3=+full output; overrides RSYSDSL_TRACE).
    #[arg(long, global = true)]
    trace_level: Option<u8>,

    /// Path to shared JSONL trace file (overrides RSYSDSL_TRACE_LOG).
    #[arg(long, global = true)]
    trace_log: Option<PathBuf>,

    /// Mirror compact trace events to stderr (overrides RSYSDSL_TRACE_STDERR).
    #[arg(long, global = true)]
    trace_stderr: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Write a Rust model as SysML v2.
    ///
    /// Deterministically emit OMG-valid SysML v2 (.sysml) from a Rust DSL model.
    Emit(cmd::EmitArgs),

    /// Table of what each product of a product line is made of.
    ///
    /// Product line: the products x usages matrix (core / product feature / module variant / product-specific), the product features and the products.
    ProductMatrix(cmd::ProductMatrixArgs),

    /// Propose core, variants and features for products mixed in one place.
    ///
    /// Product line migration: propose the layers (product core, module variants, product feature
    /// candidates, product attributes) for a model whose products are still mixed in one place.
    Layer(cmd::LayerArgs),

    /// Turn SysML files into Rust source.
    ///
    /// Lift existing `.sysml` files into compilable Rust DSL (`#[sysml::*]`) source code.
    Lift(cmd::LiftArgs),

    /// Check that SysML -> model -> SysML loses nothing.
    ///
    /// Check bidirectional SysML v2 -> IR/Rust DSL -> SysML v2 round-trip fidelity.
    RoundtripCheck(cmd::RoundtripCheckArgs),

    /// Run a model's simulation and write it as a web page.
    ///
    /// Run a built-in model's simulation and write a live HTML page: block diagram derived from
    /// the model, data flow, events and verdicts (open it in a browser; works offline).
    SimView(cmd::SimViewArgs),

    /// Run the closed-loop scenarios and report which requirements hold.
    ///
    /// Execute registered closed-loop verification scenarios (sysml-sim) and emit JSON verdicts.
    Verify(cmd::VerifyArgs),

    /// Try every reachable state of a small state model.
    ///
    /// Exhaustive explicit-state BFS/DFID discrete model checking (`sysml-sim::bfs`).
    ModelCheck(cmd::ModelCheckArgs),

    /// Find wrong references, orphan requirements and missing verification.
    ///
    /// Audit semantic validity, orphan requirements, and verification traceability completeness.
    Audit(cmd::AuditArgs),

    /// List what is still open, with reason, owner and due phase.
    ///
    /// Print the TBD ledger (every escape hatch with its reason, owner and resolve-by phase).
    Tbd(cmd::TbdArgs),

    /// Table from each requirement to what satisfies and verifies it.
    ///
    /// Generate an ASPICE bidirectional traceability matrix (JSON, Markdown, or CSV).
    TraceMatrix(cmd::TraceMatrixArgs),

    /// Check SysML files against the standard, with an independent parser.
    ///
    /// Validate `.sysml` files using the embedded Open-MBEE `sysml-toolkit` oracle.
    Validate(cmd::ValidateArgs),

    /// Safety goals, failure ranking and smallest fault combinations.
    ///
    /// Generate an ISO 26262 Safety, FMEA Ranking & Minimal Fault Cut-Set report (JSON or Markdown).
    SafetyReport(cmd::SafetyReportArgs),

    /// Find weak structure: missing hierarchy, reuse and physics.
    ///
    /// Lint a model for architecture, hierarchy, reuse, and physical-modeling smells.
    Lint(cmd::LintArgs),

    /// Audit, lint, cross-checks and a map of the model in one report.
    ///
    /// Unified single-command model evaluation dossier (OMG stdlib audit + lint + cross-view checks + Model Atlas + fix hints).
    Review(cmd::ReviewArgs),

    /// Draw the model as an interactive web page.
    ///
    /// Generate a standalone offline interactive HTML diagram viewer (or serve locally).
    View(cmd::ViewArgs),

    /// Draw a live self-painting WebAssembly page for a model.
    ///
    /// Compile a `.msysml` or SysML model to a standalone CSP-safe HTML page with CSS graphical style sheets bound to WebAssembly memory.
    Paint(micro_cmd::PaintArgs),

    /// Compile a model to WebAssembly and run it locally.
    ///
    /// Run a `.msysml`, `.sysml`, or built-in model deterministically inside `wasmi` with fuel metering and continuous requirement checks.
    Run(micro_cmd::RunArgs),

    /// Create a new model crate that compiles.
    ///
    /// Scaffold a new compiling model crate (defaults to an out-of-source standalone crate in ~/my_sys/<name>).
    New(cmd::NewArgs),

    /// Build, emit, audit and lint a model crate, with a fix per problem.
    ///
    /// Single-command model check (`cargo check` -> emit -> strict OMG audit -> lint) with 1-line `fix:` hints.
    Check(cmd::CheckArgs),

    /// Say what a code of a finding means and how to repair it.
    ///
    /// Print the meaning and the usual repair of a code that `check`, `review`, `lint`, `audit` or `net-check` gives; without a code, all of them.
    Explain(cmd::ExplainArgs),

    /// Compare a model with a knowledge graph of its documents.
    ///
    /// Reconcile a SysML v2 model against a cppognee/docmem Knowledge Graph export (`kg_export.json`).
    Reconcile(cmd::ReconcileArgs),

    /// Add up mass, power, heat, cost and latency against their limits.
    ///
    /// Compute cross-domain budgets (mass, power, waste heat, cost), DAG critical-path latency, FPS bottleneck, and top-3 hot spots.
    Budget(cmd::BudgetArgs),

    /// Evaluate every design variant and keep the best trade-offs.
    ///
    /// Expand the design space (variation usages x `--range` grid), evaluate the model's bound requirements and compute a Pareto frontier over totals and margins.
    TradeStudy(cmd::TradeStudyArgs),

    /// Change each parameter a little and rank what matters most.
    ///
    /// Run a ±delta% Tornado sensitivity sweep ranking which parameters move budgets most.
    WhatIf(cmd::WhatIfArgs),

    /// Prove that some design meets the requirements, or show which clash.
    ///
    /// Prove whether the model's bound requirements are feasible over its design space (variation usages + `--range`); if UNSAT, output a minimal unsatisfiable core + minimum relaxations.
    Refute(cmd::RefuteArgs),

    /// Find parts that share structure and propose a common base.
    ///
    /// Analyze sibling parts for shared structure and propose `#[sysml::part(abstract)]` / `sysml-std` elevations.
    Elevate(cmd::ElevateArgs),

    /// Cut out one aspect of a model, such as power or safety.
    ///
    /// Project a unified multi-domain model onto a single aspect (`thermal`, `power`, `comms`, `safety`, `latency`, `mechanics`, `hmi`) and emit `.sysml`.
    Slice(cmd::SliceArgs),

    /// Generate an example network of a chosen size.
    ///
    /// Generate a networked-sensor configuration (SysML v2, SysmlStdNet) for a target-space point.
    #[cfg(feature = "net")]
    NetConfig(net::NetConfigArgs),

    /// Simulate a network and report which requirements hold.
    ///
    /// Simulate a SysmlStdNet network (gPTP, TSN queues, fragmentation) and report verdicts;
    /// every internal state is recorded under its SysML path.
    #[cfg(feature = "net")]
    NetSim(net::NetSimArgs),

    /// Connect live network pages to captures, control and other programs.
    ///
    /// Local HTTP + WebSocket bridge for browser WASM simulations (`/ws/sim`, `/ws/control`,
    /// `/ingest/<if>`) with SHB/IDB replay cache, timestamp merge, and credit backpressure.
    #[cfg(feature = "net")]
    NetServe(net_serve::NetServeArgs),

    /// Find address clashes and loops in a network.
    ///
    /// Check a SysmlStdNet network's configuration: MAC and IP addresses that clash in a
    /// broadcast domain, layer-2 loops without loop protection. Findings an element allows
    /// (`allow = ("mac_clash: <reason>")`) are notes; any other is an error (exit code 1).
    #[cfg(feature = "net")]
    NetCheck(net::NetCheckArgs),

    /// Turn a SysML network into Rust source.
    ///
    /// Write an imported SysML network as a Rust model: a module whose function builds the same
    /// network (`sysml_net::net::Network`), so the model's source of truth is code.
    #[cfg(feature = "net")]
    NetImport(net::NetImportArgs),

    /// Write a network as SysML.
    ///
    /// Write a network as SysML: one package over `SysmlStdNet` with the values as they are now
    /// (`--set`, or a live-edited network saved as JSON). Reading it back gives the same network.
    #[cfg(feature = "net")]
    NetExport(net::NetExportArgs),

    /// On every save: check the network, run it and show what changed.
    ///
    /// Model as you simulate: on every save of a Rust model crate, run the check and the
    /// model's report binary, then print the report and what changed since the last save.
    #[cfg(feature = "net")]
    NetWatch(net_watch::NetWatchArgs),

    /// Read any state of a recorded run at a given time.
    ///
    /// Read any state of a `net-sim --out` run at a given time (`'*.clock.servo.servoState' --at 2.5`).
    #[cfg(feature = "net")]
    NetQuery(net::NetQueryArgs),

    /// Draw a recorded run as a web page.
    ///
    /// Render a `net-sim --out` run directory as one offline HTML page: topology with link load,
    /// queues and servo states at a scrubbed time, and every clock's offset over the run.
    #[cfg(feature = "net")]
    NetView(net::NetViewArgs),

    /// Run a `.msysml` network simulation in WebAssembly with streaming PCAPNG I/O.
    ///
    /// Execute a `.msysml` model inside `msysml_playground.wasm` via `wasmi`, piping PCAPNG
    /// sensor feeds from stdin/file (`--feed`) and streaming captured port frames to PCAPNG (`--pcapng`).
    #[cfg(feature = "net")]
    NetWasm(net_wasm::NetWasmArgs),

    /// Show everything that a change of a requirement touches.
    ///
    /// Compute change-impact blast radius for a requirement across parts, bindings, connections, states, safety, tests, and products.
    BlastRadius(cmd::BlastRadiusArgs),

    /// Show how two or more requirements depend on each other.
    ///
    /// Analyze structural, logical, sensitivity-tension, and UNSAT-core co-dependence between requirements.
    Codependence(cmd::CodependenceArgs),

    /// Write a line into the shared session log.
    ///
    /// Append a lightweight agent intent/phase note to the shared session trace JSONL (`RSYSDSL_TRACE_LOG`).
    Note(cmd::NoteArgs),
}

fn command_name(cmd: &Commands) -> &'static str {
    match cmd {
        Commands::Emit(_) => "emit",
        Commands::ProductMatrix(_) => "product-matrix",
        Commands::Layer(_) => "layer",
        Commands::Lift(_) => "lift",
        Commands::RoundtripCheck(_) => "roundtrip-check",
        Commands::Verify(_) => "verify",
        Commands::SimView(_) => "sim-view",
        Commands::ModelCheck(_) => "model-check",
        Commands::Audit(_) => "audit",
        Commands::Tbd(_) => "tbd",
        Commands::TraceMatrix(_) => "trace-matrix",
        Commands::Validate(_) => "validate",
        Commands::SafetyReport(_) => "safety-report",
        Commands::Lint(_) => "lint",
        Commands::Review(_) => "review",
        Commands::View(_) => "view",
        Commands::Paint(_) => "paint",
        Commands::Run(_) => "run",
        Commands::New(_) => "new",
        Commands::Check(_) => "check",
        Commands::Explain(_) => "explain",
        Commands::Reconcile(_) => "reconcile",
        Commands::Budget(_) => "budget",
        Commands::TradeStudy(_) => "trade-study",
        Commands::WhatIf(_) => "what-if",
        Commands::Refute(_) => "refute",
        Commands::Elevate(_) => "elevate",
        Commands::Slice(_) => "slice",
        Commands::Note(_) => "note",
        #[cfg(feature = "net")]
        Commands::NetConfig(_) => "net-config",
        #[cfg(feature = "net")]
        Commands::NetSim(_) => "net-sim",
        #[cfg(feature = "net")]
        Commands::NetServe(_) => "net-serve",
        #[cfg(feature = "net")]
        Commands::NetCheck(_) => "net-check",
        #[cfg(feature = "net")]
        Commands::NetImport(_) => "net-import",
        #[cfg(feature = "net")]
        Commands::NetExport(_) => "net-export",
        #[cfg(feature = "net")]
        Commands::NetWatch(_) => "net-watch",
        #[cfg(feature = "net")]
        Commands::NetQuery(_) => "net-query",
        #[cfg(feature = "net")]
        Commands::NetView(_) => "net-view",
        #[cfg(feature = "net")]
        Commands::NetWasm(_) => "net-wasm",
        Commands::BlastRadius(_) => "blast-radius",
        Commands::Codependence(_) => "codependence",
    }
}

fn exit_code_u8(code: ExitCode) -> u8 {
    if code == ExitCode::SUCCESS {
        0
    } else if code == ExitCode::from(1) {
        1
    } else {
        2
    }
}

/// Runs the command line of this process, as the program `name` with `models` built in.
///
/// ```no_run
/// # fn checked_model() -> sysml_ir::Model { todo!() }
/// # fn scenarios() -> Vec<sysml_sim::RegisteredScenario> { todo!() }
/// fn main() -> std::process::ExitCode {
///     let pump = sysml_cli::BuiltInModel::new("pump", "Water pump", checked_model).scenarios(scenarios());
///     sysml_cli::run("pump-tool", vec![pump]) // `pump-tool verify --scenario all`
/// }
/// ```
pub fn run(name: &'static str, models: Vec<BuiltInModel>) -> ExitCode {
    let command = commands::with_guide(Cli::command())
        .name(name)
        .bin_name(name);
    let cli = Cli::from_arg_matches(&command.get_matches()).unwrap_or_else(|e| e.exit());
    trace_log::init(cli.trace_level, cli.trace_log, cli.trace_stderr);
    let arguments = std::env::args().skip(1).collect();
    let guard = trace_log::CmdGuard::start(command_name(&cli.command), arguments);
    let tool = Tool {
        name,
        pretty: cli.pretty,
        models,
    };
    let code = run_command(cli.command, &tool).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        ExitCode::from(2)
    });
    guard.finish(exit_code_u8(code));
    code
}

fn run_command(command: Commands, tool: &Tool) -> Outcome {
    match command {
        Commands::Emit(a) => cmd::cmd_emit(a, tool),
        Commands::ProductMatrix(a) => cmd::cmd_product_matrix(a, tool),
        Commands::Layer(a) => cmd::cmd_layer(a, tool),
        Commands::Lift(a) => cmd::cmd_lift(a, tool),
        Commands::RoundtripCheck(a) => cmd::cmd_roundtrip_check(a, tool),
        Commands::SimView(a) => cmd::cmd_sim_view(a, tool),
        Commands::Verify(a) => cmd::cmd_verify(a, tool),
        Commands::ModelCheck(a) => cmd::cmd_model_check(a, tool),
        Commands::Audit(a) => cmd::cmd_audit(a, tool),
        Commands::Tbd(a) => cmd::cmd_tbd(a, tool),
        Commands::TraceMatrix(a) => cmd::cmd_trace_matrix(a, tool),
        Commands::Validate(a) => cmd::cmd_validate(a, tool),
        Commands::SafetyReport(a) => cmd::cmd_safety_report(a, tool),
        Commands::Lint(a) => cmd::cmd_lint(a, tool),
        Commands::Review(a) => cmd::cmd_review(a, tool),
        Commands::View(a) => cmd::cmd_view(a, tool),
        Commands::Paint(a) => micro_cmd::cmd_paint(a, tool),
        Commands::Run(a) => micro_cmd::cmd_run(a, tool),
        Commands::New(a) => cmd::cmd_new(a, tool),
        Commands::Check(a) => cmd::cmd_check(a, tool),
        Commands::Explain(a) => cmd::cmd_explain(a, tool),
        Commands::Reconcile(a) => cmd::cmd_reconcile(a, tool),
        Commands::Budget(a) => cmd::cmd_budget(a, tool),
        Commands::TradeStudy(a) => cmd::cmd_trade_study(a, tool),
        Commands::WhatIf(a) => cmd::cmd_what_if(a, tool),
        Commands::Refute(a) => cmd::cmd_refute(a, tool),
        Commands::Elevate(a) => cmd::cmd_elevate(a, tool),
        Commands::Slice(a) => cmd::cmd_slice(a, tool),
        Commands::BlastRadius(a) => cmd::cmd_blast_radius(a, tool),
        Commands::Codependence(a) => cmd::cmd_codependence(a, tool),
        Commands::Note(a) => cmd::cmd_note(a, tool),
        #[cfg(feature = "net")]
        Commands::NetConfig(a) => Ok(net::cmd_net_config(a)),
        #[cfg(feature = "net")]
        Commands::NetSim(a) => Ok(net::cmd_net_sim(a, tool.pretty)),
        #[cfg(feature = "net")]
        Commands::NetServe(a) => Ok(net_serve::cmd_net_serve(a)),
        #[cfg(feature = "net")]
        Commands::NetCheck(a) => Ok(net::cmd_net_check(a, tool.pretty)),
        #[cfg(feature = "net")]
        Commands::NetImport(a) => Ok(net::cmd_net_import(a)),
        #[cfg(feature = "net")]
        Commands::NetExport(a) => Ok(net::cmd_net_export(a)),
        #[cfg(feature = "net")]
        Commands::NetWatch(a) => Ok(net_watch::cmd_net_watch(a)),
        #[cfg(feature = "net")]
        Commands::NetQuery(a) => Ok(net::cmd_net_query(a, tool.pretty)),
        #[cfg(feature = "net")]
        Commands::NetView(a) => Ok(net::cmd_net_view(a)),
        #[cfg(feature = "net")]
        Commands::NetWasm(a) => Ok(net_wasm::cmd_net_wasm(a, tool.pretty)),
    }
}
