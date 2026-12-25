//! What is said of an action where a part performs it or another action has it.

use std::collections::BTreeSet;

use super::*;
use crate::codegen_behavior::{rust_name, steps_of};

/// `mult = "2", with(limit = "5.0", out done = "flag"), steps = blink`: `steps` is the action
/// that has the steps written in place.
pub(super) fn action_usage(usage: &ActionUsage, steps: Option<&str>) -> Vec<String> {
    let mult = usage.multiplicity.iter();
    let mut args: Vec<String> = mult.map(|m| text("mult", &m.render())).collect();
    args.extend(usage.redefines.iter().map(|r| text("redefines", r)));
    args.extend(usage.subsets.iter().map(|s| text("subsets", s)));
    // The documentation stands with the steps.
    let doc = usage.doc.iter().filter(|_| steps.is_none());
    args.extend(doc.map(|d| text("doc", d)));
    let bound = usage.arguments.iter().filter_map(|a| {
        let direction = match a.direction {
            Direction::In => "",
            Direction::Out => "out ",
            Direction::InOut => "inout ",
        };
        let name = rust_name(&a.name).ok()?;
        Some(format!("{direction}{}", text(&name, &a.value)))
    });
    let bound: Vec<String> = bound.collect();
    args.extend((!bound.is_empty()).then(|| format!("with({})", bound.join(", "))));
    args.extend(steps.map(|s| format!("steps = {s}")));
    args
}

/// What the Rust form of the use of an action leaves out.
pub(super) fn argument_gap(usage: &ActionUsage) -> Option<String> {
    let mut names = usage.arguments.iter().map(|a| rust_name(&a.name));
    names.find_map(Result::err)
}

/// Writes the steps that stand where an action is used as an action of its own, `name` or a name
/// like it. `None` when there are none.
pub(super) fn steps_in_place(
    usage: &ActionUsage,
    name: String,
    behaviors: &Behaviors<'_>,
    taken: &mut BTreeSet<String>,
    out: &mut String,
) -> Result<Option<String>, String> {
    if usage.body.is_empty() {
        return Ok(None);
    }
    let name = structure::free_name(name, taken);
    let Some(list) = ActionList::steps(&usage.body) else {
        let (name, function) = behaviors.steps_in_place(&steps_of(usage, &name))?;
        out.push_str(&function);
        return Ok(Some(name));
    };
    if list.steps.is_empty() {
        return Err("no step between its start and its end".into());
    }
    emit_doc_comments(&usage.doc, "    ", out);
    emit_steps_head(&list, vec!["inline"], behaviors.types, out);
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    let _ = writeln!(out, "    pub struct {name};\n");
    Ok(Some(name))
}

/// `#[sysml::action(..)]` with a `#[sysml::step(burn: Burn)]` for each step.
pub(super) fn emit_steps_head(
    list: &ActionList<'_>,
    mut args: Vec<&str>,
    types: &Types,
    out: &mut String,
) {
    if !list.steps.is_empty() {
        args.extend((!list.has_start).then_some("no_start"));
        args.extend((!list.has_done).then_some("no_done"));
    }
    let args = match args.is_empty() {
        true => String::new(),
        false => format!("({})", args.join(", ")),
    };
    let _ = writeln!(out, "    #[sysml::action{args}]");
    for step in &list.steps {
        let Some(usage) = step.performed() else {
            continue;
        };
        let ty = usage
            .type_name
            .as_ref()
            .map(|t| format!(": {}", types.rust(t)));
        let order = if step.is_then { "" } else { ", unordered" };
        let ty = ty.unwrap_or_default();
        let _ = writeln!(out, "    #[sysml::step({}{ty}{order})]", usage.name);
    }
}
