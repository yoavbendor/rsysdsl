//! Action bodies as SysML v2 text.

use std::fmt::Write;
use sysml_ir::{ActionNode, ActionStep, ActionUsage, Argument, BodyStep, Formula};

use sysml_ir::names::{escape_qualified, escape_sysml_name};

use crate::text::{emit_doc, format_ref, indent};

/// The members of an action body, one per line.
pub(crate) fn emit_body(body: &[BodyStep], level: usize, out: &mut String) {
    for step in body {
        let then = if step.is_then { "then " } else { "" };
        let _ = write!(out, "{}{then}", indent(level));
        emit_node(&step.node, level, out);
    }
}

/// `in x = value;` for each parameter that is bound.
pub(crate) fn emit_arguments(arguments: &[Argument], level: usize, out: &mut String) {
    for a in arguments {
        let dir = a.direction.keyword();
        let name = escape_sysml_name(&a.name);
        let _ = writeln!(out, "{}{dir} {name} = {};", indent(level), a.value);
    }
}

/// `{ ... }`, without a line break after it.
fn braces(body: &[BodyStep], level: usize, out: &mut String) {
    out.push_str("{\n");
    emit_body(body, level + 1, out);
    let _ = write!(out, "{}}}", indent(level));
}

fn emit_node(node: &ActionNode, level: usize, out: &mut String) {
    let opt =
        |kw: &str, v: &Option<Formula>| v.as_ref().map_or(String::new(), |v| format!(" {kw} {v}"));
    let _ = match node {
        ActionNode::First(name) => writeln!(out, "first {};", format_ref(name)),
        ActionNode::Succession { source, target } => match source {
            Some(s) => writeln!(out, "first {} then {};", format_ref(s), format_ref(target)),
            None => writeln!(out, "then {};", format_ref(target)),
        },
        ActionNode::Guarded { condition, target } => match condition {
            Some(c) => writeln!(out, "if {c} then {};", format_ref(target)),
            None => writeln!(out, "else {};", format_ref(target)),
        },
        ActionNode::Control { kind, name } => {
            writeln!(out, "{}{};", kind.keyword(), with_name(name))
        }
        ActionNode::Local {
            name,
            type_name,
            value,
        } => {
            let ty = type_name.as_deref().map(escape_qualified);
            let ty = ty.map_or(String::new(), |t| format!(" : {t}"));
            let name = escape_sysml_name(name);
            writeln!(out, "attribute {name}{ty}{};", opt("=", value))
        }
        ActionNode::Assign { target, value } => writeln!(out, "assign {target} := {value};"),
        ActionNode::If {
            condition,
            then_body,
            else_body,
        } => {
            let _ = write!(out, "if {condition} ");
            braces(then_body, level, out);
            if let Some(body) = else_body {
                out.push_str(" else ");
                braces(body, level, out);
            }
            writeln!(out)
        }
        ActionNode::While {
            condition,
            body,
            until,
        } => {
            match condition {
                Some(c) => {
                    let _ = write!(out, "while {c} ");
                }
                None => out.push_str("loop "),
            }
            braces(body, level, out);
            match until {
                Some(u) => writeln!(out, " until {u};"),
                None => writeln!(out),
            }
        }
        ActionNode::For {
            var,
            sequence,
            body,
        } => {
            let _ = write!(out, "for {} in {sequence} ", escape_sysml_name(var));
            braces(body, level, out);
            writeln!(out)
        }
        ActionNode::Send { payload, via, to } => {
            let payload = payload.as_ref().map_or(String::new(), |p| format!(" {p}"));
            writeln!(out, "send{payload}{}{};", opt("via", via), opt("to", to))
        }
        ActionNode::Accept {
            name,
            item_type,
            trigger,
            via,
        } => {
            let item = item_type.as_deref().map(escape_qualified);
            let what = match (name.as_deref().map(escape_sysml_name), item) {
                (Some(n), Some(t)) => format!(" {n} : {t}"),
                (Some(n), None) => format!(" {n}"),
                (None, Some(t)) => format!(" {t}"),
                (None, None) => String::new(),
            };
            let trigger = trigger.as_ref().map_or(String::new(), |t| format!(" {t}"));
            writeln!(out, "accept{what}{trigger}{};", opt("via", via))
        }
        ActionNode::Perform(usage) => {
            let has_body = emit_action_head(usage, level, out);
            writeln!(out, "{}", if has_body { "" } else { ";" })
        }
    };
}

/// The name after a keyword, if there is one.
fn with_name(name: &str) -> String {
    match name {
        "" => String::new(),
        name => format!(" {}", escape_sysml_name(name)),
    }
}

/// The action without the end of the line; `true` when it has a body.
pub(crate) fn emit_action_head(a: &ActionUsage, level: usize, out: &mut String) -> bool {
    // `do act;`: with a name of its own, `do action name ::> act;`.
    match &a.references {
        Some(reference) if a.name.is_empty() => out.push_str(&format_ref(reference)),
        _ => {
            let _ = write!(out, "action{}", with_name(&a.name));
        }
    }
    if let Some(mult) = &a.multiplicity {
        let _ = write!(out, "{}", mult.render());
    }
    if let Some(ty) = &a.type_name {
        let _ = write!(out, " : {}", escape_qualified(ty));
    }
    if !a.subsets.is_empty() {
        let joined: Vec<_> = a.subsets.iter().map(|s| format_ref(s)).collect();
        let _ = write!(out, " :> {}", joined.join(", "));
    }
    if !a.redefines.is_empty() {
        let joined = a
            .redefines
            .iter()
            .map(|r| format_ref(r))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :>> {joined}");
    }
    if let Some(reference) = a.references.as_ref().filter(|_| !a.name.is_empty()) {
        let _ = write!(out, " ::> {}", format_ref(reference));
    }
    if a.doc.is_none()
        && !a.has_initial_start
        && a.steps.is_empty()
        && !a.has_done
        && a.body.is_empty()
        && a.arguments.is_empty()
    {
        return false;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&a.doc, level + 1, out);
    emit_arguments(&a.arguments, level + 1, out);
    emit_steps(a.has_initial_start, &a.steps, a.has_done, level + 1, out);
    emit_body(&a.body, level + 1, out);
    let _ = write!(out, "{}}}", indent(level));
    true
}

pub(crate) fn emit_steps(
    start: bool,
    steps: &[ActionStep],
    done: bool,
    level: usize,
    out: &mut String,
) {
    let ind = indent(level);
    if start {
        let _ = writeln!(out, "{ind}first start;");
    }
    for step in steps {
        let then_kw = if step.is_then { "then " } else { "" };
        let _ = write!(out, "{ind}{then_kw}action");
        if !step.name.is_empty() {
            let _ = write!(out, " {}", escape_sysml_name(&step.name));
        }
        if let Some(ty) = &step.type_name {
            let _ = write!(out, " : {}", escape_qualified(ty));
        }
        let _ = writeln!(out, ";");
    }
    if done {
        let _ = writeln!(out, "{ind}then done;");
    }
}
