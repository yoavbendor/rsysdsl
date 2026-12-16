//! Agent-first CLI for `rsysdsl` (inspired by `nomograph-ai/sysml`).
//!
//! Conventions:
//! - Compact JSON on `stdout` by default (`--pretty` for indented JSON).
//! - Human/tool diagnostics strictly on `stderr`.
//! - Exit codes: `0` = ok, `1` = validation/audit/roundtrip/verification failure, `2` = IO/parse error.

use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sysml_emit::{
    analyze_budgets, audit_model_with_lib, audit_units_with_lib, build_safety_report,
    build_trace_matrix, build_viewer_snapshot, compute_blast_radius, discover_omg_stdlib,
    elevate_model, emit_model, iso26262_metadata_package, lint_model, overall_not_applicable,
    render_blast_radius_markdown, render_budget_markdown, render_elevate_markdown,
    render_lint_markdown, render_reconcile_markdown, render_refute_markdown,
    render_review_markdown, render_safety_report_markdown, render_standalone_html,
    render_trace_matrix_csv, render_trace_matrix_markdown, render_trade_study_markdown,
    render_what_if_markdown, review_model, review_units, validate_sysml_units,
    validate_sysml_units_with_lib, BudgetLimits, KgExport, ModelAspect, ReconcileSeverity,
    RefuteLimits, ReviewOptions, ViewerOptions, ViewerTheme, ViewerView,
};
mod check;
mod net;
mod product_line_cmd;
mod scaffold;
mod trace_log;

use sysml_lift::{
    compare_sysml_roundtrip, generate_rust_dsl_with_drops, lift_sysml_units, CodegenOptions,
    RustDropped,
};

#[derive(Parser)]
#[command(
    name = "rsysdsl",
    version,
    about = "Bidirectional Rust DSL <-> SysML v2 (System as Code) CLI"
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

    /// Check bidirectional SysML v2 -> IR/Rust DSL -> SysML v2 round-trip fidelity.
    RoundtripCheck {
        /// Input `.sysml` file paths.
        #[arg(required = true)]
        files: Vec<PathBuf>,

        /// Optional path to write the re-emitted `.sysml` output.
        #[arg(long)]
        reemitted_out: Option<PathBuf>,
    },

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

        /// Deprecated no-op alias (standalone out-of-source crates are now the default).
        #[arg(long, hide = true)]
        no_workspace: bool,

        /// One file per package: `src/types.rs`, `src/requirements.rs`, `src/subsystems.rs` and
        /// `src/context.rs`, pulled into `src/lib.rs` with `include!` (compiler errors keep their
        /// file and line). Package files demand a `/// Source:` line on every valued attribute.
        #[arg(long)]
        split: bool,

        /// A product line in four layer packages: modules, product core, product features and
        /// products (PATTERNS Pattern 11), with placeholder modules to replace.
        #[arg(long)]
        product_line: bool,
    },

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

        /// DEPRECATED: there is no model-independent runtime. Listed under `unevaluated`;
        /// bind the requirement's runtime attribute (`#[sysml::satisfy(..., bind(...))]`) instead.
        #[arg(long)]
        min_runtime_s: Option<f64>,

        /// Candidate limit on the total mass [kg] of the context roots (budget rollup).
        #[arg(long)]
        max_mass_kg: Option<f64>,

        /// Candidate limit on the total power [W] of the context roots (budget rollup).
        #[arg(long)]
        max_power_w: Option<f64>,

        /// DEPRECATED: there is no model-independent noise metric. Listed under `unevaluated`;
        /// bind the requirement's noise attribute instead.
        #[arg(long)]
        max_noise_db: Option<f64>,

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

    /// Generate a networked-sensor configuration (SysML v2, SysmlStdNet) for a target-space point.
    NetConfig(net::NetConfigArgs),

    /// Simulate a SysmlStdNet network (gPTP, TSN queues, fragmentation) and report verdicts;
    /// every internal state is recorded under its SysML path.
    NetSim(net::NetSimArgs),

    /// Read any state of a `net-sim --out` run at a given time (`'*.clock.servo.servoState' --at 2.5`).
    NetQuery(net::NetQueryArgs),

    /// Render a `net-sim --out` run directory as one offline HTML page: topology with link load,
    /// queues and servo states at a scrubbed time, and every clock's offset over the run.
    NetView(net::NetViewArgs),

    /// Compute change-impact blast radius for a requirement across parts, bindings, connections, states, safety, tests, and products.
    BlastRadius {
        /// Requirement ID, name, or `Package::Name` to analyze.
        #[arg(long)]
        req: String,
        /// `.sysml` files to analyze (mutually exclusive with `--model`).
        #[arg(long, num_args = 1.., conflicts_with = "model")]
        files: Vec<PathBuf>,
        /// Built-in showcase model to analyze.
        #[arg(long, value_enum)]
        model: Option<BuiltinModel>,
        /// Output format: json or markdown.
        #[arg(long, default_value = "json")]
        format: String,
        /// Fail with exit code 1 if the requirement has zero design/test coupling (`!design_coupled`).
        #[arg(long)]
        strict: bool,
    },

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
enum BuiltinModel {
    #[value(name = "apollo11-model")]
    Apollo11Model,
    #[value(name = "embedded-flight-controller")]
    EmbeddedFlightController,
    #[value(name = "microwave")]
    Microwave,
    #[value(name = "dishwasher")]
    Dishwasher,
    #[value(name = "power-tools-family")]
    PowerToolsFamily,
    #[value(name = "power-tools-line")]
    PowerToolsLine,
    #[value(name = "ptp-switch")]
    PtpSwitch,
    #[value(name = "networked-sensors")]
    NetworkedSensors,
}

impl BuiltinModel {
    fn as_str(self) -> &'static str {
        match self {
            BuiltinModel::Apollo11Model => "apollo11-model",
            BuiltinModel::EmbeddedFlightController => "embedded-flight-controller",
            BuiltinModel::Microwave => "microwave",
            BuiltinModel::Dishwasher => "dishwasher",
            BuiltinModel::PowerToolsFamily => "power-tools-family",
            BuiltinModel::PowerToolsLine => "power-tools-line",
            BuiltinModel::PtpSwitch => "ptp-switch",
            BuiltinModel::NetworkedSensors => "networked-sensors",
        }
    }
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
enum TraceFormat {
    Json,
    Markdown,
    Csv,
}

#[derive(Clone, Copy, ValueEnum)]
enum SafetyFormat {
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
enum LintFormat {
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

fn read_units(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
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
    let defines_net = units
        .iter()
        .any(|(_, t)| t.contains("package SysmlStdNet"));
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
        let std_model = sysml_ir::Model::new(std_pkgs);
        units.push((
            SYSML_STD_UNIT.to_string(),
            sysml_emit::emit_model(&std_model),
        ));
    }
    Ok(units)
}

fn resolve_lib_dir(stdlib: bool, lib: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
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
        Commands::NetQuery(_) => "net-query",
        Commands::NetView(_) => "net-view",
        Commands::BlastRadius { .. } => "blast-radius",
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
    let cli = Cli::parse();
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
        } => cmd_emit(&model, output, raw, pretty, product.as_deref(), as_variation, split),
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
        } => product_line_cmd::cmd_layer(&model, &files, &products, variation.as_deref(), format, pretty),
        Commands::Lift {
            files,
            output,
            emit_main,
        } => cmd_lift(&files, output, emit_main, pretty),
        Commands::RoundtripCheck {
            files,
            reemitted_out,
        } => cmd_roundtrip_check(&files, reemitted_out, pretty),
        Commands::SimView { model, all, out } => cmd_sim_view(model.as_deref(), all, out, pretty),
        Commands::Verify {
            scenario,
            reqs,
            list,
            trace,
        } => cmd_verify(scenario.as_deref(), &reqs, list, trace, pretty),
        Commands::ModelCheck {
            check,
            list,
            files,
            continue_past_violations,
            dfid,
            threads,
            slots,
        } => cmd_model_check(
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
        } => cmd_audit(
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
                cmd_tbd_baseline(&model, &files, &path, write_baseline, pretty)
            } else {
                cmd_tbd(&model, &files, format, output, pretty)
            }
        }
        Commands::TraceMatrix {
            model,
            files,
            format,
            verify,
            output,
        } => cmd_trace_matrix(&model, &files, format, verify, output, pretty),
        Commands::Validate {
            files,
            stdlib,
            lib,
            strict,
        } => cmd_validate(&files, stdlib, lib, strict, pretty),
        Commands::SafetyReport {
            model,
            files,
            format,
            output,
        } => cmd_safety_report(&model, &files, format, output, pretty),
        Commands::Lint {
            model,
            files,
            format,
            strict,
            output,
        } => cmd_lint(&model, &files, format, strict, output, pretty),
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
        } => cmd_review(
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
            cmd_view_product_line(&files, &model, output, title, product.as_deref())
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
        } => cmd_view(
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
            no_workspace: _,
            split,
            product_line,
        } => cmd_new(&name, dir, in_repo_example, split, product_line, pretty),
        Commands::Check {
            dir,
            no_lint,
            format,
        } => cmd_check(&dir, no_lint, format, pretty),
        Commands::Reconcile {
            kg,
            files,
            model,
            corpus_dir,
            format,
            strict,
            min_entity_coverage,
        } => cmd_reconcile(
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
            cmd_budget(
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
            cmd_trade_study(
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
            cmd_what_if(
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
            min_runtime_s,
            max_mass_kg,
            max_power_w,
            max_noise_db,
            max_cost_usd,
            ranges,
            contexts,
            grid,
            format,
            strict,
        } => {
            product_line_cmd::set_product(product);
            cmd_refute(
            &files,
            &model,
            RefuteLimits {
                min_runtime_s,
                max_mass_kg,
                max_power_w,
                max_noise_db,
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
        } => cmd_elevate(&files, &model, format, pretty),
        Commands::Slice {
            aspect,
            files,
            model,
            output,
        } => cmd_slice(aspect.into(), &files, &model, output),
        Commands::NetConfig(a) => net::cmd_net_config(a),
        Commands::NetSim(a) => net::cmd_net_sim(a, pretty),
        Commands::NetQuery(a) => net::cmd_net_query(a, pretty),
        Commands::NetView(a) => net::cmd_net_view(a),
        Commands::BlastRadius {
            req,
            files,
            model,
            format,
            strict,
        } => cmd_blast_radius(&req, &files, model, &format, strict, pretty),
        Commands::Note {
            intent,
            phase,
            model,
        } => cmd_note(&intent, phase.as_deref(), model.as_deref(), pretty),
    }
}

fn cmd_elevate(files: &[PathBuf], model_name: &str, format: LintFormat, pretty: bool) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let report = elevate_model(&model);
    match format {
        LintFormat::Markdown => print!("{}", render_elevate_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    ExitCode::SUCCESS
}

fn cmd_slice(
    aspect: ModelAspect,
    files: &[PathBuf],
    model_name: &str,
    output: Option<PathBuf>,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (sliced, unclassified) = sysml_emit::slice_model_report(&model, aspect);
    report_unclassified(&unclassified);
    let sysml = emit_model(&sliced);
    if let Some(out) = output {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(e) = fs::write(&out, &sysml) {
            eprintln!("error: failed to write '{}': {e}", out.display());
            return ExitCode::FAILURE;
        }
        eprintln!(
            "wrote {} ({} bytes, aspect={})",
            out.display(),
            sysml.len(),
            aspect.as_str()
        );
    } else {
        print!("{sysml}");
    }
    ExitCode::SUCCESS
}

/// `slice` / `view --aspect`: list the elements no structural rule could classify (never guessed).
fn report_unclassified(unclassified: &[String]) {
    if !unclassified.is_empty() {
        eprintln!(
            "note: {} element(s) match no aspect structurally (no std flow-item port, std base, or classifying unit) and are left out of every slice: {}",
            unclassified.len(),
            unclassified.join(", ")
        );
    }
}

fn parse_ranges(raw: &[String]) -> Result<Vec<sysml_emit::RangeSpec>, String> {
    raw.iter().map(|r| r.parse()).collect()
}

fn cmd_refute(
    files: &[PathBuf],
    model_name: &str,
    limits: RefuteLimits,
    (ranges, contexts, grid): (Vec<String>, Vec<String>, usize),
    format: LintFormat,
    strict: bool,
    pretty: bool,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let ranges = match parse_ranges(&ranges) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let opts = sysml_emit::RefuteOptions {
        limits,
        ranges,
        contexts,
        grid,
    };
    let report = match sysml_emit::refute_with(&model, &opts) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    match format {
        LintFormat::Markdown => print!("{}", render_refute_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    if strict && report.status == sysml_emit::RefuteStatus::Refuted {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn trade_options(
    limits: BudgetLimits,
    (ranges, contexts, grid): (Vec<String>, Vec<String>, usize),
) -> Result<sysml_emit::TradeOptions, String> {
    Ok(sysml_emit::TradeOptions {
        limits,
        ranges: parse_ranges(&ranges)?,
        contexts,
        grid,
    })
}

fn cmd_trade_study(
    files: &[PathBuf],
    model_name: &str,
    format: LintFormat,
    limits: BudgetLimits,
    space: (Vec<String>, Vec<String>, usize),
    pretty: bool,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let report = match trade_options(limits, space)
        .and_then(|o| sysml_emit::run_trade_study_with(&model, &o))
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    match format {
        LintFormat::Markdown => print!("{}", render_trade_study_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    ExitCode::SUCCESS
}

fn cmd_what_if(
    files: &[PathBuf],
    model_name: &str,
    delta_pct: f64,
    format: LintFormat,
    space: (Vec<String>, Vec<String>, usize),
    pretty: bool,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let report = match trade_options(BudgetLimits::default(), space)
        .and_then(|o| sysml_emit::run_what_if_with(&model, delta_pct, &o))
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    match format {
        LintFormat::Markdown => print!("{}", render_what_if_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    ExitCode::SUCCESS
}

pub(crate) fn load_files_or_builtin(files: &[PathBuf], model_name: &str) -> Result<sysml_ir::Model, String> {
    let model = if !files.is_empty() {
        let units = read_units_with_std(files)?;
        lift_sysml_units(&units).model
    } else {
        resolve_builtin_model(model_name)?
    };
    product_line_cmd::apply_product(model)
}

#[allow(clippy::too_many_arguments)]
fn cmd_reconcile(
    kg_path: &Path,
    files: &[PathBuf],
    model_name: &str,
    corpus_dir: Option<&Path>,
    format: LintFormat,
    strict: bool,
    min_entity_coverage: f64,
    pretty: bool,
) -> ExitCode {
    if !(0.0..=100.0).contains(&min_entity_coverage) {
        eprintln!("error: --min-entity-coverage must be between 0 and 100");
        return ExitCode::from(2);
    }
    let kg_raw = match fs::read_to_string(kg_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "error: failed to read KG export '{}': {e}",
                kg_path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let kg: KgExport = match serde_json::from_str(&kg_raw) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("error: invalid KG JSON '{}': {e}", kg_path.display());
            return ExitCode::FAILURE;
        }
    };
    let model = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        lift_sysml_units(&units).model
    } else {
        match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    };

    let report =
        sysml_emit::reconcile_model_with_min_coverage(&model, &kg, corpus_dir, min_entity_coverage);
    match format {
        LintFormat::Markdown => print!("{}", render_reconcile_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    let has_warn = report
        .findings
        .iter()
        .any(|f| f.severity == ReconcileSeverity::Warning);
    if !report.ok || (strict && has_warn) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn cmd_budget(
    files: &[PathBuf],
    model_name: &str,
    format: LintFormat,
    limits: BudgetLimits,
    strict: bool,
    pretty: bool,
) -> ExitCode {
    let model = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        lift_sysml_units(&units).model
    } else {
        match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    let model = match product_line_cmd::apply_product(model) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };

    let report = analyze_budgets(&model, &limits);
    match format {
        LintFormat::Markdown => print!("{}", render_budget_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    // Nothing to check at all (every domain `not_applicable`) keeps the exit code it had before:
    // `ok` is false there, so it does not read as a pass, but `--strict` does not start to fail.
    if strict && !report.ok && !overall_not_applicable(&report) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[allow(clippy::too_many_arguments)]
/// `rsysdsl view --product-line [--product P]`: the product line page (`product_line_view`).
fn cmd_view_product_line(
    files: &[PathBuf],
    model_name: &str,
    output: Option<PathBuf>,
    title: Option<String>,
    product: Option<&str>,
) -> ExitCode {
    let (model, stem, dir) = if files.is_empty() {
        match resolve_builtin_model(model_name) {
            Ok(m) => (m, model_name.to_string(), PathBuf::new()),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            lifted.parse_errors.iter().for_each(|e| eprintln!("parse error: {e}"));
            return ExitCode::from(2);
        }
        let stem = files[0].file_stem().and_then(|s| s.to_str()).unwrap_or("product_line").to_string();
        let dir = files[0].parent().map(PathBuf::from).unwrap_or_default();
        (lifted.model, stem, dir)
    };
    let matrix = sysml_emit::product_line::product_matrix(&model);
    if matrix.products.is_empty() {
        eprintln!("error: no products: `view --product-line` needs a model with #[sysml::product] parts");
        return ExitCode::from(2);
    }
    if let Some(p) = product {
        if !matrix.products.iter().any(|x| x == p) {
            eprintln!("error: unknown product `{p}`; products: {}", matrix.products.join(", "));
            return ExitCode::from(2);
        }
    }
    let title = title.unwrap_or_else(|| format!("{stem}: product line"));
    let html = sysml_emit::product_line_view::product_line_html(&matrix, &title, product);
    let out = output.unwrap_or_else(|| dir.join(format!("{stem}.product-line.html")));
    if let Err(e) = std::fs::write(&out, html) {
        eprintln!("error: cannot write {}: {e}", out.display());
        return ExitCode::from(2);
    }
    println!("{}", out.display());
    ExitCode::SUCCESS
}

/// The viewer draws the packages of the files it was given, not the library packages that
/// `read_units_with_std` added only so that their names resolve.
fn drop_added_library_packages(model: &mut sysml_ir::Model, units: &[(String, String)]) {
    let declared_by_user = |name: &str| {
        units.iter().any(|(path, text)| {
            !path.starts_with('<') && text.contains(&format!("package {name}"))
        })
    };
    model
        .packages
        .retain(|p| !p.name.starts_with("SysmlStd") || declared_by_user(&p.name));
}

fn cmd_view(
    files: &[PathBuf],
    model_name: &str,
    output: Option<PathBuf>,
    view: ViewerView,
    theme: ViewerTheme,
    title_override: Option<String>,
    json_snapshot: bool,
    serve: bool,
    trace_path: Option<PathBuf>,
    aspect: Option<ModelAspect>,
    port: u16,
    pretty: bool,
) -> ExitCode {
    let (default_title, default_out, raw_model) = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let mut lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        drop_added_library_packages(&mut lifted.model, &units);
        let first = &files[0];
        let stem = first
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("sysml_model");
        let default_title = if files.len() == 1 {
            first
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(stem)
                .to_string()
        } else {
            format!("{stem} (+{} files)", files.len() - 1)
        };
        let default_out = match first.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(format!("{stem}.html")),
            _ => PathBuf::from(format!("{stem}.html")),
        };
        (default_title, default_out, lifted.model)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let default_out = PathBuf::from(format!("{model_name}.html"));
        (model_name.to_string(), default_out, model)
    };
    let model = match aspect {
        Some(a) => {
            let (sliced, unclassified) = sysml_emit::slice_model_report(&raw_model, a);
            report_unclassified(&unclassified);
            sliced
        }
        None => raw_model,
    };

    let title = title_override.unwrap_or(default_title);
    let snapshot = build_viewer_snapshot(&model, view);

    if json_snapshot {
        print_json(&snapshot, pretty);
        return ExitCode::SUCCESS;
    }

    let trace_json = match trace_path {
        Some(p) => match fs::read_to_string(&p) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("error: failed to read trace '{}': {e}", p.display());
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };

    let html = render_standalone_html(
        &model,
        &ViewerOptions {
            title: title.clone(),
            initial_view: view,
            theme,
            trace_json,
        },
    );

    if serve {
        if let Some(out) = &output {
            if let Some(parent) = out.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            if let Err(e) = fs::write(out, &html) {
                eprintln!("error: failed to write '{}': {e}", out.display());
                return ExitCode::from(2);
            }
        }
        let addr = format!("127.0.0.1:{port}");
        let listener = match TcpListener::bind(&addr) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("error: failed to bind HTTP server on {addr}: {e}");
                return ExitCode::from(2);
            }
        };
        let actual_addr = listener.local_addr().map_or(addr, |a| a.to_string());
        eprintln!("Serving SysML v2 viewer at http://{actual_addr}/ (Ctrl+C to stop)");
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("warning: accept error: {e}");
                    continue;
                }
            };
            let mut reader = BufReader::new(&stream);
            let mut request_line = String::new();
            let _ = reader.read_line(&mut request_line);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if line.trim().is_empty() {
                    break;
                }
                line.clear();
            }

            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                html.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(html.as_bytes());
            let _ = stream.flush();
        }
        return ExitCode::SUCCESS;
    }

    let out = output.unwrap_or(default_out);
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    if let Err(e) = fs::write(&out, &html) {
        eprintln!("error: failed to write '{}': {e}", out.display());
        return ExitCode::from(2);
    }

    #[derive(Serialize)]
    struct ViewOutput {
        ok: bool,
        output: String,
        bytes: usize,
        title: String,
        view: &'static str,
        theme: &'static str,
        packages: usize,
        relationships: usize,
    }
    print_json(
        &ViewOutput {
            ok: true,
            output: out.display().to_string(),
            bytes: html.len(),
            title,
            view: view.runtime_id(),
            theme: theme.as_str(),
            packages: snapshot.elements.len(),
            relationships: snapshot.relationships.len(),
        },
        pretty,
    );
    ExitCode::SUCCESS
}

fn resolve_builtin_model(model_name: &str) -> Result<sysml_ir::Model, String> {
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
fn builtin_verification(model_name: &str) -> Result<sysml_ir::VerificationReport, String> {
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

fn cmd_safety_report(
    model_name: &str,
    files: &[PathBuf],
    format: SafetyFormat,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model) = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        let label = if files.len() == 1 {
            files[0].display().to_string()
        } else {
            format!("{} files", files.len())
        };
        (label, lifted.model)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        (model_name.to_string(), model)
    };

    let report = build_safety_report(label, &model);
    let rendered = match format {
        SafetyFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&report)
            } else {
                serde_json::to_string(&report)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize safety report: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        SafetyFormat::Markdown => render_safety_report_markdown(&report),
    };

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    ExitCode::SUCCESS
}

/// Load a model from `--files` (lifted, sysml-std appended when referenced) or a built-in name.
fn load_model(model_name: &str, files: &[PathBuf]) -> Result<(String, sysml_ir::Model), ExitCode> {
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

fn cmd_tbd(
    model_name: &str,
    files: &[PathBuf],
    format: LintFormat,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model) = match load_model(model_name, files) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ledger = sysml_emit::tbd_ledger_report(label, &model);
    let rendered = match format {
        LintFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&ledger)
            } else {
                serde_json::to_string(&ledger)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize TBD ledger: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        LintFormat::Markdown => sysml_emit::render_tbd_markdown(&ledger),
    };
    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    ExitCode::SUCCESS
}

/// `rsysdsl tbd --baseline <file> --check | --write-baseline`.
fn cmd_tbd_baseline(
    model_name: &str,
    files: &[PathBuf],
    baseline_path: &std::path::Path,
    write: bool,
    pretty: bool,
) -> ExitCode {
    let (label, model) = match load_model(model_name, files) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let current = sysml_emit::tbd_ledger_report(label, &model);
    if write {
        let text = match serde_json::to_string_pretty(&current) {
            Ok(t) => format!("{t}\n"),
            Err(e) => {
                eprintln!("error: failed to serialize TBD baseline: {e}");
                return ExitCode::from(2);
            }
        };
        if let Err(e) = fs::write(baseline_path, text) {
            eprintln!("error: failed to write '{}': {e}", baseline_path.display());
            return ExitCode::from(2);
        }
        eprintln!(
            "wrote TBD baseline {} ({} TBD(s))",
            baseline_path.display(),
            current.tbd_count
        );
        print_json(&current, pretty);
        return ExitCode::SUCCESS;
    }
    let baseline: sysml_emit::TbdLedger = match fs::read_to_string(baseline_path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
    {
        Ok(b) => b,
        Err(e) => {
            eprintln!(
                "error: cannot read TBD baseline '{}': {e} (create it with `rsysdsl tbd --files ... --baseline {} --write-baseline`)",
                baseline_path.display(),
                baseline_path.display()
            );
            return ExitCode::from(2);
        }
    };
    let ratchet = sysml_emit::check_tbd_ratchet(&baseline, &current);
    print_json(&ratchet, pretty);
    if ratchet.ok {
        if !ratchet.resolved_entries.is_empty() {
            eprintln!(
                "note: {} baseline TBD(s) resolved; lower the baseline with --write-baseline to lock that in",
                ratchet.resolved_entries.len()
            );
        }
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "error: TBD count rose above the baseline ({}); new TBDs:",
            ratchet.rose.join(", ")
        );
        for e in &ratchet.new_entries {
            eprintln!(
                "  + {} [{}, resolve by {}]: {}",
                e.element,
                e.kind.as_str(),
                e.resolve_by.as_str(),
                e.reason
            );
        }
        eprintln!(
            "help: resolve them, or raise the baseline deliberately in the same commit: rsysdsl tbd --files ... --baseline {} --write-baseline",
            baseline_path.display()
        );
        ExitCode::from(1)
    }
}

fn cmd_lint(
    model_name: &str,
    files: &[PathBuf],
    format: LintFormat,
    strict: bool,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model) = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        let label = if files.len() == 1 {
            files[0].display().to_string()
        } else {
            format!("{} files", files.len())
        };
        (label, lifted.model)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        (model_name.to_string(), model)
    };

    let report = lint_model(label, &model);
    let rendered = match format {
        LintFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&report)
            } else {
                serde_json::to_string(&report)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize lint report: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        LintFormat::Markdown => render_lint_markdown(&report),
    };

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    if report.summary.error_count > 0 {
        eprintln!(
            "error: lint found {} rule violation(s) (E003/E004) and {} warning(s)",
            report.summary.error_count, report.summary.warning_count
        );
        ExitCode::from(1)
    } else if strict && !report.clean {
        eprintln!(
            "error: lint failed in strict mode with {} warning(s)",
            report.summary.warning_count
        );
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_review(
    model_name: &str,
    files: &[PathBuf],
    format: LintFormat,
    load_stdlib: bool,
    lib: Option<PathBuf>,
    strict: bool,
    maturity: Option<sysml_ir::TbdPhase>,
    ignore: &[String],
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model, raw_units) = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        let label = if files.len() == 1 {
            files[0].display().to_string()
        } else {
            format!("{} files", files.len())
        };
        (label, lifted.model, Some(units))
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        (model_name.to_string(), model, None)
    };

    let opts = ReviewOptions {
        stdlib_path: lib,
        load_stdlib,
        strict,
        maturity,
        ignore_codes: ignore.iter().cloned().collect(),
    };
    let report = match &raw_units {
        Some(units) => review_units(label, units, &model, &opts),
        None => review_model(label, &model, &opts),
    };
    let rendered = match format {
        LintFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&report)
            } else {
                serde_json::to_string(&report)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize review report: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        LintFormat::Markdown => render_review_markdown(&report),
    };

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    if !report.ok {
        eprintln!(
            "error: review verdict is {} ({} error(s), {} warning(s))",
            report.summary.verdict.label(),
            report.summary.errors,
            report.summary.warnings
        );
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn cmd_emit(
    model_name: &str,
    output: Option<PathBuf>,
    raw: bool,
    pretty: bool,
    product: Option<&str>,
    as_variation: bool,
    split: Option<PathBuf>,
) -> ExitCode {
    let model = match resolve_builtin_model(model_name)
        .and_then(|m| sysml_emit::emit_cli::product_line_view(&m, product, as_variation))
    {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    if let Some(dir) = &split {
        return match sysml_emit::emit_cli::write_split(dir, &model) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(2)
            }
        };
    }
    let sysml = emit_model(&model);
    let validation = validate_sysml_units(&[(format!("{model_name}.sysml"), sysml.clone())]);

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &sysml) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }

    if raw {
        print!("{sysml}");
    } else {
        #[derive(Serialize)]
        struct EmitOutput {
            model: String,
            packages: usize,
            bytes: usize,
            output_path: Option<String>,
            validation_ok: bool,
            validation_errors: usize,
            sysml: String,
        }
        print_json(
            &EmitOutput {
                model: model_name.to_string(),
                packages: model.packages.len(),
                bytes: sysml.len(),
                output_path: output.map(|p| p.display().to_string()),
                validation_ok: validation.valid,
                validation_errors: validation.error_count,
                sysml,
            },
            pretty,
        );
    }

    if validation.valid {
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "error: emitted SysML v2 failed validation with {} error(s)",
            validation.error_count
        );
        ExitCode::from(1)
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_audit(
    model_name: &str,
    files: &[PathBuf],
    with_verify: bool,
    stdlib: bool,
    lib: Option<PathBuf>,
    strict: bool,
    maturity: sysml_ir::TbdPhase,
    pretty: bool,
) -> ExitCode {
    let lib_dir = match resolve_lib_dir(stdlib, lib) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let mut report = if !files.is_empty() {
        if with_verify {
            eprintln!(
                "error: `--verify` is only supported for executable built-in models, not `--files`"
            );
            return ExitCode::from(2);
        }
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        audit_units_with_lib(&units, &lifted.model, None, lib_dir.as_deref(), strict)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let verification = if with_verify {
            match builtin_verification(model_name) {
                Ok(v) => Some(v),
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            }
        } else {
            None
        };
        audit_model_with_lib(
            model_name,
            &model,
            verification.as_ref(),
            lib_dir.as_deref(),
            strict,
        )
    };
    sysml_emit::apply_maturity(&mut report, maturity, strict);
    let v = &report.verification;
    eprintln!(
        "audit: {} open TBDs; requirements: {} pass, {} fail, {} unknown, {} error",
        v.open_tbds,
        v.requirements.pass,
        v.requirements.fail,
        v.requirements.unknown,
        v.requirements.error
    );
    print_json(&report, pretty);
    if report.ok {
        ExitCode::SUCCESS
    } else {
        if !report.overdue_tbds.is_empty() && strict {
            eprintln!(
                "error: {} TBD(s) due by maturity `{}` are still open (see `overdue_tbds`)",
                report.overdue_tbds.len(),
                report.maturity.as_str()
            );
        }
        eprintln!(
            "error: audit failed with {} finding(s)",
            report.findings.len()
        );
        ExitCode::from(1)
    }
}

fn cmd_trace_matrix(
    model_name: &str,
    files: &[PathBuf],
    format: TraceFormat,
    with_verify: bool,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model, verification) = if !files.is_empty() {
        if with_verify {
            eprintln!(
                "error: `--verify` is only supported for executable built-in models, not `--files`"
            );
            return ExitCode::from(2);
        }
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        let label = if files.len() == 1 {
            files[0].display().to_string()
        } else {
            format!("{} files", files.len())
        };
        (label, lifted.model, None)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let verification = if with_verify {
            match builtin_verification(model_name) {
                Ok(v) => Some(v),
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            }
        } else {
            None
        };
        (model_name.to_string(), model, verification)
    };

    let matrix = build_trace_matrix(label, &model, verification.as_ref());
    let rendered = match format {
        TraceFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&matrix)
            } else {
                serde_json::to_string(&matrix)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize trace matrix: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        TraceFormat::Markdown => render_trace_matrix_markdown(&matrix),
        TraceFormat::Csv => render_trace_matrix_csv(&matrix),
    };

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    ExitCode::SUCCESS
}

/// `attribute_def 1, flow 2`: the count of each kind of construct the Rust DSL drops.
fn rust_dropped_summary(dropped: &[RustDropped]) -> String {
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    for d in dropped {
        *by_kind.entry(d.kind.as_str()).or_default() += 1;
    }
    by_kind
        .iter()
        .map(|(kind, n)| format!("{kind} {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn cmd_lift(files: &[PathBuf], output: Option<PathBuf>, emit_main: bool, pretty: bool) -> ExitCode {
    let units = match read_units(files) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let mut report = lift_sysml_units(&units);
    if !report.parse_errors.is_empty() {
        for err in &report.parse_errors {
            eprintln!("parse error: {err}");
        }
        return ExitCode::from(2);
    }

    let (rust_src, rust_dropped) = generate_rust_dsl_with_drops(
        &report.model,
        &CodegenOptions {
            emit_model_fn: true,
            emit_main_emitter: emit_main,
        },
    );
    report.stats.rust_dropped_count = rust_dropped.len();

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rust_src) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }

    if !report.unsupported.is_empty() {
        eprintln!(
            "info: lifted {} package(s) with {} explicitly logged unsupported construct(s)",
            report.stats.packages,
            report.unsupported.len()
        );
    }
    if !rust_dropped.is_empty() {
        eprintln!(
            "warning: lossy lift: the Rust DSL drops {} construct(s) ({}); see rust_dropped",
            rust_dropped.len(),
            rust_dropped_summary(&rust_dropped)
        );
    }

    #[derive(Serialize)]
    struct LiftOutput {
        ok: bool,
        output_path: Option<String>,
        stats: sysml_lift::LiftStats,
        unsupported: Vec<sysml_lift::UnsupportedConstruct>,
        rust_dropped: Vec<RustDropped>,
        rust_bytes: usize,
        rust_source: String,
    }
    print_json(
        &LiftOutput {
            ok: true,
            output_path: output.map(|p| p.display().to_string()),
            stats: report.stats,
            unsupported: report.unsupported,
            rust_dropped,
            rust_bytes: rust_src.len(),
            rust_source: rust_src,
        },
        pretty,
    );
    ExitCode::SUCCESS
}

fn cmd_roundtrip_check(
    files: &[PathBuf],
    reemitted_out: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let units = match read_units(files) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let lifted = lift_sysml_units(&units);
    if !lifted.parse_errors.is_empty() {
        for err in &lifted.parse_errors {
            eprintln!("parse error: {err}");
        }
        return ExitCode::from(2);
    }

    let reemitted = emit_model(&lifted.model);
    if let Some(path) = &reemitted_out {
        if let Err(e) = fs::write(path, &reemitted) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }

    let validation = validate_sysml_units(&[("reemitted.sysml".to_string(), reemitted.clone())]);
    let diff = compare_sysml_roundtrip(&units, &[("reemitted.sysml".to_string(), reemitted)]);

    let ok = validation.valid && diff.fidelity_ok;
    #[derive(Serialize)]
    struct RoundtripOutput {
        ok: bool,
        validation_ok: bool,
        validation_errors: usize,
        roundtrip: sysml_lift::RoundTripDiff,
        unsupported_logged: usize,
    }
    print_json(
        &RoundtripOutput {
            ok,
            validation_ok: validation.valid,
            validation_errors: validation.error_count,
            roundtrip: diff,
            unsupported_logged: lifted.unsupported.len(),
        },
        pretty,
    );

    if ok {
        ExitCode::SUCCESS
    } else {
        eprintln!("error: roundtrip-check detected validation or semantic fidelity mismatch");
        ExitCode::from(1)
    }
}

/// Every scenario `rsysdsl verify` can run: the showcase registry.
fn verify_registry() -> sysml_sim::Registry {
    showcase::registry()
}

/// `--scenario all` output: `{"ok": .., "<key>": report, ...}` in registration order.
struct AllVerifyOutput {
    ok: bool,
    reports: Vec<(&'static str, sysml_ir::VerificationReport)>,
}

impl Serialize for AllVerifyOutput {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.reports.len() + 1))?;
        map.serialize_entry("ok", &self.ok)?;
        for (key, report) in &self.reports {
            map.serialize_entry(key, report)?;
        }
        map.end()
    }
}

fn cmd_sim_view(model: Option<&str>, all: bool, out: Option<PathBuf>, pretty: bool) -> ExitCode {
    let dir = out.unwrap_or_else(|| PathBuf::from("target/sim-live"));
    let showcase = showcase::models();
    let selected: Vec<&showcase::ShowcaseModel> = if all {
        showcase.iter().collect()
    } else {
        let name = model.unwrap_or_default();
        match showcase.iter().find(|m| m.name == name) {
            Some(m) => vec![m],
            None => {
                let names: Vec<_> = showcase.iter().map(|m| m.name).collect();
                eprintln!(
                    "no showcase simulation for model `{name}` (available: {})",
                    names.join(", ")
                );
                return ExitCode::from(2);
            }
        }
    };
    let mut pages = Vec::new();
    for m in selected {
        let ir = (m.ir)();
        let scenarios: Vec<_> = (m.scenarios)();
        match sysml_sim::live::write_page(m.name, m.title, scenarios, &ir, &dir) {
            Ok(path) => pages.push((path, m.title)),
            Err(e) => {
                eprintln!("sim-view: {}: {e}", m.name);
                return ExitCode::from(2);
            }
        }
    }
    let index = if all {
        let rows: Vec<(String, String)> = pages
            .iter()
            .map(|(p, t)| {
                (
                    p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    t.to_string(),
                )
            })
            .collect();
        match sysml_sim::live::write_index(&rows, &dir) {
            Ok(path) => Some(path),
            Err(e) => {
                eprintln!("sim-view: index: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };
    let outputs: Vec<String> = pages
        .iter()
        .map(|(p, _)| p.display().to_string())
        .chain(index.map(|p| p.display().to_string()))
        .collect();
    print_json(
        &serde_json::json!({ "ok": true, "output": outputs }),
        pretty,
    );
    ExitCode::SUCCESS
}

fn cmd_verify(
    scenario: Option<&str>,
    reqs: &[String],
    list: bool,
    trace: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let registry = verify_registry();
    if list {
        print_json(&registry.iter().collect::<Vec<_>>(), pretty);
        return ExitCode::SUCCESS;
    }

    if !reqs.is_empty() {
        #[derive(serde::Serialize)]
        struct ReqScenarioVerdict {
            scenario: &'static str,
            model: &'static str,
            expect_pass: bool,
            meets_expectation: bool,
            verdict: sysml_ir::VerificationVerdict,
        }

        #[derive(serde::Serialize)]
        struct ReqVerifyOutput {
            requested: Vec<String>,
            ok: bool,
            matched_scenarios: usize,
            missing_requirements: Vec<String>,
            verdicts: Vec<ReqScenarioVerdict>,
        }

        let candidates: Vec<&sysml_sim::RegisteredScenario> = match scenario {
            None | Some("all") => registry.iter().collect(),
            Some(name) => match registry.find(name) {
                Some(s) => vec![s],
                None => {
                    let names: Vec<_> = registry.iter().map(|s| s.name).collect();
                    eprintln!(
                        "error: unknown scenario '{name}' (available: all, {}; see `rsysdsl verify --list`)",
                        names.join(", ")
                    );
                    return ExitCode::from(2);
                }
            },
        };

        let outcomes: Vec<_> = candidates.iter().map(|s| (*s, (s.run)())).collect();
        let mut matched_flags = vec![false; reqs.len()];
        let mut matched_runs: Vec<&sysml_sim::RunResult> = Vec::new();
        let mut verdicts: Vec<ReqScenarioVerdict> = Vec::new();

        for (s, outcome) in &outcomes {
            let mut scenario_matched = false;
            for v in &outcome.report.verdicts {
                let mut hit = false;
                for (i, q) in reqs.iter().enumerate() {
                    if v.req_id.eq_ignore_ascii_case(q) || v.req_name.eq_ignore_ascii_case(q) {
                        matched_flags[i] = true;
                        hit = true;
                    }
                }
                if hit {
                    scenario_matched = true;
                    let meets_expectation = if s.expect_pass {
                        v.status == sysml_ir::VerificationStatus::Pass
                    } else {
                        s.meets_expectation(outcome)
                    };
                    verdicts.push(ReqScenarioVerdict {
                        scenario: s.name,
                        model: s.model,
                        expect_pass: s.expect_pass,
                        meets_expectation,
                        verdict: v.clone(),
                    });
                }
            }
            if scenario_matched {
                matched_runs.push(&outcome.run);
            }
        }

        if let Some(path) = trace {
            let text = if matched_runs.len() == 1 {
                serde_json::to_string(matched_runs[0])
            } else {
                serde_json::to_string(&matched_runs)
            }
            .expect("run results serialize");
            if let Err(e) = fs::write(&path, text) {
                eprintln!("error: cannot write trace to {}: {e}", path.display());
                return ExitCode::from(2);
            }
        }

        let missing_requirements: Vec<String> = reqs
            .iter()
            .zip(matched_flags.iter())
            .filter_map(|(q, &matched)| if !matched { Some(q.clone()) } else { None })
            .collect();
        let ok = missing_requirements.is_empty()
            && !verdicts.is_empty()
            && verdicts.iter().all(|v| v.meets_expectation);
        let out = ReqVerifyOutput {
            requested: reqs.to_vec(),
            ok,
            matched_scenarios: matched_runs.len(),
            missing_requirements,
            verdicts,
        };
        print_json(&out, pretty);
        return if ok {
            ExitCode::SUCCESS
        } else {
            eprintln!("error: requirement verification failed or missing requirement(s)");
            ExitCode::from(1)
        };
    }

    let scenario = scenario.unwrap_or("nominal");
    let selected: Vec<&sysml_sim::RegisteredScenario> = if scenario == "all" {
        registry.iter().collect()
    } else {
        match registry.find(scenario) {
            Some(s) => vec![s],
            None => {
                let names: Vec<_> = registry.iter().map(|s| s.name).collect();
                eprintln!(
                    "error: unknown scenario '{scenario}' (available: all, {}; see `rsysdsl verify --list`)",
                    names.join(", ")
                );
                return ExitCode::from(2);
            }
        }
    };

    let outcomes: Vec<_> = selected.iter().map(|s| (s, (s.run)())).collect();

    if let Some(path) = trace {
        let runs: Vec<&sysml_sim::RunResult> = outcomes.iter().map(|(_, o)| &o.run).collect();
        let text = if runs.len() == 1 {
            serde_json::to_string(runs[0])
        } else {
            serde_json::to_string(&runs)
        }
        .expect("run results serialize");
        if let Err(e) = fs::write(&path, text) {
            eprintln!("error: cannot write trace to {}: {e}", path.display());
            return ExitCode::from(2);
        }
    }

    if scenario == "all" {
        let ok = outcomes.iter().all(|(s, o)| s.meets_expectation(o));
        let reports = outcomes
            .into_iter()
            .map(|(s, o)| (s.key, o.report))
            .collect();
        print_json(&AllVerifyOutput { ok, reports }, pretty);
        return if ok {
            ExitCode::SUCCESS
        } else {
            eprintln!("error: verification suite expectation mismatch");
            ExitCode::from(1)
        };
    }

    let (entry, outcome) = &outcomes[0];
    let report = &outcome.report;
    print_json(report, pretty);
    if report.all_passed {
        ExitCode::SUCCESS
    } else if !entry.expect_pass {
        eprintln!(
            "info: fault-injection scenario triggered {} expected requirement failure(s)",
            report.failed
        );
        ExitCode::from(1)
    } else {
        eprintln!(
            "error: {} requirement(s) failed verification",
            report.failed
        );
        ExitCode::from(1)
    }
}

/// Every discrete BFS/DFID check `rsysdsl model-check` can run. Runner crates register here.
fn bfs_registry() -> sysml_sim::bfs::BfsRegistry {
    let mut reg = sysml_sim::bfs::BfsRegistry::new();
    reg.extend(microwave_sim::bfs_checks());
    reg.extend(ptp_switch_sim::bfs_checks());
    reg
}

#[allow(clippy::too_many_arguments)]
fn cmd_model_check(
    check_name: &str,
    list: bool,
    files: &[PathBuf],
    continue_past_violations: bool,
    dfid: Option<usize>,
    threads: Option<usize>,
    slots: Option<usize>,
    pretty: bool,
) -> ExitCode {
    if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        let reports = sysml_sim::bfs::check_ir_state_machines(&lifted.model);
        let ok = reports.iter().all(|r| r.unreachable_states.is_empty());
        let out = serde_json::json!({
            "ok": ok,
            "mode": "ir_state_machines",
            "state_machines": reports,
        });
        print_json(&out, pretty);
        return if ok {
            ExitCode::SUCCESS
        } else {
            eprintln!("error: one or more state machines have unreachable states");
            ExitCode::from(1)
        };
    }

    let registry = bfs_registry();
    if list {
        print_json(&registry.iter().collect::<Vec<_>>(), pretty);
        return ExitCode::SUCCESS;
    }

    let mut cfg = sysml_sim::bfs::BfsConfig::default();
    cfg.continue_past_violations = continue_past_violations;
    if let Some(t) = threads {
        cfg.threads = t.max(1);
    }
    if let Some(s) = slots {
        cfg.slots = s;
    } else {
        cfg.slots = 1 << 16;
    }

    let selected: Vec<&sysml_sim::bfs::RegisteredBfsCheck> = if check_name == "all" {
        registry.iter().collect()
    } else {
        match registry.find(check_name) {
            Some(c) => vec![c],
            None => {
                let names: Vec<_> = registry.iter().map(|c| c.name).collect();
                eprintln!(
                    "error: unknown model-check '{check_name}' (available: all, {}; see `rsysdsl model-check --list`)",
                    names.join(", ")
                );
                return ExitCode::from(2);
            }
        }
    };

    let outcomes: Vec<_> = selected
        .iter()
        .map(|c| (c, (c.run)(cfg.clone(), dfid)))
        .collect();

    if check_name == "all" {
        let ok = outcomes.iter().all(|(c, r)| c.meets_expectation(r));
        let mut map = serde_json::Map::new();
        map.insert("ok".into(), serde_json::json!(ok));
        for (c, r) in outcomes {
            map.insert(
                c.name.into(),
                serde_json::to_value(r).expect("BfsReport serializes"),
            );
        }
        print_json(&serde_json::Value::Object(map), pretty);
        return if ok {
            ExitCode::SUCCESS
        } else {
            eprintln!("error: model-check suite expectation mismatch");
            ExitCode::from(1)
        };
    }

    let (entry, report) = &outcomes[0];
    print_json(report, pretty);
    if report.status == sysml_sim::bfs::BfsStatus::Ok {
        ExitCode::SUCCESS
    } else if entry.expect_status == sysml_sim::bfs::BfsStatus::Violations
        && report.status == sysml_sim::bfs::BfsStatus::Violations
    {
        eprintln!(
            "info: fault-injection model-check found {} expected violation class(es)",
            report.violations.len()
        );
        ExitCode::from(1)
    } else {
        eprintln!(
            "error: model-check '{}' finished with status {:?}",
            entry.name, report.status
        );
        ExitCode::from(1)
    }
}

fn cmd_validate(
    files: &[PathBuf],
    stdlib: bool,
    lib: Option<PathBuf>,
    strict: bool,
    pretty: bool,
) -> ExitCode {
    let units = match read_units_with_std(files) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let lib_dir = match resolve_lib_dir(stdlib, lib) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let report = validate_sysml_units_with_lib(&units, lib_dir.as_deref());
    print_json(&report, pretty);
    let ok = report.valid && (!strict || report.warning_count == 0);
    if ok {
        ExitCode::SUCCESS
    } else if !report.valid {
        eprintln!(
            "error: validation failed with {} error(s)",
            report.error_count
        );
        ExitCode::from(1)
    } else {
        eprintln!(
            "error: strict validation failed with {} warning(s)",
            report.warning_count
        );
        ExitCode::from(1)
    }
}

fn cmd_new(
    name: &str,
    dir: Option<PathBuf>,
    in_repo_example: bool,
    split: bool,
    product_line: bool,
    pretty: bool,
) -> ExitCode {
    match scaffold::scaffold_with(name, dir, in_repo_example, split, product_line) {
        Ok(report) => {
            eprintln!("created {} at {}", report.package, report.dir);
            print_json(&report, pretty);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn cmd_check(dir: &Path, no_lint: bool, format: LintFormat, pretty: bool) -> ExitCode {
    match check::run_check(dir, no_lint) {
        Ok(report) => {
            if trace_log::enabled(2) {
                let mut fields = serde_json::Map::new();
                fields.insert("crate_dir".into(), serde_json::json!(report.crate_dir));
                fields.insert("ok".into(), serde_json::json!(report.ok));
                fields.insert(
                    "stage_reached".into(),
                    serde_json::json!(report.stage_reached),
                );
                fields.insert(
                    "diagnostic_count".into(),
                    serde_json::json!(report.diagnostics.len()),
                );
                if let Ok(diags) = serde_json::to_value(&report.diagnostics) {
                    fields.insert("diagnostics".into(), diags);
                }
                trace_log::emit("check.result", 2, fields);
            }
            match format {
                LintFormat::Markdown => {
                    let md = check::render_check_markdown(&report);
                    trace_log::emit_output("markdown", &md);
                    print!("{md}");
                }
                LintFormat::Json => print_json(&report, pretty),
            }
            if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => {
            if trace_log::enabled(1) {
                let mut fields = serde_json::Map::new();
                fields.insert(
                    "crate_dir".into(),
                    serde_json::json!(dir.display().to_string()),
                );
                fields.insert("error".into(), serde_json::json!(e));
                trace_log::emit("check.error", 1, fields);
            }
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn cmd_blast_radius(
    req: &str,
    files: &[PathBuf],
    model: Option<BuiltinModel>,
    format: &str,
    strict: bool,
    pretty: bool,
) -> ExitCode {
    let is_markdown = match format.to_ascii_lowercase().as_str() {
        "json" => false,
        "markdown" | "md" => true,
        other => {
            eprintln!("error: unknown format '{other}' (expected 'json' or 'markdown')");
            return ExitCode::from(2);
        }
    };
    let model_name = model.map(|m| m.as_str()).unwrap_or("apollo11-model");
    let (label, ir_model) = match load_model(model_name, files) {
        Ok(v) => v,
        Err(code) => return code,
    };

    let report = compute_blast_radius(label, &ir_model, req);
    if is_markdown {
        let md = render_blast_radius_markdown(&report);
        trace_log::emit_output("markdown", &md);
        print!("{md}");
    } else {
        print_json(&report, pretty);
    }

    if !report.found {
        eprintln!(
            "error: requirement '{}' not found in model '{}'",
            req, report.model
        );
        ExitCode::from(2)
    } else if strict && !report.design_coupled {
        eprintln!(
            "error: requirement '{}' has zero design/test coupling (paper satisfy)",
            req
        );
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn cmd_note(intent: &str, phase: Option<&str>, model: Option<&str>, pretty: bool) -> ExitCode {
    let path = trace_log::emit_agent_note(intent, phase, model);
    #[derive(Serialize)]
    struct NoteOut<'a> {
        ok: bool,
        intent: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        phase: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<&'a str>,
        log_path: String,
    }
    print_json(
        &NoteOut {
            ok: true,
            intent,
            phase,
            model,
            log_path: path.display().to_string(),
        },
        pretty,
    );
    ExitCode::SUCCESS
}
