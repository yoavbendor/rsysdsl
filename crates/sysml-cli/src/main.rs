//! Agent-first CLI for `rsysdsl` (inspired by `nomograph-ai/sysml`).
//!
//! Conventions:
//! - Compact JSON on `stdout` by default (`--pretty` for indented JSON).
//! - Human/tool diagnostics strictly on `stderr`.
//! - Exit codes: `0` = ok, `1` = validation/audit/roundtrip/verification failure, `2` = IO/parse error.

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use sysml_emit::{
    discover_omg_stdlib, iso26262_metadata_package, BudgetLimits, ModelAspect, RefuteLimits,
    ViewerTheme, ViewerView,
};
use sysml_lift::lift_sysml_units;

mod check;
mod cmd;
mod commands;
mod net;
mod net_control;
mod net_serve;
mod net_watch;
mod product_line_cmd;
mod scaffold;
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
    Emit {
        /// Built-in model name to emit.
        #[arg(long, default_value = "apollo11-model")]
        model: String,

        /// Write emitted `.sysml` text to a file path.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Print raw `.sysml` text to stdout instead of a JSON envelope.
        #[arg(long)]
        raw: bool,

        /// Product line: emit only what this product uses (core, its product features, modules, variants).
        #[arg(long)]
        product: Option<String>,

        /// Product line: add the products as one SysML `variation` (for tools / design-space operators).
        #[arg(long)]
        as_variation: bool,

        /// Write each package to `<DIR>/<Package>.sysml` (modules, core, product features, products, libraries).
        #[arg(long)]
        split: Option<PathBuf>,
    },

    /// Table of what each product of a product line is made of.
    ///
    /// Product line: the products x usages matrix (core / product feature / module variant / product-specific), the product features and the products.
    ProductMatrix {
        /// `.sysml` files to lift (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "power-tools-line")]
        model: String,

        /// Output format.
        #[arg(long, value_enum, default_value = "markdown")]
        format: product_line_cmd::MatrixFormat,

        /// Also write the output to this file.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Propose core, variants and features for products mixed in one place.
    ///
    /// Product line migration: propose the layers (product core, module variants, product feature
    /// candidates, product attributes) for a model whose products are still mixed in one place.
    Layer {
        /// `.sysml` files to lift (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "power-tools-family")]
        model: String,

        /// The products (part definitions), comma-separated; default: the variants of a `variation`.
        #[arg(long, value_delimiter = ',')]
        products: Vec<String>,

        /// The `variation part def` that lists the products (default: the one whose variants have the most parts).
        #[arg(long)]
        variation: Option<String>,

        /// Output format.
        #[arg(long, value_enum, default_value = "markdown")]
        format: product_line_cmd::LayerFormat,
    },

    /// Turn SysML files into Rust source.
    ///
    /// Lift existing `.sysml` files into compilable Rust DSL (`#[sysml::*]`) source code.
    Lift {
        /// Input `.sysml` file paths.
        #[arg(required = true)]
        files: Vec<PathBuf>,

        /// Write generated `.rs` source to a file path.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Include a `main()` that re-emits `.sysml` to stdout.
        #[arg(long)]
        emit_main: bool,
    },

    /// Check that SysML -> model -> SysML loses nothing.
    ///
    /// Check bidirectional SysML v2 -> IR/Rust DSL -> SysML v2 round-trip fidelity.
    RoundtripCheck {
        /// Input `.sysml` file paths.
        #[arg(required = true)]
        files: Vec<PathBuf>,

        /// Optional path to write the re-emitted `.sysml` output.
        #[arg(long)]
        reemitted_out: Option<PathBuf>,
    },

    /// Run a model's simulation and write it as a web page.
    ///
    /// Run a showcase model's simulation and write a live HTML page: block diagram derived from
    /// the model, data flow, events and verdicts (open it in a browser; works offline).
    SimView {
        /// Showcase model name (`apollo11-model`, `microwave`, `dishwasher`, `power-tools-family`,
        /// `ptp-switch`, `networked-sensors`). Required unless `--all`.
        #[arg(long, required_unless_present = "all", conflicts_with = "all")]
        model: Option<String>,
        /// Render every showcase model and an `index.html` listing them.
        #[arg(long)]
        all: bool,
        /// Output directory (default: `target/sim-live`); each page is `<model>.html`.
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Run the closed-loop scenarios and report which requirements hold.
    ///
    /// Execute registered closed-loop verification scenarios (sysml-sim) and emit JSON verdicts.
    Verify {
        /// Scenario name or alias (see `--list`); defaults to `nominal` unless `--req` is given, and `all` runs every registered scenario.
        #[arg(long)]
        scenario: Option<String>,
        /// Filter and run registered verification scenarios covering the given requirement ID(s) or name(s); repeatable.
        #[arg(long = "req")]
        reqs: Vec<String>,
        /// List registered scenarios as JSON and exit.
        #[arg(long)]
        list: bool,
        /// Write the sysml-sim run (JSON time-series trace + per-requirement verdicts) here.
        #[arg(long)]
        trace: Option<PathBuf>,
    },

    /// Try every reachable state of a small state model.
    ///
    /// Exhaustive explicit-state BFS/DFID discrete model checking (`sysml-sim::bfs`).
    ModelCheck {
        /// Registered discrete check name or alias (see `--list`); `all` runs every check.
        #[arg(long, default_value = "all")]
        check: String,
        /// List registered executable discrete checks as JSON and exit.
        #[arg(long)]
        list: bool,
        /// Optional `.sysml` files to run IR-level BFS state-machine reachability & deadlock checks on.
        #[arg(long, num_args = 1..)]
        files: Vec<PathBuf>,
        /// Continue exploring past the first violation (`warpspec --continue`) to catalog all violation classes.
        #[arg(long = "continue")]
        continue_past_violations: bool,
        /// Use bounded-depth iterative deepening (DFID) up to N transitions instead of BFS.
        #[arg(long)]
        dfid: Option<usize>,
        /// Worker threads for multi-core BFS (default: available CPU cores).
        #[arg(long)]
        threads: Option<usize>,
        /// Fingerprint table slots (rounded up to a power of two; default 65536).
        #[arg(long)]
        slots: Option<usize>,
    },

    /// Find wrong references, orphan requirements and missing verification.
    ///
    /// Audit semantic validity, orphan requirements, and verification traceability completeness.
    Audit {
        /// Built-in model name to audit (ignored when `--files` is provided).
        #[arg(long, default_value = "apollo11-model")]
        model: String,

        /// Optional `.sysml` input files to validate and audit directly instead of a built-in model.
        #[arg(long, num_args = 1..)]
        files: Vec<PathBuf>,

        /// Also run executable verification and require PASS verdicts for all constrained requirements.
        #[arg(long)]
        verify: bool,

        /// Auto-discover and load the official OMG Standard Library (`sysml.library`).
        #[arg(long)]
        stdlib: bool,

        /// Explicit path to the OMG Standard Library (`sysml.library`) directory.
        #[arg(long)]
        lib: Option<PathBuf>,

        /// Fail with exit code 1 if any Open-MBEE validation warnings are emitted (and if any
        /// TBD is overdue at `--maturity`).
        #[arg(long)]
        strict: bool,

        /// Design maturity: every TBD whose `resolve_by` is at or before this phase is overdue
        /// (an error in `--strict`). `release` therefore allows no TBDs.
        #[arg(long, value_enum, default_value = "concept")]
        maturity: CliPhase,
    },

    /// List what is still open, with reason, owner and due phase.
    ///
    /// Print the TBD ledger (every escape hatch with its reason, owner and resolve-by phase).
    Tbd {
        /// Built-in model name (ignored when `--files` is provided).
        #[arg(long, default_value = "apollo11-model")]
        model: String,

        /// `.sysml` input files to lift (emitted by a model's `emit` binary).
        #[arg(long, num_args = 1..)]
        files: Vec<PathBuf>,

        /// Output format: json or markdown.
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,

        /// Optional file path to write the rendered ledger.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// TBD baseline JSON (a ledger written by `--write-baseline`), used by `--check`.
        #[arg(long)]
        baseline: Option<PathBuf>,

        /// Ratchet: exit 1 if the TBD count (total or any kind) rose above `--baseline`, printing
        /// the new entries. Raising the baseline must be a deliberate change in the same commit.
        #[arg(long, requires = "baseline")]
        check: bool,

        /// Write the current ledger to `--baseline` (creates or overwrites it).
        #[arg(long, requires = "baseline", conflicts_with = "check")]
        write_baseline: bool,
    },

    /// Table from each requirement to what satisfies and verifies it.
    ///
    /// Generate an ASPICE bidirectional traceability matrix (JSON, Markdown, or CSV).
    TraceMatrix {
        /// Built-in model name to trace (ignored when `--files` is provided).
        #[arg(long, default_value = "apollo11-model")]
        model: String,

        /// Optional `.sysml` input files to lift and trace directly instead of a built-in model.
        #[arg(long, num_args = 1..)]
        files: Vec<PathBuf>,

        /// Output format: json, markdown, or csv.
        #[arg(long, value_enum, default_value = "json")]
        format: TraceFormat,

        /// Run executable verification on the built-in model and populate pass/fail verdicts & evidence.
        #[arg(long)]
        verify: bool,

        /// Optional file path to write the rendered traceability matrix.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Check SysML files against the standard, with an independent parser.
    ///
    /// Validate `.sysml` files using the embedded Open-MBEE `sysml-toolkit` oracle.
    Validate {
        /// Input `.sysml` file paths.
        #[arg(required = true)]
        files: Vec<PathBuf>,

        /// Auto-discover and load the official OMG Standard Library (`sysml.library`).
        #[arg(long)]
        stdlib: bool,

        /// Explicit path to the OMG Standard Library (`sysml.library`) directory.
        #[arg(long)]
        lib: Option<PathBuf>,

        /// Fail with exit code 1 if any Open-MBEE validation warnings are emitted.
        #[arg(long)]
        strict: bool,
    },

    /// Safety goals, failure ranking and smallest fault combinations.
    ///
    /// Generate an ISO 26262 Safety, FMEA Ranking & Minimal Fault Cut-Set report (JSON or Markdown).
    SafetyReport {
        /// Built-in model name (ignored when `--files` is provided).
        #[arg(long, default_value = "embedded-flight-controller")]
        model: String,

        /// Optional `.sysml` input files to lift and analyze directly.
        #[arg(long, num_args = 1..)]
        files: Vec<PathBuf>,

        /// Output format: json or markdown.
        #[arg(long, value_enum, default_value = "json")]
        format: SafetyFormat,

        /// Optional file path to write the rendered report.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Find weak structure: missing hierarchy, reuse and physics.
    ///
    /// Lint a model for architecture, hierarchy, reuse, and physical-modeling smells.
    Lint {
        /// Built-in model name (ignored when `--files` is provided).
        #[arg(long, default_value = "apollo11-model")]
        model: String,

        /// Optional `.sysml` input files to lift and lint directly.
        #[arg(long, num_args = 1..)]
        files: Vec<PathBuf>,

        /// Output format: json or markdown.
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,

        /// Fail with exit code 1 if any lint warnings are detected (`!report.clean`). Rule
        /// violations (`E003` / `E004`, SW/HW execution rules) always exit 1.
        #[arg(long)]
        strict: bool,

        /// Optional file path to write the rendered lint report.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Audit, lint, cross-checks and a map of the model in one report.
    ///
    /// Unified single-command model evaluation dossier (OMG stdlib audit + lint + cross-view checks + Model Atlas + fix hints).
    Review {
        /// Built-in model name (ignored when `--files` is provided).
        #[arg(long, default_value = "apollo11-model")]
        model: String,

        /// Optional `.sysml` input files to lift and review directly.
        #[arg(long, num_args = 1..)]
        files: Vec<PathBuf>,

        /// Output format: markdown or json.
        #[arg(long, value_enum, default_value = "markdown")]
        format: LintFormat,

        /// Auto-discover and load the official OMG Standard Library (`sysml.library`) (enabled by default; accepted for CLI compatibility).
        #[arg(long)]
        stdlib: bool,

        /// Skip loading the OMG Standard Library (`sysml.library`).
        #[arg(long)]
        no_stdlib: bool,

        /// Explicit path to the OMG Standard Library (`sysml.library`) directory.
        #[arg(long)]
        lib: Option<PathBuf>,

        /// Fail with exit code 1 if any warnings are detected (`NEEDS_FIXES` or `FAIL`).
        #[arg(long)]
        strict: bool,

        /// Optional design maturity phase (`concept`, `preliminary`, `detailed`, `release`) for overdue-TBD gating.
        #[arg(long, value_enum)]
        maturity: Option<CliPhase>,

        /// Comma-separated rule codes to suppress (e.g. `missing_doc,unverified_requirement`).
        #[arg(long, value_delimiter = ',')]
        ignore: Vec<String>,

        /// Optional file path to write the rendered review dossier.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Draw the model as an interactive web page.
    ///
    /// Generate a standalone offline interactive HTML diagram viewer (or serve locally).
    View {
        /// Optional `.sysml` files to lift and view (uses `--model` when empty).
        files: Vec<PathBuf>,

        /// Built-in model name when no positional files are passed (`apollo11-model` or `embedded-flight-controller`).
        #[arg(long, default_value = "apollo11-model")]
        model: String,

        /// Output `.html` path (defaults to `<stem>.html` alongside the first file or `<model>.html`).
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Initial diagram view.
        #[arg(long, value_enum, default_value = "general")]
        view: CliViewerView,

        /// Default color theme (`dark` or `light`).
        #[arg(long, value_enum, default_value = "dark")]
        theme: CliViewerTheme,

        /// Custom HTML page title (defaults to filename or model name).
        #[arg(long)]
        title: Option<String>,

        /// Print the `ViewerSnapshot` JSON to stdout instead of writing HTML.
        #[arg(long)]
        json_snapshot: bool,

        /// Serve the generated HTML on `http://127.0.0.1:<port>` instead of exiting after writing.
        #[arg(long)]
        serve: bool,

        /// Optional simulation trace JSON (`rsysdsl verify --trace <path>`) to embed for interactive playback.
        #[arg(long)]
        trace: Option<PathBuf>,

        /// Optional domain aspect projection (`thermal`, `power`, `comms`, `safety`, `latency`, `mechanics`, `hmi`).
        #[arg(long, value_enum)]
        aspect: Option<CliAspect>,

        /// TCP port for `--serve`.
        #[arg(long, default_value_t = 8080)]
        port: u16,

        /// Product line page instead of the diagram viewer: modules at the bottom, core and product
        /// features in the middle, products on top; pick a product to highlight its path.
        #[arg(long)]
        product_line: bool,

        /// Product line page with this product's path highlighted (implies `--product-line`).
        #[arg(long)]
        product: Option<String>,
    },

    /// Create a new model crate that compiles.
    ///
    /// Scaffold a new compiling model crate (defaults to an out-of-source standalone crate in ~/my_sys/<name>).
    New {
        /// System name in any case (`my_system`, `my-system`, `MySystem`); package name becomes kebab-case.
        name: String,

        /// Target directory (default: `~/my_sys/<snake_name>` when standalone, or `<repo>/examples/<snake_name>` with `--in-repo-example`). Must not exist.
        #[arg(long)]
        dir: Option<PathBuf>,

        /// Opt-in for repository maintainers: scaffold inside `<rsysdsl>/examples/<snake_name>` and register in the root workspace `Cargo.toml`.
        #[arg(long)]
        in_repo_example: bool,

        /// One file per package: `src/types.rs`, `src/requirements.rs`, `src/subsystems.rs` and
        /// `src/context.rs`, pulled into `src/lib.rs` with `include!` (compiler errors keep their
        /// file and line). Package files demand a `/// Source:` line on every valued attribute.
        #[arg(long)]
        split: bool,

        /// A product line in four layer packages: modules, product core, product features and
        /// products (PATTERNS Pattern 11), with placeholder modules to replace.
        #[arg(long)]
        product_line: bool,

        /// A network instead of a system: a camera, a switch and an ECU, ready for `net-watch`
        /// and `net-sim`.
        #[arg(long, conflicts_with_all = ["in_repo_example", "split", "product_line"])]
        network: bool,
    },

    /// Build, emit, audit and lint a model crate, with a fix per problem.
    ///
    /// Single-command model check (`cargo check` -> emit -> strict OMG audit -> lint) with 1-line `fix:` hints.
    Check {
        /// Path to the model crate directory (defaults to current directory `.`).
        #[arg(default_value = ".")]
        dir: PathBuf,

        /// Skip the architecture `lint` stage (run `rustc` + emit + OMG stdlib audit only).
        #[arg(long)]
        no_lint: bool,

        /// Output format (`json` or `markdown`).
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,
    },

    /// Compare a model with a knowledge graph of its documents.
    ///
    /// Reconcile a SysML v2 model against a cppognee/docmem Knowledge Graph export (`kg_export.json`).
    Reconcile {
        /// Path to `kg_export.json` produced by `tools/corpus_kg/`.
        #[arg(long)]
        kg: PathBuf,

        /// `.sysml` files to lift and reconcile (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "apollo11-model")]
        model: String,

        /// Optional corpus directory containing `manifest.json` for stale-document detection.
        #[arg(long)]
        corpus_dir: Option<PathBuf>,

        /// Output format (`json` or `markdown`).
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,

        /// Exit with non-zero code on any error OR warning (alias drift, missing entity, unresolved conflict).
        #[arg(long)]
        strict: bool,

        /// Minimum percentage of KG entities the model must match (`matched / kg entities`).
        /// Below it the status is `incomplete` and the run exits non-zero.
        #[arg(long, default_value_t = sysml_emit::DEFAULT_MIN_ENTITY_COVERAGE_PCT)]
        min_entity_coverage: f64,
    },

    /// Add up mass, power, heat, cost and latency against their limits.
    ///
    /// Compute cross-domain budgets (mass, power, waste heat, cost), DAG critical-path latency, FPS bottleneck, and top-3 hot spots.
    Budget {
        /// `.sysml` files to lift and analyze (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "dishwasher")]
        model: String,

        /// Product line: analyze only this product (its core, product features, modules and variants).
        #[arg(long)]
        product: Option<String>,

        /// Output format (`json` or `markdown`).
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,

        /// Maximum allowed critical-path latency [ms].
        #[arg(long)]
        max_latency_ms: Option<f64>,

        /// Minimum required pipeline FPS.
        #[arg(long)]
        min_fps: Option<f64>,

        /// Maximum allowed total power [W].
        #[arg(long)]
        max_power_w: Option<f64>,

        /// Maximum allowed total mass [kg].
        #[arg(long)]
        max_mass_kg: Option<f64>,

        /// Maximum allowed BOM cost [USD].
        #[arg(long)]
        max_cost_usd: Option<f64>,

        /// Exit 1 unless `ok`: every domain with a limit must be `pass` (`fail` or `incomplete` exit 1).
        /// `ok` is also false when every domain is `not_applicable` (nothing to check); that case still exits 0.
        #[arg(long)]
        strict: bool,
    },

    /// Evaluate every design variant and keep the best trade-offs.
    ///
    /// Expand the design space (variation usages x `--range` grid), evaluate the model's bound requirements and compute a Pareto frontier over totals and margins.
    TradeStudy {
        /// `.sysml` files to lift and evaluate (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "power-tools-family")]
        model: String,

        /// Product line: analyze only this product (its core, product features, modules and variants).
        #[arg(long)]
        product: Option<String>,

        /// Output format (`json` or `markdown`).
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,

        /// Optional maximum mass [kg].
        #[arg(long)]
        max_mass_kg: Option<f64>,

        /// Optional maximum power [W].
        #[arg(long)]
        max_power_w: Option<f64>,

        /// Optional limit on the total cost of the context roots.
        #[arg(long)]
        max_cost_usd: Option<f64>,

        /// Continuous design range `<Def.attr>=<lo>..<hi>` (bounds in the attribute's unit,
        /// optionally written `1.5[kg]..2.5[kg]`); repeatable.
        #[arg(long = "range")]
        ranges: Vec<String>,

        /// Context root(s) whose totals are reported and limited (default: the roots holding a
        /// variation usage, else a ranged definition, else every root); repeatable.
        #[arg(long = "context")]
        contexts: Vec<String>,

        /// Grid points per `--range` (endpoints included).
        #[arg(long, default_value_t = 9)]
        grid: usize,
    },

    /// Change each parameter a little and rank what matters most.
    ///
    /// Run a ±delta% Tornado sensitivity sweep ranking which parameters move budgets most.
    WhatIf {
        /// `.sysml` files to lift and sweep (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "power-tools-family")]
        model: String,

        /// Product line: analyze only this product (its core, product features, modules and variants).
        #[arg(long)]
        product: Option<String>,

        /// Perturbation percentage (±%, default 10.0); ignored for `--range` parameters.
        #[arg(long, default_value_t = 10.0)]
        delta_pct: f64,

        /// Continuous design range `<Def.attr>=<lo>..<hi>` (bounds in the attribute's unit,
        /// optionally written `1.5[kg]..2.5[kg]`); repeatable.
        #[arg(long = "range")]
        ranges: Vec<String>,

        /// Context root(s) whose totals are reported and limited (default: the roots holding a
        /// variation usage, else a ranged definition, else every root); repeatable.
        #[arg(long = "context")]
        contexts: Vec<String>,

        /// Grid points per `--range` (endpoints included).
        #[arg(long, default_value_t = 9)]
        grid: usize,

        /// Output format (`json` or `markdown`).
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,
    },

    /// Prove that some design meets the requirements, or show which clash.
    ///
    /// Prove whether the model's bound requirements are feasible over its design space (variation usages + `--range`); if UNSAT, output a minimal unsatisfiable core + minimum relaxations.
    Refute {
        /// `.sysml` files to lift and check (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "power-tools-family")]
        model: String,

        /// Product line: analyze only this product (its core, product features, modules and variants).
        #[arg(long)]
        product: Option<String>,

        /// Candidate limit on the total mass [kg] of the context roots (budget rollup).
        #[arg(long)]
        max_mass_kg: Option<f64>,

        /// Candidate limit on the total power [W] of the context roots (budget rollup).
        #[arg(long)]
        max_power_w: Option<f64>,

        /// Candidate limit on the total cost of the context roots (budget rollup).
        #[arg(long)]
        max_cost_usd: Option<f64>,

        /// Continuous design range `<Def.attr>=<lo>..<hi>` (bounds in the attribute's unit,
        /// optionally written `1.5[kg]..2.5[kg]`); repeatable.
        #[arg(long = "range")]
        ranges: Vec<String>,

        /// Context root(s) whose totals the limits constrain (default: the roots holding a
        /// variation usage, else a ranged definition, else every root); repeatable.
        #[arg(long = "context")]
        contexts: Vec<String>,

        /// Grid points per `--range` (endpoints included).
        #[arg(long, default_value_t = 9)]
        grid: usize,

        /// Output format (`json` or `markdown`).
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,

        /// Exit with non-zero code if the requirement set is refuted (UNSAT; `not_applicable` exits 0).
        #[arg(long)]
        strict: bool,
    },

    /// Find parts that share structure and propose a common base.
    ///
    /// Analyze sibling parts for shared structure and propose `#[sysml::part(abstract)]` / `sysml-std` elevations.
    Elevate {
        /// `.sysml` files to lift and analyze (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "dishwasher")]
        model: String,

        /// Output format (`json` or `markdown`).
        #[arg(long, value_enum, default_value = "json")]
        format: LintFormat,
    },

    /// Cut out one aspect of a model, such as power or safety.
    ///
    /// Project a unified multi-domain model onto a single aspect (`thermal`, `power`, `comms`, `safety`, `latency`, `mechanics`, `hmi`) and emit `.sysml`.
    Slice {
        /// Domain aspect to project onto.
        #[arg(long, value_enum)]
        aspect: CliAspect,

        /// `.sysml` files to lift and slice (uses `--model` when empty).
        #[arg(long)]
        files: Vec<PathBuf>,

        /// Built-in model name when `--files` is empty.
        #[arg(long, default_value = "dishwasher")]
        model: String,

        /// Optional output `.sysml` file path (prints to stdout when omitted).
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Generate an example network of a chosen size.
    ///
    /// Generate a networked-sensor configuration (SysML v2, SysmlStdNet) for a target-space point.
    NetConfig(net::NetConfigArgs),

    /// Simulate a network and report which requirements hold.
    ///
    /// Simulate a SysmlStdNet network (gPTP, TSN queues, fragmentation) and report verdicts;
    /// every internal state is recorded under its SysML path.
    NetSim(net::NetSimArgs),

    /// Connect live network pages to captures, control and other programs.
    ///
    /// Local HTTP + WebSocket bridge for browser WASM simulations (`/ws/sim`, `/ws/control`,
    /// `/ingest/<if>`) with SHB/IDB replay cache, timestamp merge, and credit backpressure.
    NetServe(net_serve::NetServeArgs),

    /// Find address clashes and loops in a network.
    ///
    /// Check a SysmlStdNet network's configuration: MAC and IP addresses that clash in a
    /// broadcast domain, layer-2 loops without loop protection. Findings an element allows
    /// (`allow = ("mac_clash: <reason>")`) are notes; any other is an error (exit code 1).
    NetCheck(net::NetCheckArgs),

    /// Turn a SysML network into Rust source.
    ///
    /// Write an imported SysML network as a Rust model: a module whose function builds the same
    /// network (`sysml_net::net::Network`), so the model's source of truth is code.
    NetImport(net::NetImportArgs),

    /// Write a network as SysML.
    ///
    /// Write a network as SysML: one package over `SysmlStdNet` with the values as they are now
    /// (`--set`, or a live-edited network saved as JSON). Reading it back gives the same network.
    NetExport(net::NetExportArgs),

    /// On every save: check the network, run it and show what changed.
    ///
    /// Model as you simulate: on every save of a Rust model crate, run the check and the
    /// model's report binary, then print the report and what changed since the last save.
    NetWatch(net_watch::NetWatchArgs),

    /// Read any state of a recorded run at a given time.
    ///
    /// Read any state of a `net-sim --out` run at a given time (`'*.clock.servo.servoState' --at 2.5`).
    NetQuery(net::NetQueryArgs),

    /// Draw a recorded run as a web page.
    ///
    /// Render a `net-sim --out` run directory as one offline HTML page: topology with link load,
    /// queues and servo states at a scrubbed time, and every clock's offset over the run.
    NetView(net::NetViewArgs),

    /// Show everything that a change of a requirement touches.
    ///
    /// Compute change-impact blast radius for a requirement across parts, bindings, connections, states, safety, tests, and products.
    BlastRadius {
        /// Requirement ID, name, or `Package::Name` to analyze.
        #[arg(long)]
        req: String,
        /// `.sysml` files to analyze (mutually exclusive with `--model`).
        #[arg(long, num_args = 1.., conflicts_with = "model")]
        files: Vec<PathBuf>,
        /// Built-in showcase model to analyze (ignored when `--files` is provided).
        #[arg(long)]
        model: Option<String>,
        /// Output format: json or markdown.
        #[arg(long, default_value = "json")]
        format: String,
        /// Fail with exit code 1 if the requirement has zero design/test coupling (`!design_coupled`).
        #[arg(long)]
        strict: bool,
    },

    /// Show how two or more requirements depend on each other.
    ///
    /// Analyze structural, logical, sensitivity-tension, and UNSAT-core co-dependence between requirements.
    Codependence {
        /// Optional requirement ID(s) or name(s) (0 = full model matrix, 1 = all peers of that req, 2+ = pairwise).
        #[arg(long = "req")]
        reqs: Vec<String>,
        /// `.sysml` files to analyze (mutually exclusive with `--model`).
        #[arg(long, num_args = 1.., conflicts_with = "model")]
        files: Vec<PathBuf>,
        /// Built-in showcase model to analyze.
        #[arg(long)]
        model: Option<String>,
        /// Perturbation percentage for `what-if` sensitivity tension detection (default 10%).
        #[arg(long, default_value_t = 10.0)]
        delta_pct: f64,
        /// Output format: json or markdown.
        #[arg(long, default_value = "json")]
        format: String,
    },

    /// Write a line into the shared session log.
    ///
    /// Append a lightweight agent intent/phase note to the shared session trace JSONL (`RSYSDSL_TRACE_LOG`).
    Note {
        /// Short description of current modeling intent, decision, or obstacle.
        intent: String,

        /// Optional crystallization phase label (e.g. `phase-1`, `phase-2`, `debug`).
        #[arg(long)]
        phase: Option<String>,

        /// Optional model or crate name this note applies to.
        #[arg(long)]
        model: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliAspect {
    Thermal,
    Power,
    Comms,
    Safety,
    Latency,
    Mechanics,
    Hmi,
}

impl From<CliAspect> for ModelAspect {
    fn from(a: CliAspect) -> Self {
        match a {
            CliAspect::Thermal => ModelAspect::Thermal,
            CliAspect::Power => ModelAspect::Power,
            CliAspect::Comms => ModelAspect::Comms,
            CliAspect::Safety => ModelAspect::Safety,
            CliAspect::Latency => ModelAspect::Latency,
            CliAspect::Mechanics => ModelAspect::Mechanics,
            CliAspect::Hmi => ModelAspect::Hmi,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum TraceFormat {
    Json,
    Markdown,
    Csv,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum SafetyFormat {
    Json,
    Markdown,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliPhase {
    Concept,
    Preliminary,
    Detailed,
    Release,
}

impl From<CliPhase> for sysml_ir::TbdPhase {
    fn from(p: CliPhase) -> Self {
        match p {
            CliPhase::Concept => sysml_ir::TbdPhase::Concept,
            CliPhase::Preliminary => sysml_ir::TbdPhase::Preliminary,
            CliPhase::Detailed => sysml_ir::TbdPhase::Detailed,
            CliPhase::Release => sysml_ir::TbdPhase::Release,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum LintFormat {
    Json,
    Markdown,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliViewerView {
    General,
    Interconnection,
    State,
    Activity,
    Sequence,
    Usecase,
    Tree,
    Package,
    Graph,
    Hierarchy,
}

impl From<CliViewerView> for ViewerView {
    fn from(v: CliViewerView) -> Self {
        match v {
            CliViewerView::General => ViewerView::General,
            CliViewerView::Interconnection => ViewerView::Interconnection,
            CliViewerView::State => ViewerView::State,
            CliViewerView::Activity => ViewerView::Activity,
            CliViewerView::Sequence => ViewerView::Sequence,
            CliViewerView::Usecase => ViewerView::UseCase,
            CliViewerView::Tree => ViewerView::Tree,
            CliViewerView::Package => ViewerView::Package,
            CliViewerView::Graph => ViewerView::Graph,
            CliViewerView::Hierarchy => ViewerView::Hierarchy,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliViewerTheme {
    Dark,
    Light,
}

impl From<CliViewerTheme> for ViewerTheme {
    fn from(t: CliViewerTheme) -> Self {
        match t {
            CliViewerTheme::Dark => ViewerTheme::Dark,
            CliViewerTheme::Light => ViewerTheme::Light,
        }
    }
}

pub(crate) fn print_json<T: Serialize>(val: &T, pretty: bool) {
    let text = if pretty {
        serde_json::to_string_pretty(val)
    } else {
        serde_json::to_string(val)
    };
    match text {
        Ok(s) => {
            trace_log::emit_output("json", &s);
            println!("{s}");
        }
        Err(e) => eprintln!("error: failed to serialize JSON output: {e}"),
    }
}

pub(crate) fn read_units(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut units = Vec::with_capacity(files.len());
    for path in files {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
        units.push((path.display().to_string(), content));
    }
    Ok(units)
}

/// Name of the synthetic unit holding the sysml-std library when it is auto-loaded.
const SYSML_STD_UNIT: &str = "<sysml-std>";

/// Like [`read_units`], but when the files reference `SysmlStd*` packages without defining
/// them (emitted with `emit --omit-std`), append the bundled sysml-std library as an extra
/// unit so validation, lint and trace resolve it.
pub(crate) fn read_units_with_std(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut units = read_units(files)?;
    let references_net = units.iter().any(|(_, t)| t.contains("SysmlStdNet"));
    let defines_net = units.iter().any(|(_, t)| t.contains("package SysmlStdNet"));
    if references_net && !defines_net {
        units.push((
            "<SysmlStdNet>".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ));
    }
    let references_std = units.iter().any(|(_, t)| {
        t.match_indices("SysmlStd")
            .any(|(i, _)| !t[i..].starts_with("SysmlStdNet"))
    });
    let defines_std = units
        .iter()
        .any(|(_, t)| t.contains("library package SysmlStd") || t.contains("package SysmlStd"));
    if references_std && !defines_std {
        let mut std_pkgs = sysml_std::std_packages();
        if units
            .iter()
            .any(|(_, t)| t.contains(sysml_ir::PRODUCT_LINE_PACKAGE))
        {
            std_pkgs.push(sysml_ir::product_line_metadata_package());
        }
        if units
            .iter()
            .any(|(_, t)| t.contains(sysml_ir::UNITS_METADATA_PACKAGE))
        {
            std_pkgs.push(sysml_emit::units_metadata_package());
        }
        let std_model = sysml_ir::Model::new(std_pkgs);
        units.push((
            SYSML_STD_UNIT.to_string(),
            sysml_emit::emit_model(&std_model),
        ));
    }
    Ok(units)
}

pub(crate) fn resolve_lib_dir(
    stdlib: bool,
    lib: Option<PathBuf>,
) -> Result<Option<PathBuf>, String> {
    if let Some(dir) = lib {
        if !dir.is_dir() {
            return Err(format!(
                "standard library path '{}' does not exist or is not a directory",
                dir.display()
            ));
        }
        return Ok(Some(dir));
    }
    if stdlib {
        return discover_omg_stdlib().map(Some).ok_or_else(|| {
            "OMG standard library (`sysml.library`) could not be auto-discovered; pass `--lib <PATH>` or set `SYSML_LIBRARY_DIR`".to_string()
        });
    }
    Ok(None)
}

fn command_name(cmd: &Commands) -> &'static str {
    match cmd {
        Commands::Emit { .. } => "emit",
        Commands::ProductMatrix { .. } => "product-matrix",
        Commands::Layer { .. } => "layer",
        Commands::Lift { .. } => "lift",
        Commands::RoundtripCheck { .. } => "roundtrip-check",
        Commands::Verify { .. } => "verify",
        Commands::SimView { .. } => "sim-view",
        Commands::ModelCheck { .. } => "model-check",
        Commands::Audit { .. } => "audit",
        Commands::Tbd { .. } => "tbd",
        Commands::TraceMatrix { .. } => "trace-matrix",
        Commands::Validate { .. } => "validate",
        Commands::SafetyReport { .. } => "safety-report",
        Commands::Lint { .. } => "lint",
        Commands::Review { .. } => "review",
        Commands::View { .. } => "view",
        Commands::New { .. } => "new",
        Commands::Check { .. } => "check",
        Commands::Reconcile { .. } => "reconcile",
        Commands::Budget { .. } => "budget",
        Commands::TradeStudy { .. } => "trade-study",
        Commands::WhatIf { .. } => "what-if",
        Commands::Refute { .. } => "refute",
        Commands::Elevate { .. } => "elevate",
        Commands::Slice { .. } => "slice",
        Commands::Note { .. } => "note",
        Commands::NetConfig(_) => "net-config",
        Commands::NetSim(_) => "net-sim",
        Commands::NetServe(_) => "net-serve",
        Commands::NetCheck(_) => "net-check",
        Commands::NetImport(_) => "net-import",
        Commands::NetExport(_) => "net-export",
        Commands::NetWatch(_) => "net-watch",
        Commands::NetQuery(_) => "net-query",
        Commands::NetView(_) => "net-view",
        Commands::BlastRadius { .. } => "blast-radius",
        Commands::Codependence { .. } => "codependence",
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

fn main() -> ExitCode {
    let raw_argv: Vec<String> = std::env::args().skip(1).collect();
    let cli = Cli::from_arg_matches(&commands::with_guide(Cli::command()).get_matches());
    let cli = cli.unwrap_or_else(|e| e.exit());
    trace_log::init(cli.trace_level, cli.trace_log, cli.trace_stderr);
    let guard = trace_log::CmdGuard::start(command_name(&cli.command), raw_argv);
    let code = run_command(cli.command, cli.pretty);
    guard.finish(exit_code_u8(code));
    code
}

fn run_command(command: Commands, pretty: bool) -> ExitCode {
    match command {
        Commands::Emit {
            model,
            output,
            raw,
            product,
            as_variation,
            split,
        } => cmd::cmd_emit(
            &model,
            output,
            raw,
            pretty,
            product.as_deref(),
            as_variation,
            split,
        ),
        Commands::ProductMatrix {
            files,
            model,
            format,
            output,
        } => product_line_cmd::cmd_product_matrix(&model, &files, format, output, pretty),
        Commands::Layer {
            files,
            model,
            products,
            variation,
            format,
        } => product_line_cmd::cmd_layer(
            &model,
            &files,
            &products,
            variation.as_deref(),
            format,
            pretty,
        ),
        Commands::Lift {
            files,
            output,
            emit_main,
        } => cmd::cmd_lift(&files, output, emit_main, pretty),
        Commands::RoundtripCheck {
            files,
            reemitted_out,
        } => cmd::cmd_roundtrip_check(&files, reemitted_out, pretty),
        Commands::SimView { model, all, out } => {
            cmd::cmd_sim_view(model.as_deref(), all, out, pretty)
        }
        Commands::Verify {
            scenario,
            reqs,
            list,
            trace,
        } => cmd::cmd_verify(scenario.as_deref(), &reqs, list, trace, pretty),
        Commands::ModelCheck {
            check,
            list,
            files,
            continue_past_violations,
            dfid,
            threads,
            slots,
        } => cmd::cmd_model_check(
            &check,
            list,
            &files,
            continue_past_violations,
            dfid,
            threads,
            slots,
            pretty,
        ),
        Commands::Audit {
            model,
            files,
            verify,
            stdlib,
            lib,
            strict,
            maturity,
        } => cmd::cmd_audit(
            &model,
            &files,
            verify,
            stdlib,
            lib,
            strict,
            maturity.into(),
            pretty,
        ),
        Commands::Tbd {
            model,
            files,
            format,
            output,
            baseline,
            check,
            write_baseline,
        } => {
            if let Some(path) = baseline.filter(|_| check || write_baseline) {
                cmd::cmd_tbd_baseline(&model, &files, &path, write_baseline, pretty)
            } else {
                cmd::cmd_tbd(&model, &files, format, output, pretty)
            }
        }
        Commands::TraceMatrix {
            model,
            files,
            format,
            verify,
            output,
        } => cmd::cmd_trace_matrix(&model, &files, format, verify, output, pretty),
        Commands::Validate {
            files,
            stdlib,
            lib,
            strict,
        } => cmd::cmd_validate(&files, stdlib, lib, strict, pretty),
        Commands::SafetyReport {
            model,
            files,
            format,
            output,
        } => cmd::cmd_safety_report(&model, &files, format, output, pretty),
        Commands::Lint {
            model,
            files,
            format,
            strict,
            output,
        } => cmd::cmd_lint(&model, &files, format, strict, output, pretty),
        Commands::Review {
            model,
            files,
            format,
            stdlib: _,
            no_stdlib,
            lib,
            strict,
            maturity,
            ignore,
            output,
        } => cmd::cmd_review(
            &model,
            &files,
            format,
            !no_stdlib,
            lib,
            strict,
            maturity.map(Into::into),
            &ignore,
            output,
            pretty,
        ),
        Commands::View {
            files,
            model,
            output,
            view,
            theme,
            title,
            json_snapshot,
            serve,
            trace,
            aspect,
            port,
            product_line,
            product,
        } if product_line || product.is_some() => {
            let _ = (view, theme, json_snapshot, serve, trace, aspect, port);
            cmd::cmd_view_product_line(&files, &model, output, title, product.as_deref())
        }
        Commands::View {
            files,
            model,
            output,
            view,
            theme,
            title,
            json_snapshot,
            serve,
            trace,
            aspect,
            port,
            ..
        } => cmd::cmd_view(
            &files,
            &model,
            output,
            view.into(),
            theme.into(),
            title,
            json_snapshot,
            serve,
            trace,
            aspect.map(Into::into),
            port,
            pretty,
        ),
        Commands::New {
            name,
            dir,
            in_repo_example,
            split,
            product_line,
            network,
        } => {
            let made = if network {
                scaffold::scaffold_network(&name, dir)
            } else {
                scaffold::scaffold_with(&name, dir, in_repo_example, split, product_line)
            };
            cmd::cmd_new(made, pretty)
        }
        Commands::Check {
            dir,
            no_lint,
            format,
        } => cmd::cmd_check(&dir, no_lint, format, pretty),
        Commands::Reconcile {
            kg,
            files,
            model,
            corpus_dir,
            format,
            strict,
            min_entity_coverage,
        } => cmd::cmd_reconcile(
            &kg,
            &files,
            &model,
            corpus_dir.as_deref(),
            format,
            strict,
            min_entity_coverage,
            pretty,
        ),
        Commands::Budget {
            product,
            files,
            model,
            format,
            max_latency_ms,
            min_fps,
            max_power_w,
            max_mass_kg,
            max_cost_usd,
            strict,
        } => {
            product_line_cmd::set_product(product);
            cmd::cmd_budget(
                &files,
                &model,
                format,
                BudgetLimits {
                    max_latency_ms,
                    min_fps,
                    max_power_w,
                    max_mass_kg,
                    max_cost_usd,
                },
                strict,
                pretty,
            )
        }
        Commands::TradeStudy {
            product,
            files,
            model,
            format,
            max_mass_kg,
            max_power_w,
            max_cost_usd,
            ranges,
            contexts,
            grid,
        } => {
            product_line_cmd::set_product(product);
            cmd::cmd_trade_study(
                &files,
                &model,
                format,
                BudgetLimits {
                    max_mass_kg,
                    max_power_w,
                    max_cost_usd,
                    ..Default::default()
                },
                (ranges, contexts, grid),
                pretty,
            )
        }
        Commands::WhatIf {
            product,
            files,
            model,
            delta_pct,
            format,
            ranges,
            contexts,
            grid,
        } => {
            product_line_cmd::set_product(product);
            cmd::cmd_what_if(
                &files,
                &model,
                delta_pct,
                format,
                (ranges, contexts, grid),
                pretty,
            )
        }
        Commands::Refute {
            product,
            files,
            model,
            max_mass_kg,
            max_power_w,
            max_cost_usd,
            ranges,
            contexts,
            grid,
            format,
            strict,
        } => {
            product_line_cmd::set_product(product);
            cmd::cmd_refute(
                &files,
                &model,
                RefuteLimits {
                    max_mass_kg,
                    max_power_w,
                    max_cost_usd,
                },
                (ranges, contexts, grid),
                format,
                strict,
                pretty,
            )
        }
        Commands::Elevate {
            files,
            model,
            format,
        } => cmd::cmd_elevate(&files, &model, format, pretty),
        Commands::Slice {
            aspect,
            files,
            model,
            output,
        } => cmd::cmd_slice(aspect.into(), &files, &model, output),
        Commands::NetConfig(a) => net::cmd_net_config(a),
        Commands::NetSim(a) => net::cmd_net_sim(a, pretty),
        Commands::NetServe(a) => net_serve::cmd_net_serve(a),
        Commands::NetCheck(a) => net::cmd_net_check(a, pretty),
        Commands::NetImport(a) => net::cmd_net_import(a),
        Commands::NetExport(a) => net::cmd_net_export(a),
        Commands::NetWatch(a) => net_watch::cmd_net_watch(a),
        Commands::NetQuery(a) => net::cmd_net_query(a, pretty),
        Commands::NetView(a) => net::cmd_net_view(a),
        Commands::BlastRadius {
            req,
            files,
            model,
            format,
            strict,
        } => cmd::cmd_blast_radius(
            &req,
            &files,
            model.as_deref().unwrap_or("apollo11-model"),
            &format,
            strict,
            pretty,
        ),
        Commands::Codependence {
            reqs,
            files,
            model,
            delta_pct,
            format,
        } => cmd::cmd_codependence(
            &reqs,
            &files,
            model.as_deref().unwrap_or("apollo11-model"),
            delta_pct,
            &format,
            pretty,
        ),
        Commands::Note {
            intent,
            phase,
            model,
        } => cmd::cmd_note(&intent, phase.as_deref(), model.as_deref(), pretty),
    }
}

/// `slice` / `view --aspect`: list the elements no structural rule could classify (never guessed).
pub(crate) fn report_unclassified(unclassified: &[String]) {
    if !unclassified.is_empty() {
        eprintln!(
            "note: {} element(s) match no aspect structurally (no std flow-item port, std base, or classifying unit) and are left out of every slice: {}",
            unclassified.len(),
            unclassified.join(", ")
        );
    }
}

pub(crate) fn load_files_or_builtin(
    files: &[PathBuf],
    model_name: &str,
) -> Result<sysml_ir::Model, String> {
    let model = if !files.is_empty() {
        let units = read_units_with_std(files)?;
        lift_sysml_units(&units).model
    } else {
        resolve_builtin_model(model_name)?
    };
    product_line_cmd::apply_product(model)
}

pub(crate) fn resolve_builtin_model(model_name: &str) -> Result<sysml_ir::Model, String> {
    match model_name {
        "apollo11-model" => Ok(apollo11_model::build_apollo11_model()),
        "embedded-flight-controller" => Ok(sysml_ir::Model::new(vec![
            iso26262_metadata_package(),
            embedded_flight_controller::flight_controller::sysml_package(),
        ])),
        "microwave" => Ok(microwave::build_model()),
        "dishwasher" => Ok(dishwasher::build_model()),
        "power-tools-family" => Ok(power_tools_family::build_model()),
        "power-tools-line" => Ok(power_tools_line::build_model()),
        "ptp-switch" => Ok(ptp_switch::build_model()),
        "networked-sensors" => Ok(networked_sensors::model()),
        other => Err(format!(
            "unknown model '{other}' (available: apollo11-model, embedded-flight-controller, microwave, dishwasher, power-tools-family, power-tools-line, ptp-switch)"
        )),
    }
}

/// Executable verification evidence for a built-in model (`--verify`).
pub(crate) fn builtin_verification(
    model_name: &str,
) -> Result<sysml_ir::VerificationReport, String> {
    match model_name {
        "apollo11-model" => Ok(apollo11_sim::run_nominal_verification()),
        "microwave" => Ok(microwave_sim::verification_report()),
        "dishwasher" => Ok(dishwasher_sim::verification_report()),
        "power-tools-family" => Ok(power_tools_family_sim::verification_report()),
        "ptp-switch" => Ok(ptp_switch_sim::verification_report()),
        other => Err(format!(
            "`--verify` has no simulation runner for model '{other}' (available: apollo11-model, microwave, dishwasher, power-tools-family, ptp-switch)"
        )),
    }
}

/// Load a model from `--files` (lifted, sysml-std appended when referenced) or a built-in name.
pub(crate) fn load_model(
    model_name: &str,
    files: &[PathBuf],
) -> Result<(String, sysml_ir::Model), ExitCode> {
    if files.is_empty() {
        return resolve_builtin_model(model_name)
            .map(|m| (model_name.to_string(), m))
            .map_err(|e| {
                eprintln!("error: {e}");
                ExitCode::from(2)
            });
    }
    let units = read_units_with_std(files).map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::from(2)
    })?;
    let lifted = lift_sysml_units(&units);
    if !lifted.parse_errors.is_empty() {
        for err in &lifted.parse_errors {
            eprintln!("parse error: {err}");
        }
        return Err(ExitCode::from(2));
    }
    let label = if files.len() == 1 {
        files[0].display().to_string()
    } else {
        format!("{} files", files.len())
    };
    Ok((label, lifted.model))
}
