use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sysml_emit::{
    build_viewer_snapshot, emit_model, render_standalone_html, validate_sysml_units, ModelAspect,
    ViewerOptions, ViewerTheme, ViewerView,
};
use sysml_lift::{
    compare_sysml_roundtrip, generate_rust_dsl_with_drops, lift_sysml_units, CodegenOptions,
    RustDropped,
};

use crate::{
    check, print_json, read_units, read_units_with_std, report_unclassified, resolve_builtin_model,
    scaffold, trace_log, LintFormat,
};

#[allow(clippy::too_many_arguments)]
/// `rsysdsl view --product-line [--product P]`: the product line page (`product_line_view`).
pub(crate) fn cmd_view_product_line(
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
            lifted
                .parse_errors
                .iter()
                .for_each(|e| eprintln!("parse error: {e}"));
            return ExitCode::from(2);
        }
        let stem = files[0]
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("product_line")
            .to_string();
        let dir = files[0].parent().map(PathBuf::from).unwrap_or_default();
        (lifted.model, stem, dir)
    };
    let matrix = sysml_emit::product_line::product_matrix(&model);
    if matrix.products.is_empty() {
        eprintln!(
            "error: no products: `view --product-line` needs a model with #[sysml::product] parts"
        );
        return ExitCode::from(2);
    }
    if let Some(p) = product {
        if !matrix.products.iter().any(|x| x == p) {
            eprintln!(
                "error: unknown product `{p}`; products: {}",
                matrix.products.join(", ")
            );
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
        units
            .iter()
            .any(|(path, text)| !path.starts_with('<') && text.contains(&format!("package {name}")))
    };
    model
        .packages
        .retain(|p| !p.name.starts_with("SysmlStd") || declared_by_user(&p.name));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cmd_view(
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

pub(crate) fn cmd_emit(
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

pub(crate) fn cmd_lift(
    files: &[PathBuf],
    output: Option<PathBuf>,
    emit_main: bool,
    pretty: bool,
) -> ExitCode {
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

pub(crate) fn cmd_roundtrip_check(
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

#[derive(clap::Args)]
pub(crate) struct NewArgs {
    /// System name in any case (`my_system`, `my-system`, `MySystem`); package name becomes kebab-case.
    pub(crate) name: String,

    /// Target directory (default: `~/my_sys/<snake_name>` when standalone, or `<repo>/examples/<snake_name>` with `--in-repo-example`). Must not exist.
    #[arg(long)]
    pub(crate) dir: Option<PathBuf>,

    /// Opt-in for repository maintainers: scaffold inside `<rsysdsl>/examples/<snake_name>` and register in the root workspace `Cargo.toml`.
    #[arg(long)]
    pub(crate) in_repo_example: bool,

    /// One file per package: `src/types.rs`, `src/requirements.rs`, `src/subsystems.rs` and
    /// `src/context.rs`, pulled into `src/lib.rs` with `include!` (compiler errors keep their
    /// file and line). Package files demand a `/// Source:` line on every valued attribute.
    #[arg(long)]
    pub(crate) split: bool,

    /// A product line in four layer packages: modules, product core, product features and
    /// products (PATTERNS Pattern 11), with placeholder modules to replace.
    #[arg(long)]
    pub(crate) product_line: bool,

    /// A network instead of a system: a camera, a switch and an ECU, ready for `net-watch`
    /// and `net-sim`.
    #[arg(long, conflicts_with_all = ["in_repo_example", "split", "product_line"])]
    pub(crate) network: bool,
}

pub(crate) fn cmd_new(a: NewArgs, pretty: bool) -> ExitCode {
    let made = if a.network {
        scaffold::scaffold_network(&a.name, a.dir)
    } else {
        scaffold::scaffold_with(&a.name, a.dir, a.in_repo_example, a.split, a.product_line)
    };
    match made {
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

pub(crate) fn cmd_check(dir: &Path, no_lint: bool, format: LintFormat, pretty: bool) -> ExitCode {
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

pub(crate) fn cmd_note(
    intent: &str,
    phase: Option<&str>,
    model: Option<&str>,
    pretty: bool,
) -> ExitCode {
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
