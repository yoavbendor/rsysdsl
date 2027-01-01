//! State machines as WebAssembly: events, times, conditions, and the actions of the states.

use std::collections::BTreeMap;

use sysml_core::units::DimVal;
use sysml_ir::names::{last, path_names};
use sysml_ir::{
    ActionDef, ActionNode, ActionUsage, BodyStep, Formula, StateDef, StateUsage, Transition,
    TriggerKind,
};

use crate::check_types::SymIndex;
use crate::infer::unit_named;
use crate::wasm_encode::Body;
use crate::wasm_expr::{Gen, Place, Scope};
use crate::wasm_objects::{Objects, Slot};

/// So many transitions can follow each other in one step, before it is taken for an endless round.
const MOST_AT_ONCE: i32 = 64;

pub(crate) struct Machine<'a> {
    pub def: &'a StateDef,
    /// Layout/export name (`Mode` for single instance, `<Parent>_<child>_Mode` for multi-instance).
    pub name: String,
    /// Target object instance in `Objects::all`, if bound to a specific part instance.
    pub object: Option<usize>,
    pub modes: BTreeMap<String, i32>,
    /// Where the number of the current mode is.
    pub mode_at: u32,
    /// Where the seconds since the last transition are, if they matter.
    pub clock_at: Option<u32>,
}

impl<'a> Machine<'a> {
    pub fn new(def: &'a StateDef) -> Self {
        let modes = def.states.iter().map(|m| m.name.clone()).zip(0..);
        Self {
            def,
            name: def.name.clone(),
            object: None,
            modes: modes.collect(),
            mode_at: 0,
            clock_at: None,
        }
    }

    pub fn for_instance(def: &'a StateDef, label: &str, object: usize) -> Self {
        let mut m = Self::new(def);
        m.name = format!("{}_{}", label.replace("::", "_"), def.name);
        m.object = Some(object);
        m
    }

    pub fn initial(&self) -> i32 {
        let name = self.def.initial_state.as_ref();
        name.and_then(|n| self.modes.get(n)).copied().unwrap_or(0)
    }

    /// Whether something happens in it without an event.
    pub fn runs_by_itself(&self) -> bool {
        let has_do = self.def.states.iter().any(|m| m.do_action.is_some());
        has_do || self.def.transitions.iter().any(|t| t.timing.is_some())
    }

    fn mode(&self, name: &str) -> Option<&'a StateUsage> {
        self.def.states.iter().find(|m| m.name == name)
    }
}

/// Writes the machines of a model.
pub(crate) struct Machines<'g, 'm, 'a> {
    pub gen: &'g Gen<'m, 'a>,
    pub actions: BTreeMap<&'a str, &'a ActionDef>,
    pub events: &'g BTreeMap<String, i32>,
    /// The function that computes the values that are formulas.
    pub refresh: Option<u32>,
}

impl<'a> Machines<'_, '_, 'a> {
    /// `step_state_X(event) -> mode`
    pub fn on_event(&self, m: &Machine<'a>) -> Body {
        let mut b = Body::default();
        self.refresh(&mut b);
        for tr in &m.def.transitions {
            let event = tr.trigger.as_deref().and_then(|t| self.events.get(last(t)));
            let (Some(event), true) = (event, is_complete(m, tr)) else {
                continue;
            };
            is_in(m, &tr.source, &mut b);
            b.local_get(0);
            b.i32_const(*event);
            b.i32_eq();
            b.i32_and();
            let scope = self.scope(m, tr.trigger.as_deref(), tr.trigger_payload_name.as_deref());
            self.guard(&scope, tr, &mut b);
            b.if_void();
            self.go(m, tr, &mut b);
            b.i32_const(m.modes[&tr.target]);
            b.ret();
            b.end();
        }
        b.i32_const(0);
        b.i32_load(m.mode_at);
        b
    }

    /// What happens in a step of `dt` seconds (local 0): times and conditions, then what the state
    /// does.
    pub fn on_time(&self, m: &Machine<'a>) -> Body {
        let mut b = Body::default();
        let count = 1;
        b.add_local(1, crate::wasm_encode::ValType::I32);
        if let Some(clock) = m.clock_at {
            b.i32_const(0);
            b.i32_const(0);
            b.f64_load(clock);
            b.local_get(0);
            b.f64_add();
            b.f64_store(clock);
        }
        b.block_void();
        b.loop_void();
        for tr in &m.def.transitions {
            let (Some(_), true) = (&tr.timing, is_complete(m, tr)) else {
                continue;
            };
            is_in(m, &tr.source, &mut b);
            let scope = self.scope(m, None, None);
            self.is_time(m, &scope, tr, &mut b);
            b.i32_and();
            self.guard(&scope, tr, &mut b);
            b.if_void();
            self.go(m, tr, &mut b);
            b.local_get(count);
            b.i32_const(1);
            b.i32_add();
            b.local_tee(count);
            b.i32_const(MOST_AT_ONCE);
            b.i32_lt_s();
            b.br_if(1);
            b.br(2);
            b.end();
        }
        b.end();
        b.end();
        for mode in &m.def.states {
            let Some(action) = &mode.do_action else {
                continue;
            };
            is_in(m, &mode.name, &mut b);
            b.if_void();
            self.perform(m, action_name(action), &mut b);
            b.end();
        }
        b
    }

    /// The first state, with its entry action.
    pub fn begin(&self, m: &Machine<'a>, b: &mut Body) {
        b.i32_const(0);
        b.i32_const(m.initial());
        b.i32_store(m.mode_at);
        reset_clock(m, b);
        let initial = m.def.states.get(m.initial() as usize);
        if let Some(entry) = initial.and_then(|s| s.entry_action.as_ref()) {
            self.perform(m, action_name(entry), b);
        }
    }

    pub fn refresh(&self, b: &mut Body) {
        if let Some(function) = self.refresh {
            b.call(function);
        }
    }

    /// The names of a guard: the values of the part, and those of the event.
    fn scope(&self, m: &Machine<'a>, event: Option<&str>, payload: Option<&str>) -> Scope<'a> {
        let mut scope = Scope {
            elem: m.def.name.clone(),
            ..Scope::default()
        };
        if let Some(part) = m.def.subject_type.as_deref() {
            scope.object = m.object.or_else(|| self.gen.objects.of_def(part));
            let prefixes = ["target", "subject", "self"];
            scope.env.parts.extend(prefixes.map(|name| (name, part)));
        }
        if let Some(item) = event.and_then(|e| self.gen.objects.of_def(e)) {
            let prefix = format!("{}.", payload.unwrap_or("event"));
            scope.env.values = self.gen.units_of(item, &prefix);
            for (name, slot) in &self.gen.objects.all[item].values {
                let place = Place::Slot(*slot);
                scope.bound.insert(format!("{prefix}{name}"), place);
            }
        }
        scope
    }

    fn guard(&self, scope: &Scope<'a>, tr: &'a Transition, b: &mut Body) {
        if let Some(guard) = &tr.guard {
            self.gen.condition(scope, guard, true, b);
            b.i32_and();
        }
    }

    fn is_time(&self, m: &Machine<'a>, scope: &Scope<'a>, tr: &'a Transition, b: &mut Body) {
        match (&tr.timing, m.clock_at) {
            (Some(t), _) if t.kind == TriggerKind::When => {
                self.gen.condition(scope, &t.expr, true, b)
            }
            (Some(t), Some(clock)) if t.kind == TriggerKind::After => {
                b.i32_const(0);
                b.f64_load(clock);
                self.gen.formula(scope, &t.expr, DimVal::from_unit("s"), b);
                // The sum of the steps can be a little less than the time.
                b.f64_const(1e-9);
                b.f64_sub();
                b.f64_ge();
            }
            _ => {
                let problem = format!("`{}` -> `{}` is at a time of day", tr.source, tr.target);
                self.gen.problem(scope, problem);
                b.i32_const(0);
            }
        }
    }

    /// Exit action, effect, entry action.
    fn go(&self, m: &Machine<'a>, tr: &'a Transition, b: &mut Body) {
        let exit = m.mode(&tr.source).and_then(|s| s.exit_action.as_ref());
        let entry = m.mode(&tr.target).and_then(|s| s.entry_action.as_ref());
        if let Some(exit) = exit {
            self.perform(m, action_name(exit), b);
        }
        b.i32_const(0);
        b.i32_const(m.modes[&tr.target]);
        b.i32_store(m.mode_at);
        reset_clock(m, b);
        let declared = tr.effect_action.as_ref().map(action_name);
        if let Some(effect) = tr.effect.as_deref().or(declared) {
            self.perform(m, effect, b);
        }
        if let Some(entry) = entry {
            self.perform(m, action_name(entry), b);
        }
    }

    fn perform(&self, m: &Machine<'a>, name: &str, b: &mut Body) {
        let mut scope = self.scope(m, None, None);
        let Some(action) = self.actions.get(last(name)) else {
            return self
                .gen
                .problem(&scope, format!("the action `{name}` is not in the model"));
        };
        scope.elem.clone_from(&action.name);
        let param = action.params.first();
        if let Some((name, def)) =
            param.and_then(|p| Some((p.name.as_deref()?, p.type_name.as_deref()?)))
        {
            scope.object = subject(self.gen.idx, self.gen.objects, scope.object, def);
            scope.env.parts = vec![(name, def), ("self", def), ("target", def)];
        }
        self.steps(&scope, &action.body, true, b);
    }

    /// Values that a step sets become "not a number" where `is_known` is false: after a step that is
    /// not simulated, nothing may look like a result.
    fn steps(&self, scope: &Scope<'a>, steps: &'a [BodyStep], is_known: bool, b: &mut Body) {
        let mut is_known = is_known;
        for (i, step) in steps.iter().enumerate() {
            match &step.node {
                node if is_begin_or_end(node, i, steps.len()) => {}
                ActionNode::Perform(usage) if is_only_a_name(usage) => {
                    let name = &usage.name;
                    let problem = format!("the step `{name}` has only a name: it changes nothing");
                    self.gen.problem(scope, problem);
                }
                ActionNode::Assign { target, value } => {
                    self.assign(scope, target, is_known.then_some(value), b);
                }
                ActionNode::If {
                    condition,
                    then_body,
                    else_body,
                } => {
                    let other = else_body.as_deref().unwrap_or_default();
                    if is_known {
                        self.gen.condition(scope, condition, true, b);
                        b.if_void();
                        self.steps(scope, then_body, true, b);
                        b.else_op();
                        self.steps(scope, other, true, b);
                        b.end();
                    } else {
                        self.steps(scope, then_body, false, b);
                        self.steps(scope, other, false, b);
                    }
                }
                node => {
                    let problem =
                        "a step that is neither an assignment nor an `if` is not simulated, \
                                   nor is what comes after it";
                    self.gen.problem(scope, problem.into());
                    is_known = false;
                    if let ActionNode::While { body, .. } | ActionNode::For { body, .. } = node {
                        self.steps(scope, body, false, b);
                    }
                }
            }
        }
    }

    /// `target := value`, or not a number without a `value`.
    fn assign(
        &self,
        scope: &Scope<'a>,
        target: &'a Formula,
        value: Option<&'a Formula>,
        b: &mut Body,
    ) {
        let names = path_names(target.as_str());
        let path: Vec<String> = names.iter().map(|s| s.trim().into()).collect();
        let Some(Place::Slot(slot)) = self.gen.place(scope, &path) else {
            let problem = format!("`{}` is no value of the part", target.as_str());
            return self.gen.problem(scope, problem);
        };
        b.i32_const(0);
        match value {
            Some(value) => {
                let unit = unit_named(Some(self.gen.objects.slots[slot].unit));
                self.gen.formula(scope, value, unit, b);
            }
            None => b.f64_const(f64::NAN),
        }
        b.f64_store(Slot::offset(slot));
        self.refresh(b);
    }
}

/// `first start;` as the first, and `then done;` as the last of `count` steps.
fn is_begin_or_end(node: &ActionNode, i: usize, count: usize) -> bool {
    match node {
        ActionNode::First(name) => i == 0 && name == "start",
        ActionNode::Succession { source, target } => {
            i + 1 == count && source.is_none() && target == "done"
        }
        _ => false,
    }
}

/// `then action warmUp;`
fn is_only_a_name(usage: &ActionUsage) -> bool {
    let only = ActionUsage {
        name: usage.name.clone(),
        doc: usage.doc.clone(),
        ..ActionUsage::default()
    };
    *usage == only
}

/// The part that an action on a `def` changes: that of the machine, if it is one.
fn subject(
    idx: &SymIndex<'_>,
    objects: &Objects<'_, '_>,
    of_machine: Option<usize>,
    def: &str,
) -> Option<usize> {
    let fits = |o: &usize| idx.specializes_or_eq(objects.all[*o].def, def);
    of_machine.filter(fits).or_else(|| objects.of_def(def))
}

fn is_complete(m: &Machine<'_>, tr: &Transition) -> bool {
    m.modes.contains_key(&tr.source) && m.modes.contains_key(&tr.target)
}

fn is_in(m: &Machine<'_>, mode: &str, b: &mut Body) {
    b.i32_const(0);
    b.i32_load(m.mode_at);
    b.i32_const(m.modes[mode]);
    b.i32_eq();
}

fn reset_clock(m: &Machine<'_>, b: &mut Body) {
    if let Some(clock) = m.clock_at {
        b.i32_const(0);
        b.f64_const(0.0);
        b.f64_store(clock);
    }
}

fn action_name(action: &ActionUsage) -> &str {
    let named = action.references.as_deref().or(action.type_name.as_deref());
    named.unwrap_or(&action.name)
}
