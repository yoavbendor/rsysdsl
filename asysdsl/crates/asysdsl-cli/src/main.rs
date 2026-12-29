//! `asysdsl`: zero-`rustc` CLI for `.msysml` checking, frozen-package gating,
//! deterministic direct `.wasm` compilation, binary validation, SysML v2 emission,
//! and standalone offline HTML viewing.

use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use serde_json::json;
mod net_cmd;
mod paint_cmd;
mod run_cmd;

use sysml_ir::{Model, Severity};
use sysml_micro::{validate_wasm_bytes, MicroDiagnostic, MicroReport, MicroSession};
use sysml_view::{render_standalone_html, ViewerOptions, ViewerTheme, ViewerView};

fn usage() -> &'static str {
    "usage:
  asysdsl check <file.msysml> [--patch <p>]... [--freeze <pkg>]... [--no-stdlib]
  asysdsl emit-wasm <file.msysml> -o <out.wasm> [--layout <out.json>] [--no-stdlib]
  asysdsl run <file.msysml> [--steps <N>] [--dt <S>] [--set <Part::attr>=<number>]... [--event <seconds>:<Event>]... [--fuel <F>] [--no-stdlib]
  asysdsl validate-wasm <file.wasm>
  asysdsl emit-sysml <file.msysml> [-o <out.sysml>] [--no-stdlib]
  asysdsl view <file.msysml> -o <out.html> [--title <t>] [--no-stdlib]
  asysdsl paint <file.msysml> -o <out.html> [--css <style.css>] [--title <t>] [--no-stdlib]
  asysdsl net-check <file.net|file.json>
  asysdsl net-sim <file.net|file.json> [--out <run.jsonl>]
  asysdsl net-run <file.net|file.json> [--ticks <N>] [--burst <idx>] [--fuel <F>]
  asysdsl net-query <run.jsonl> <glob> [--at <time>]
  asysdsl net-emit-wasm <file.net|file.json> -o <out.wasm> [--layout <out.json>]
  asysdsl net-emit-sysml <file.net|file.json> [-o <out.sysml>]
  asysdsl net-view <file.net|file.json> -o <out.html>
  asysdsl net-paint <file.net|file.json> -o <out.html> [--css <style.css>] [--title <t>]"
}

fn flag_val(args: &[String], short: &str, long: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == short || w[0] == long)
        .map(|w| w[1].clone())
}

fn flag_vals(args: &[String], flag: &str) -> Vec<String> {
    args.windows(2)
        .filter(|w| w[0] == flag)
        .map(|w| w[1].clone())
        .collect()
}

fn ensure_parent(path: &str) -> Result<(), String> {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
        }
    }
    Ok(())
}

fn read_text(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("failed to read '{path}': {e}"))
}

fn print_report(report: &MicroReport, extra: Option<serde_json::Value>) {
    let mut obj = serde_json::Map::new();
    obj.insert("ok".into(), json!(report.ok));
    obj.insert("error_count".into(), json!(report.error_count));
    obj.insert("warning_count".into(), json!(report.warning_count));
    obj.insert("stdlib_audited".into(), json!(report.stdlib_audited));
    obj.insert("timings".into(), json!(report.timings));
    obj.insert("diagnostics".into(), json!(report.diagnostics));
    if let Some(serde_json::Value::Object(m)) = extra {
        obj.extend(m);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::Value::Object(obj)).unwrap()
    );
}

fn load_session(file: &str, audit: bool) -> Result<(MicroSession, MicroReport), Box<MicroReport>> {
    let src = read_text(file).map_err(|e| Box::new(unread_report(e)))?;
    let mut session = MicroSession::new();
    let report = session.apply_patch(&src, audit);
    if !report.ok {
        return Err(Box::new(report));
    }
    Ok((session, report))
}

/// The report on a file that cannot be read.
fn unread_report(problem: String) -> MicroReport {
    let mut report = MicroSession::new().apply_patch("", false);
    report.ok = false;
    report.error_count = 1;
    report.diagnostics = vec![MicroDiagnostic {
        code: "file_not_read".into(),
        severity: Severity::Error,
        element: String::new(),
        problem,
        fix: "give the path of the model as the first argument".into(),
        line: None,
    }];
    report
}

fn cmd_check(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!("{}", usage());
        return ExitCode::from(2);
    };
    let no_stdlib = args.iter().any(|a| a == "--no-stdlib");
    let patches = flag_vals(args, "--patch");
    let freezes = flag_vals(args, "--freeze");
    let src = match read_text(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let mut session = MicroSession::new();
    let mut report = session.apply_patch(&src, !no_stdlib && patches.is_empty());
    if report.ok {
        for pkg in &freezes {
            session.freeze_package(pkg);
        }
        for (i, p) in patches.iter().enumerate() {
            let text = match read_text(p) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            };
            report = session.apply_patch(&text, !no_stdlib && i + 1 == patches.len());
            if !report.ok {
                break;
            }
        }
    }
    print_report(&report, None);
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn cmd_emit_wasm(args: &[String]) -> ExitCode {
    let (Some(file), Some(out)) = (args.first(), flag_val(args, "-o", "--output")) else {
        eprintln!("{}", usage());
        return ExitCode::from(2);
    };
    let audit = !args.iter().any(|a| a == "--no-stdlib");
    let (session, report) = match load_session(file, audit) {
        Ok(v) => v,
        Err(rep) => {
            print_report(&rep, None);
            return ExitCode::from(1);
        }
    };
    let t0 = Instant::now();
    let compiled = session.emit_wasm();
    let wasm_compile_us = t0.elapsed().as_micros() as u64;
    if let Err(e) = validate_wasm_bytes(&compiled.bytes) {
        eprintln!("error: generated wasm failed validation: {e}");
        return ExitCode::from(1);
    }
    if let Err(e) = ensure_parent(&out).and_then(|()| {
        fs::write(&out, &compiled.bytes).map_err(|e| format!("failed to write '{out}': {e}"))
    }) {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    if let Some(layout_path) = flag_val(args, "", "--layout") {
        let layout_json = serde_json::to_string_pretty(&compiled.layout).unwrap();
        if let Err(e) = ensure_parent(&layout_path).and_then(|()| {
            fs::write(&layout_path, layout_json)
                .map_err(|e| format!("failed to write '{layout_path}': {e}"))
        }) {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    }
    print_report(
        &report,
        Some(json!({
            "wasm_bytes": compiled.bytes.len(),
            "wasm_compile_us": wasm_compile_us,
            "exports": compiled.layout.exports,
        })),
    );
    ExitCode::SUCCESS
}

fn cmd_validate_wasm(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!("{}", usage());
        return ExitCode::from(2);
    };
    let bytes = match fs::read(file) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: failed to read '{file}': {e}");
            return ExitCode::from(2);
        }
    };
    match validate_wasm_bytes(&bytes) {
        Ok(()) => {
            println!("{}", json!({ "ok": true, "bytes": bytes.len() }));
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{}", json!({ "ok": false, "error": e }));
            ExitCode::from(1)
        }
    }
}

fn cmd_emit_sysml(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!("{}", usage());
        return ExitCode::from(2);
    };
    let audit = !args.iter().any(|a| a == "--no-stdlib");
    let (session, report) = match load_session(file, audit) {
        Ok(v) => v,
        Err(rep) => {
            print_report(&rep, None);
            return ExitCode::from(1);
        }
    };
    let sysml = session.emit_sysml();
    if let Some(out) = flag_val(args, "-o", "--output") {
        if let Err(e) = ensure_parent(&out).and_then(|()| {
            fs::write(&out, &sysml).map_err(|e| format!("failed to write '{out}': {e}"))
        }) {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
        print_report(
            &report,
            Some(json!({ "output": out, "bytes": sysml.len() })),
        );
    } else {
        print!("{sysml}");
    }
    ExitCode::SUCCESS
}

fn cmd_view(args: &[String]) -> ExitCode {
    let (Some(file), Some(out)) = (args.first(), flag_val(args, "-o", "--output")) else {
        eprintln!("{}", usage());
        return ExitCode::from(2);
    };
    let audit = !args.iter().any(|a| a == "--no-stdlib");
    let (session, report) = match load_session(file, audit) {
        Ok(v) => v,
        Err(rep) => {
            print_report(&rep, None);
            return ExitCode::from(1);
        }
    };
    let full = session.sysml_model();
    let user_pkgs = full
        .packages
        .into_iter()
        .filter(|pkg| !pkg.comes_with_the_tool())
        .collect();
    let mut view_model = Model::new(user_pkgs);
    view_model.checked = full.checked;
    let title = flag_val(args, "", "--title").unwrap_or_else(|| "asysdsl Model Viewer".into());
    let html = render_standalone_html(
        &view_model,
        &ViewerOptions {
            title,
            initial_view: ViewerView::Interconnection,
            theme: ViewerTheme::Dark,
            trace_json: None,
        },
    );
    if let Err(e) = ensure_parent(&out)
        .and_then(|()| fs::write(&out, &html).map_err(|e| format!("failed to write '{out}': {e}")))
    {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    print_report(&report, Some(json!({ "output": out, "bytes": html.len() })));
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        eprintln!("{}", usage());
        return ExitCode::from(2);
    };
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", usage());
        return ExitCode::SUCCESS;
    }
    match cmd.as_str() {
        "check" => cmd_check(&args[1..]),
        "emit-wasm" => cmd_emit_wasm(&args[1..]),
        "run" => run_cmd::cmd_run(&args[1..]),
        "validate-wasm" => cmd_validate_wasm(&args[1..]),
        "emit-sysml" => cmd_emit_sysml(&args[1..]),
        "view" => cmd_view(&args[1..]),
        "paint" => paint_cmd::cmd_paint(&args[1..]),
        "net-check" => net_cmd::cmd_net_check(&args[1..]),
        "net-sim" => net_cmd::cmd_net_sim(&args[1..]),
        "net-run" => run_cmd::cmd_net_run(&args[1..]),
        "net-query" => net_cmd::cmd_net_query(&args[1..]),
        "net-emit-wasm" => net_cmd::cmd_net_emit_wasm(&args[1..]),
        "net-emit-sysml" => net_cmd::cmd_net_emit_sysml(&args[1..]),
        "net-view" => net_cmd::cmd_net_view(&args[1..]),
        "net-paint" => paint_cmd::cmd_net_paint(&args[1..]),
        "-h" | "--help" | "help" => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("error: unknown command '{other}'\n{}", usage());
            ExitCode::from(2)
        }
    }
}
