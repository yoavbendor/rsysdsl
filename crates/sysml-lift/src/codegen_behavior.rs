//! IR -> Rust that runs: `#[sysml::action] fn`, `#[sysml::calc] fn` and `#[sysml::state] enum`.
//!
//! What the Rust forms cannot say is an `Err` with the reason; the caller then writes the
//! declaration alone and reports the loss.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_core::measures::{quantity_type, UNITS};
use sysml_ir::expr::{render, BinOp, Expr};
use sysml_ir::names::{bare, last, owner_and_name, segments};
use sysml_ir::*;

use crate::codegen::{
    attr_args, emit_doc_comments, emit_rust_tbd_attrs, escape_rust_str, is_checked_si_unit,
    param_args, to_pascal_ident, to_snake_ident,
};
use crate::codegen_structure::{ByName, Enums};
use crate::lift::clean_lifted_unit;
use crate::types::{join, Types};

type Res<T> = Result<T, String>;

/// The type of an expression, as far as the generated Rust depends on it.
#[derive(Debug, Clone, PartialEq)]
enum Ty {
    Real,
    Int,
    Bool,
    Quantity,
    /// A part or an item, by its [`Types::key`].
    Def(String),
    /// A value of the enumeration of this name.
    Enum(String),
    /// A parameter that things are sent to.
    Receiver,
}

/// The behaviors of a model, converted when they are first asked for.
pub(crate) struct Behaviors<'a> {
    pub types: &'a Types,
    /// The Rust module of each action and calculation.
    modules: ByName<String>,
    actions: ByName<&'a ActionDef>,
    calcs: ByName<&'a CalcDef>,
    attributes: ByName<&'a [AttributeUsage]>,
    parts: ByName<&'a [PartUsage]>,
    enums: Enums<'a>,
    /// By the address of the definition: another package can have one of the same name.
    done: RefCell<BTreeMap<*const ActionDef, Res<String>>>,
    called_calcs: RefCell<BTreeSet<*const CalcDef>>,
}

impl<'a> Behaviors<'a> {
    pub(crate) fn new(model: &'a Model, types: &'a Types) -> Self {
        let mut all = Self {
            types,
            modules: ByName::default(),
            actions: ByName::default(),
            calcs: ByName::default(),
            attributes: ByName::default(),
            parts: ByName::default(),
            enums: Enums::new(model, types),
            done: RefCell::default(),
            called_calcs: RefCell::default(),
        };
        for p in &model.packages {
            all.index(p, "crate", "");
        }
        // Every action and state machine is converted once now, so that it is known which calcs
        // they call.
        for p in &model.packages {
            all.convert_all(p);
        }
        all
    }

    /// The type of a number, a Boolean or a value of an enumeration.
    fn value_type(&self, sysml: &str) -> Res<Ty> {
        match self.enums.path(sysml) {
            Some(_) => Ok(Ty::Enum(self.types.key(sysml).to_string())),
            None => number_type(sysml),
        }
    }

    /// The type of the parameter `p`: with a unit it is a quantity, as an attribute is.
    fn param_type(&self, p: &AttributeUsage) -> Res<Ty> {
        match &p.unit {
            Some(_) => self.attribute_type(p),
            None => self.number_or_value(p.type_name.as_deref().unwrap_or_default()),
        }
    }

    fn rust_type(&self, ty: &Ty) -> String {
        match ty {
            Ty::Enum(e) => self.enums.path(e).unwrap_or_default().to_string(),
            ty => rust_type(ty).to_string(),
        }
    }

    /// The type of the field that the code generator writes for an attribute.
    fn attribute_type(&self, a: &AttributeUsage) -> Res<Ty> {
        match (self.enums.attribute_type(a), a.type_name.as_deref()) {
            ("Quantity<f64>", _) => Ok(Ty::Quantity),
            (_, Some(t)) => self.number_or_value(t),
            (_, None) => Ok(Ty::Real),
        }
    }

    /// The type of an attribute or a parameter: one of a [`library_quantity`] without a unit is an
    /// `f64` that keeps its SysML type (`ty = "DurationValue"`).
    fn number_or_value(&self, sysml: &str) -> Res<Ty> {
        match library_quantity(sysml) {
            true => Ok(Ty::Real),
            false => self.value_type(sysml),
        }
    }

    fn index(&mut self, package: &'a Package, parent: &str, scope: &str) {
        let module = format!("{parent}::{}", to_snake_ident(&package.name));
        let path = join(scope, &package.name);
        let key = |name: &str| self.types.own_key(&path, name);
        for m in &package.members {
            match m {
                PackageMember::ActionDef(a) => {
                    self.modules.insert(key(&a.name), module.clone());
                    self.actions.insert(key(&a.name), a);
                }
                PackageMember::CalcDef(c) => {
                    self.modules.insert(key(&c.name), module.clone());
                    self.calcs.insert(key(&c.name), c);
                }
                PackageMember::ItemDef(i) => {
                    self.attributes.insert(key(&i.name), &i.attributes);
                }
                PackageMember::PartDef(p) => {
                    self.attributes.insert(key(&p.name), &p.attributes);
                    self.parts.insert(key(&p.name), &p.parts);
                }
                PackageMember::Package(sub) => self.index(sub, &module, &path),
                _ => {}
            }
        }
    }

    fn convert_all(&self, package: &Package) {
        for m in &package.members {
            match m {
                PackageMember::ActionDef(a) => {
                    // One without steps is a function only when something calls it.
                    match ActionList::parts_and_steps(&a.body) {
                        Some(list) => self.convert_steps(list.parts.into_iter()),
                        None => {
                            let _ = self.action(a);
                        }
                    }
                }
                PackageMember::StateDef(s) => {
                    let _ = self.state(s, false);
                }
                PackageMember::PartDef(p) => self.convert_performed(&p.performs, &p.parts),
                PackageMember::PartUsage(u) => {
                    self.convert_performed(&u.performs, &u.nested_parts);
                }
                PackageMember::Package(sub) => self.convert_all(sub),
                _ => {}
            }
        }
    }

    fn convert_steps<'u>(&self, usages: impl Iterator<Item = &'u ActionUsage>) {
        for usage in usages.filter(|u| ActionList::steps(&u.body).is_none()) {
            let _ = self.steps_in_place(&steps_of(usage, "Steps"));
        }
    }

    fn convert_performed(&self, performs: &[PerformAction], parts: &[PartUsage]) {
        self.convert_steps(performs.iter().filter_map(|x| x.detail.as_ref()));
        for part in parts {
            self.convert_performed(&part.performs, &part.nested_parts);
        }
    }

    /// Has the action steps, or does a behavior call it, so that it has to be a function?
    pub(crate) fn runs(&self, action: &ActionDef) -> bool {
        let converted = self.done.borrow();
        ActionList::parts_and_steps(&action.body).is_none()
            || converted.contains_key(&std::ptr::from_ref(action))
    }

    /// Is the calc called by a behavior, so that it has to be a function?
    pub(crate) fn calls(&self, calc: &CalcDef) -> bool {
        self.called_calcs
            .borrow()
            .contains(&std::ptr::from_ref(calc))
    }

    /// `path::to::name` of the function for a definition, as seen from anywhere.
    fn function(&self, def: &str) -> Res<String> {
        let name = rust_name(&lower_first(last(def)))?;
        match self.modules.get(self.types.key(def)) {
            Some(module) => Ok(format!("{module}::{name}")),
            None => Err(format!("`{def}` is not defined in the model")),
        }
    }

    // ---- actions ----

    /// `#[sysml::action] pub fn ...` for a definition with steps.
    pub(crate) fn action(&self, a: &ActionDef) -> Res<String> {
        if let Some(done) = self.done.borrow().get(&std::ptr::from_ref(a)) {
            return done.clone();
        }
        let started = Err(format!("`{}` performs itself", a.name));
        self.done.borrow_mut().insert(a, started);
        let result = self.convert_action(a);
        self.done.borrow_mut().insert(a, result.clone());
        result
    }

    fn convert_action(&self, a: &ActionDef) -> Res<String> {
        if !a.body.is_empty() && ActionList::parts_and_steps(&a.body).is_some() {
            return Err("its parts have no order".into());
        }
        let mut out = self.function_of(a, "action")?;
        // What refers to the action by its type name still does.
        alias(
            &a.name,
            "action",
            &rust_name(&lower_first(&a.name))?,
            &mut out,
        );
        Ok(out)
    }

    /// The steps that a part writes where it performs the action: the name of the function and
    /// the function.
    pub(crate) fn steps_in_place(&self, a: &ActionDef) -> Res<(String, String)> {
        let name = rust_name(&lower_first(&a.name))?;
        Ok((name, self.function_of(a, "action(inline)")?))
    }

    fn function_of(&self, a: &ActionDef, attribute: &str) -> Res<String> {
        if a.is_abstract || !a.specializes.is_empty() || !a.refinements.is_empty() {
            return Err("an action function cannot specialize or refine".into());
        }
        let name = rust_name(&lower_first(&a.name))?;
        let mut code = Code::new(self, &a.name);
        code.mutable = assigned_roots(&a.body);
        let mut params = Vec::new();
        for p in &a.params {
            params.push(code.param(p, &a.body)?);
        }
        code.steps(&a.body, 2)?;
        let mut out = String::new();
        emit_doc_comments(&a.doc, "    ", &mut out);
        let _ = writeln!(out, "    #[sysml::{attribute}]");
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&a.name));
        let params = param_list(&params);
        let _ = writeln!(out, "    pub fn {name}({params}) {{");
        out.push_str(&code.out);
        let _ = writeln!(out, "    }}");
        Ok(out)
    }

    /// The item types sent to the parameter `to` in `body`, directly or by an action it performs.
    fn received(&self, body: &[BodyStep], to: &str, found: &mut BTreeSet<String>) -> Res<()> {
        for step in body {
            match &step.node {
                ActionNode::Send {
                    payload: Some(p),
                    to: Some(t),
                    ..
                } if t == to => {
                    let (item, _) = constructor(p)?;
                    found.insert(self.types.key(item).to_string());
                }
                ActionNode::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    self.received(then_body, to, found)?;
                    self.received(else_body.as_deref().unwrap_or(&[]), to, found)?;
                }
                ActionNode::While { body, .. } | ActionNode::For { body, .. } => {
                    self.received(body, to, found)?;
                }
                ActionNode::Perform(usage) => {
                    let def = usage.type_name.as_ref();
                    let Some(callee) = def.and_then(|t| self.actions.get(self.types.key(t))) else {
                        continue;
                    };
                    for arg in usage.arguments.iter().filter(|a| last(&a.value) == to) {
                        self.received(&callee.body, &arg.name, found)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    // ---- calculations ----

    /// `#[sysml::calc] pub fn ...`.
    pub(crate) fn calc(&self, c: &CalcDef) -> Res<String> {
        if !matches!(c.return_name.as_str(), "" | "result")
            || c.return_subsets.is_some()
            || c.return_multiplicity.is_some()
        {
            return Err("its result has a name or a kind of its own".into());
        }
        let of_part = c.rate_of.as_deref().and_then(|f| self.law_of_part(c, f));
        let c = of_part.as_ref().unwrap_or(c);
        let name = rust_name(&c.name)?;
        let mut code = Code::new(self, &c.name);
        let mut params = Vec::new();
        for p in &c.params {
            if p.subsets.is_some() || p.multiplicity.is_some() || p.value.is_some() {
                return Err(format!("parameter `{}` is not a plain number", p.name));
            }
            let part = self.types.key(&p.type_name);
            let ty = match self.attributes.has(part) {
                true => Ty::Def(part.to_string()),
                false => self.value_type(part)?,
            };
            let rust = code.declare(&p.name, ty.clone())?;
            let mut param = String::new();
            emit_doc_comments(&p.doc, "        ", &mut param);
            param.push_str(&match ty {
                Ty::Def(d) => format!("{rust}: &{}", self.types.rust(&d)),
                ty => format!("{rust}: {}", self.rust_type(&ty)),
            });
            params.push(param);
        }
        for l in &c.locals {
            let (value, ty) = code.formula(&l.expr)?;
            let rust = code.declare(&l.name, ty)?;
            let _ = writeln!(code.out, "        let {rust} = {value};");
        }
        let returns = number_type(&c.return_type)?;
        let (value, ty) = code.formula(&c.result_expr)?;
        let value = coerce(value, &ty, &returns)?;
        let mut out = String::new();
        emit_doc_comments(&c.doc, "    ", &mut out);
        let law = c.rate_of.as_ref().map(|f| self.law(f)).transpose()?;
        let _ = writeln!(out, "    #[sysml::calc{}]", law.unwrap_or_default());
        let params = param_list(&params);
        let _ = writeln!(
            out,
            "    pub fn {name}({params}) -> {} {{",
            rust_type(&returns)
        );
        let _ = writeln!(out, "{}        {value}\n    }}", code.out);
        alias(&c.name, "calc", &name, &mut out);
        Ok(out)
    }

    /// A law on numbers (`in power; in cap; power / cap`) as Rust writes it, on the part that has them:
    /// `in heater : Heater; heater.power / heater.cap`. `None` if it is one, or if the part lacks one.
    fn law_of_part(&self, c: &CalcDef, feature: &str) -> Option<CalcDef> {
        let (part, _) = owner_and_name(feature)?;
        let of = self.attributes.get(self.types.key(part))?;
        let is_there = |p: &CalcParam| of.iter().any(|a| a.known_as() == Some(&p.name));
        if c.params.is_empty() || !c.params.iter().all(is_there) {
            return None;
        }
        let names: BTreeSet<&str> = c.params.iter().map(|p| p.name.as_str()).collect();
        let locals = c.locals.iter().map(|l| l.name.as_str());
        let taken: BTreeSet<&str> = names.iter().copied().chain(locals).collect();
        let mut subject = lower_first(last(part));
        while taken.contains(subject.as_str()) {
            subject.push('_');
        }
        let of_subject = |f: &Formula| {
            let mut tree = f.tree().ok()?.clone();
            put_in_front(&mut tree, &names, &subject);
            Some(Formula::from(sysml_ir::expr::render(&tree)))
        };
        let mut out = c.clone();
        for local in &mut out.locals {
            local.expr = of_subject(&local.expr)?;
        }
        out.result_expr = of_subject(&c.result_expr)?;
        out.params = vec![CalcParam {
            name: subject.clone(),
            type_name: part.to_string(),
            ..CalcParam::default()
        }];
        Some(out)
    }

    /// `(rate_of = Tank::level)` for `Tank::level`.
    fn law(&self, feature: &str) -> Res<String> {
        let known = owner_and_name(feature).filter(|(part, name)| {
            let of = self
                .attributes
                .get(self.types.key(part))
                .unwrap_or_default();
            of.iter().any(|a| a.name.as_deref() == Some(*name))
        });
        let (part, name) = known.ok_or(format!("`{feature}` is not a feature of the model"))?;
        Ok(format!(
            "(rate_of = {}::{})",
            self.types.rust(part),
            to_snake_ident(name)
        ))
    }

    // ---- state machines ----

    /// `#[sysml::state] pub enum ...`; `inline` for one that a part exhibits without a definition.
    pub(crate) fn state(&self, s: &StateDef, inline: bool) -> Res<String> {
        if s.states.is_empty() {
            return Err("it has no states".into());
        }
        if s.is_parallel {
            return Err("its states are parallel".into());
        }
        if s.is_abstract || s.entry_action.is_some() || s.do_action.is_some() {
            return Err("it is abstract or has an action of its own".into());
        }
        if s.exit_action.is_some() {
            return Err("it has an exit action of its own".into());
        }
        let mut out = String::new();
        emit_doc_comments(&s.doc, "    ", &mut out);
        let mut options = Vec::new();
        if inline {
            options.push("inline".to_string());
        }
        if s.initial_state.is_none() && !s.states.is_empty() {
            options.push("unstated_start".to_string());
        }
        if let Some(t) = &s.subject_type {
            options.push(format!("subject = {}", self.types.rust(t)));
        }
        let options = match options.is_empty() {
            true => String::new(),
            false => format!("({})", options.join(", ")),
        };
        let _ = writeln!(out, "    #[sysml::state{options}]");
        emit_rust_tbd_attrs(&s.tbd, "    ", &mut out);
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&s.name));
        if !s.specializes.is_empty() {
            let bases = s.specializes.iter().map(|b| self.types.rust(b));
            let bases = bases.collect::<Vec<_>>().join(", ");
            let _ = writeln!(out, "    #[sysml::specializes({bases})]");
        }
        let _ = writeln!(out, "    #[derive(Debug, Clone, Copy, PartialEq, Eq)]");
        let _ = writeln!(out, "    pub enum {} {{", to_pascal_ident(&s.name));
        let mut variants = BTreeSet::new();
        for state in &s.states {
            if !variants.insert(to_pascal_ident(&state.name)) {
                return Err(format!(
                    "two states become `{}`",
                    to_pascal_ident(&state.name)
                ));
            }
        }
        let known = |name: &str| s.states.iter().any(|st| st.name == bare(name));
        if let Some(t) = (s.transitions.iter()).find(|t| !known(&t.source) || !known(&t.target)) {
            return Err(format!("no states for `{}` -> `{}`", t.source, t.target));
        }
        for state in &s.states {
            self.variant(s, state, &mut out)?;
        }
        let _ = writeln!(out, "    }}\n");
        Ok(out)
    }

    fn variant(&self, machine: &StateDef, state: &StateUsage, out: &mut String) -> Res<()> {
        if !state.states.is_empty() || !state.transitions.is_empty() || state.is_parallel {
            return Err(format!("`{}` has states of its own", state.name));
        }
        emit_doc_comments(&state.doc, "        ", out);
        emit_rust_tbd_attrs(&state.tbd, "        ", out);
        if machine.initial_state.as_ref() == Some(&state.name) {
            let _ = writeln!(out, "        #[sysml::initial]");
        }
        let variant = to_pascal_ident(&state.name);
        if lower_first(&variant) != state.name {
            let name = escape_rust_str(&state.name);
            let _ = writeln!(out, "        #[sysml::name = \"{name}\"]");
        }
        if let Some(t) = &state.type_name {
            let ty = self.types.rust(t);
            let _ = writeln!(out, "        #[sysml::state_type({ty})]");
        }
        let mut uses = BTreeMap::new();
        for (key, action) in [
            ("entry", &state.entry_action),
            ("during", &state.do_action),
            ("exit", &state.exit_action),
        ] {
            if let Some(a) = action {
                let n = uses.entry(&a.type_name).or_insert(0);
                *n += 1;
                // Older models repeat the name, which is not valid: the Rust form numbers it.
                let repeated = self.action_call(machine, None, a, 1);
                let call = repeated.or_else(|_| self.action_call(machine, None, a, *n))?;
                let _ = writeln!(out, "        #[sysml::{key}({call})]");
            }
        }
        for t in machine
            .transitions
            .iter()
            .filter(|t| bare(&t.source) == state.name)
        {
            let _ = writeln!(
                out,
                "        #[sysml::transition({})]",
                self.transition(machine, t)?
            );
        }
        let _ = writeln!(out, "        {variant},");
        Ok(())
    }

    /// The names in the guards, times and calls of a machine.
    fn machine_scope(&self, machine: &StateDef, event: Option<&Transition>) -> Code<'_> {
        let mut code = Code::new(self, &machine.name);
        code.in_guard = true;
        if let Some(t) = &machine.subject_type {
            let ty = Ty::Def(self.types.key(t).to_string());
            code.names.insert("target".into(), ("subject".into(), ty));
        }
        if let Some(item) = event.and_then(|t| t.trigger.as_ref()) {
            let ty = Ty::Def(self.types.key(item).to_string());
            let payload = event.and_then(|t| t.trigger_payload_name.clone());
            let payload = payload.unwrap_or_else(|| "payload".into());
            code.names.insert(payload, ("event".into(), ty));
        }
        code
    }

    fn transition(&self, machine: &StateDef, t: &Transition) -> Res<String> {
        let mut args = Vec::new();
        if let Some(n) = &t.name {
            args.push(format!("name = \"{}\"", escape_rust_str(n)));
        }
        let scope = self.machine_scope(machine, Some(t));
        if let Some(item) = &t.trigger {
            if !self.attributes.has(self.types.key(item)) {
                return Err(format!(
                    "`{item}`, which it accepts, is not an item of the model"
                ));
            }
            args.push(format!("on = {}", self.types.rust(item)));
        }
        match &t.timing {
            None => {}
            Some(TimedTrigger {
                kind: TriggerKind::After,
                expr,
            }) => args.push(format!("after = {}", scope.seconds(expr)?)),
            Some(TimedTrigger {
                kind: TriggerKind::When,
                expr,
            }) => args.push(format!("when = {}", scope.formula(expr)?.0)),
            Some(at) => return Err(format!("`{at}` waits for a time of day")),
        }
        if let Some(g) = &t.guard {
            args.push(format!("guard = {}", scope.formula(g)?.0));
        }
        if let Some(e) = &t.effect {
            args.push(format!("effect = \"{}\"", escape_rust_str(e)));
        }
        if let Some(a) = &t.effect_action {
            args.push(format!(
                "effect = {}",
                self.action_call(machine, Some(t), a, 1)?
            ));
        }
        if let Some(d) = &t.doc {
            args.push(format!("doc = \"{}\"", escape_rust_str(d)));
        }
        if let Some(mark) = t.tbd.first() {
            args.push(format!("tbd = \"{}\"", escape_rust_str(&mark.reason)));
        }
        args.push(format!("to = {}", to_pascal_ident(&t.target)));
        Ok(args.join(", "))
    }

    /// An entry, do, exit or effect action as the call of an action function: the `n`th use of its
    /// definition there.
    fn action_call(
        &self,
        machine: &StateDef,
        event: Option<&Transition>,
        a: &ActionUsage,
        n: usize,
    ) -> Res<String> {
        let def = plain_use(a)?;
        self.machine_scope(machine, event)
            .call(&a.name, def, &a.arguments, n)
    }
}

/// `a: f64, b: f64`, or a line of its own for each one that says more than its type.
fn param_list(params: &[String]) -> String {
    let lines = params
        .iter()
        .map(|p| format!("        {},\n", p.trim_start()));
    match params.iter().any(|p| p.contains('\n')) {
        true => format!("\n{}    ", lines.collect::<String>()),
        false => params.join(", "),
    }
}

/// The definition of an action that is used as it is, which is a call in Rust.
fn plain_use(a: &ActionUsage) -> Res<&str> {
    let plain = a.references.is_none()
        && a.body.is_empty()
        && a.multiplicity.is_none()
        && a.redefines.is_empty()
        && a.subsets.is_empty();
    let def = a.type_name.as_deref().filter(|_| plain);
    def.ok_or_else(|| format!("action `{}` is not the use of an action definition", a.name))
}

/// The steps written where an action is used, as an action called `name`.
pub(crate) fn steps_of(usage: &ActionUsage, name: &str) -> ActionDef {
    ActionDef {
        name: name.to_string(),
        doc: usage.doc.clone(),
        body: usage.body.clone(),
        ..ActionDef::default()
    }
}

/// `pub type SwitchOff = __sysml_action_marker_switch_off;`
fn alias(def: &str, kind: &str, function: &str, out: &mut String) {
    let ty = to_pascal_ident(def);
    let _ = writeln!(
        out,
        "    pub type {ty} = __sysml_{kind}_marker_{function};\n"
    );
}

/// The code of one function, or of the expressions of one state machine.
struct Code<'b> {
    all: &'b Behaviors<'b>,
    /// The definition: its members can be written `Owner::name`.
    owner: String,
    names: BTreeMap<String, (String, Ty)>,
    mutable: BTreeSet<String>,
    /// In the attributes of a state machine numbers of any type mix.
    in_guard: bool,
    performed: BTreeMap<String, usize>,
    out: String,
}

impl<'b> Code<'b> {
    fn new(all: &'b Behaviors<'_>, owner: &str) -> Self {
        Self {
            all,
            owner: owner.to_string(),
            names: BTreeMap::new(),
            mutable: BTreeSet::new(),
            in_guard: false,
            performed: BTreeMap::new(),
            out: String::new(),
        }
    }

    fn declare(&mut self, name: &str, ty: Ty) -> Res<String> {
        let rust = rust_name(name)?;
        self.names.insert(name.to_string(), (rust.clone(), ty));
        Ok(rust)
    }

    fn param(&mut self, p: &AttributeUsage, body: &[BodyStep]) -> Res<String> {
        let (Some(name), Some(type_name)) = (&p.name, p.type_name.as_deref()) else {
            return Err("a parameter has no name or no type".into());
        };
        if !p.redefines.is_empty() {
            return Err(format!("`{name}` redefines another parameter"));
        }
        let ty = match last(type_name) {
            "Occurrence" => Ty::Receiver,
            _ => {
                let part = self.all.types.key(type_name).to_string();
                let value = self.all.param_type(p);
                value.unwrap_or(Ty::Def(part))
            }
        };
        let rust = self.declare(name, ty.clone())?;
        let more = param_attributes(p);
        let ty = match &ty {
            Ty::Receiver => {
                let mut items = BTreeSet::new();
                self.all.received(body, name, &mut items)?;
                if items.is_empty() {
                    return Err(format!("nothing is sent to `{name}`"));
                }
                let items = items
                    .iter()
                    .map(|i| format!("Receives<{}> + ", self.all.types.rust(i)));
                format!("(impl {}?Sized)", items.collect::<String>())
            }
            Ty::Def(d) if self.all.attributes.has(d) => self.all.types.rust(d),
            Ty::Def(d) => return Err(format!("parameter type `{d}` is not a part or an item")),
            value => self.all.rust_type(value),
        };
        match (p.direction.unwrap_or_default(), &self.names[name].1) {
            (Direction::InOut, _) => Ok(format!("{more}{rust}: &mut {ty}")),
            (Direction::In, Ty::Def(_)) => Ok(format!("{more}{rust}: &{ty}")),
            (Direction::In, _) => Ok(format!("{more}{rust}: {ty}")),
            (Direction::Out, _) => Err(format!("`{name}` is an `out` parameter")),
        }
    }

    // ---- steps ----

    fn steps(&mut self, body: &[BodyStep], level: usize) -> Res<()> {
        let outer = self.names.clone();
        for (i, step) in body.iter().enumerate() {
            let is_step = !matches!(step.node, ActionNode::Local { .. });
            if i > 0 && is_step && !step.is_then {
                return Err("its steps have no order (`then` is missing)".into());
            }
            self.step(&step.node, level)?;
        }
        self.names = outer;
        Ok(())
    }

    fn line(&mut self, level: usize, text: &str) {
        let _ = writeln!(self.out, "{}{text}", "    ".repeat(level));
    }

    fn step(&mut self, node: &ActionNode, level: usize) -> Res<()> {
        match node {
            ActionNode::Local {
                name,
                type_name,
                value: Some(value),
            } => {
                let (mut value, mut ty) = self.formula(value)?;
                let mut annotation = String::new();
                if let Some(t) = type_name {
                    let declared = self.all.value_type(t)?;
                    value = coerce(value, &ty, &declared)?;
                    annotation = format!(": {}", self.all.rust_type(&declared));
                    ty = declared;
                }
                let mutability = ["", "mut "][self.mutable.contains(name) as usize];
                let name = self.declare(name, ty)?;
                self.line(
                    level,
                    &format!("let {mutability}{name}{annotation} = {value};"),
                );
            }
            ActionNode::Assign { target, value } => {
                let (target, want) = self.formula(target)?;
                let value = self.value(tree(value)?, &want)?;
                self.line(level, &format!("{target} = {value};"));
            }
            ActionNode::If {
                condition,
                then_body,
                else_body,
            } => {
                let condition = self.condition(condition)?;
                self.line(level, &format!("if {condition} {{"));
                self.steps(then_body, level + 1)?;
                if let Some(e) = else_body {
                    self.line(level, "} else {");
                    self.steps(e, level + 1)?;
                }
                self.line(level, "}");
            }
            ActionNode::While {
                condition: Some(c),
                body,
                until: None,
            } => {
                let condition = self.condition(c)?;
                self.line(level, &format!("while {condition} {{"));
                self.steps(body, level + 1)?;
                self.line(level, "}");
            }
            ActionNode::For {
                var,
                sequence,
                body,
            } => {
                let Expr::Range(lhs, rhs) = tree(sequence)? else {
                    return Err(format!("`{sequence}` is not a range"));
                };
                let ((from, a), (to, b)) = (self.expr(lhs)?, self.expr(rhs)?);
                if (&a, &b) != (&Ty::Int, &Ty::Int) {
                    return Err(format!("`{sequence}` is not a range of integers"));
                }
                let outer = self.names.clone();
                let var = self.declare(var, Ty::Int)?;
                self.line(level, &format!("for {var} in {from}..={to} {{"));
                self.steps(body, level + 1)?;
                self.names = outer;
                self.line(level, "}");
            }
            ActionNode::Send {
                payload: Some(p),
                via: None,
                to: Some(to),
            } => {
                let item = self.new_item(p)?;
                let (to, ty) = self.formula(to)?;
                if ty != Ty::Receiver {
                    return Err(format!("`{to}` is not a parameter to send to"));
                }
                self.line(level, &format!("{to}.send({item});"));
            }
            ActionNode::Perform(usage) => {
                let def = plain_use(usage)?;
                let n = self.performed.entry(last(def).to_string()).or_default();
                *n += 1;
                let n = *n;
                let call = self.call(&usage.name, def, &usage.arguments, n)?;
                self.line(level, &format!("{call};"));
            }
            other => return Err(format!("no Rust form for {}", kind(other))),
        }
        Ok(())
    }

    fn condition(&self, condition: &Formula) -> Res<String> {
        match self.formula(condition)? {
            (c, Ty::Bool) => Ok(c),
            _ => Err(format!("`{condition}` is not a condition")),
        }
    }

    /// The `n`th use of the action `def` as a call.
    fn call(&self, name: &str, def: &str, arguments: &[Argument], n: usize) -> Res<String> {
        let key = self.all.types.key(def);
        let def = last(def);
        let Some(action) = self.all.actions.get(key) else {
            return Err(format!("`{def}` is not an action of the model"));
        };
        self.all
            .action(action)
            .map_err(|e| format!("`{def}`: {e}"))?;
        let expected = match n {
            1 => lower_first(def),
            n => format!("{}{n}", lower_first(def)),
        };
        if name != expected {
            return Err(format!(
                "the use of `{def}` is called `{name}`, not `{expected}`"
            ));
        }
        let mut args = Vec::new();
        for p in &action.params {
            let name = p.known_as().unwrap_or_default();
            let Some(arg) = arguments.iter().find(|a| a.name == name) else {
                return Err(format!("`{def}` gets no `{name}`"));
            };
            let (value, ty) = self.formula(&arg.value)?;
            let is_changed = p.direction == Some(Direction::InOut);
            args.push(match (&ty, self.all.param_type(p)) {
                (Ty::Receiver, _) => format!("&mut *{value}"),
                (Ty::Def(_), _) if !value.contains('.') => value,
                (Ty::Def(_), _) if is_changed => format!("&mut {value}"),
                (Ty::Def(_), _) => format!("&{value}"),
                (_, Ok(want)) => coerce(value, &ty, &want)?,
                (_, Err(e)) => return Err(e),
            });
        }
        Ok(format!("{}({})", self.all.function(key)?, args.join(", ")))
    }

    /// `new Beep(volume = x)` -> `Beep { volume: x }`.
    fn new_item(&self, payload: &Formula) -> Res<String> {
        let (item, args) = constructor(payload)?;
        let ty = self.all.types.rust(item);
        let Some(attributes) = self.all.attributes.get(self.all.types.key(item)) else {
            return Err(format!("`{item}` is not an item of the model"));
        };
        if attributes.len() != args.len() {
            return Err(format!("`{payload}` does not set every value"));
        }
        let mut fields = Vec::new();
        for (name, value) in args {
            let field = attributes.iter().find(|a| a.name.as_ref() == Some(name));
            let field = field.ok_or(format!("`{item}` has no `{name}`"))?;
            let want = self.all.attribute_type(field)?;
            fields.push(format!(
                "{}: {}",
                field_name(name, attributes)?,
                self.value(value, &want)?
            ));
        }
        match fields.is_empty() {
            true => Ok(ty),
            false => Ok(format!("{ty} {{ {} }}", fields.join(", "))),
        }
    }

    /// The time of `accept after`.
    fn seconds(&self, time: &Formula) -> Res<String> {
        let (value, unit) = match tree(time)? {
            Expr::WithUnit(value, unit) => (&**value, Some(last(unit))),
            e => (e, None),
        };
        match (unit, self.expr(value)?) {
            (Some("s"), (v, Ty::Real)) => Ok(v),
            (Some("s"), (v, Ty::Int)) => Ok(match v.parse::<u64>() {
                Ok(_) => format!("{v}.0"),
                Err(_) => return Err(format!("`{time}` is not a real number of seconds")),
            }),
            (None, (v, Ty::Quantity)) => Ok(v),
            _ => Err(format!("`{time}` is not a time in seconds")),
        }
    }

    // ---- expressions ----

    fn formula(&self, formula: &Formula) -> Res<(String, Ty)> {
        self.expr(tree(formula)?)
    }

    /// The expression as a value of the type `want`.
    fn value(&self, e: &Expr, want: &Ty) -> Res<String> {
        match want {
            Ty::Quantity => self.quantity(e),
            _ => {
                let (value, ty) = self.expr(e)?;
                coerce(value, &ty, want)
            }
        }
    }

    /// A quantity: written out, a value of the model, a sum of such, or a multiple of one.
    fn quantity(&self, e: &Expr) -> Res<String> {
        if let Expr::Bin(op @ (BinOp::Add | BinOp::Sub), lhs, rhs) = e {
            let (a, mut b) = (self.quantity(lhs)?, self.quantity(rhs)?);
            if matches!(**rhs, Expr::Bin(..)) {
                b = format!("({b})");
            }
            return Ok(format!("{a} {} {b}", op.symbol()));
        }
        if let Expr::Bin(op @ (BinOp::Mul | BinOp::Div), lhs, rhs) = e {
            let (number, ty) = self.operand(rhs, precedence(*op) + 1)?;
            // By another quantity it is one of another kind.
            if ty != Ty::Quantity {
                if let Ok(a) = self.quantity(lhs) {
                    let sum = matches!(**lhs, Expr::Bin(BinOp::Add | BinOp::Sub, ..));
                    let a = if sum { format!("({a})") } else { a };
                    let number = coerce(number, &ty, &Ty::Real)?;
                    return Ok(format!("{a} {} {number}", op.symbol()));
                }
            }
        }
        let (value, ty) = self.expr(e)?;
        coerce(value, &ty, &Ty::Quantity)
            .map_err(|_| format!("`{}` has no unit, and one is needed", render(e)))
    }

    /// `number [unit]`.
    fn with_unit(&self, number: &Expr, unit: &str) -> Res<(String, Ty)> {
        let value = self.value(number, &Ty::Real)?;
        let unit = clean_lifted_unit(unit);
        if !is_checked_si_unit(&unit) {
            return Err(format!("`{unit}` is not a unit that the Rust form knows"));
        }
        Ok((format!("Quantity::new({value}, \"{unit}\")"), Ty::Quantity))
    }

    fn expr(&self, e: &Expr) -> Res<(String, Ty)> {
        let no = || Err(format!("no Rust form for `{}`", render(e)));
        match e {
            Expr::Bool(b) => Ok((b.to_string(), Ty::Bool)),
            Expr::Num { text, .. } => {
                let is_whole = text.bytes().all(|b| b.is_ascii_digit());
                let zero = if text.starts_with('.') { "0" } else { "" };
                Ok((
                    format!("{zero}{text}"),
                    if is_whole { Ty::Int } else { Ty::Real },
                ))
            }
            Expr::Ref(path) => {
                let mut at = self.name(&path[0])?;
                for member in &path[1..] {
                    at = self.member(at, last(member))?;
                }
                Ok(at)
            }
            Expr::WithUnit(number, unit) => self.with_unit(number, unit),
            Expr::If(condition, then, other) => {
                let (c, Ty::Bool) = self.expr(condition)? else {
                    return no();
                };
                let (a, b, ty) = same_type(self.expr(then)?, self.expr(other)?)?;
                Ok((format!("if {c} {{ {a} }} else {{ {b} }}"), ty))
            }
            Expr::Not(x) => match self.operand(x, 9)? {
                (v, Ty::Bool) => Ok((format!("!{v}"), Ty::Bool)),
                _ => no(),
            },
            Expr::Neg(x) => match self.operand(x, 9)? {
                (v, ty @ (Ty::Real | Ty::Int)) => Ok((format!("-{v}"), ty)),
                _ => no(),
            },
            Expr::Bin(op, lhs, rhs) => {
                let binding = precedence(*op);
                // `a < b == c` is not Rust.
                let left = if binding == 3 { 4 } else { binding };
                let (a, b) = (self.operand(lhs, left)?, self.operand(rhs, binding + 1)?);
                self.binary(*op, a, b)
            }
            Expr::Call(name, args) => {
                let values = args.iter().map(|a| self.expr(a));
                self.invocation(name, values.collect::<Res<Vec<_>>>()?)
            }
            Expr::Str(_) | Expr::Range(..) | Expr::New(..) => no(),
        }
    }

    /// An expression below an operator that binds as strongly as `binding`: the parentheses of the
    /// source are not in its syntax tree.
    fn operand(&self, e: &Expr, binding: u8) -> Res<(String, Ty)> {
        let (value, ty) = self.expr(e)?;
        let loose = match e {
            Expr::Bin(op, ..) => precedence(*op) < binding,
            Expr::If(..) => true,
            _ => false,
        };
        Ok((if loose { format!("({value})") } else { value }, ty))
    }

    fn binary(&self, op: BinOp, a: (String, Ty), b: (String, Ty)) -> Res<(String, Ty)> {
        let symbol = match op {
            BinOp::Or => "||",
            BinOp::And => "&&",
            _ => op.symbol(),
        };
        let gives_bool = !matches!(symbol, "+" | "-" | "*" | "/");
        if matches!(symbol, "||" | "&&") {
            return match (&a.1, &b.1) {
                (Ty::Bool, Ty::Bool) => Ok((format!("{} {symbol} {}", a.0, b.0), Ty::Bool)),
                _ => Err(format!("`{}` or `{}` is not a condition", a.0, b.0)),
            };
        }
        if self.in_guard && !matches!(symbol, "==" | "!=") {
            // The generated code converts every number itself.
            let ty = if gives_bool { Ty::Bool } else { Ty::Real };
            return Ok((format!("{} {symbol} {}", a.0, b.0), ty));
        }
        if gives_bool && (&a.1, &b.1) == (&Ty::Quantity, &Ty::Quantity) {
            return Ok((format!("{} {symbol} {}", a.0, b.0), Ty::Bool));
        }
        let (a, b, ty) = same_type(a, b)?;
        if symbol == "/" && ty == Ty::Int {
            // Rust would cut the result off.
            return Err(format!("`{a} / {b}` divides integers"));
        }
        let is_enum = matches!(ty, Ty::Enum(_));
        if matches!(ty, Ty::Def(_) | Ty::Receiver)
            || (is_enum && !matches!(symbol, "==" | "!="))
            || (ty == Ty::Bool && !gives_bool)
        {
            return Err(format!("`{a} {symbol} {b}` is not about numbers"));
        }
        // A cast before `<` would read as the start of type arguments.
        let a = if symbol.starts_with('<') && a.ends_with("as f64") {
            format!("({a})")
        } else {
            a
        };
        Ok((
            format!("{a} {symbol} {b}"),
            if gives_bool { Ty::Bool } else { ty },
        ))
    }

    fn name(&self, name: &str) -> Res<(String, Ty)> {
        let path = segments(name);
        if let [ty @ .., literal] = &path[..] {
            let ty = ty.join("::");
            if let Some(value) = self.all.enums.value(&ty, literal) {
                return Ok((value, Ty::Enum(self.all.types.key(&ty).to_string())));
            }
        }
        let found = match path[..] {
            [name] => self.names.get(name),
            [.., owner, name] if owner == self.owner => self.names.get(name),
            _ => None,
        };
        found
            .cloned()
            .ok_or_else(|| format!("`{name}` is not a parameter or a local"))
    }

    fn member(&self, (base, ty): (String, Ty), name: &str) -> Res<(String, Ty)> {
        let Ty::Def(def) = &ty else {
            return Err(format!("`{base}` has no `{name}`"));
        };
        let attributes = self.all.attributes.get(def).unwrap_or_default();
        let rust = format!("{base}.{}", field_name(name, attributes)?);
        if let Some(a) = attributes.iter().find(|a| a.name.as_deref() == Some(name)) {
            return Ok((rust, self.all.attribute_type(a)?));
        }
        let parts = self.all.parts.get(def).unwrap_or_default();
        match parts.iter().find(|p| p.name.as_deref() == Some(name)) {
            Some(p) if p.multiplicity.is_none() && p.type_names.len() == 1 => {
                let ty = self.all.types.key(&p.type_names[0]);
                Ok((rust, Ty::Def(ty.to_string())))
            }
            _ => Err(format!("`{def}` has no `{name}` of its own")),
        }
    }

    fn invocation(&self, path: &str, args: Vec<(String, Ty)>) -> Res<(String, Ty)> {
        let name = last(path);
        if let ("min" | "max", [a, b]) = (name, &args[..]) {
            let (a, b, ty) = same_type(a.clone(), b.clone())?;
            // `1.0.min(x)` has no type for Rust.
            let a = if a.parse::<f64>().is_ok() {
                format!("{a}_{}", rust_type(&ty))
            } else {
                a
            };
            let a = if a.contains(' ') { format!("({a})") } else { a };
            return Ok((format!("{a}.{name}({b})"), ty));
        }
        if let ("abs" | "sqrt" | "floor" | "round", [(a, ty)]) = (name, &args[..]) {
            let a = coerce(a.clone(), ty, &Ty::Real)?;
            let a = match a.parse::<f64>() {
                Ok(_) => format!("{a}_f64"),
                Err(_) if a.contains(' ') || a.starts_with('-') => format!("({a})"),
                Err(_) => a,
            };
            return Ok((format!("{a}.{name}()"), Ty::Real));
        }
        let key = self.all.types.key(path);
        let Some(calc) = self.all.calcs.get(key) else {
            return Err(format!("`{name}` is not a calculation of the model"));
        };
        if self.in_guard {
            return Err(format!("a guard cannot call `{name}`"));
        }
        self.all.calc(calc).map_err(|e| format!("`{name}`: {e}"))?;
        self.all.called_calcs.borrow_mut().insert(calc);
        if calc.params.len() != args.len() {
            return Err(format!("`{name}` needs {} values", calc.params.len()));
        }
        let mut values = Vec::new();
        for (p, (v, ty)) in calc.params.iter().zip(args) {
            values.push(match (&ty, self.all.value_type(&p.type_name)) {
                (Ty::Def(_), _) if v.contains('.') => format!("&{v}"),
                (Ty::Def(_), _) => v,
                (_, want) => coerce(v, &ty, &want?)?,
            });
        }
        let call = format!("{}({})", self.all.function(key)?, values.join(", "));
        Ok((call, number_type(&calc.return_type)?))
    }
}

// ---- types and names ----

/// How strongly an operator binds; higher is stronger.
fn precedence(op: BinOp) -> u8 {
    match op {
        BinOp::Or => 1,
        BinOp::And => 2,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => 3,
        BinOp::Add | BinOp::Sub => 6,
        BinOp::Mul | BinOp::Div => 7,
    }
}

fn number_type(sysml: &str) -> Res<Ty> {
    match last(sysml) {
        "Real" | "RatioValue" => Ok(Ty::Real),
        "Integer" | "Natural" => Ok(Ty::Int),
        "Boolean" => Ok(Ty::Bool),
        other => Err(format!("`{other}` is not a number or a Boolean")),
    }
}

/// `DurationValue` and the like: the SysML types of the numbers with a unit in their Rust type.
fn library_quantity(sysml: &str) -> bool {
    let mut units = UNITS.iter().map(|(_, unit)| *unit);
    units.any(|unit| quantity_type(unit) == Some(last(sysml)))
}

fn rust_type(ty: &Ty) -> &'static str {
    match ty {
        Ty::Int => "i64",
        Ty::Bool => "bool",
        Ty::Quantity => "Quantity<f64>",
        _ => "f64",
    }
}

/// The value as a value of the type `want`.
fn coerce(value: String, ty: &Ty, want: &Ty) -> Res<String> {
    let whole = !value.contains(' ') || value.ends_with(')') && value.starts_with('(');
    match (ty, want) {
        (a, b) if a == b => Ok(value),
        (Ty::Int, Ty::Real) if value.parse::<u64>().is_ok() => Ok(format!("{value}.0")),
        (Ty::Int, Ty::Real) if !whole => Ok(format!("({value}) as f64")),
        (Ty::Int, Ty::Real) => Ok(format!("{value} as f64")),
        (Ty::Quantity, Ty::Real) => Ok(format!("{value}.value()")),
        _ => Err(format!("`{value}` is not of the type that is needed")),
    }
}

fn same_type(a: (String, Ty), b: (String, Ty)) -> Res<(String, String, Ty)> {
    if a.1 == b.1 && a.1 != Ty::Quantity {
        return Ok((a.0, b.0, a.1));
    }
    let (x, y) = (coerce(a.0, &a.1, &Ty::Real)?, coerce(b.0, &b.1, &Ty::Real)?);
    Ok((x, y, Ty::Real))
}

/// The field of the attribute `name` of a definition with `attributes`. The macros know its SysML name
/// from the definition, so that it can be any, as long as no other becomes the same field.
fn field_name(name: &str, attributes: &[AttributeUsage]) -> Res<String> {
    let rust = to_snake_ident(name);
    let names = attributes.iter().filter_map(|a| a.name.as_deref());
    match names.filter(|n| to_snake_ident(n) == rust).count() {
        1 => Ok(rust),
        _ => rust_name(name),
    }
}

/// The Rust name that the macros turn back into this SysML name.
pub(crate) fn rust_name(sysml: &str) -> Res<String> {
    let rust = to_snake_ident(sysml);
    let mut back = String::new();
    let mut upper = false;
    for c in rust.trim_start_matches("r#").chars() {
        match (c, upper) {
            ('_', _) => upper = !back.is_empty(),
            (c, true) => {
                back.push(c.to_ascii_uppercase());
                upper = false;
            }
            (c, false) => back.push(c),
        }
    }
    match back == sysml {
        true => Ok(rust),
        false => Err(format!("the name `{sysml}` would become `{back}`")),
    }
}

/// `power` becomes `heater.power` for each name in `names`.
fn put_in_front(tree: &mut Expr, names: &BTreeSet<&str>, subject: &str) {
    let inside = |e: &mut Expr| put_in_front(e, names, subject);
    match tree {
        Expr::Ref(path) if path.len() == 1 && names.contains(path[0].as_str()) => {
            path.insert(0, subject.to_string());
        }
        Expr::WithUnit(e, _) | Expr::Neg(e) | Expr::Not(e) => inside(e),
        Expr::Bin(_, l, r) | Expr::Range(l, r) => [l, r].into_iter().for_each(|e| inside(e)),
        Expr::If(c, t, e) => [c, t, e].into_iter().for_each(|e| inside(e)),
        Expr::Call(_, args) => args.iter_mut().for_each(inside),
        _ => {}
    }
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    let first = c.next().map(|f| f.to_ascii_lowercase());
    first.into_iter().chain(c).collect()
}

fn kind(node: &ActionNode) -> &'static str {
    match node {
        ActionNode::First(_) | ActionNode::Succession { .. } => "an order given by `first`",
        ActionNode::Guarded { .. } => "a step with a guard",
        ActionNode::Control { .. } => "fork, join, merge, decide or terminate",
        ActionNode::Accept { .. } => "`accept` in an action (a wait is a state)",
        ActionNode::Send { .. } => "a `send` without `to`",
        ActionNode::While { .. } => "a loop with `until`",
        _ => "a local without a value",
    }
}

/// What stands before a parameter with more to it than a direction, a name and a type.
fn param_attributes(p: &AttributeUsage) -> String {
    // The function gives it its name.
    let unnamed = AttributeUsage {
        name: None,
        ..p.clone()
    };
    let mut out = String::new();
    emit_doc_comments(&p.doc, "        ", &mut out);
    emit_rust_tbd_attrs(&p.tbd, "        ", &mut out);
    let has_type = p.type_name.as_deref().is_some_and(library_quantity);
    let args = param_args(&unnamed).or_else(|| {
        let typed = AttributeUsage {
            type_name: p.type_name.clone(),
            ..AttributeUsage::default()
        };
        has_type.then(|| attr_args(&typed))
    });
    out.extend(args.map(|args| format!("        {args}\n")));
    match out.is_empty() {
        true => out,
        false => format!("{}\n        ", out.trim()),
    }
}

/// The names that some step of `body` assigns to.
fn assigned_roots(body: &[BodyStep]) -> BTreeSet<String> {
    let mut roots = BTreeSet::new();
    for step in body {
        match &step.node {
            ActionNode::Assign { target, .. } => {
                roots.insert(target.split('.').next().unwrap_or(target).to_string());
            }
            ActionNode::If {
                then_body,
                else_body,
                ..
            } => {
                roots.extend(assigned_roots(then_body));
                roots.extend(assigned_roots(else_body.as_deref().unwrap_or(&[])));
            }
            ActionNode::While { body, .. } | ActionNode::For { body, .. } => {
                roots.extend(assigned_roots(body));
            }
            _ => {}
        }
    }
    roots
}

fn tree(formula: &Formula) -> Res<&Expr> {
    let no = |_| format!("`{formula}` is not an expression that Rust can have");
    formula.tree().map_err(no)
}

/// `new Beep(volume = 1.0)` -> `Beep` and its named values.
fn constructor(payload: &Formula) -> Res<(&str, &[(String, Expr)])> {
    match payload.tree() {
        Ok(Expr::New(item, values)) => Ok((item, values)),
        _ => Err(format!("`{payload}` does not make an item with `new`")),
    }
}
