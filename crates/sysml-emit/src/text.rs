//! Names and indentation, as every part of the writer needs them.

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
