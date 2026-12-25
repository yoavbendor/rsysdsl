//! What a statement says besides its declaration: the ends of a succession, what an `accept` waits for,
//! the body of an `if`. [`lost_in_statement`] lists what the model has no place for.

use super::*;
use ast::{UsageDetail, UsageKind};

/// The actions that are written into `u`: the bodies of an `if` or a loop, the effect of a transition.
pub(super) fn inner_actions(u: &ast::Usage) -> Vec<&ast::Usage> {
    let (first, second) = match &u.detail {
        UsageDetail::IfNode {
            then_body,
            else_body,
            ..
        } => (Some(then_body), else_body.as_ref()),
        UsageDetail::WhileLoop { body, .. } | UsageDetail::ForLoop { body, .. } => {
            (Some(body), None)
        }
        UsageDetail::Transition { effect, .. } => (effect.as_ref(), None),
        _ => (None, None),
    };
    first.into_iter().chain(second).map(|u| &**u).collect()
}

pub(super) fn lost_in_statement(u: &ast::Usage) -> Vec<&'static str> {
    let mut lost = Vec::new();
    if has_lost_members(u) {
        lost.push("{ .. }");
    }
    let has_number = |e: &ast::ConnectorEnd| e.multiplicity.is_some();
    match &u.detail {
        UsageDetail::Accept { payload, .. } => lost.extend(lost_in_payload(payload, true)),
        UsageDetail::Flow {
            payload: Some(payload),
            ..
        } => lost.extend(lost_in_payload(payload, false)),
        UsageDetail::ForLoop { var, .. } => {
            if !var.specializations.is_empty() || var.multiplicity.is_some() {
                lost.push("type of the variable");
            }
        }
        UsageDetail::Binding { ends } if ends.iter().any(has_number) => lost.push("[n] of an end"),
        UsageDetail::Connector { ends } if u.kind == UsageKind::Allocation && ends.len() > 2 => {
            lost.push("third end");
        }
        UsageDetail::Succession { source, target } => {
            if source.iter().chain([target]).any(|e| has_number(e)) {
                lost.push("[n] of an end");
            }
        }
        UsageDetail::Transition {
            trigger, target, ..
        } => {
            if let Some(UsageDetail::Accept { payload, .. }) = trigger.as_deref() {
                lost.extend(lost_in_payload(payload, true));
            }
            if target.iter().any(|e| has_number(e)) {
                lost.push("[n] of an end");
            }
        }
        _ => {}
    }
    lost
}

/// Whether a statement that keeps no members has some, or a transition other ones than those it keeps.
fn has_lost_members(u: &ast::Usage) -> bool {
    use UsageKind::*;
    let has = |is_lost: fn(&ast::Member) -> bool| u.body.iter().flatten().any(is_lost);
    match u.kind {
        Accept | Send | Assign | Succession | Fork | Join | Merge | Decide => has(|_| true),
        Transition => has(|m| match &m.kind {
            ast::MemberKind::Usage(u) => !is_tbd_metadata(u),
            _ => !matches!(m.kind, ast::MemberKind::Doc(_)),
        }),
        _ => false,
    }
}

/// What `x : Item` in `accept x : Item` or `flow of x : Item` says besides the name and the type.
fn lost_in_payload(p: &ast::PayloadPart, keeps_name: bool) -> Vec<&'static str> {
    use ast::FeatureSpecialization::TypedBy;
    let types = p.specializations.iter().map(|s| match s {
        TypedBy(types) => types.len(),
        _ => 0,
    });
    let has_type = types.clone().any(|n| n > 0);
    let there = [
        // A name alone is the type.
        (
            !keeps_name && has_type && p.id.name.is_some(),
            "name of the item",
        ),
        (p.id.short_name.is_some(), "<shortName>"),
        (types.sum::<usize>() > 1, "second type"),
        (
            p.specializations.iter().any(|s| !matches!(s, TypedBy(_))),
            ":>",
        ),
        (p.multiplicity.is_some(), "[n]"),
        (p.is_ordered, "ordered"),
        (p.is_nonunique, "nonunique"),
        (p.value.is_some(), "= value"),
    ];
    there.into_iter().filter(|w| w.0).map(|w| w.1).collect()
}
