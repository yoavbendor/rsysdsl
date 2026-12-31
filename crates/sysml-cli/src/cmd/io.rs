//! Write, read and draw models: `new`, `check`, `emit`, `lift`, `view`.

use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sysml_analyze::{product_line, validate_sysml_units};
use sysml_emit::emit_model;
use sysml_lift::{
    compare_sysml_roundtrip, generate_rust_dsl_with_drops, lift_sysml_units, CodegenOptions,
    RustDropped,
};
use sysml_view::{
    build_viewer_snapshot, render_standalone_html, ViewerOptions, ViewerTheme, ViewerView,
};

use super::{report_unclassified, CliAspect, CliViewerTheme, CliViewerView};
use crate::output::{exit, print_json, show, write_file, Format, Outcome};
use crate::source::{read_as_sysml, Source};
use crate::tool::Tool;
use crate::{check, scaffold, trace_log};

/// The viewer draws the packages of the files it was given, not the library packages that
/// `read_units_with_std` added only so that their names resolve.
fn drop_added_library_packages(model: &mut sysml_ir::Model, units: &[(String, String)]) {
    let declared_by_user = |name: &str| {
        units
            .iter()
            .any(|(path, text)| !path.starts_with('<') && text.contains(&format!("package {name}")))
    };
    model
        .packages
        .retain(|p| !p.name.starts_with("SysmlStd") || declared_by_user(&p.name));
}

/// Where the page of a model goes if the user does not say: next to its first file.
fn page_beside(files: &[PathBuf], label: &str, extension: &str) -> PathBuf {
    match files.first() {
        Some(file) => file.with_extension(extension),
        None => PathBuf::from(format!("{label}.{extension}")),
    }
}

#[derive(clap::Args)]
pub(crate) struct ViewArgs {
    #[command(flatten)]
    source: Source,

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
}

pub(crate) fn cmd_view(a: ViewArgs, tool: &Tool) -> Outcome {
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
    if a.product_line || a.product.is_some() {
        return view_product_line(a, tool);
    }
    let files = a.source.files();
    let mut loaded = a.source.load(tool)?;
    if let Some(units) = &loaded.units {
        drop_added_library_packages(&mut loaded.model, units);
    }
    let mut model = loaded.model;
    if let Some(aspect) = a.aspect {
        let (sliced, unclassified) = sysml_analyze::slice_model_report(&model, aspect.into());
        report_unclassified(&unclassified);
        model.packages = sliced.packages;
    }
    let (view, theme) = (ViewerView::from(a.view), ViewerTheme::from(a.theme));
    let snapshot = build_viewer_snapshot(&model, view);
    if a.json_snapshot {
        print_json(&snapshot, tool.pretty);
        return Ok(ExitCode::SUCCESS);
    }
    let read = |p: &PathBuf| {
        fs::read_to_string(p).map_err(|e| format!("failed to read trace '{}': {e}", p.display()))
    };
    let title = a.title.unwrap_or_else(|| title_of(&files, &loaded.label));
    let options = ViewerOptions {
        title: title.clone(),
        initial_view: view,
        theme,
        trace_json: a.trace.as_ref().map(read).transpose()?,
    };
    let html = render_standalone_html(&model, &options);
    if a.serve {
        if let Some(out) = &a.output {
            write_file(out, &html)?;
        }
        return serve(&html, a.port);
    }
    let out = (a.output).unwrap_or_else(|| page_beside(&files, &loaded.label, "html"));
    write_file(&out, &html)?;
    let output = ViewOutput {
        ok: true,
        output: out.display().to_string(),
        bytes: html.len(),
        title,
        view: view.runtime_id(),
        theme: theme.as_str(),
        packages: snapshot.elements.len(),
        relationships: snapshot.relationships.len(),
    };
    print_json(&output, tool.pretty);
    Ok(ExitCode::SUCCESS)
}

/// `car.sysml`, `car (+2 files)`, or the name of the example.
fn title_of(files: &[PathBuf], label: &str) -> String {
    let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into();
    match files {
        [] => label.to_string(),
        [file] => text(file.file_name()),
        [first, others @ ..] => {
            let stem: String = text(first.file_stem());
            format!("{stem} (+{} files)", others.len())
        }
    }
}

/// The page on a local port, until the user stops it.
fn serve(html: &str, port: u16) -> Outcome {
    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)
        .map_err(|e| format!("failed to bind HTTP server on {addr}: {e}"))?;
    let addr = listener.local_addr().map_or(addr, |a| a.to_string());
    eprintln!("Serving SysML v2 viewer at http://{addr}/ (Ctrl+C to stop)");
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => answer(stream, html),
            Err(e) => eprintln!("warning: accept error: {e}"),
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Whatever is asked: the page. A browser that has gone away is no error.
fn answer(mut stream: TcpStream, html: &str) {
    let request = BufReader::new(&stream).lines();
    request
        .map_while(Result::ok)
        .take_while(|line| !line.trim().is_empty())
        .for_each(drop);
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        html.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(html.as_bytes());
    let _ = stream.flush();
}

/// `view --product-line [--product P]`: the products and what each of them uses.
fn view_product_line(a: ViewArgs, tool: &Tool) -> Outcome {
    let loaded = a.source.load(tool)?;
    let matrix = product_line::product_matrix(&loaded.model);
    if matrix.products.is_empty() {
        return Err(
            "no products: `view --product-line` needs a model with #[sysml::product] parts".into(),
        );
    }
    if let Some(p) = a.product.as_ref().filter(|p| !matrix.products.contains(p)) {
        let products = matrix.products.join(", ");
        return Err(format!("unknown product `{p}`; products: {products}"));
    }
    let page = page_beside(&a.source.files(), &loaded.label, "product-line.html");
    let name = page.file_name().unwrap_or_default().to_string_lossy();
    let name = name.trim_end_matches(".product-line.html");
    let title = a.title.unwrap_or_else(|| format!("{name}: product line"));
    let product = a.product.as_deref();
    let html = sysml_view::product_line_view::product_line_html(&matrix, &title, product);
    let html = loaded.model.watermarked(html);
    let out = a.output.unwrap_or(page);
    write_file(&out, &html)?;
    println!("{}", out.display());
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct EmitArgs {
    #[command(flatten)]
    source: Source,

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
}

pub(crate) fn cmd_emit(a: EmitArgs, tool: &Tool) -> Outcome {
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
    let loaded = a.source.load(tool)?;
    let (product, label) = (a.product.as_deref(), loaded.label);
    let model = sysml_emit::emit_cli::product_line_view(&loaded.model, product, a.as_variation)?;
    if let Some(dir) = &a.split {
        sysml_emit::emit_cli::write_split(dir, &model)?;
        return Ok(ExitCode::SUCCESS);
    }
    let sysml = emit_model(&model);
    let validation = validate_sysml_units(&[(format!("{label}.sysml"), sysml.clone())]);
    if let Some(path) = &a.output {
        write_file(path, &sysml)?;
    }
    if a.raw {
        print!("{sysml}");
    } else {
        let output = EmitOutput {
            model: label,
            packages: model.packages.len(),
            bytes: sysml.len(),
            output_path: a.output.map(|p| p.display().to_string()),
            validation_ok: validation.valid,
            validation_errors: validation.error_count,
            sysml,
        };
        print_json(&output, tool.pretty);
    }
    if !validation.valid {
        let errors = validation.error_count;
        eprintln!("error: emitted SysML v2 failed validation with {errors} error(s)");
    }
    Ok(exit(validation.valid))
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

#[derive(clap::Args)]
pub(crate) struct LiftArgs {
    /// Input `.sysml` file paths.
    #[arg(required = true)]
    files: Vec<PathBuf>,

    /// Write generated `.rs` source to a file path.
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Include a `main()` that re-emits `.sysml` to stdout.
    #[arg(long)]
    emit_main: bool,
}

pub(crate) fn cmd_lift(a: LiftArgs, tool: &Tool) -> Outcome {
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
    let mut report = lift_sysml_units(&read_as_sysml(&a.files)?);
    if !report.parse_errors.is_empty() {
        return Err(report.parse_errors.join("\nerror: "));
    }
    let options = CodegenOptions {
        emit_model_fn: true,
        emit_main_emitter: a.emit_main,
    };
    let (rust_src, rust_dropped) = generate_rust_dsl_with_drops(&report.model, &options);
    report.stats.rust_dropped_count = rust_dropped.len();
    if let Some(path) = &a.output {
        write_file(path, &rust_src)?;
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
    let output = LiftOutput {
        ok: true,
        output_path: a.output.map(|p| p.display().to_string()),
        stats: report.stats,
        unsupported: report.unsupported,
        rust_dropped,
        rust_bytes: rust_src.len(),
        rust_source: rust_src,
    };
    print_json(&output, tool.pretty);
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct RoundtripCheckArgs {
    /// Input `.sysml` file paths.
    #[arg(required = true)]
    files: Vec<PathBuf>,

    /// Optional path to write the re-emitted `.sysml` output.
    #[arg(long)]
    reemitted_out: Option<PathBuf>,
}

pub(crate) fn cmd_roundtrip_check(a: RoundtripCheckArgs, tool: &Tool) -> Outcome {
    #[derive(Serialize)]
    struct RoundtripOutput {
        ok: bool,
        validation_ok: bool,
        validation_errors: usize,
        roundtrip: sysml_lift::RoundTripDiff,
        unsupported_logged: usize,
    }
    let units = read_as_sysml(&a.files)?;
    let lifted = lift_sysml_units(&units);
    if !lifted.parse_errors.is_empty() {
        return Err(lifted.parse_errors.join("\nerror: "));
    }
    let reemitted = emit_model(&lifted.model);
    if let Some(path) = &a.reemitted_out {
        write_file(path, &reemitted)?;
    }
    let reemitted = [("reemitted.sysml".to_string(), reemitted)];
    let validation = validate_sysml_units(&reemitted);
    let diff = compare_sysml_roundtrip(&units, &reemitted);
    let ok = validation.valid && diff.fidelity_ok;
    let output = RoundtripOutput {
        ok,
        validation_ok: validation.valid,
        validation_errors: validation.error_count,
        roundtrip: diff,
        unsupported_logged: lifted.unsupported.len(),
    };
    print_json(&output, tool.pretty);
    if !ok {
        eprintln!("error: roundtrip-check detected validation or semantic fidelity mismatch");
    }
    Ok(exit(ok))
}

#[derive(clap::Args)]
pub(crate) struct NewArgs {
    /// System name in any case (`my_system`, `my-system`, `MySystem`); package name becomes kebab-case.
    /// With `.msysml` at the end: one file with a model to change, and no crate.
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
}

pub(crate) fn cmd_new(a: NewArgs, tool: &Tool) -> Outcome {
    let is_msysml = crate::source::is_msysml(std::path::Path::new(&a.name));
    if is_msysml && (a.in_repo_example || a.split || a.product_line || a.network) {
        return Err("the options are for a crate: a `.msysml` model is one file".into());
    }
    let report = match a.network {
        _ if is_msysml => scaffold::scaffold_msysml(&a.name, a.dir)?,
        true => scaffold::scaffold_network(&a.name, a.dir)?,
        false => {
            scaffold::scaffold_with(&a.name, a.dir, a.in_repo_example, a.split, a.product_line)?
        }
    };
    eprintln!("created {} at {}", report.package, report.dir);
    print_json(&report, tool.pretty);
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct CheckArgs {
    /// Path to the model crate directory or `.msysml` file (defaults to current directory `.`),
    /// or `-` for the text of a `.msysml` model on standard input.
    #[arg(default_value = ".")]
    dir: PathBuf,

    /// Skip the architecture `lint` stage (run `rustc` + emit + OMG stdlib audit only).
    #[arg(long)]
    no_lint: bool,

    /// Overlay `.msysml` patch file(s) after loading the base `.msysml` model; `-` is standard input.
    #[arg(long)]
    patch: Vec<PathBuf>,

    /// Freeze package name(s) so subsequent `--patch` overlays or crate edits cannot modify them.
    #[arg(long)]
    freeze: Vec<String>,

    /// Baseline `.sysml` or `.msysml` model file to compare `--freeze` packages against.
    #[arg(long)]
    baseline: Option<PathBuf>,

    /// Skip the OMG stdlib audit when checking `.msysml` inputs.
    #[arg(long)]
    no_stdlib: bool,

    /// Output format (`json` or `markdown`).
    #[arg(long, value_enum, default_value = "json")]
    format: Format,
}

pub(crate) fn cmd_check(a: CheckArgs, tool: &Tool) -> Outcome {
    let is_msysml = check::is_stdin(&a.dir) || crate::source::is_msysml(&a.dir);
    let inputs = std::iter::once(&a.dir).chain(&a.patch);
    let done = if inputs.filter(|p| check::is_stdin(p)).count() > 1 {
        Err("`-` can be given once: standard input has one text".into())
    } else if a.baseline.is_some() && a.freeze.is_empty() {
        Err("`--baseline` compares nothing without `--freeze <PACKAGE>`".into())
    } else if is_msysml && !a.freeze.is_empty() && a.baseline.is_none() && a.patch.is_empty() {
        Err("`--freeze` needs a `--baseline <FILE>` to compare with, or a `--patch`".into())
    } else if is_msysml {
        let options = check::MsysmlOptions {
            patches: &a.patch,
            baseline: a.baseline.as_deref(),
            freezes: &a.freeze,
            skip_lint: a.no_lint,
            no_stdlib: a.no_stdlib,
        };
        check::run_check_msysml(&a.dir, &options)
    } else if !a.patch.is_empty() || a.no_stdlib {
        Err("`--patch` and `--no-stdlib` currently require a `.msysml` file".into())
    } else if !a.freeze.is_empty() && a.baseline.is_none() {
        Err("`--freeze` on a Rust model crate requires `--baseline <FILE>`".into())
    } else {
        check::run_check_with_baseline(&a.dir, a.no_lint, a.baseline.as_deref(), &a.freeze)
    };
    log_check(&a.dir, &done);
    let report = done?;
    show(
        &report,
        a.format,
        check::render_check_markdown,
        None,
        tool.pretty,
    )?;
    Ok(exit(report.ok))
}

/// The result for the trace log (`--trace-log`), which shows how an agent works.
fn log_check(dir: &Path, done: &Result<check::CheckReport, String>) {
    let (event, level, fields) = match done {
        Ok(r) => (
            "check.result",
            2,
            serde_json::json!({
                "crate_dir": r.crate_dir,
                "ok": r.ok,
                "stage_reached": r.stage_reached,
                "diagnostic_count": r.diagnostics.len(),
                "diagnostics": r.diagnostics,
            }),
        ),
        Err(e) => (
            "check.error",
            1,
            serde_json::json!({ "crate_dir": dir.display().to_string(), "error": e }),
        ),
    };
    if let (true, serde_json::Value::Object(fields)) = (trace_log::enabled(level), fields) {
        trace_log::emit(event, level, fields);
    }
}

#[derive(clap::Args)]
pub(crate) struct NoteArgs {
    /// Short description of current modeling intent, decision, or obstacle.
    intent: String,

    /// Optional crystallization phase label (e.g. `phase-1`, `phase-2`, `debug`).
    #[arg(long)]
    phase: Option<String>,

    /// Optional model or crate name this note applies to.
    #[arg(long)]
    model: Option<String>,
}

pub(crate) fn cmd_note(a: NoteArgs, tool: &Tool) -> Outcome {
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
    let (phase, model) = (a.phase.as_deref(), a.model.as_deref());
    let path = trace_log::emit_agent_note(&a.intent, phase, model);
    let output = NoteOut {
        ok: true,
        intent: &a.intent,
        phase,
        model,
        log_path: path.display().to_string(),
    };
    print_json(&output, tool.pretty);
    Ok(ExitCode::SUCCESS)
}
