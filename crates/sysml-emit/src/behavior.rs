//! Action bodies as SysML v2 text.

use std::fmt::Write;
use sysml_ir::{ActionNode, Argument, BodyStep, Direction, Formula};

use sysml_ir::names::{escape_qualified, escape_sysml_name};

use crate::text::{format_ref, indent};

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
        let dir = match a.direction {
            Direction::In => "in",
            Direction::Out => "out",
            Direction::InOut => "inout",
        };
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
            writeln!(out, "{} {};", kind.keyword(), escape_sysml_name(name))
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
        ActionNode::Perform {
            name,
            type_name,
            arguments,
            body,
        } => {
            out.push_str("action");
            if !name.is_empty() {
                let _ = write!(out, " {}", escape_sysml_name(name));
            }
            if let Some(t) = type_name {
                let _ = write!(out, " : {}", escape_qualified(t));
            }
            if arguments.is_empty() && body.is_empty() {
                writeln!(out, ";")
            } else {
                out.push_str(" {\n");
                emit_arguments(arguments, level + 1, out);
                emit_body(body, level + 1, out);
                writeln!(out, "{}}}", indent(level))
            }
        }
    };
}
