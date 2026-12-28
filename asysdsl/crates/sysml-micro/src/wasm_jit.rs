//! Direct `sysml-ir -> raw .wasm` behavioral JIT compiler (zero `rustc`, zero LLVM).
//!
//! Compiles numeric/boolean attributes, `calc` functions, `rate_of` ODEs (4th-order Runge-Kutta),
//! guarded `state` machines, `action` assignments, and `require_constraint` monitors straight into
//! a standalone WebAssembly 1.0 module in < 1 ms.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sysml_ir::expr::{parse_expr, BinOp, Expr};
use sysml_ir::names::last;
use sysml_ir::{ActionDef, ActionNode, CalcDef, Model, PackageMember, RequirementDef, StateDef};

use crate::wasm_encode::{Body, FuncType, ValType, WasmModule};
use crate::wasm_math::{MathFn, MathLib};

/// Linear memory map emitted alongside `.wasm` bytes so hosts/UIs can read/write signals.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WasmLayout {
    /// Byte offset (`f64`, 8-byte aligned) for `<Type>::<attr>` slots.
    pub attrs: BTreeMap<String, u32>,
    /// Byte offset (`f64`, 8-byte aligned) for `<Assembly>::<child>::<attr>` instance slots.
    #[serde(default)]
    pub instances: BTreeMap<String, u32>,
    /// Byte offset (`i32`, 4-byte aligned) for each `StateDef` current-mode slot.
    pub states: BTreeMap<String, u32>,
    /// Mode name -> numeric state ID for each `StateDef`.
    pub state_modes: BTreeMap<String, BTreeMap<String, i32>>,
    /// Trigger event name -> numeric event ID.
    pub events: BTreeMap<String, i32>,
    /// Exported WASM function names.
    pub exports: Vec<String>,
}

/// Compiled WebAssembly binary and its linear-memory layout metadata.
#[derive(Debug, Clone)]
pub struct CompiledWasm {
    pub bytes: Vec<u8>,
    pub layout: WasmLayout,
}

struct IrCollect<'a> {
    calcs: Vec<&'a CalcDef>,
    reqs: Vec<&'a RequirementDef>,
    actions: BTreeMap<String, &'a ActionDef>,
    states: Vec<&'a StateDef>,
    parts: Vec<&'a sysml_ir::PartDef>,
    defaults: Vec<(u32, f64)>,
    state_inits: Vec<(u32, i32)>,
    req_bindings: BTreeMap<String, BTreeMap<String, String>>,
}

/// Compile all behavioral elements of `model` directly to a standalone `.wasm` module.
pub fn compile_model_to_wasm(model: &Model) -> CompiledWasm {
    let mut layout = WasmLayout::default();
    let mut col = IrCollect {
        calcs: Vec::new(),
        reqs: Vec::new(),
        actions: BTreeMap::new(),
        states: Vec::new(),
        parts: Vec::new(),
        defaults: Vec::new(),
        state_inits: Vec::new(),
        req_bindings: BTreeMap::new(),
    };
    let mut next_f64 = 0u32;
    collect_layout(model, &mut layout, &mut col, &mut next_f64);
    collect_instance_slots(&mut layout, &mut col, &mut next_f64);
    let mut next_i32 = (next_f64 + 7) & !7;
    collect_state_slots(&mut layout, &mut col, &mut next_i32);
    let mut module = WasmModule::new(1);
    let mut calc_indices = BTreeMap::new();
    let mut math = MathLib::default();
    scan_math_uses(&col, &mut math);
    let mut exports = vec!["memory".into()];
    emit_init(&mut module, &col, &mut exports);
    math.emit(&mut module);
    reserve_calcs(&mut module, &col.calcs, &mut calc_indices, &mut exports);
    emit_calcs(&mut module, &layout, &col.calcs, &calc_indices, &math);
    let req_indices = emit_reqs(
        &mut module,
        &layout,
        &col,
        &calc_indices,
        &math,
        &mut exports,
    );
    let check_idx = emit_check_all_reqs(&mut module, &req_indices, &mut exports);
    emit_states(
        &mut module,
        &layout,
        &col,
        &calc_indices,
        &math,
        &mut exports,
    );
    let rk4_idx = emit_rk4_step(
        &mut module,
        &layout,
        &col.calcs,
        &calc_indices,
        &mut exports,
    );
    emit_run_steps(&mut module, rk4_idx, check_idx, &mut exports);
    layout.exports = exports;
    CompiledWasm {
        bytes: module.finish(),
        layout,
    }
}

fn scan_math_uses(col: &IrCollect<'_>, math: &mut MathLib) {
    let mut scan_str = |s: &str| {
        if let Ok(e) = parse_expr(s) {
            scan_expr_math(&e, math);
        }
    };
    for c in &col.calcs {
        for loc in &c.locals {
            scan_str(loc.expr.as_str());
        }
        scan_str(c.result_expr.as_str());
    }
    for r in &col.reqs {
        for rc in &r.require_constraints {
            scan_str(rc.as_str());
        }
    }
    for s in &col.states {
        for tr in &s.transitions {
            if let Some(g) = &tr.guard {
                scan_str(g.as_str());
            }
        }
    }
    for act in col.actions.values() {
        for step in &act.body {
            if let ActionNode::Assign { value, .. } = &step.node {
                scan_str(value.as_str());
            }
        }
    }
}

fn scan_expr_math(expr: &Expr, math: &mut MathLib) {
    match expr {
        Expr::WithUnit(inner, _) | Expr::Neg(inner) | Expr::Not(inner) => {
            scan_expr_math(inner, math);
        }
        Expr::Bin(_, l, r) => {
            scan_expr_math(l, math);
            scan_expr_math(r, math);
        }
        Expr::If(c, t, e) => {
            scan_expr_math(c, math);
            scan_expr_math(t, math);
            scan_expr_math(e, math);
        }
        Expr::Call(name, args) => {
            if let Some(mf) = MathFn::from_name(last(name)) {
                math.require(mf);
            }
            for a in args {
                scan_expr_math(a, math);
            }
        }
        _ => {}
    }
}

fn collect_layout<'a>(
    model: &'a Model,
    layout: &mut WasmLayout,
    col: &mut IrCollect<'a>,
    next_f64: &mut u32,
) {
    let mut event_id = 1i32;
    for pkg in &model.packages {
        if pkg.comes_with_the_tool() {
            continue;
        }
        collect_pkg_members(&pkg.members, layout, col, next_f64, &mut event_id);
    }
}

fn collect_pkg_members<'a>(
    members: &'a [PackageMember],
    layout: &mut WasmLayout,
    col: &mut IrCollect<'a>,
    next_f64: &mut u32,
    event_id: &mut i32,
) {
    for m in members {
        match m {
            PackageMember::Package(sub) => {
                collect_pkg_members(&sub.members, layout, col, next_f64, event_id);
            }
            PackageMember::PartDef(p) => {
                alloc_attrs(&p.name, &p.attributes, layout, col, next_f64);
                col.parts.push(p);
            }
            PackageMember::ItemDef(i) => alloc_attrs(&i.name, &i.attributes, layout, col, next_f64),
            PackageMember::RequirementDef(r) => {
                alloc_attrs(&r.name, &r.attributes, layout, col, next_f64);
                col.reqs.push(r);
            }
            PackageMember::CalcDef(c) => col.calcs.push(c),
            PackageMember::ActionDef(a) => {
                col.actions.insert(a.name.clone(), a);
            }
            PackageMember::StateDef(s) => {
                for tr in &s.transitions {
                    if let Some(ev) = &tr.trigger {
                        let key = last(ev).to_string();
                        layout.events.entry(key).or_insert_with(|| {
                            let id = *event_id;
                            *event_id += 1;
                            id
                        });
                    }
                }
                col.states.push(s);
            }
            _ => {}
        }
    }
}

fn collect_instance_slots(layout: &mut WasmLayout, col: &mut IrCollect<'_>, next_f64: &mut u32) {
    let by_name: BTreeMap<&str, &sysml_ir::PartDef> =
        col.parts.iter().map(|p| (p.name.as_str(), *p)).collect();
    let parts = col.parts.clone();
    for p in &parts {
        let mut type_counts: BTreeMap<&str, usize> = BTreeMap::new();
        for c in &p.parts {
            if let Some(ty) = c.type_names.first() {
                *type_counts.entry(last(ty)).or_default() += 1;
            }
        }
        for c in &p.parts {
            let (Some(cname), Some(ty)) = (c.name.as_deref(), c.type_names.first()) else {
                continue;
            };
            let Some(child_def) = by_name.get(last(ty)) else {
                continue;
            };
            if type_counts.get(last(ty)).copied().unwrap_or(0) >= 2 {
                for a in &child_def.attributes {
                    let Some(aname) = a.known_as() else { continue };
                    let key = format!("{}::{cname}::{aname}", p.name);
                    if layout.instances.contains_key(&key) {
                        continue;
                    }
                    let off = *next_f64;
                    *next_f64 += 8;
                    layout.instances.insert(key, off);
                    let init = a
                        .value
                        .as_ref()
                        .and_then(|f| f.as_str().trim().parse::<f64>().ok())
                        .unwrap_or(0.0);
                    col.defaults.push((off, init));
                }
            }
        }
        record_satisfy_bindings(p, &type_counts, col);
    }
}

fn record_satisfy_bindings(
    p: &sysml_ir::PartDef,
    type_counts: &BTreeMap<&str, usize>,
    col: &mut IrCollect<'_>,
) {
    for sat in &p.satisfies {
        let map = col
            .req_bindings
            .entry(last(&sat.requirement).into())
            .or_default();
        for b in &sat.bindings {
            if let Some(val) = &b.value {
                let raw = val.as_str();
                let resolved = if let Some((child, attr)) = raw.split_once('.') {
                    let child_ty = p
                        .parts
                        .iter()
                        .find(|c| c.name.as_deref() == Some(child))
                        .and_then(|c| c.type_names.first())
                        .map(|s| last(s))
                        .unwrap_or(child);
                    if type_counts.get(child_ty).copied().unwrap_or(0) >= 2 {
                        format!("{}::{child}::{attr}", p.name)
                    } else {
                        format!("{child_ty}::{attr}")
                    }
                } else {
                    format!("{}::{raw}", p.name)
                };
                map.insert(b.attribute.clone(), resolved);
            }
        }
    }
}

fn alloc_attrs(
    owner: &str,
    attrs: &[sysml_ir::AttributeUsage],
    layout: &mut WasmLayout,
    col: &mut IrCollect<'_>,
    next_f64: &mut u32,
) {
    for a in attrs {
        let Some(name) = a.known_as() else { continue };
        let key = format!("{owner}::{name}");
        if layout.attrs.contains_key(&key) {
            continue;
        }
        let off = *next_f64;
        *next_f64 += 8;
        layout.attrs.insert(key, off);
        let init = a
            .value
            .as_ref()
            .and_then(|f| f.as_str().trim().parse::<f64>().ok())
            .unwrap_or(0.0);
        col.defaults.push((off, init));
    }
}

fn collect_state_slots(layout: &mut WasmLayout, col: &mut IrCollect<'_>, next_i32: &mut u32) {
    for s in &col.states {
        let off = *next_i32;
        *next_i32 += 4;
        layout.states.insert(s.name.clone(), off);
        let mut modes = BTreeMap::new();
        for (i, m) in s.states.iter().enumerate() {
            modes.insert(m.name.clone(), i as i32);
        }
        let init_id = s
            .initial_state
            .as_deref()
            .and_then(|n| modes.get(n).copied())
            .unwrap_or(0);
        col.state_inits.push((off, init_id));
        layout.state_modes.insert(s.name.clone(), modes);
    }
}

fn emit_init(module: &mut WasmModule, col: &IrCollect<'_>, exports: &mut Vec<String>) {
    let ty = module.intern_type(FuncType {
        params: vec![],
        results: vec![],
    });
    let mut b = Body::default();
    for &(off, val) in &col.defaults {
        b.i32_const(0);
        b.f64_const(val);
        b.f64_store(off);
    }
    for &(off, val) in &col.state_inits {
        b.i32_const(0);
        b.i32_const(val);
        b.i32_store(off);
    }
    module.add_func(ty, b, Some("init_defaults"));
    exports.push("init_defaults".into());
}

fn reserve_calcs(
    module: &mut WasmModule,
    calcs: &[&CalcDef],
    indices: &mut BTreeMap<String, u32>,
    exports: &mut Vec<String>,
) {
    for c in calcs {
        let ty = module.intern_type(FuncType {
            params: vec![ValType::F64; c.params.len()],
            results: vec![ValType::F64],
        });
        let name = format!("calc_{}", c.name);
        let idx = module.reserve_func(ty, Some(&name));
        indices.insert(c.name.clone(), idx);
        exports.push(name);
    }
}

fn emit_calcs(
    module: &mut WasmModule,
    layout: &WasmLayout,
    calcs: &[&CalcDef],
    indices: &BTreeMap<String, u32>,
    math: &MathLib,
) {
    for c in calcs {
        let Some(&idx) = indices.get(&c.name) else {
            continue;
        };
        let mut params = BTreeMap::new();
        for (i, p) in c.params.iter().enumerate() {
            params.insert(p.name.clone(), i as u32);
        }
        let mut b = Body::default();
        if !c.locals.is_empty() {
            b.add_local(c.locals.len() as u32, ValType::F64);
            let base = c.params.len() as u32;
            for (li, loc) in c.locals.iter().enumerate() {
                if let Ok(lexpr) = parse_expr(loc.expr.as_str()) {
                    emit_f64(&lexpr, &params, layout, None, None, indices, math, &mut b);
                } else {
                    b.f64_const(0.0);
                }
                let lidx = base + li as u32;
                b.local_set(lidx);
                params.insert(loc.name.clone(), lidx);
            }
        }
        if let Ok(expr) = parse_expr(c.result_expr.as_str()) {
            emit_f64(&expr, &params, layout, None, None, indices, math, &mut b);
        } else {
            b.f64_const(0.0);
        }
        module.set_func_body(idx, b);
    }
}

fn emit_reqs(
    module: &mut WasmModule,
    layout: &WasmLayout,
    col: &IrCollect<'_>,
    calc_indices: &BTreeMap<String, u32>,
    math: &MathLib,
    exports: &mut Vec<String>,
) -> Vec<u32> {
    let ty = module.intern_type(FuncType {
        params: vec![],
        results: vec![ValType::I32],
    });
    let mut out = Vec::new();
    for r in &col.reqs {
        let mut b = Body::default();
        if r.require_constraints.is_empty() {
            b.i32_const(1);
        } else {
            for (i, c) in r.require_constraints.iter().enumerate() {
                if let Ok(expr) = parse_expr(c.as_str()) {
                    emit_i32(
                        &expr,
                        &BTreeMap::new(),
                        layout,
                        Some(&r.name),
                        col.req_bindings.get(&r.name),
                        calc_indices,
                        math,
                        &mut b,
                    );
                } else {
                    b.i32_const(0);
                }
                if i > 0 {
                    b.i32_and();
                }
            }
        }
        let name = format!("req_{}", r.name);
        out.push(module.add_func(ty, b, Some(&name)));
        exports.push(name);
    }
    out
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

fn emit_states(
    module: &mut WasmModule,
    layout: &WasmLayout,
    col: &IrCollect<'_>,
    calc_indices: &BTreeMap<String, u32>,
    math: &MathLib,
    exports: &mut Vec<String>,
) {
    let ty = module.intern_type(FuncType {
        params: vec![ValType::I32], // event_id
        results: vec![ValType::I32],
    });
    for s in &col.states {
        let Some(&state_off) = layout.states.get(&s.name) else {
            continue;
        };
        let modes = &layout.state_modes[&s.name];
        let mut b = Body::default();
        b.add_local(1, ValType::I32); // local 1 = current state
        b.i32_load_at(state_off);
        b.local_set(1);
        for tr in &s.transitions {
            emit_one_transition(
                s,
                tr,
                state_off,
                modes,
                col,
                layout,
                calc_indices,
                math,
                &mut b,
            );
        }
        b.local_get(1);
        let name = format!("step_state_{}", s.name);
        module.add_func(ty, b, Some(&name));
        exports.push(name);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_one_transition(
    s: &StateDef,
    tr: &sysml_ir::Transition,
    state_off: u32,
    modes: &BTreeMap<String, i32>,
    col: &IrCollect<'_>,
    layout: &WasmLayout,
    calc_indices: &BTreeMap<String, u32>,
    math: &MathLib,
    b: &mut Body,
) {
    let Some(&src_id) = modes.get(&tr.source) else {
        return;
    };
    let Some(&dst_id) = modes.get(&tr.target) else {
        return;
    };
    let Some(trig) = &tr.trigger else { return };
    let Some(&ev_id) = layout.events.get(last(trig)) else {
        return;
    };
    b.local_get(1);
    b.i32_const(src_id);
    b.i32_eq();
    b.local_get(0);
    b.i32_const(ev_id);
    b.i32_eq();
    b.i32_and();
    if let Some(g) = &tr.guard {
        if let Ok(expr) = parse_expr(g.as_str()) {
            emit_i32(
                &expr,
                &BTreeMap::new(),
                layout,
                s.subject_type.as_deref(),
                None,
                calc_indices,
                math,
                b,
            );
            b.i32_and();
        }
    }
    b.if_void();
    emit_transition_body(s, tr, state_off, dst_id, col, layout, calc_indices, math, b);
    b.end();
}

#[allow(clippy::too_many_arguments)]
fn emit_transition_body(
    s: &StateDef,
    tr: &sysml_ir::Transition,
    state_off: u32,
    dst_id: i32,
    col: &IrCollect<'_>,
    layout: &WasmLayout,
    calc_indices: &BTreeMap<String, u32>,
    math: &MathLib,
    b: &mut Body,
) {
    b.i32_const(0);
    b.i32_const(dst_id);
    b.i32_store(state_off);
    if let Some(eff) = &tr.effect {
        emit_action_call(
            eff,
            col,
            layout,
            s.subject_type.as_deref(),
            calc_indices,
            math,
            b,
        );
    }
    if let Some(m) = s.states.iter().find(|m| m.name == tr.target) {
        if let Some(ent) = &m.entry_action {
            let aname = ent
                .references
                .as_deref()
                .or(ent.type_name.as_deref())
                .unwrap_or(&ent.name);
            emit_action_call(
                aname,
                col,
                layout,
                s.subject_type.as_deref(),
                calc_indices,
                math,
                b,
            );
        }
    }
    b.i32_const(dst_id);
    b.ret();
}

trait I32LoadAt {
    fn i32_load_at(&mut self, offset: u32);
}
impl I32LoadAt for Body {
    fn i32_load_at(&mut self, offset: u32) {
        self.i32_const(0);
        self.i32_load(offset);
    }
}

fn emit_action_call(
    action_name: &str,
    col: &IrCollect<'_>,
    layout: &WasmLayout,
    owner: Option<&str>,
    calc_indices: &BTreeMap<String, u32>,
    math: &MathLib,
    b: &mut Body,
) {
    let Some(act) = col.actions.get(last(action_name)) else {
        return;
    };
    let subj = act
        .params
        .first()
        .and_then(|p| p.type_name.as_deref())
        .or(owner);
    for step in &act.body {
        if let ActionNode::Assign { target, value } = &step.node {
            let field = target.split('.').next_back().unwrap_or(target);
            let Some(s) = subj else { continue };
            let Some(&off) = layout.attrs.get(&format!("{s}::{field}")) else {
                continue;
            };
            b.i32_const(0);
            if let Ok(expr) = parse_expr(value.as_str()) {
                emit_f64(
                    &expr,
                    &BTreeMap::new(),
                    layout,
                    Some(s),
                    None,
                    calc_indices,
                    math,
                    b,
                );
            } else {
                b.f64_const(0.0);
            }
            b.f64_store(off);
        }
    }
}

struct OdeSlot<'a> {
    calc: &'a CalcDef,
    y_off: u32,
    fn_idx: u32,
    y0: u32,
    k1: u32,
    k2: u32,
    k3: u32,
    k4: u32,
}

fn emit_rk4_step(
    module: &mut WasmModule,
    layout: &WasmLayout,
    calcs: &[&CalcDef],
    calc_indices: &BTreeMap<String, u32>,
    exports: &mut Vec<String>,
) -> u32 {
    let ty = module.intern_type(FuncType {
        params: vec![ValType::F64], // dt
        results: vec![],
    });
    let mut b = Body::default();
    let mut local_idx = 1u32;
    let mut slots = Vec::new();
    for c in calcs {
        let Some(rate_of) = &c.rate_of else { continue };
        let Some(&y_off) = layout.attrs.get(rate_of) else {
            continue;
        };
        let Some(&fn_idx) = calc_indices.get(&c.name) else {
            continue;
        };
        slots.push(OdeSlot {
            calc: c,
            y_off,
            fn_idx,
            y0: local_idx,
            k1: local_idx + 1,
            k2: local_idx + 2,
            k3: local_idx + 3,
            k4: local_idx + 4,
        });
        local_idx += 5;
    }
    if !slots.is_empty() {
        b.add_local((slots.len() * 5) as u32, ValType::F64);
        emit_coupled_rk4(&slots, layout, &mut b);
    }
    let idx = module.add_func(ty, b, Some("rk4_step"));
    exports.push("rk4_step".into());
    idx
}

fn emit_coupled_rk4(slots: &[OdeSlot<'_>], layout: &WasmLayout, b: &mut Body) {
    for s in slots {
        b.i32_const(0);
        b.f64_load(s.y_off);
        b.local_set(s.y0);
    }
    eval_rk4_stage(slots, layout, |s| s.k1, b);
    store_rk4_stage(slots, 0.5, |s| s.k1, b);
    eval_rk4_stage(slots, layout, |s| s.k2, b);
    store_rk4_stage(slots, 0.5, |s| s.k2, b);
    eval_rk4_stage(slots, layout, |s| s.k3, b);
    store_rk4_stage(slots, 1.0, |s| s.k3, b);
    eval_rk4_stage(slots, layout, |s| s.k4, b);
    for s in slots {
        b.i32_const(0);
        b.local_get(s.y0);
        b.local_get(0);
        b.f64_const(6.0);
        b.f64_div();
        b.local_get(s.k1);
        b.f64_const(2.0);
        b.local_get(s.k2);
        b.f64_mul();
        b.f64_add();
        b.f64_const(2.0);
        b.local_get(s.k3);
        b.f64_mul();
        b.f64_add();
        b.local_get(s.k4);
        b.f64_add();
        b.f64_mul();
        b.f64_add();
        b.f64_store(s.y_off);
    }
}

fn eval_rk4_stage(
    slots: &[OdeSlot<'_>],
    layout: &WasmLayout,
    k_loc: impl Fn(&OdeSlot<'_>) -> u32,
    b: &mut Body,
) {
    for s in slots {
        push_ode_args_mem(s.calc, layout, b);
        b.call(s.fn_idx);
        b.local_set(k_loc(s));
    }
}

fn store_rk4_stage(
    slots: &[OdeSlot<'_>],
    factor: f64,
    k_loc: impl Fn(&OdeSlot<'_>) -> u32,
    b: &mut Body,
) {
    for s in slots {
        b.i32_const(0);
        b.local_get(s.y0);
        b.local_get(k_loc(s));
        b.local_get(0); // dt
        b.f64_mul();
        if (factor - 1.0).abs() > f64::EPSILON {
            b.f64_const(factor);
            b.f64_mul();
        }
        b.f64_add();
        b.f64_store(s.y_off);
    }
}

fn push_ode_args_mem(c: &CalcDef, layout: &WasmLayout, b: &mut Body) {
    let owner = c
        .rate_of
        .as_deref()
        .and_then(|r| r.split_once("::").map(|(o, _)| o));
    for p in &c.params {
        let off = owner
            .and_then(|o| layout.attrs.get(&format!("{o}::{}", p.name)).copied())
            .or_else(|| {
                layout
                    .attrs
                    .iter()
                    .find(|(k, _)| k.ends_with(&format!("::{}", p.name)))
                    .map(|(_, v)| *v)
            });
        if let Some(o) = off {
            b.i32_const(0);
            b.f64_load(o);
        } else {
            b.f64_const(0.0);
        }
    }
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

#[allow(clippy::too_many_arguments)]
fn emit_f64(
    expr: &Expr,
    params: &BTreeMap<String, u32>,
    layout: &WasmLayout,
    owner: Option<&str>,
    bindings: Option<&BTreeMap<String, String>>,
    calcs: &BTreeMap<String, u32>,
    math: &MathLib,
    b: &mut Body,
) {
    match expr {
        Expr::Num { value, .. } => b.f64_const(*value),
        Expr::Bool(v) => b.f64_const(if *v { 1.0 } else { 0.0 }),
        Expr::WithUnit(inner, _) => {
            emit_f64(inner, params, layout, owner, bindings, calcs, math, b)
        }
        Expr::Neg(inner) => {
            emit_f64(inner, params, layout, owner, bindings, calcs, math, b);
            b.f64_neg();
        }
        Expr::Not(inner) => {
            emit_i32(inner, params, layout, owner, bindings, calcs, math, b);
            b.i32_eqz();
            b.f64_convert_i32_s();
        }
        Expr::Ref(segs) => emit_ref_f64(segs, params, layout, owner, bindings, b),
        Expr::Call(name, args) => {
            emit_call_f64(name, args, params, layout, owner, bindings, calcs, math, b);
        }
        Expr::If(cond, t, e) => {
            emit_i32(cond, params, layout, owner, bindings, calcs, math, b);
            b.if_f64();
            emit_f64(t, params, layout, owner, bindings, calcs, math, b);
            b.else_op();
            emit_f64(e, params, layout, owner, bindings, calcs, math, b);
            b.end();
        }
        Expr::Bin(op, l, r) => {
            emit_bin_f64(*op, l, r, params, layout, owner, bindings, calcs, math, b)
        }
        _ => b.f64_const(0.0),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_call_f64(
    name: &str,
    args: &[Expr],
    params: &BTreeMap<String, u32>,
    layout: &WasmLayout,
    owner: Option<&str>,
    bindings: Option<&BTreeMap<String, String>>,
    calcs: &BTreeMap<String, u32>,
    math: &MathLib,
    b: &mut Body,
) {
    let fname = last(name);
    if let Some(&idx) = calcs.get(fname) {
        for a in args {
            emit_f64(a, params, layout, owner, bindings, calcs, math, b);
        }
        b.call(idx);
        return;
    }
    match (fname, args) {
        ("abs", [x]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            b.f64_abs();
        }
        ("floor", [x]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            b.f64_floor();
        }
        ("ceil", [x]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            b.f64_ceil();
        }
        ("trunc", [x]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            b.f64_trunc();
        }
        ("nearest", [x]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            b.f64_nearest();
        }
        ("sqrt", [x]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            b.f64_sqrt();
        }
        ("min", [x, y]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            emit_f64(y, params, layout, owner, bindings, calcs, math, b);
            b.f64_min();
        }
        ("max", [x, y]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            emit_f64(y, params, layout, owner, bindings, calcs, math, b);
            b.f64_max();
        }
        ("copysign", [x, y]) => {
            emit_f64(x, params, layout, owner, bindings, calcs, math, b);
            emit_f64(y, params, layout, owner, bindings, calcs, math, b);
            b.f64_copysign();
        }
        _ => {
            if let Some(mf) = MathFn::from_name(fname) {
                if args.len() == mf.arity() {
                    if let Some(idx) = math.index(mf) {
                        for a in args {
                            emit_f64(a, params, layout, owner, bindings, calcs, math, b);
                        }
                        b.call(idx);
                        return;
                    }
                }
            }
            b.f64_const(0.0);
        }
    }
}

fn emit_ref_f64(
    segs: &[String],
    params: &BTreeMap<String, u32>,
    layout: &WasmLayout,
    owner: Option<&str>,
    bindings: Option<&BTreeMap<String, String>>,
    b: &mut Body,
) {
    let field = segs.last().map(String::as_str).unwrap_or("");
    if let Some(&idx) = params.get(field) {
        b.local_get(idx);
        return;
    }
    let bound_key = bindings.and_then(|m| m.get(field)).map(String::as_str);
    let off = bound_key
        .and_then(|k| {
            layout
                .instances
                .get(k)
                .or_else(|| layout.attrs.get(k))
                .copied()
        })
        .or_else(|| owner.and_then(|o| layout.attrs.get(&format!("{o}::{field}")).copied()))
        .or_else(|| {
            layout
                .attrs
                .iter()
                .find(|(k, _)| k.ends_with(&format!("::{field}")))
                .map(|(_, v)| *v)
        });
    if let Some(o) = off {
        b.i32_const(0);
        b.f64_load(o);
    } else {
        b.f64_const(0.0);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_bin_f64(
    op: BinOp,
    l: &Expr,
    r: &Expr,
    params: &BTreeMap<String, u32>,
    layout: &WasmLayout,
    owner: Option<&str>,
    bindings: Option<&BTreeMap<String, String>>,
    calcs: &BTreeMap<String, u32>,
    math: &MathLib,
    b: &mut Body,
) {
    match op {
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
            emit_f64(l, params, layout, owner, bindings, calcs, math, b);
            emit_f64(r, params, layout, owner, bindings, calcs, math, b);
            match op {
                BinOp::Add => b.f64_add(),
                BinOp::Sub => b.f64_sub(),
                BinOp::Mul => b.f64_mul(),
                _ => b.f64_div(),
            }
        }
        _ => {
            emit_i32(
                &Expr::Bin(op, Box::new(l.clone()), Box::new(r.clone())),
                params,
                layout,
                owner,
                bindings,
                calcs,
                math,
                b,
            );
            b.f64_convert_i32_s();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_i32(
    expr: &Expr,
    params: &BTreeMap<String, u32>,
    layout: &WasmLayout,
    owner: Option<&str>,
    bindings: Option<&BTreeMap<String, String>>,
    calcs: &BTreeMap<String, u32>,
    math: &MathLib,
    b: &mut Body,
) {
    match expr {
        Expr::Bool(v) => b.i32_const(if *v { 1 } else { 0 }),
        Expr::Not(inner) => {
            emit_i32(inner, params, layout, owner, bindings, calcs, math, b);
            b.i32_eqz();
        }
        Expr::Bin(BinOp::And, l, r) => {
            emit_i32(l, params, layout, owner, bindings, calcs, math, b);
            emit_i32(r, params, layout, owner, bindings, calcs, math, b);
            b.i32_and();
        }
        Expr::Bin(BinOp::Or, l, r) => {
            emit_i32(l, params, layout, owner, bindings, calcs, math, b);
            emit_i32(r, params, layout, owner, bindings, calcs, math, b);
            b.i32_or();
        }
        Expr::Bin(
            op @ (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne),
            l,
            r,
        ) => {
            emit_f64(l, params, layout, owner, bindings, calcs, math, b);
            emit_f64(r, params, layout, owner, bindings, calcs, math, b);
            match op {
                BinOp::Lt => b.f64_lt(),
                BinOp::Le => b.f64_le(),
                BinOp::Gt => b.f64_gt(),
                BinOp::Ge => b.f64_ge(),
                BinOp::Eq => b.f64_eq(),
                _ => b.f64_ne(),
            }
        }
        other => {
            emit_f64(other, params, layout, owner, bindings, calcs, math, b);
            b.f64_const(0.0);
            b.f64_ne();
        }
    }
}
