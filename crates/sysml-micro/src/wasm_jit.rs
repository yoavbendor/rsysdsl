//! Direct `sysml-ir -> raw .wasm` behavioral JIT compiler (zero `rustc`, zero LLVM).
//!
//! Compiles attributes, `calc` functions, `rate_of` laws (4th-order Runge-Kutta), `state` machines
//! with events, times and conditions, `action` assignments, and requirements straight into a
//! standalone WebAssembly 1.0 module in < 1 ms.
//!
//! What it cannot compute it names ([`WasmLayout::problems`]), and gives no number for.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sysml_core::units::DimVal;
use sysml_ir::expr::Expr;
use sysml_ir::names::last;
use sysml_ir::scope::{unique_names, Scoped};
use sysml_ir::{ActionNode, BodyStep, CalcDef, Formula, Model, RequirementDef, SatisfyStmt};

use crate::check_types::SymIndex;
use crate::infer::{unit_named, CalcSigs};
use crate::lower::ProgramMeta;
use crate::subject::{self, reads_subject};
use crate::wasm_encode::{Body, FuncType, ValType, WasmModule};
use crate::wasm_expr::{convert, names_in, require_math, Gen, Place, Scope, SimProblem};
use crate::wasm_machine::{Machine, Machines};
use crate::wasm_math::MathLib;
use crate::wasm_objects::{Kind, Objects, Slot, Start};

/// Linear memory map emitted alongside `.wasm` bytes so hosts/UIs can read/write signals.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WasmLayout {
    /// Byte offset (`f64`, 8-byte aligned) for `<Type>::<attr>` slots, with the package before if
    /// two packages have a `<Type>`.
    pub attrs: BTreeMap<String, u32>,
    /// Byte offset (`f64`, 8-byte aligned) for `<Assembly>::<child>::<attr>` instance slots.
    #[serde(default)]
    pub instances: BTreeMap<String, u32>,
    /// The unit of each value of `attrs` and `instances` that has one.
    #[serde(default)]
    pub units: BTreeMap<String, String>,
    /// Byte offset (`i32`, 4-byte aligned) for each `StateDef` current-mode slot.
    pub states: BTreeMap<String, u32>,
    /// Mode name -> numeric state ID for each `StateDef`.
    pub state_modes: BTreeMap<String, BTreeMap<String, i32>>,
    /// Trigger event name -> numeric event ID.
    pub events: BTreeMap<String, i32>,
    /// Exported WASM function names.
    pub exports: Vec<String>,
    /// Attributes of requirements that take their value from the design. They are not read.
    #[serde(default)]
    pub bound: Vec<String>,
    /// Values that the model does not give: they begin with 0.
    #[serde(default)]
    pub no_value: Vec<String>,
    /// What is not simulated. Whatever depends on it is not a number (NaN).
    #[serde(default)]
    pub problems: Vec<SimProblem>,
    /// Values that are computed from themselves.
    #[serde(default)]
    pub cycles: Vec<SimProblem>,
    /// Missing/TBD value keys actually read by each requirement (`req_name -> [keys]`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub req_missing: BTreeMap<String, Vec<String>>,
    /// Requirements with a condition that reads no value of the design, so that nothing can break it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_linked: Vec<String>,
    /// The same, but a verification case is said to check them. A run knows nothing about them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checked_elsewhere: Vec<String>,
    /// The key of each value by the place of its part, where that is the only one of its kind:
    /// `Unit::motor::power` is `Motor::power`.
    #[serde(skip)]
    pub by_place: BTreeMap<String, String>,
    /// Values that are computed from one that the model does not give.
    #[serde(skip)]
    pub(crate) uncertain: BTreeSet<String>,
}

/// Compiled WebAssembly binary and its linear-memory layout metadata.
#[derive(Debug, Clone)]
pub struct CompiledWasm {
    pub bytes: Vec<u8>,
    pub layout: WasmLayout,
}

const PAGE: u32 = 65536;

/// Compile all behavioral elements of `model` directly to a standalone `.wasm` module. The model
/// does not say in which units its `calc`s compute, so they get their arguments as they are.
pub fn compile_ir_to_wasm(model: &Model) -> CompiledWasm {
    compile_program(model, &ProgramMeta::default())
}

pub(crate) fn compile_program(model: &Model, meta: &ProgramMeta) -> CompiledWasm {
    let scoped = unique_names(model);
    let calcs = meta.named_as_in(&scoped).calc_sigs;
    let idx = SymIndex::build(&scoped.model);
    let objects = Objects::new(&idx);
    Compiler::new(&idx, &objects, &calcs).compile(&scoped)
}

/// The functions of the program, while they are written.
struct Compiler<'m, 'a> {
    gen: Gen<'m, 'a>,
    machines: Vec<Machine<'a>>,
    events: BTreeMap<String, i32>,
    module: WasmModule,
    exports: Vec<String>,
    /// Size of the memory in use.
    memory: u32,
}

impl<'m, 'a> Compiler<'m, 'a> {
    fn new(idx: &'m SymIndex<'a>, objects: &'m Objects<'m, 'a>, calcs: &'a CalcSigs) -> Self {
        let mut machines = Vec::new();
        for (_, s) in &idx.user_states {
            let parts = s.subject_type.as_deref().map(|part| objects.apart(part));
            match parts.unwrap_or_default().as_slice() {
                [] => machines.push(Machine::new(s)),
                [only] => machines.push(Machine {
                    object: Some(*only),
                    ..Machine::new(s)
                }),
                several => machines.extend(
                    several
                        .iter()
                        .map(|part| Machine::for_instance(s, &objects.label(*part), *part)),
                ),
            }
        }
        let mut memory = Slot::offset(objects.slots.len());
        for m in machines.iter_mut().filter(|m| m.runs_by_itself()) {
            m.clock_at = Some(memory);
            memory += 8;
        }
        for m in &mut machines {
            m.mode_at = memory;
            memory += 4;
        }
        Self {
            gen: Gen {
                idx,
                objects,
                calcs,
                calc_fns: BTreeMap::new(),
                math: math_of(idx),
                problems: RefCell::default(),
                read: RefCell::default(),
            },
            machines,
            events: events_of(idx),
            module: WasmModule::new(memory / PAGE + 1),
            exports: vec!["memory".into()],
            memory,
        }
    }

    fn compile(mut self, scoped: &Scoped<'_>) -> CompiledWasm {
        let formulas = Formulas::new(&self.gen);
        let init = self.reserve(&[], &[], Some("init_defaults"));
        self.gen.math.emit(&mut self.module);
        self.calcs();
        let refresh = (!formulas.live.is_empty()).then(|| {
            let mut b = Body::default();
            formulas.live.iter().for_each(|s| self.compute(*s, &mut b));
            self.add(&[], &[], None, b)
        });
        let reqs = self.requirements(refresh);
        let check = emit_check_all_reqs(&mut self.module, &reqs.functions, &mut self.exports);
        let ticks = self.machines(refresh, init, &formulas);
        let step = self.rk4_step(refresh, &ticks);
        emit_run_steps(&mut self.module, step, check, &mut self.exports);
        let layout = self.layout(scoped, reqs, &formulas);
        CompiledWasm {
            bytes: self.module.finish(),
            layout,
        }
    }

    fn reserve(&mut self, params: &[ValType], results: &[ValType], name: Option<&str>) -> u32 {
        let ty = self.module.intern_type(FuncType {
            params: params.to_vec(),
            results: results.to_vec(),
        });
        self.exports.extend(name.map(String::from));
        self.module.reserve_func(ty, name)
    }

    fn add(&mut self, params: &[ValType], results: &[ValType], name: Option<&str>, b: Body) -> u32 {
        let function = self.reserve(params, results, name);
        self.module.set_func_body(function, b);
        function
    }

    fn calcs(&mut self) {
        let idx = self.gen.idx;
        for (_, c) in &idx.user_calcs {
            if is_part_param_calc(idx, c) {
                continue;
            }
            let params = vec![ValType::F64; c.params.len()];
            let name = format!("calc_{}", c.name);
            let function = self.reserve(&params, &[ValType::F64], Some(&name));
            self.gen.calc_fns.insert(&c.name, function);
        }
        for (_, c) in &idx.user_calcs {
            if is_part_param_calc(idx, c) {
                continue;
            }
            let b = calc_body(&self.gen, c);
            self.module
                .set_func_body(self.gen.calc_fns[c.name.as_str()], b);
        }
    }

    /// Stores the value of a slot that is a formula.
    fn compute(&self, slot: usize, b: &mut Body) {
        let it = &self.gen.objects.slots[slot];
        let Start::Formula(formula) = it.start else {
            return;
        };
        let mut scope = self.gen.scope_of(it.owner);
        scope.elem.clone_from(&it.key);
        b.i32_const(0);
        self.gen
            .formula(&scope, formula, unit_named(Some(it.unit)), b);
        b.f64_store(Slot::offset(slot));
    }

    /// `req_X() -> 0 | 1` for each requirement.
    fn requirements(&mut self, refresh: Option<u32>) -> Requirements {
        let mut out = Requirements::default();
        let idx = self.gen.idx;
        for (_, req) in &idx.user_reqs {
            let scopes = requirement_scopes(&self.gen, req);
            let mut b = Body::default();
            if let Some(function) = refresh {
                b.call(function);
            }
            let saved_read = std::mem::take(&mut *self.gen.read.borrow_mut());
            b.i32_const(1);
            for scope in &scopes {
                self.gen.requirement(scope, req, &mut b);
                b.i32_and();
                let bound = scope.bound.iter();
                out.bound
                    .extend(bound.filter_map(|(name, place)| match place {
                        Place::Formula(_) => None,
                        _ => Some(format!("{}::{name}", req.name)),
                    }));
            }
            let reads = std::mem::replace(&mut *self.gen.read.borrow_mut(), saved_read);
            self.gen.read.borrow_mut().extend(reads.iter().copied());
            if !self.is_linked(req, &scopes, &reads) {
                match idx.verified.contains(req.name.as_str()) {
                    true => out.checked_elsewhere.push(req.name.clone()),
                    false => {
                        out.not_linked.push(req.name.clone());
                        b.i32_const(0);
                        b.i32_and();
                    }
                }
            }
            let missing: Vec<usize> = reads
                .into_iter()
                .filter(|&slot| {
                    let it = &self.gen.objects.slots[slot];
                    matches!(it.start, Start::Missing)
                        && self.gen.objects.all[it.owner].kind != Kind::Item
                })
                .collect();
            if !missing.is_empty() {
                out.missing.insert(req.name.clone(), missing);
            }
            let name = format!("req_{}", req.name);
            let function = self.add(&[], &[ValType::I32], Some(&name), b);
            out.functions.push(function);
        }
        out
    }

    /// Whether the design, or what was measured on it, can break `req`, whose conditions read `reads`.
    fn is_linked(
        &self,
        req: &RequirementDef,
        scopes: &[Scope<'_>],
        reads: &BTreeSet<usize>,
    ) -> bool {
        let objects = self.gen.objects;
        let is_of_part = |slot: &usize| objects.all[objects.slots[*slot].owner].kind == Kind::Part;
        let is_told = |s: &Scope<'_>| s.bound.values().any(|p| matches!(p, Place::Nothing));
        let of_req = req.attributes.iter().filter(|a| a.is_evidence);
        let measured: Vec<_> = of_req.filter_map(|a| a.known_as()).collect();
        let is_measured = |slot: &usize| measured.contains(&last(&objects.slots[*slot].key));
        req.require_constraints.is_empty()
            || reads.iter().any(is_measured)
            || reads.iter().any(is_of_part)
            || scopes.iter().any(is_told)
    }

    /// The functions for events, `init_defaults`, and those that are called in each step.
    fn machines(&mut self, refresh: Option<u32>, init: u32, formulas: &Formulas) -> Vec<u32> {
        let actions = self.gen.idx.user_actions.iter();
        let events = std::mem::take(&mut self.events);
        let writer = Machines {
            gen: &self.gen,
            actions: actions.map(|(_, a)| (a.name.as_str(), *a)).collect(),
            events: &events,
            refresh,
        };
        let mut begin = Body::default();
        for (slot, it) in self.gen.objects.slots.iter().enumerate() {
            let value = match it.start {
                Start::Number(n) => n,
                Start::Formula(_) if formulas.is_cyclic(slot) => f64::NAN,
                _ => 0.0,
            };
            begin.i32_const(0);
            begin.f64_const(value);
            begin.f64_store(Slot::offset(slot));
        }
        formulas
            .order
            .iter()
            .for_each(|s| self.compute(*s, &mut begin));
        let (mut steps, mut ticks) = (Vec::new(), Vec::new());
        for m in &self.machines {
            writer.begin(m, &mut begin);
            steps.push((format!("step_state_{}", m.name), writer.on_event(m)));
            if m.runs_by_itself() {
                ticks.push(writer.on_time(m));
            }
        }
        self.events = events;
        self.module.set_func_body(init, begin);
        for (name, body) in steps {
            self.add(&[ValType::I32], &[ValType::I32], Some(&name), body);
        }
        let ticks = ticks.into_iter();
        ticks
            .map(|body| self.add(&[ValType::F64], &[], None, body))
            .collect()
    }

    /// `rk4_step(dt)`: the laws, then the machines.
    fn rk4_step(&mut self, refresh: Option<u32>, ticks: &[u32]) -> u32 {
        let mut laws = Law::all(&self.gen);
        for law in &mut laws {
            if let Some((object, def)) = law.part_target {
                let body = part_law_body(&self.gen, law.calc, object, def, law.slot);
                law.part_fn = Some(self.add(&[], &[ValType::F64], None, body));
            }
        }
        let mut b = Body::default();
        if !laws.is_empty() {
            b.add_local((laws.len() * 5) as u32, ValType::F64);
        }
        let refresh = |b: &mut Body| refresh.into_iter().for_each(|f| b.call(f));
        refresh(&mut b);
        if !laws.is_empty() {
            emit_coupled_rk4(&self.gen, &laws, &refresh, &mut b);
        }
        for tick in ticks {
            b.local_get(0);
            b.call(*tick);
        }
        self.add(&[ValType::F64], &[], Some("rk4_step"), b)
    }

    fn layout(&self, scoped: &Scoped<'_>, reqs: Requirements, formulas: &Formulas) -> WasmLayout {
        let objects = self.gen.objects;
        let readable = |p: SimProblem| SimProblem {
            element: scoped.readable(&p.element),
            problem: scoped.readable(&p.problem),
        };
        let mut out = WasmLayout {
            events: self.events.clone(),
            exports: self.exports.clone(),
            bound: reqs.bound.iter().map(|b| scoped.readable(b)).collect(),
            problems: self
                .gen
                .problems
                .borrow()
                .iter()
                .cloned()
                .map(readable)
                .collect(),
            req_missing: self.readable_req_missing(scoped, reqs.missing),
            not_linked: reqs.not_linked,
            checked_elsewhere: reqs.checked_elsewhere,
            by_place: by_place(objects, scoped),
            ..WasmLayout::default()
        };
        debug_assert!(self.memory >= Slot::offset(objects.slots.len()));
        for (slot, it) in objects.slots.iter().enumerate() {
            let (key, owner) = (scoped.readable(&it.key), &objects.all[it.owner]);
            let is_read = self.gen.read.borrow().contains(&slot);
            if formulas.uncertain.contains(&slot) {
                out.uncertain.insert(key.clone());
            }
            if formulas.is_cyclic(slot) {
                out.cycles.push(SimProblem {
                    element: key.clone(),
                    problem: format!("`{key}` is computed from itself"),
                });
            }
            if it.is_hidden && !is_read {
                continue;
            }
            if matches!(it.start, Start::Missing) && owner.kind != Kind::Item {
                out.no_value.push(key.clone());
            }
            if !it.unit.is_empty() {
                out.units.insert(key.clone(), it.unit.to_string());
            }
            let of_kind = if owner.is_instance {
                &mut out.instances
            } else {
                &mut out.attrs
            };
            of_kind.insert(key, Slot::offset(slot));
        }
        for m in &self.machines {
            out.states.insert(m.name.clone(), m.mode_at);
            out.state_modes.insert(m.name.clone(), m.modes.clone());
        }
        out
    }

    fn readable_req_missing(
        &self,
        scoped: &Scoped<'_>,
        raw: BTreeMap<String, Vec<usize>>,
    ) -> BTreeMap<String, Vec<String>> {
        raw.into_iter()
            .map(|(req, slots)| {
                let keys = slots
                    .into_iter()
                    .map(|s| scoped.readable(&self.gen.objects.slots[s].key))
                    .collect();
                (req, keys)
            })
            .collect()
    }
}

/// The functions `req_X`, and what is to be known about the requirements.
#[derive(Default)]
struct Requirements {
    functions: Vec<u32>,
    /// `Limit::actual`: takes its value from the design.
    bound: BTreeSet<String>,
    /// The values without a number that each reads.
    missing: BTreeMap<String, Vec<usize>>,
    not_linked: Vec<String>,
    checked_elsewhere: Vec<String>,
}

/// The values that are formulas.
#[derive(Default)]
struct Formulas {
    /// Each after those that it reads.
    order: Vec<usize>,
    /// Those that follow what they are computed from. The others are where a law or an action
    /// begins, or have only numbers in them.
    live: Vec<usize>,
    cycles: BTreeSet<usize>,
    /// Those that need a value that the model does not give.
    uncertain: BTreeSet<usize>,
}

impl Formulas {
    fn new(gen: &Gen<'_, '_>) -> Self {
        let mut out = Self::default();
        let slots = &gen.objects.slots;
        let mut reads: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (slot, it) in slots.iter().enumerate() {
            let Start::Formula(formula) = it.start else {
                continue;
            };
            let mut names = Vec::new();
            if let Ok(tree) = formula.tree() {
                names_in(tree, &mut names);
            }
            let scope = gen.scope_of(it.owner);
            let places = names.into_iter().filter_map(|n| gen.place(&scope, n));
            let read = places.filter_map(|p| match p {
                Place::Slot(slot) => Some(slot),
                _ => None,
            });
            reads.insert(slot, read.collect());
        }
        for slot in reads.keys() {
            out.visit(*slot, &reads, &mut Vec::new());
        }
        for slot in &out.order {
            let is_open =
                |s: &usize| matches!(slots[*s].start, Start::Missing) || out.uncertain.contains(s);
            if reads[slot].iter().any(is_open) {
                out.uncertain.insert(*slot);
            }
        }
        let changed = changed_by_behavior(gen);
        let is_live = |s: &&usize| !changed.contains(s) && !reads[s].is_empty();
        out.live = out.order.iter().filter(is_live).copied().collect();
        out
    }

    fn visit(&mut self, slot: usize, reads: &BTreeMap<usize, Vec<usize>>, open: &mut Vec<usize>) {
        if let Some(start) = open.iter().position(|s| *s == slot) {
            self.cycles.extend(&open[start..]);
            return;
        }
        let Some(inner) = reads.get(&slot) else {
            return;
        };
        if self.order.contains(&slot) || self.cycles.contains(&slot) {
            return;
        }
        open.push(slot);
        inner.iter().for_each(|s| self.visit(*s, reads, open));
        open.pop();
        if !self.cycles.contains(&slot) {
            self.order.push(slot);
        }
    }

    fn is_cyclic(&self, slot: usize) -> bool {
        self.cycles.contains(&slot)
    }
}

/// The values that a law or an action changes.
fn changed_by_behavior(gen: &Gen<'_, '_>) -> BTreeSet<usize> {
    let (idx, objects) = (gen.idx, gen.objects);
    let mut out: BTreeSet<usize> = Law::all(gen).iter().map(|l| l.slot).collect();
    for (_, action) in &idx.user_actions {
        let param = action.params.first();
        let Some(def) = param.and_then(|p| p.type_name.as_deref()) else {
            continue;
        };
        let name = param.and_then(|p| p.name.as_deref()).unwrap_or_default();
        for step in &action.body {
            let ActionNode::Assign { target, .. } = &step.node else {
                continue;
            };
            let path: Vec<&str> = target.split('.').map(str::trim).collect();
            let path = path.strip_prefix(&[name]).unwrap_or(&path);
            let parts = objects.that_are(def).into_iter();
            out.extend(parts.filter_map(|o| objects.slot(o, path)));
        }
    }
    out
}

/// [`WasmLayout::by_place`].
fn by_place(objects: &Objects<'_, '_>, scoped: &Scoped<'_>) -> BTreeMap<String, String> {
    let key = |slot: usize| scoped.readable(&objects.slots[slot].key);
    let all = objects.only_ones().into_iter();
    all.map(|(place, slot)| (scoped.readable(&place), key(slot)))
        .collect()
}

fn events_of(idx: &SymIndex<'_>) -> BTreeMap<String, i32> {
    let mut out = BTreeMap::new();
    let transitions = idx.user_states.iter().flat_map(|(_, s)| &s.transitions);
    for event in transitions.filter_map(|t| t.trigger.as_deref()) {
        let id = out.len() as i32 + 1;
        out.entry(last(event).to_string()).or_insert(id);
    }
    out
}

fn formulas_of_steps<'a>(steps: &'a [BodyStep], out: &mut Vec<&'a Formula>) {
    for step in steps {
        match &step.node {
            ActionNode::Assign { value, .. } => out.push(value),
            ActionNode::If {
                condition,
                then_body,
                else_body,
            } => {
                out.push(condition);
                formulas_of_steps(then_body, out);
                formulas_of_steps(else_body.as_deref().unwrap_or_default(), out);
            }
            _ => {}
        }
    }
}

/// The library functions that the formulas of the model use.
fn math_of(idx: &SymIndex<'_>) -> MathLib {
    let mut formulas: Vec<&Formula> = Vec::new();
    for (_, c) in &idx.user_calcs {
        formulas.extend(c.locals.iter().map(|l| &l.expr));
        formulas.push(&c.result_expr);
    }
    for (_, r) in &idx.user_reqs {
        formulas.extend(r.require_constraints.iter().chain(&r.assume_constraints));
        formulas.extend(r.attributes.iter().filter_map(|a| a.value.as_ref()));
    }
    for part in idx.parts.values() {
        let usages = part.parts.iter().flat_map(|p| &p.attributes);
        let attributes = part.attributes.iter().chain(usages);
        formulas.extend(attributes.filter_map(|a| a.value.as_ref()));
    }
    for t in idx.user_states.iter().flat_map(|(_, s)| &s.transitions) {
        formulas.extend(&t.guard);
        formulas.extend(t.timing.as_ref().map(|t| &t.expr));
    }
    for (_, action) in &idx.user_actions {
        formulas_of_steps(&action.body, &mut formulas);
    }
    let mut math = MathLib::default();
    let trees = formulas.into_iter().filter_map(|f| f.tree().ok());
    trees.for_each(|tree: &Expr| require_math(tree, &mut math));
    math
}

fn calc_body<'a>(gen: &Gen<'_, 'a>, c: &'a CalcDef) -> Body {
    let mut b = Body::default();
    let mut scope = Scope {
        elem: c.name.clone(),
        ..Scope::default()
    };
    let sig = gen.calcs.get(&c.name);
    let count = c.params.len();
    for (i, p) in c.params.iter().enumerate() {
        let unit = sig
            .and_then(|s| s.params.get(i))
            .map(|(_, unit)| unit.as_str());
        let unit = unit.map_or(DimVal::UNKNOWN, |u| unit_named(Some(u)));
        scope.env.values.insert(p.name.clone(), unit);
        scope.bound.insert(p.name.clone(), Place::Local(i as u32));
    }
    if !c.locals.is_empty() {
        b.add_local(c.locals.len() as u32, ValType::F64);
    }
    for (i, local) in c.locals.iter().enumerate() {
        let unit = local
            .expr
            .tree()
            .map_or(DimVal::UNKNOWN, |e| gen.unit(&scope, e));
        gen.formula(&scope, &local.expr, unit, &mut b);
        let index = (count + i) as u32;
        b.local_set(index);
        scope.env.values.insert(local.name.clone(), unit);
        scope.bound.insert(local.name.clone(), Place::Local(index));
    }
    let returns = sig.map_or(DimVal::UNKNOWN, |s| unit_named(Some(&s.returns)));
    gen.formula(&scope, &c.result_expr, returns, &mut b);
    b
}

impl<'a> Gen<'_, 'a> {
    /// Whether `req` holds in `scope`: 1 or 0. It asks for nothing where one of its conditions is
    /// not given.
    fn requirement(&self, scope: &Scope<'a>, req: &'a RequirementDef, b: &mut Body) {
        b.i32_const(1);
        for constraint in &req.require_constraints {
            self.condition(scope, constraint, true, b);
            b.i32_and();
        }
        for assumed in &req.assume_constraints {
            self.condition(scope, assumed, false, b);
            b.i32_or();
        }
    }
}

/// The parts that say that they satisfy `req`: those that the system has, or if none does all of them.
fn satisfied_by<'a>(gen: &Gen<'_, 'a>, req: &RequirementDef) -> Vec<(usize, Vec<&'a SatisfyStmt>)> {
    let objects = gen.objects;
    let parts = (0..objects.all.len()).filter(|o| objects.all[*o].kind == Kind::Part);
    let mut out: Vec<_> = parts
        .filter_map(|object| {
            let lineage = gen.idx.lineage(objects.all[object].def).into_iter();
            let all = lineage.flat_map(|d| &d.satisfies);
            let of_req: Vec<_> = all.filter(|s| last(&s.requirement) == req.name).collect();
            (!of_req.is_empty()).then_some((object, of_req))
        })
        .collect();
    let in_use = objects.in_use();
    if out.iter().any(|(object, _)| in_use.contains(object)) {
        out.retain(|(object, _)| in_use.contains(object));
    }
    out
}

/// The parts that `req` is about when none says that it satisfies it: every one of its kind.
fn subjects_of(gen: &Gen<'_, '_>, req: &RequirementDef) -> Vec<usize> {
    let kind = req.subject.as_ref().map(|s| s.type_name.as_str());
    let is_one = |o: &usize| {
        let def = gen.objects.all[*o].def;
        kind.is_some_and(|kind| gen.idx.specializes_or_eq(def, kind))
    };
    gen.objects.in_use().into_iter().filter(is_one).collect()
}

/// `weather.wind` for an actor `weather : Weather`: the value of the one `Weather` that the system
/// has. Without one, or with more, it is not known.
fn values_of_actors<'a>(gen: &Gen<'_, 'a>, req: &RequirementDef) -> Vec<(String, Place<'a>)> {
    let mut out = Vec::new();
    for actor in &req.involved.actors {
        let is_one = |o: &usize| {
            let def = gen.objects.all[*o].def;
            gen.idx.specializes_or_eq(def, &actor.type_name)
        };
        let all: Vec<_> = gen.objects.in_use().into_iter().filter(is_one).collect();
        let conditions = req
            .require_constraints
            .iter()
            .chain(&req.assume_constraints);
        for feature in conditions.flat_map(|c| c.features_of(&actor.name)) {
            let path: Vec<&str> = feature.split('.').collect();
            let slot = match all[..] {
                [one] => gen.objects.slot(one, &path),
                _ => None,
            };
            let place = slot.map_or(Place::Nothing, Place::Slot);
            out.push((format!("{}.{feature}", actor.name), place));
        }
    }
    out
}

/// What the names of `req` mean for each part that satisfies it, or without any for each that it is
/// about. One that reads no part has only the values that it has itself.
fn requirement_scopes<'a>(gen: &Gen<'_, 'a>, req: &'a RequirementDef) -> Vec<Scope<'a>> {
    let Some(own) = gen.objects.of_def(&req.name) else {
        return Vec::new();
    };
    let new_scope = |subject: Option<usize>| {
        let mut scope = gen.scope_of(own);
        scope.env.parts = subject::names_in_requirement(req);
        scope.subject = subject;
        scope.bound.extend(values_of_actors(gen, req));
        // With another value of an attribute, what is computed from it changes too.
        for (name, slot) in &gen.objects.all[own].values {
            if let Start::Formula(formula) = gen.objects.slots[*slot].start {
                scope
                    .bound
                    .insert(name.to_string(), Place::Formula(formula));
            }
        }
        scope
    };
    let mut out: Vec<Scope<'a>> = Vec::new();
    for (object, satisfies) in satisfied_by(gen, req) {
        for satisfy in satisfies {
            let by = satisfy.by.iter().flat_map(|by| by.split('.'));
            let mut by = by.filter(|name| *name != "self");
            let part = by.try_fold(object, |part, name| gen.objects.child(part, name));
            let mut scope = new_scope(part);
            bind(gen, object, satisfy, &mut scope);
            let is_same = |s: &Scope<'a>| s.bound == scope.bound && s.subject == scope.subject;
            if !out.iter().any(is_same) {
                out.push(scope);
            }
        }
    }
    if out.is_empty() {
        out = match reads_subject(gen.idx, req) {
            true => {
                let parts = subjects_of(gen, req).into_iter();
                parts.map(|o| new_scope(Some(o))).collect()
            }
            false => vec![new_scope(None)],
        };
    }
    out
}

/// Puts the values that `satisfy` in `object` gives to the requirement in `scope`.
fn bind<'a>(gen: &Gen<'_, 'a>, object: usize, satisfy: &'a SatisfyStmt, scope: &mut Scope<'a>) {
    for binding in &satisfy.bindings {
        let place = match (&binding.value, binding.total) {
            (_, Some(role)) => gen.objects.total(object, role).map(Place::Total),
            (Some(value), None) => {
                let path: Vec<&str> = value.split('.').map(str::trim).collect();
                let slot = gen.objects.slot(object, &path).map(Place::Slot);
                slot.ok_or_else(|| format!("`{}` has no value", value.as_str()))
            }
            _ => continue,
        };
        let place = place.unwrap_or_else(|problem| {
            gen.problem(scope, problem);
            Place::Nothing
        });
        scope.bound.insert(binding.attribute.clone(), place);
    }
}

fn is_part_param_calc(idx: &SymIndex<'_>, c: &CalcDef) -> bool {
    c.params
        .iter()
        .any(|p| idx.parts.contains_key(last(&p.type_name)))
}

fn part_law_body<'a>(
    gen: &Gen<'_, 'a>,
    c: &'a CalcDef,
    object: usize,
    def: &'a str,
    slot: usize,
) -> Body {
    let mut b = Body::default();
    let mut scope = gen.scope_of(object);
    scope.elem.clone_from(&c.name);
    scope.env.parts.push((&c.params[0].name, def));
    if !c.locals.is_empty() {
        b.add_local(c.locals.len() as u32, ValType::F64);
    }
    for (i, local) in c.locals.iter().enumerate() {
        let unit = local
            .expr
            .tree()
            .map_or(DimVal::UNKNOWN, |e| gen.unit(&scope, e));
        gen.formula(&scope, &local.expr, unit, &mut b);
        let index = i as u32;
        b.local_set(index);
        scope.env.values.insert(local.name.clone(), unit);
        scope.bound.insert(local.name.clone(), Place::Local(index));
    }
    let per_second = unit_named(Some(gen.objects.slots[slot].unit)).div(DimVal::from_unit("s"));
    gen.formula(&scope, &c.result_expr, per_second, &mut b);
    b
}

/// A value that changes in time, with the function that tells how fast.
struct Law<'a> {
    calc: &'a CalcDef,
    slot: usize,
    /// The value for each parameter (scalar `rate_of` laws).
    args: Vec<Option<usize>>,
    /// `(object, def)` when the law takes a single `&Part` receiver parameter.
    part_target: Option<(usize, &'a str)>,
    /// Compiled zero-arg WASM function for `part_target`.
    part_fn: Option<u32>,
}

impl<'a> Law<'a> {
    /// One for each part that has the value.
    fn all(gen: &Gen<'_, 'a>) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        for (_, calc) in &gen.idx.user_calcs {
            let Some(rate) = calc.rate_of.as_deref() else {
                continue;
            };
            let name = sysml_ir::names::last(rate);
            let Some(def) = rate.strip_suffix(name).and_then(|s| s.strip_suffix("::")) else {
                continue;
            };
            for object in gen.objects.that_are(def) {
                let Some(slot) = gen.objects.slot(object, &[name]) else {
                    continue;
                };
                if out
                    .iter()
                    .any(|l| l.slot == slot && l.calc.name == calc.name)
                {
                    continue;
                }
                if is_part_param_calc(gen.idx, calc) {
                    if calc.params.len() == 1 && last(&calc.params[0].type_name) == def {
                        out.push(Self {
                            calc,
                            slot,
                            args: Vec::new(),
                            part_target: Some((object, def)),
                            part_fn: None,
                        });
                    }
                    continue;
                }
                let arg = |p: &sysml_ir::CalcParam| gen.objects.slot(object, &[&p.name]);
                let args = calc.params.iter().map(arg).collect();
                out.push(Self {
                    calc,
                    slot,
                    args,
                    part_target: None,
                    part_fn: None,
                });
            }
        }
        out
    }

    /// The change in a second, in the unit of the value.
    fn rate(&self, gen: &Gen<'_, 'a>, b: &mut Body) {
        if let Some(f) = self.part_fn {
            b.call(f);
            return;
        }
        let sig = gen.calcs.get(&self.calc.name);
        let unit_of = |slot: usize| unit_named(Some(gen.objects.slots[slot].unit));
        for (i, (param, arg)) in self.calc.params.iter().zip(&self.args).enumerate() {
            let Some(slot) = arg else {
                let scope = Scope {
                    elem: self.calc.name.clone(),
                    ..Scope::default()
                };
                gen.nothing(&scope, format!("`{}` has no value", param.name), b);
                continue;
            };
            gen.load(*slot, b);
            if let Some((_, unit)) = sig.and_then(|s| s.params.get(i)) {
                convert(unit_of(*slot), unit_named(Some(unit)), b);
            }
        }
        b.call(gen.calc_fns[self.calc.name.as_str()]);
        if let Some(sig) = sig {
            let per_second = unit_of(self.slot).div(DimVal::from_unit("s"));
            convert(unit_named(Some(&sig.returns)), per_second, b);
        }
    }

    fn offset(&self) -> u32 {
        Slot::offset(self.slot)
    }
}

/// The local of law `i` with the value before the step (0) or its rate in stage 1 to 4.
fn local(i: usize, stage: u32) -> u32 {
    1 + 5 * i as u32 + stage
}

/// All values at once, as each can depend on all others. Local 0 is the time of the step.
fn emit_coupled_rk4(
    gen: &Gen<'_, '_>,
    laws: &[Law<'_>],
    refresh: &dyn Fn(&mut Body),
    b: &mut Body,
) {
    for (i, law) in laws.iter().enumerate() {
        gen.load(law.slot, b);
        b.local_set(local(i, 0));
    }
    for (stage, of_step) in [(1, 0.5), (2, 0.5), (3, 1.0), (4, 0.0)] {
        for (i, law) in laws.iter().enumerate() {
            law.rate(gen, b);
            b.local_set(local(i, stage));
        }
        if stage < 4 {
            store_rk4_stage(laws, stage, of_step, b);
            refresh(b);
        }
    }
    for (i, law) in laws.iter().enumerate() {
        b.i32_const(0);
        b.local_get(local(i, 0));
        b.local_get(0);
        b.f64_const(6.0);
        b.f64_div();
        b.local_get(local(i, 1));
        for stage in [2, 3] {
            b.f64_const(2.0);
            b.local_get(local(i, stage));
            b.f64_mul();
            b.f64_add();
        }
        b.local_get(local(i, 4));
        b.f64_add();
        b.f64_mul();
        b.f64_add();
        b.f64_store(law.offset());
    }
    refresh(b);
}

fn store_rk4_stage(laws: &[Law<'_>], stage: u32, factor: f64, b: &mut Body) {
    for (i, law) in laws.iter().enumerate() {
        b.i32_const(0);
        b.local_get(local(i, 0));
        b.local_get(local(i, stage));
        b.local_get(0); // dt
        b.f64_mul();
        if factor != 1.0 {
            b.f64_const(factor);
            b.f64_mul();
        }
        b.f64_add();
        b.f64_store(law.offset());
    }
}

fn emit_check_all_reqs(
    module: &mut WasmModule,
    req_indices: &[u32],
    exports: &mut Vec<String>,
) -> u32 {
    let ty = module.intern_type(FuncType {
        params: vec![],
        results: vec![ValType::I32],
    });
    let mut b = Body::default();
    if req_indices.is_empty() {
        b.i32_const(1);
    } else {
        for (i, &ri) in req_indices.iter().enumerate() {
            b.call(ri);
            if i > 0 {
                b.i32_and();
            }
        }
    }
    let idx = module.add_func(ty, b, Some("check_all_reqs"));
    exports.push("check_all_reqs".into());
    idx
}

fn emit_run_steps(
    module: &mut WasmModule,
    rk4_idx: u32,
    check_idx: u32,
    exports: &mut Vec<String>,
) {
    let ty = module.intern_type(FuncType {
        params: vec![ValType::I32, ValType::F64], // n, dt
        results: vec![ValType::I32],              // 1 = all reqs held on all steps, 0 = violated
    });
    let mut b = Body::default();
    b.add_local(1, ValType::I32); // local 2 = i
    b.i32_const(0);
    b.local_set(2);
    b.block_void();
    b.loop_void();
    b.local_get(2);
    b.local_get(0);
    b.i32_lt_s();
    b.i32_eqz();
    b.br_if(1);
    b.local_get(1);
    b.call(rk4_idx);
    b.call(check_idx);
    b.i32_eqz();
    b.if_void();
    b.i32_const(0);
    b.ret();
    b.end();
    b.local_get(2);
    b.i32_const(1);
    b.i32_add();
    b.local_set(2);
    b.br(0);
    b.end();
    b.end();
    b.i32_const(1);
    module.add_func(ty, b, Some("run_steps"));
    exports.push("run_steps".into());
}
