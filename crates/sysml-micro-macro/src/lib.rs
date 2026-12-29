//! Proc-macro bridge for hybrid Rust + `.msysml` models.
//!
//! `include_msysml!("path/to/model.msysml")` parses and statically checks the `.msysml` file at
//! compile time (emitting `compile_error!` on any diagnostic) and expands to its generated Rust
//! DSL items via `sysml_micro::MicroSession::emit_rust()`. With `sysml_model()` and the line that
//! checks it, so one goes into each module:
//!
//! ```ignore
//! mod cooler {
//!     sysml_micro_macro::include_msysml!("models/cooler.msysml");
//! }
//! ```
//!
//! The crate needs `sysml-dsl` and `sysml-emit`, and `sysml-analyze` for its tests, as a model that is
//! written in Rust does.

use proc_macro::TokenStream;
use std::path::{Path, PathBuf};
use syn::{parse_macro_input, LitStr};
use sysml_micro::MicroSession;

/// Load, check, and embed a `.msysml` file directly as Rust `#[sysml::*]` items.
#[proc_macro]
pub fn include_msysml(input: TokenStream) -> TokenStream {
    let lit = parse_macro_input!(input as LitStr);
    let rel = lit.value();
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let path = PathBuf::from(manifest_dir).join(&rel);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            let msg = format!("include_msysml! failed to read '{}': {e}", path.display());
            return quote::quote!(compile_error!(#msg);).into();
        }
    };
    let mut session = MicroSession::new();
    let report = session.apply_patch(&text, false);
    if !report.ok {
        let errs: Vec<String> = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == sysml_ir::Severity::Error)
            .map(|d| match d.line {
                Some(l) => format!("[{}] line {l}: {} (fix: {})", d.code, d.problem, d.fix),
                None => format!("[{}] {} (fix: {})", d.code, d.problem, d.fix),
            })
            .collect();
        let msg = format!(
            "include_msysml!('{rel}') failed checks:\n{}",
            errs.join("\n")
        );
        return quote::quote!(compile_error!(#msg);).into();
    }
    let (generated, dropped) = session.emit_rust();
    if !dropped.is_empty() {
        let lost: Vec<String> = dropped
            .iter()
            .map(|d| {
                let why = d.reason.as_deref().unwrap_or("it has no form in Rust");
                format!("{} {} of {}: {why}", d.kind, d.name, d.owner)
            })
            .collect();
        let msg = format!(
            "include_msysml!('{rel}'): Rust cannot say all of this model, so it would not be the same:\n{}",
            lost.join("\n")
        );
        return quote::quote!(compile_error!(#msg);).into();
    }
    let generated = as_items(&generated, &path);
    match generated.parse::<TokenStream>() {
        Ok(tokens) => tokens,
        Err(e) => {
            let msg = format!("include_msysml!('{rel}') emitted unparseable Rust: {e}");
            quote::quote!(compile_error!(#msg);).into()
        }
    }
}

/// The text of a whole file as items that can stand in any module. What the file allows for all of it
/// goes to each module, and paths from the root of the crate become relative. The compiler has to look
/// again when the `.msysml` changes.
fn as_items(file: &str, path: &Path) -> String {
    let path = path.display().to_string();
    let mut out = format!("const _: &str = ::core::include_str!({path:?});\n");
    let packages: Vec<&str> = file.lines().filter_map(module).collect();
    let mut allowed = String::new();
    // How far each module is indented that the line stands in.
    let mut open: Vec<usize> = Vec::new();
    for line in file.lines() {
        if let Some(rest) = line.strip_prefix("#![allow(") {
            allowed = format!("#[allow({rest}\n");
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if line.trim() == "}" && open.last() == Some(&indent) {
            open.pop();
        }
        if module(line).is_some() {
            out.push_str(&allowed);
        }
        let mut line = line.to_string();
        for package in &packages {
            let outside = format!("{}{package}::", "super::".repeat(open.len()));
            line = line.replace(&format!("crate::{package}::"), &outside);
        }
        out.push_str(&line);
        out.push('\n');
        if line.trim_start().starts_with("pub mod ") && line.ends_with('{') {
            open.push(indent);
        }
    }
    out
}

/// `cooler` of `pub mod cooler {` at the start of a line.
fn module(line: &str) -> Option<&str> {
    line.strip_prefix("pub mod ")?.strip_suffix(" {")
}
