//! Proc-macro bridge for hybrid Rust + `.msysml` models.
//!
//! `include_msysml!("path/to/model.msysml")` parses and statically checks the `.msysml` file at
//! compile time (emitting `compile_error!` on any diagnostic) and expands to its generated Rust
//! DSL items via `sysml_micro::MicroSession::emit_rust()`.

use proc_macro::TokenStream;
use std::path::PathBuf;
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
    let generated = session.emit_rust();
    match generated.parse::<TokenStream>() {
        Ok(tokens) => tokens,
        Err(e) => {
            let msg = format!("include_msysml!('{rel}') emitted unparseable Rust: {e}");
            quote::quote!(compile_error!(#msg);).into()
        }
    }
}
