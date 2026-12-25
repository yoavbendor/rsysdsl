//! Names and indentation, as every part of the writer needs them.

use std::fmt::Write;
use sysml_ir::names::escape_qualified;

/// Format a qualified name or dot-separated feature chain, escaping individual segments as needed.
pub(crate) fn format_ref(s: &str) -> String {
    if s.contains('.') {
        s.split('.')
            .map(escape_qualified)
            .collect::<Vec<_>>()
            .join(".")
    } else {
        escape_qualified(s)
    }
}

pub(crate) fn indent(level: usize) -> String {
    "    ".repeat(level)
}

pub(crate) fn sanitize_doc(doc: &str) -> String {
    doc.replace("*/", "* /")
}

pub(crate) fn emit_doc(doc: &Option<String>, level: usize, out: &mut String) {
    if let Some(d) = doc {
        let ind = indent(level);
        let clean = sanitize_doc(d.trim());
        if clean.contains('\n') {
            let _ = writeln!(out, "{ind}doc /*");
            for line in clean.lines() {
                let _ = writeln!(out, "{ind}    {}", line.trim());
            }
            let _ = writeln!(out, "{ind}*/");
        } else {
            let _ = writeln!(out, "{ind}doc /* {clean} */");
        }
    }
}
