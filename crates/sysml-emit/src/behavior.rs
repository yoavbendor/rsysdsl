//! Actions and states.

use sysml_ir::names::{escape_path, escape_qualified, escape_sysml_name};
use sysml_ir::*;

use crate::metadata::tbd;
use crate::text::*;

pub(crate) fn action_def(a: &ActionDef, t: &mut Text) {
    let head = definition(a.is_abstract, "action", &a.name, &a.specializes);
    t.element(head, |t| {
        for p in &a.params {
            let (name, ty) = (escape_sysml_name(&p.name), escape_qualified(&p.type_name));
            t.line(format!("{} {name} : {ty};", p.direction.keyword()));
        }
        t.doc(&a.doc);
        steps(&a.body, t);
        t.refinements(&a.refinements);
    });
}

fn steps(body: &[BodyStep], t: &mut Text) {
    for step in body {
        t.start(when(step.is_then, "then "));
        node(&step.node, t);
        t.push("\n");
    }
}

/// One step, without the end of its line.
fn node(node: &ActionNode, t: &mut Text) {
    match node {
        ActionNode::First(name) => t.push(format!("first {};", escape_path(name))),
        ActionNode::Succession { source, target } => {
            let first = with("first ", &source.as_deref().map(|s| escape_path(s) + " "));
            t.push(format!("{first}then {};", escape_path(target)));
        }
        ActionNode::Guarded { condition, target } => {
            let target = escape_path(target);
            t.push(match condition {
                Some(c) => format!("if {c} then {target};"),
                None => format!("else {target};"),
            });
        }
        ActionNode::Control { kind, name } => {
            t.push(format!("{}{};", kind.keyword(), with_name(name)))
        }
        ActionNode::Local {
            name,
            type_name,
            value,
        } => {
            let (name, ty) = (escape_sysml_name(name), of_type(type_name));
            t.push(format!("attribute {name}{ty}{};", with(" = ", value)));
        }
        ActionNode::Assign { target, value } => t.push(format!("assign {target} := {value};")),
        ActionNode::If { .. } | ActionNode::While { .. } | ActionNode::For { .. } => {
            control_flow(node, t)
        }
        ActionNode::Send { payload, via, to } => {
            let (payload, via) = (with(" ", payload), with(" via ", via));
            t.push(format!("send{payload}{via}{};", with(" to ", to)));
        }
        ActionNode::Accept { .. } => t.push(accept(node)),
        ActionNode::Perform(usage) => action_usage(usage, t),
    }
}

/// `if`, `while`, `loop` and `for`, with the steps in their braces.
fn control_flow(node: &ActionNode, t: &mut Text) {
    match node {
        ActionNode::If {
            condition,
            then_body,
            else_body,
        } => {
            t.push(format!("if {condition} "));
            t.braces(|t| steps(then_body, t));
            if let Some(body) = else_body {
                t.push(" else ");
                t.braces(|t| steps(body, t));
            }
        }
        ActionNode::While {
            condition,
            body,
            until,
        } => {
            t.push(match condition {
                Some(c) => format!("while {c} "),
                None => "loop ".to_string(),
            });
            t.braces(|t| steps(body, t));
            t.push(with(" until ", &until.as_ref().map(|u| format!("{u};"))));
        }
        ActionNode::For {
            var,
            sequence,
            body,
        } => {
            t.push(format!("for {} in {sequence} ", escape_sysml_name(var)));
            t.braces(|t| steps(body, t));
        }
        _ => {}
    }
}

/// `accept name : Item via port;`
fn accept(node: &ActionNode) -> String {
    let ActionNode::Accept {
        name,
        item_type,
        trigger,
        via,
    } = node
    else {
        return String::new();
    };
    let name = name.as_deref().map(escape_sysml_name);
    let item = item_type.as_deref().map(escape_qualified);
    let item = with(if name.is_some() { " : " } else { " " }, &item);
    let (name, trigger, via) = (with(" ", &name), with(" ", trigger), with(" via ", via));
    format!("accept{name}{item}{trigger}{via};")
}

/// `action name : Type { ... }` or `action name : Type;`, without the end of the line.
fn action_usage(a: &ActionUsage, t: &mut Text) {
    if !action(a, t) {
        t.push(";");
    }
}

/// The same without the `;`; `true` when it has a body.
fn action(a: &ActionUsage, t: &mut Text) -> bool {
    // `do act;`: with a name of its own, `do action name ::> act;`.
    let reference = a.references.as_deref().map(escape_path);
    let (name, reference) = match reference {
        Some(reference) if a.name.is_empty() => (reference, None),
        reference => (format!("action{}", with_name(&a.name)), reference),
    };
    let head = [
        name,
        mult(&a.multiplicity),
        of_type(&a.type_name),
        refs(":>", &a.subsets),
        refs(":>>", &a.redefines),
        with(" ::> ", &reference),
    ];
    t.push(head.concat());
    t.body(|t| {
        t.doc(&a.doc);
        for a in &a.arguments {
            let (direction, name) = (a.direction.keyword(), escape_sysml_name(&a.name));
            t.line(format!("{direction} {name} = {};", a.value));
        }
        steps(&a.body, t);
    })
}

pub(crate) fn perform_action(p: &PerformAction, t: &mut Text) {
    let detail = p.detail.clone().unwrap_or_default();
    let performed = ActionUsage {
        name: p.name.clone().unwrap_or_default(),
        references: p.references.clone(),
        type_name: p.action_type.clone(),
        redefines: p.redefines.clone(),
        ..detail
    };
    action_line("perform ", &Some(performed), t);
}

fn action_line(keyword: &str, a: &Option<ActionUsage>, t: &mut Text) {
    if let Some(a) = a {
        t.start(keyword);
        action_usage(a, t);
        t.push("\n");
    }
}

fn transition(tr: &Transition, t: &mut Text) {
    let name = with_name(tr.name.as_deref().unwrap_or_default());
    t.start(format!(
        "transition{name} first {}",
        escape_path(&tr.source)
    ));
    if let Some(trigger) = &tr.trigger {
        let payload = tr.trigger_payload_name.as_deref().map(escape_sysml_name);
        let payload = payload.map_or(String::new(), |name| format!("{name} : "));
        t.push(format!(" accept {payload}{}", escape_qualified(trigger)));
    }
    t.push(with(" accept ", &tr.timing));
    t.push(with(" if ", &tr.guard));
    if let Some(effect) = &tr.effect {
        t.push(format!(" do {effect}"));
    } else if let Some(effect) = &tr.effect_action {
        t.push(" do ");
        action(effect, t);
    }
    t.push(format!(" then {}", escape_path(&tr.target)));
    let has_body = t.body(|t| {
        t.doc(&tr.doc);
        tbd(&tr.tbd, t);
    });
    t.push(if has_body { "\n" } else { ";\n" });
}

/// What a state and a definition of one have in them.
struct StateBody<'a> {
    doc: &'a Option<String>,
    tbd: &'a [TbdMark],
    /// The part that a definition is about.
    target: &'a Option<String>,
    initial: &'a Option<String>,
    entry: &'a Option<ActionUsage>,
    during: &'a Option<ActionUsage>,
    exit: &'a Option<ActionUsage>,
    states: &'a [StateUsage],
    transitions: &'a [Transition],
}

impl StateBody<'_> {
    fn write(&self, t: &mut Text) {
        t.doc(self.doc);
        tbd(self.tbd, t);
        if let Some(target) = self.target {
            t.line(format!("ref part target : {};", escape_qualified(target)));
        }
        action_line("entry ", self.entry, t);
        // `entry; then <initial state>;`
        if let Some(initial) = self.initial {
            if self.entry.is_none() {
                t.line("entry;");
            }
            t.line(format!("then {};", escape_sysml_name(initial)));
        }
        action_line("do ", self.during, t);
        action_line("exit ", self.exit, t);
        self.states.iter().for_each(|s| state_usage(s, t));
        self.transitions.iter().for_each(|tr| transition(tr, t));
    }
}

/// A parallel state has braces even with nothing in them.
fn state(head: String, is_parallel: bool, body: StateBody<'_>, t: &mut Text) {
    match is_parallel {
        true => t.block(head + " parallel", |t| body.write(t)),
        false => t.element(head, |t| body.write(t)),
    }
}

pub(crate) fn state_usage(s: &StateUsage, t: &mut Text) {
    let (exhibit, name) = (when(s.is_exhibit, "exhibit "), escape_sysml_name(&s.name));
    let head = format!("{exhibit}state {name}{}", of_type(&s.type_name));
    let body = StateBody {
        doc: &s.doc,
        tbd: &s.tbd,
        target: &None,
        initial: &s.initial_state,
        entry: &s.entry_action,
        during: &s.do_action,
        exit: &s.exit_action,
        states: &s.states,
        transitions: &s.transitions,
    };
    state(head, s.is_parallel, body, t);
}

pub(crate) fn state_def(s: &StateDef, t: &mut Text) {
    let head = definition(s.is_abstract, "state", &s.name, &s.specializes);
    let body = StateBody {
        doc: &s.doc,
        tbd: &s.tbd,
        target: &s.subject_type,
        initial: &s.initial_state,
        entry: &s.entry_action,
        during: &s.do_action,
        exit: &s.exit_action,
        states: &s.states,
        transitions: &s.transitions,
    };
    state(head, s.is_parallel, body, t);
}
