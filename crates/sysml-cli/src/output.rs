//! What a command answers: JSON or text on stdout, notes and errors on stderr, and an exit code.

use clap::ValueEnum;
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use crate::trace_log;

/// How a command ended: 0 (ok) or 1 (the model has a problem). `Err`: the question could not be
/// answered, because of an input that cannot be read or a wrong option; that is exit code 2.
pub(crate) type Outcome = Result<ExitCode, String>;

/// 0 if `ok`, else 1.
pub(crate) fn exit(ok: bool) -> ExitCode {
    ExitCode::from(u8::from(!ok))
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Format {
    Json,
    #[value(alias = "md")]
    Markdown,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum TableFormat {
    Json,
    #[value(alias = "md")]
    Markdown,
    Csv,
}

fn json<T: Serialize>(val: &T, pretty: bool) -> String {
    let text = match pretty {
        true => serde_json::to_string_pretty(val),
        false => serde_json::to_string(val),
    };
    text.expect("reports serialize")
}

pub(crate) fn print_json<T: Serialize>(val: &T, pretty: bool) {
    let text = json(val, pretty);
    trace_log::emit_output("json", &text);
    println!("{text}");
}

/// Prints `report` as `format` says, and writes the same to `output`, if given.
pub(crate) fn show<T: Serialize>(
    report: &T,
    format: Format,
    markdown: Render<T>,
    output: Option<&Path>,
    pretty: bool,
) -> Result<(), String> {
    let (kind, text) = match format {
        Format::Json => ("json", json(report, pretty) + "\n"),
        Format::Markdown => ("markdown", markdown(report)),
    };
    show_text(kind, &text, output)
}

/// Makes the text of a report.
type Render<T> = fn(&T) -> String;

/// [`show`] for a report that is a table: CSV too.
pub(crate) fn show_table<T: Serialize>(
    report: &T,
    format: TableFormat,
    (markdown, csv): (Render<T>, Render<T>),
    output: Option<&Path>,
    pretty: bool,
) -> Result<(), String> {
    match format {
        TableFormat::Json => show(report, Format::Json, markdown, output, pretty),
        TableFormat::Markdown => show(report, Format::Markdown, markdown, output, pretty),
        TableFormat::Csv => show_text("csv", &csv(report), output),
    }
}

fn show_text(kind: &str, text: &str, output: Option<&Path>) -> Result<(), String> {
    if let Some(path) = output {
        write_file(path, text)?;
    }
    trace_log::emit_output(kind, text);
    print!("{text}");
    Ok(())
}

/// Writes `text`, and makes the folder first.
pub(crate) fn write_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        let _ = fs::create_dir_all(folder);
    }
    fs::write(path, text).map_err(|e| format!("failed to write '{}': {e}", path.display()))
}
