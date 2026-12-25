//! Actions, their bodies and transitions, from the parsed text to the model.

use sysml_ir::*;
use sysmlv2_syntax::ast::{self, Dialect};
use sysmlv2_syntax::print::print_expr_source;

use crate::lift::{
    all_redefines, all_subsets, append_doc, body_tbd_marks, first_typed_by, lift_direction,
    lift_multiplicity, member_kind_label, target_ref_to_string,
};

/// What was read and has no place in the model: what it is, and where in the text.
pub(crate) type Dropped = Vec<(String, usize)>;

fn text(e: &ast::Expr) -> String {
    print_expr_source(e, Dialect::Sysml)
}

fn formula(e: &ast::Expr) -> Formula {
    text(e).into()
}

fn name_of(decl: &ast::FeatureDeclaration) -> Option<String> {
    decl.id.name.as_ref().map(|n| n.value.clone())
}

fn reference_of(decl: &ast::FeatureDeclaration) -> Option<String> {
    decl.specializations.iter().find_map(|s| match s {
        ast::FeatureSpecialization::References(t) => Some(target_ref_to_string(t)),
        _ => None,
    })
}

fn lift_trigger(t: &ast::Trigger) -> TimedTrigger {
    let kind = match t.kind {
        ast::TriggerKind::At => TriggerKind::At,
        ast::TriggerKind::After => TriggerKind::After,
        ast::TriggerKind::When => TriggerKind::When,
    };
    TimedTrigger::new(kind, formula(&t.expr))
}

/// The name and the item type of `accept name : Item` / `accept Item`.
fn payload(p: &ast::PayloadPart) -> (Option<String>, Option<String>) {
    let ty = p.specializations.iter().find_map(|s| match s {
        ast::FeatureSpecialization::TypedBy(tys) => {
            tys.first().map(|t| target_ref_to_string(&t.target))
        }
        _ => None,
    });
    match (p.id.name.as_ref().map(|n| n.value.clone()), ty) {
        // A name alone is the item.
        (Some(n), None) => (None, Some(n)),
        other => other,
    }
}

fn is_text(m: &ast::Member) -> bool {
    matches!(
        m.kind,
        ast::MemberKind::Doc(_) | ast::MemberKind::Comment(_)
    )
}

/// `action name : Type;`, which an `ActionStep` can hold.
fn is_plain_step(m: &ast::Member) -> bool {
    let ast::MemberKind::Usage(u) = &m.kind else {
        return false;
    };
    let says_more = |s: &ast::FeatureSpecialization| !matches!(s, ast::FeatureSpecialization::TypedBy(types) if types.len() == 1);
    u.kind == ast::UsageKind::Action
        && matches!(u.detail, ast::UsageDetail::None)
        && u.body.is_none()
        && u.value.is_none()
        && u.declaration.multiplicity.is_none()
        && !u.declaration.specializations.iter().any(says_more)
}

fn is_start(m: &ast::Member) -> bool {
    matches!(&m.kind, ast::MemberKind::InitialNode(name) if name.to_display_string() == "start")
        && !m.leading_then
}

/// `then done;`
fn is_done(m: &ast::Member) -> bool {
    let ast::MemberKind::Usage(u) = &m.kind else {
        return false;
    };
    matches!(&u.detail, ast::UsageDetail::Succession { source, target }
        if source.as_ref().is_none_or(|s| s.target.is_unspelled())
            && target_ref_to_string(&target.target) == "done")
}

/// `first start; then action a; action b; then done;`: a list of steps, with or without the start
/// and the end.
fn is_plain_body(body: &[ast::Member]) -> bool {
    let mut steps: Vec<_> = body.iter().filter(|m| !is_text(m)).collect();
    if steps.first().is_some_and(|m| is_start(m)) {
        steps.remove(0);
    }
    if steps.last().is_some_and(|m| is_done(m)) {
        steps.pop();
    }
    steps.into_iter().all(is_plain_step)
}

/// The parts of an action, which are actions in no order, and its steps: a list of steps can only
/// have parts before its `first start;`. A single action with arguments is a step: a call.
pub(crate) fn split_parts(body: &[ast::Member]) -> (&[ast::Member], &[ast::Member]) {
    let start = body.iter().position(is_start).unwrap_or(body.len());
    let (parts, steps) = body.split_at(start);
    let is_part = |m: &ast::Member| match &m.kind {
        ast::MemberKind::Usage(u) => {
            let is_action = u.kind == ast::UsageKind::Action;
            is_action && !m.leading_then && matches!(u.detail, ast::UsageDetail::None)
        }
        _ => is_text(m),
    };
    let is_call = |m: &ast::Member| match &m.kind {
        ast::MemberKind::Usage(u) => !split_arguments(u, &mut Dropped::new()).0.is_empty(),
        _ => false,
    };
    let actions: Vec<_> = body.iter().filter(|m| !is_text(m)).collect();
    let one_call = matches!(actions[..], [one] if is_call(one));
    match !one_call && parts.iter().all(is_part) && is_plain_body(steps) {
        true => (parts, steps),
        false => (&[], body),
    }
}

/// The members of an action body in order. `doc` takes its documentation.
pub(crate) fn lift_body(
    body: &[ast::Member],
    doc: &mut Option<String>,
    dropped: &mut Dropped,
) -> Vec<BodyStep> {
    let mut out = Vec::new();
    for m in body {
        let node = match &m.kind {
            ast::MemberKind::Doc(d) => {
                append_doc(doc, &d.body);
                continue;
            }
            ast::MemberKind::Comment(c) => {
                append_doc(doc, &c.body);
                continue;
            }
            ast::MemberKind::InitialNode(qn) => Some(ActionNode::First(qn.to_display_string())),
            ast::MemberKind::Usage(u) => lift_node(u, dropped),
            _ => None,
        };
        match node {
            Some(node) => out.push(BodyStep {
                is_then: m.leading_then,
                node,
            }),
            None => dropped.push((member_kind_label(&m.kind), m.span.start as usize)),
        }
    }
    out
}

/// The steps of the anonymous body of an `if`, `while` or `for`.
fn nested(u: &ast::Usage, dropped: &mut Dropped) -> Vec<BodyStep> {
    let mut no_doc = None;
    lift_body(u.body.as_deref().unwrap_or(&[]), &mut no_doc, dropped)
}

fn lift_node(u: &ast::Usage, dropped: &mut Dropped) -> Option<ActionNode> {
    let opt = |e: &Option<Box<ast::Expr>>| e.as_deref().map(formula);
    Some(match (&u.kind, &u.detail) {
        (_, ast::UsageDetail::Assign { target, value }) => ActionNode::Assign {
            target: formula(target),
            value: formula(value),
        },
        (_, ast::UsageDetail::Send { payload, via, to }) => ActionNode::Send {
            payload: opt(payload),
            via: opt(via),
            to: opt(to),
        },
        (
            _,
            ast::UsageDetail::Accept {
                payload: p,
                trigger,
                via,
            },
        ) => {
            let (name, item_type) = payload(p);
            ActionNode::Accept {
                name,
                item_type,
                trigger: trigger.as_deref().map(lift_trigger),
                via: opt(via),
            }
        }
        (
            _,
            ast::UsageDetail::IfNode {
                cond,
                then_body,
                else_body,
            },
        ) => ActionNode::If {
            condition: formula(cond),
            then_body: nested(then_body, dropped),
            else_body: else_body.as_deref().and_then(|e| match e.kind {
                ast::UsageKind::IfNode => {
                    lift_node(e, dropped).map(|n| BodyStep::sequence(vec![n]))
                }
                _ => Some(nested(e, dropped)),
            }),
        },
        (_, ast::UsageDetail::WhileLoop { cond, body, until }) => ActionNode::While {
            condition: opt(cond),
            body: nested(body, dropped),
            until: opt(until),
        },
        (_, ast::UsageDetail::ForLoop { var, seq, body }) => ActionNode::For {
            var: name_of(var)?,
            sequence: formula(seq),
            body: nested(body, dropped),
        },
        (_, ast::UsageDetail::Succession { source, target }) => ActionNode::Succession {
            source: (source.as_deref())
                .filter(|s| !s.target.is_unspelled())
                .map(|s| target_ref_to_string(&s.target)),
            target: target_ref_to_string(&target.target),
        },
        (
            _,
            ast::UsageDetail::Transition {
                source: None,
                trigger: None,
                effect: None,
                guard,
                target: Some(target),
                is_default,
            },
        ) if *is_default || guard.is_some() => ActionNode::Guarded {
            condition: opt(guard),
            target: target_ref_to_string(&target.target),
        },
        (ast::UsageKind::Fork, _) => control(ControlKind::Fork, u),
        (ast::UsageKind::Join, _) => control(ControlKind::Join, u),
        (ast::UsageKind::Merge, _) => control(ControlKind::Merge, u),
        (ast::UsageKind::Decide, _) => control(ControlKind::Decide, u),
        (ast::UsageKind::Attribute, _) if u.body.is_none() => ActionNode::Local {
            name: name_of(&u.declaration)?,
            type_name: first_typed_by(&u.declaration).0,
            value: u.value.as_deref().map(|v| formula(&v.expr)),
        },
        (ast::UsageKind::Action, _) => ActionNode::Perform(Box::new(lift_action_usage(u, dropped))),
        _ => return None,
    })
}

fn control(kind: ControlKind, u: &ast::Usage) -> ActionNode {
    ActionNode::Control {
        kind,
        name: name_of(&u.declaration).unwrap_or_default(),
    }
}

/// The parameters bound in the body of `u`, and its other members.
fn split_arguments(u: &ast::Usage, dropped: &mut Dropped) -> (Vec<Argument>, Vec<ast::Member>) {
    let mut arguments = Vec::new();
    let mut steps = Vec::new();
    for m in u.body.iter().flatten() {
        match &m.kind {
            ast::MemberKind::Usage(p) if p.prefix.direction.is_some() => {
                let direction = lift_direction(p.prefix.direction.unwrap());
                // `in x = 1`, and `in :>> x = 1`.
                let name = name_of(&p.declaration)
                    .or_else(|| all_redefines(&p.declaration).into_iter().next());
                match (name, &p.value) {
                    (Some(name), Some(v)) => arguments.push(Argument {
                        direction,
                        name,
                        value: formula(&v.expr),
                    }),
                    _ => dropped.push(("unbound parameter".into(), m.span.start as usize)),
                }
            }
            _ => steps.push(m.clone()),
        }
    }
    (arguments, steps)
}

/// An action usage: a part of an action definition, or an entry, do, exit or effect action.
pub(crate) fn lift_action_usage(u: &ast::Usage, dropped: &mut Dropped) -> ActionUsage {
    let mut au = ActionUsage {
        name: name_of(&u.declaration).unwrap_or_default(),
        references: reference_of(&u.declaration),
        type_name: first_typed_by(&u.declaration).0,
        multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
        redefines: all_redefines(&u.declaration),
        subsets: all_subsets(&u.declaration),
        ..ActionUsage::default()
    };
    if !matches!(u.detail, ast::UsageDetail::None) {
        au.body = BodyStep::sequence(lift_node(u, dropped).into_iter().collect());
        return au;
    }
    let (arguments, body) = split_arguments(u, dropped);
    au.arguments = arguments;
    lift_steps(&body, &mut au, dropped);
    au
}

/// Reads the members of an action's body: a list of steps where that is all it is.
pub(crate) fn lift_steps(body: &[ast::Member], au: &mut ActionUsage, dropped: &mut Dropped) {
    if !is_plain_body(body) {
        au.body = lift_body(body, &mut au.doc, dropped);
        return;
    }
    for m in body {
        match &m.kind {
            ast::MemberKind::Doc(d) => append_doc(&mut au.doc, &d.body),
            ast::MemberKind::Comment(c) => append_doc(&mut au.doc, &c.body),
            ast::MemberKind::Usage(u) if !is_done(m) => au.steps.push(ActionStep {
                name: name_of(&u.declaration).unwrap_or_default(),
                type_name: first_typed_by(&u.declaration).0,
                is_then: m.leading_then,
            }),
            ast::MemberKind::Usage(_) => au.has_done = true,
            _ => au.has_initial_start = true,
        }
    }
}

pub(crate) fn lift_transition(u: &ast::Usage, dropped: &mut Dropped) -> Option<Transition> {
    let ast::UsageDetail::Transition {
        source,
        trigger,
        guard,
        effect,
        target,
        ..
    } = &u.detail
    else {
        return None;
    };
    let mut t = Transition {
        name: name_of(&u.declaration),
        source: source.as_ref().map(target_ref_to_string)?,
        target: target.as_ref().map(|c| target_ref_to_string(&c.target))?,
        guard: guard.as_deref().map(formula),
        tbd: body_tbd_marks(u),
        ..Transition::default()
    };
    if let Some(ast::UsageDetail::Accept {
        payload: p,
        trigger,
        via,
    }) = trigger.as_deref()
    {
        (t.trigger_payload_name, t.trigger) = payload(p);
        t.timing = trigger.as_deref().map(lift_trigger);
        if via.is_some() {
            dropped.push(("accept ... via".into(), 0));
        }
        if t.timing.is_some() && t.trigger.take().is_some() {
            dropped.push(("name of a timed trigger".into(), 0));
        }
    }
    if let Some(e) = effect.as_deref() {
        let au = lift_action_usage(e, dropped);
        if au.references.is_some() && au.type_name.is_none() && au.body.is_empty() {
            t.effect = au.references;
        } else if au != ActionUsage::default() {
            t.effect_action = Some(au);
        }
    }
    for m in u.body.iter().flatten() {
        if let ast::MemberKind::Doc(d) = &m.kind {
            append_doc(&mut t.doc, &d.body);
        }
    }
    Some(t)
}
