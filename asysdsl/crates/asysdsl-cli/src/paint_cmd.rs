//! CLI subcommands for `asysdsl-paint`: `paint` (`.msysml`) and `net-paint` (`.net`/`.json`).

use std::fs;
use std::process::ExitCode;

use asysdsl_net::parse_network;
use asysdsl_paint::{paint_model_html, paint_net_html};
use serde_json::json;

use crate::{ensure_parent, flag_val, load_session, read_text};

pub fn cmd_paint(args: &[String]) -> ExitCode {
    let (Some(file), Some(out)) = (args.first(), flag_val(args, "-o", "--out")) else {
        eprintln!("usage: asysdsl paint <file.msysml> -o <out.html> [--css <style.css>] [--title <t>] [--no-stdlib]");
        return ExitCode::from(2);
    };
    let no_stdlib = args.iter().any(|a| a == "--no-stdlib");
    let (session, _report) = match load_session(file, !no_stdlib) {
        Ok(r) => r,
        Err(report) => {
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&report.diagnostics).unwrap()
            );
            return ExitCode::from(1);
        }
    };
    let css = match flag_val(args, "", "--css") {
        Some(p) => match read_text(&p) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let title =
        flag_val(args, "", "--title").unwrap_or_else(|| "asysdsl Self-Painting Parts".into());
    let html = match paint_model_html(&session, &title, css.as_deref()) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = ensure_parent(&out)
        .and_then(|()| fs::write(&out, &html).map_err(|e| format!("failed to write '{out}': {e}")))
    {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({ "ok": true, "output": out, "bytes": html.len() }))
            .unwrap()
    );
    ExitCode::SUCCESS
}

pub fn cmd_net_paint(args: &[String]) -> ExitCode {
    let (Some(file), Some(out)) = (args.first(), flag_val(args, "-o", "--out")) else {
        eprintln!("usage: asysdsl net-paint <file.net|file.json> -o <out.html> [--css <style.css>] [--title <t>]");
        return ExitCode::from(2);
    };
    let text = match read_text(file) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let spec = match parse_network(&text) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let css = match flag_val(args, "", "--css") {
        Some(p) => match read_text(&p) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let title = flag_val(args, "", "--title")
        .unwrap_or_else(|| format!("{} — Self-Painting Network", spec.system));
    let html = match paint_net_html(&spec, &title, css.as_deref()) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = ensure_parent(&out)
        .and_then(|()| fs::write(&out, &html).map_err(|e| format!("failed to write '{out}': {e}")))
    {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({ "ok": true, "output": out, "bytes": html.len() }))
            .unwrap()
    );
    ExitCode::SUCCESS
}
