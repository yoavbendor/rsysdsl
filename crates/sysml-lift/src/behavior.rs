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
    for m in u.body.iter().flatten() {
        if let ast::MemberKind::Doc(_) | ast::MemberKind::Comment(_) = &m.kind {
            let what = "documentation of an `if` or a loop";
            dropped.push((what.into(), m.span.start as usize));
        }
    }
    let mut no_doc = None;
    lift_body(u.body.as_deref().unwrap_or(&[]), &mut no_doc, dropped)
}

fn lift_node(u: &ast::Usage, dropped: &mut Dropped) -> Option<ActionNode> {
    use ast::UsageKind::*;
    // `action a accept X;`: an action with one step.
    let is_step = matches!(
        u.kind,
        Accept | Send | Assign | IfNode | WhileLoop | ForLoop
    );
    if is_step && u.declaration != ast::FeatureDeclaration::default() {
        let action = lift_action_usage(u, dropped);
        return Some(ActionNode::Perform(Box::new(action)));
    }
    statement(u, dropped)
}

fn statement(u: &ast::Usage, dropped: &mut Dropped) -> Option<ActionNode> {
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
        _ => return control_flow(u, dropped),
    })
}

/// What decides which step comes next.
fn control_flow(u: &ast::Usage, dropped: &mut Dropped) -> Option<ActionNode> {
    let opt = |e: &Option<Box<ast::Expr>>| e.as_deref().map(formula);
    Some(match &u.detail {
        ast::UsageDetail::IfNode {
            cond,
            then_body,
            else_body,
        } => ActionNode::If {
            condition: formula(cond),
            then_body: nested(then_body, dropped),
            else_body: else_body.as_deref().and_then(|e| match e.kind {
                ast::UsageKind::IfNode => {
                    lift_node(e, dropped).map(|n| BodyStep::sequence(vec![n]))
                }
                _ => Some(nested(e, dropped)),
            }),
        },
        ast::UsageDetail::WhileLoop { cond, body, until } => ActionNode::While {
            condition: opt(cond),
            body: nested(body, dropped),
            until: opt(until),
        },
        ast::UsageDetail::ForLoop { var, seq, body } => ActionNode::For {
            var: name_of(var)?,
            sequence: formula(seq),
            body: nested(body, dropped),
        },
        ast::UsageDetail::Succession { source, target } => ActionNode::Succession {
            source: (source.as_deref())
                .filter(|s| !s.target.is_unspelled())
                .map(|s| target_ref_to_string(&s.target)),
            target: target_ref_to_string(&target.target),
        },
        ast::UsageDetail::Transition {
            source: None,
            trigger: None,
            effect: None,
            guard,
            target: Some(target),
            is_default,
        } if *is_default || guard.is_some() => ActionNode::Guarded {
            condition: opt(guard),
            target: target_ref_to_string(&target.target),
        },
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
                for inside in p.body.iter().flatten() {
                    dropped.push(("member of a parameter".into(), inside.span.start as usize));
                }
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
        au.body = BodyStep::sequence(statement(u, dropped).into_iter().collect());
        return au;
    }
    let (arguments, body) = split_arguments(u, dropped);
    au.arguments = arguments;
    au.body = lift_body(&body, &mut au.doc, dropped);
    au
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
        let mut au = lift_action_usage(e, dropped);
        let references = au.references.take();
        if au == ActionUsage::default() {
            t.effect = references;
        } else {
            t.effect_action = Some(ActionUsage { references, ..au });
        }
    }
    for m in u.body.iter().flatten() {
        if let ast::MemberKind::Doc(d) = &m.kind {
            append_doc(&mut t.doc, &d.body);
        }
    }
    Some(t)
}
