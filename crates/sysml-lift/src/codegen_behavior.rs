//! IR -> Rust that runs: `#[sysml::action] fn`, `#[sysml::calc] fn` and `#[sysml::state] enum`.
//!
//! What the Rust forms cannot say is an `Err` with the reason; the caller then writes the
//! declaration alone and reports the loss.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_ir::names::{last, owner_and_name};
use sysml_ir::*;
use sysmlv2_syntax::ast::{self, BinaryOp, Expr, ExprKind, Literal, TargetRef, UnaryOp};
use sysmlv2_syntax::parser::parse_source;

use crate::codegen::{
    emit_doc_comments, emit_rust_tbd_attrs, escape_rust_str, is_checked_si_unit, to_pascal_ident,
    to_snake_ident,
};
use crate::codegen_structure::{ByName, Enums};
use crate::lift::{clean_lifted_unit, is_unit};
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
            (_, Some(t)) => self.value_type(t),
            (_, None) => Ok(Ty::Real),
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
                    let _ = self.action(a);
                }
                PackageMember::StateDef(s) => {
                    let _ = self.state(s, false);
                }
                PackageMember::Package(sub) => self.convert_all(sub),
                _ => {}
            }
        }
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
        if a.body.is_empty() {
            return Err("it has no steps".into());
        }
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
        let _ = writeln!(out, "    #[sysml::action]");
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&a.name));
        let _ = writeln!(out, "    pub fn {name}({}) {{", params.join(", "));
        out.push_str(&code.out);
        let _ = writeln!(out, "    }}");
        // What refers to the action by its type name still does.
        alias(&a.name, "action", &name, &mut out);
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
                    found.insert(self.types.key(&item).to_string());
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
                ActionNode::Perform {
                    type_name: Some(t),
                    arguments,
                    ..
                } => {
                    let Some(callee) = self.actions.get(self.types.key(t)) else {
                        continue;
                    };
                    for arg in arguments.iter().filter(|a| last(&a.value) == to) {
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
        if !matches!(c.return_name.as_str(), "" | "result") || c.return_subsets.is_some() {
            return Err("its result has a name or a kind of its own".into());
        }
        let name = rust_name(&c.name)?;
        let mut code = Code::new(self, &c.name);
        let mut params = Vec::new();
        for p in &c.params {
            if p.subsets.is_some() || p.multiplicity.is_some() {
                return Err(format!("parameter `{}` is not a plain number", p.name));
            }
            let part = self.types.key(&p.type_name);
            let ty = match self.attributes.has(part) {
                true => Ty::Def(part.to_string()),
                false => self.value_type(part)?,
            };
            let rust = code.declare(&p.name, ty.clone())?;
            params.push(match ty {
                Ty::Def(d) => format!("{rust}: &{}", self.types.rust(&d)),
                ty => format!("{rust}: {}", self.rust_type(&ty)),
            });
        }
        for l in &c.locals {
            let (value, ty) = code.expr_text(&l.expr)?;
            let rust = code.declare(&l.name, ty)?;
            let _ = writeln!(code.out, "        let {rust} = {value};");
        }
        let returns = number_type(&c.return_type)?;
        let (value, ty) = code.expr_text(&c.result_expr)?;
        let value = coerce(value, &ty, &returns)?;
        let mut out = String::new();
        emit_doc_comments(&c.doc, "    ", &mut out);
        let law = c.rate_of.as_ref().map(|f| self.law(f)).transpose()?;
        let _ = writeln!(out, "    #[sysml::calc{}]", law.unwrap_or_default());
        let params = params.join(", ");
        let _ = writeln!(
            out,
            "    pub fn {name}({params}) -> {} {{",
            rust_type(&returns)
        );
        let _ = writeln!(out, "{}        {value}\n    }}", code.out);
        alias(&c.name, "calc", &name, &mut out);
        Ok(out)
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
        let known = |name: &str| s.states.iter().any(|st| st.name == name);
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
        for (key, action) in [
            ("entry", &state.entry_action),
            ("during", &state.do_action),
            ("exit", &state.exit_action),
        ] {
            if let Some(a) = action {
                let call = self.action_call(machine, None, a)?;
                let _ = writeln!(out, "        #[sysml::{key}({call})]");
            }
        }
        for t in machine
            .transitions
            .iter()
            .filter(|t| t.source == state.name)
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
            }) => args.push(format!("when = {}", scope.expr_text(expr)?.0)),
            Some(at) => return Err(format!("`{at}` waits for a time of day")),
        }
        if let Some(g) = &t.guard {
            args.push(format!("guard = {}", scope.expr_text(g)?.0));
        }
        if let Some(e) = &t.effect {
            args.push(format!("effect = \"{}\"", escape_rust_str(e)));
        }
        if let Some(a) = &t.effect_action {
            args.push(format!(
                "effect = {}",
                self.action_call(machine, Some(t), a)?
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

    /// An entry, do, exit or effect action as the call of an action function.
    fn action_call(
        &self,
        machine: &StateDef,
        event: Option<&Transition>,
        a: &ActionUsage,
    ) -> Res<String> {
        let plain = a.references.is_none()
            && a.body.is_empty()
            && a.steps.is_empty()
            && a.multiplicity.is_none()
            && a.redefines.is_empty();
        let (true, Some(def)) = (plain, &a.type_name) else {
            return Err(format!(
                "action `{}` is not the use of an action definition",
                a.name
            ));
        };
        self.machine_scope(machine, event)
            .call(&a.name, def, &a.arguments, 1)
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

    fn param(&mut self, p: &ActionParam, body: &[BodyStep]) -> Res<String> {
        let ty = match last(&p.type_name) {
            "Occurrence" => Ty::Receiver,
            _ => {
                let part = self.all.types.key(&p.type_name).to_string();
                let value = self.all.value_type(&p.type_name);
                value.unwrap_or(Ty::Def(part))
            }
        };
        let rust = self.declare(&p.name, ty.clone())?;
        let ty = match &ty {
            Ty::Receiver => {
                let mut items = BTreeSet::new();
                self.all.received(body, &p.name, &mut items)?;
                if items.is_empty() {
                    return Err(format!("nothing is sent to `{}`", p.name));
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
        match (p.direction, &self.names[&p.name].1) {
            (Direction::InOut, _) => Ok(format!("{rust}: &mut {ty}")),
            (Direction::In, Ty::Def(_)) => Ok(format!("{rust}: &{ty}")),
            (Direction::In, _) => Ok(format!("{rust}: {ty}")),
            (Direction::Out, _) => Err(format!("`{}` is an `out` parameter", p.name)),
        }
    }

    // ---- steps ----

    fn steps(&mut self, body: &[BodyStep], level: usize) -> Res<()> {
        let outer = self.names.clone();
        for (i, step) in body.iter().enumerate() {
            if i > 0 && !step.is_then {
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
                let (mut value, mut ty) = self.expr_text(value)?;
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
                let (target, want) = self.expr_text(target)?;
                let value = self.value(&parse_expr(value)?, &want)?;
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
                let range = parse_expr(sequence)?;
                let ExprKind::Binary {
                    op: BinaryOp::Range,
                    lhs,
                    rhs,
                } = &range.kind
                else {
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
                let (to, ty) = self.expr_text(to)?;
                if ty != Ty::Receiver {
                    return Err(format!("`{to}` is not a parameter to send to"));
                }
                self.line(level, &format!("{to}.send({item});"));
            }
            ActionNode::Perform {
                name,
                type_name: Some(def),
                arguments,
                body,
            } if body.is_empty() => {
                let n = self.performed.entry(last(def).to_string()).or_default();
                *n += 1;
                let n = *n;
                let call = self.call(name, def, arguments, n)?;
                self.line(level, &format!("{call};"));
            }
            other => return Err(format!("no Rust form for {}", kind(other))),
        }
        Ok(())
    }

    fn condition(&self, text: &str) -> Res<String> {
        match self.expr_text(text)? {
            (c, Ty::Bool) => Ok(c),
            _ => Err(format!("`{text}` is not a condition")),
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
            let Some(arg) = arguments.iter().find(|a| a.name == p.name) else {
                return Err(format!("`{def}` gets no `{}`", p.name));
            };
            let (value, ty) = self.expr_text(&arg.value)?;
            args.push(match (&ty, self.all.value_type(&p.type_name)) {
                (Ty::Receiver, _) => format!("&mut *{value}"),
                (Ty::Def(_), _) if !value.contains('.') => value,
                (Ty::Def(_), _) if p.direction == Direction::InOut => format!("&mut {value}"),
                (Ty::Def(_), _) => format!("&{value}"),
                (_, Ok(want)) => coerce(value, &ty, &want)?,
                (_, Err(e)) => return Err(e),
            });
        }
        Ok(format!("{}({})", self.all.function(key)?, args.join(", ")))
    }

    /// `new Beep(volume = x)` -> `Beep { volume: x }`.
    fn new_item(&self, payload: &str) -> Res<String> {
        let (item, args) = constructor(payload)?;
        let ty = self.all.types.rust(&item);
        let Some(attributes) = self.all.attributes.get(self.all.types.key(&item)) else {
            return Err(format!("`{item}` is not an item of the model"));
        };
        if attributes.len() != args.len() {
            return Err(format!("`{payload}` does not set every value"));
        }
        let mut fields = Vec::new();
        for (name, value) in &args {
            let field = attributes.iter().find(|a| a.name.as_ref() == Some(name));
            let field = field.ok_or(format!("`{item}` has no `{name}`"))?;
            let want = self.all.attribute_type(field)?;
            fields.push(format!(
                "{}: {}",
                rust_name(name)?,
                self.value(value, &want)?
            ));
        }
        match fields.is_empty() {
            true => Ok(ty),
            false => Ok(format!("{ty} {{ {} }}", fields.join(", "))),
        }
    }

    /// The time of `accept after`.
    fn seconds(&self, text: &str) -> Res<String> {
        let e = parse_expr(text)?;
        let (value, unit) = match &e.kind {
            ExprKind::Bracket { target, arg } => (&**target, Some(arg)),
            _ => (&e, None),
        };
        match (unit.map(|u| &u.kind), self.expr(value)?) {
            (Some(ExprKind::Ref(u)), (v, Ty::Real)) if last_segment(u) == "s" => Ok(v),
            (Some(ExprKind::Ref(u)), (v, Ty::Int)) if last_segment(u) == "s" => {
                Ok(match v.parse::<u64>() {
                    Ok(_) => format!("{v}.0"),
                    Err(_) => return Err(format!("`{text}` is not a real number of seconds")),
                })
            }
            (None, (v, Ty::Quantity)) => Ok(v),
            _ => Err(format!("`{text}` is not a time in seconds")),
        }
    }

    // ---- expressions ----

    fn expr_text(&self, text: &str) -> Res<(String, Ty)> {
        self.expr(&parse_expr(text)?)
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

    /// A quantity: written out, a value of the model, or a sum of such.
    fn quantity(&self, e: &Expr) -> Res<String> {
        let sum = match &e.kind {
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinaryOp::Add => Some(('+', lhs, rhs)),
                BinaryOp::Sub => Some(('-', lhs, rhs)),
                _ => None,
            },
            _ => None,
        };
        if let Some((symbol, lhs, rhs)) = sum {
            let (a, mut b) = (self.quantity(lhs)?, self.quantity(rhs)?);
            if matches!(rhs.kind, ExprKind::Binary { .. }) {
                b = format!("({b})");
            }
            return Ok(format!("{a} {symbol} {b}"));
        }
        let (value, ty) = self.expr(e)?;
        coerce(value, &ty, &Ty::Quantity)
            .map_err(|_| format!("`{}` has no unit, and one is needed", print(e)))
    }

    /// `number [unit]`.
    fn with_unit(&self, target: &Expr, unit: &Expr) -> Res<(String, Ty)> {
        // The parentheses of `(a * b) [s]` are those of the call.
        let number = match &target.kind {
            ExprKind::Sequence(items) if items.len() == 1 => &items[0],
            _ => target,
        };
        let value = self.value(number, &Ty::Real)?;
        let unit = clean_lifted_unit(&print(unit));
        if !is_checked_si_unit(&unit) {
            return Err(format!("`{unit}` is not a unit that the Rust form knows"));
        }
        Ok((format!("Quantity::new({value}, \"{unit}\")"), Ty::Quantity))
    }

    fn expr(&self, e: &Expr) -> Res<(String, Ty)> {
        let no = || Err(format!("no Rust form for `{}`", print(e)));
        match &e.kind {
            ExprKind::Literal(Literal::Bool(b)) => Ok((b.to_string(), Ty::Bool)),
            ExprKind::Literal(Literal::Integer(i)) => Ok((i.clone(), Ty::Int)),
            ExprKind::Literal(Literal::Real(r)) => {
                let zero = if r.starts_with('.') { "0" } else { "" };
                Ok((format!("{zero}{r}"), Ty::Real))
            }
            ExprKind::Ref(q) => self.name(q),
            ExprKind::ChainStep { target, member } => {
                let members = match member {
                    TargetRef::Name(q) => vec![q],
                    TargetRef::Chain(c) => c.iter().collect(),
                };
                let mut at = self.expr(target)?;
                for m in members {
                    at = self.member(at, last_segment(m))?;
                }
                Ok(at)
            }
            ExprKind::Bracket { target, arg } if is_unit(arg) => self.with_unit(target, arg),
            ExprKind::Sequence(items) if items.len() == 1 => {
                let (v, ty) = self.expr(&items[0])?;
                Ok((format!("({v})"), ty))
            }
            ExprKind::Conditional {
                cond,
                then_branch,
                else_branch,
            } => {
                let (c, Ty::Bool) = self.expr(cond)? else {
                    return no();
                };
                let (a, b) = (self.expr(then_branch)?, self.expr(else_branch)?);
                let (a, b, ty) = same_type(a, b)?;
                Ok((format!("if {c} {{ {a} }} else {{ {b} }}"), ty))
            }
            ExprKind::Unary { op, operand } => match (op, self.operand(operand, 9)?) {
                (UnaryOp::Not, (v, Ty::Bool)) => Ok((format!("!{v}"), Ty::Bool)),
                (UnaryOp::Minus, (v, ty @ (Ty::Real | Ty::Int))) => Ok((format!("-{v}"), ty)),
                _ => no(),
            },
            ExprKind::Binary { op, lhs, rhs } => {
                let binding = precedence(*op);
                // `a < b == c` is not Rust.
                let left = if binding == 3 { 4 } else { binding };
                let (a, b) = (self.operand(lhs, left)?, self.operand(rhs, binding + 1)?);
                self.binary(*op, a, b).unwrap_or_else(no)
            }
            ExprKind::Invocation { ty, args } => {
                let TargetRef::Name(q) = &**ty else {
                    return no();
                };
                let values = args.iter().map(|a| self.expr(&a.value));
                self.invocation(q, values.collect::<Res<Vec<_>>>()?)
            }
            _ => no(),
        }
    }

    /// An expression below an operator that binds as strongly as `binding`: the parentheses of the
    /// source are not in its syntax tree.
    fn operand(&self, e: &Expr, binding: u8) -> Res<(String, Ty)> {
        let (value, ty) = self.expr(e)?;
        let loose = match &e.kind {
            ExprKind::Binary { op, .. } => precedence(*op) < binding,
            ExprKind::Conditional { .. } => true,
            _ => false,
        };
        Ok((if loose { format!("({value})") } else { value }, ty))
    }

    fn binary(&self, op: BinaryOp, a: (String, Ty), b: (String, Ty)) -> Option<Res<(String, Ty)>> {
        let symbol = match op {
            BinaryOp::CondOr | BinaryOp::OrBar => "||",
            BinaryOp::CondAnd | BinaryOp::AndAmp => "&&",
            BinaryOp::Eq => "==",
            BinaryOp::NotEq => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Gt => ">",
            BinaryOp::LtEq => "<=",
            BinaryOp::GtEq => ">=",
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            _ => return None,
        };
        let gives_bool = !matches!(symbol, "+" | "-" | "*" | "/");
        if matches!(symbol, "||" | "&&") {
            return Some(match (&a.1, &b.1) {
                (Ty::Bool, Ty::Bool) => Ok((format!("{} {symbol} {}", a.0, b.0), Ty::Bool)),
                _ => Err(format!("`{}` or `{}` is not a condition", a.0, b.0)),
            });
        }
        if self.in_guard && !matches!(symbol, "==" | "!=") {
            // The generated code converts every number itself.
            let ty = if gives_bool { Ty::Bool } else { Ty::Real };
            return Some(Ok((format!("{} {symbol} {}", a.0, b.0), ty)));
        }
        if gives_bool && (&a.1, &b.1) == (&Ty::Quantity, &Ty::Quantity) {
            return Some(Ok((format!("{} {symbol} {}", a.0, b.0), Ty::Bool)));
        }
        Some(same_type(a, b).and_then(|(a, b, ty)| {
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
        }))
    }

    fn name(&self, q: &ast::QualifiedName) -> Res<(String, Ty)> {
        let path: Vec<&str> = q.segments.iter().map(|s| s.value.as_str()).collect();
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
            .ok_or_else(|| format!("`{}` is not a parameter or a local", path.join("::")))
    }

    fn member(&self, (base, ty): (String, Ty), name: &str) -> Res<(String, Ty)> {
        let Ty::Def(def) = &ty else {
            return Err(format!("`{base}` has no `{name}`"));
        };
        let rust = format!("{base}.{}", rust_name(name)?);
        let attributes = self.all.attributes.get(def).unwrap_or_default();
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

    fn invocation(&self, q: &ast::QualifiedName, args: Vec<(String, Ty)>) -> Res<(String, Ty)> {
        let name = last_segment(q);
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
        let path = path_text(q);
        let key = self.all.types.key(&path);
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
fn precedence(op: BinaryOp) -> u8 {
    match op {
        BinaryOp::CondOr | BinaryOp::OrBar => 1,
        BinaryOp::CondAnd | BinaryOp::AndAmp => 2,
        BinaryOp::Eq | BinaryOp::NotEq => 3,
        BinaryOp::Lt | BinaryOp::Gt | BinaryOp::LtEq | BinaryOp::GtEq => 3,
        BinaryOp::Add | BinaryOp::Sub => 6,
        _ => 7,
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

fn rust_type(ty: &Ty) -> &'static str {
    match ty {
        Ty::Int => "i64",
        Ty::Bool => "bool",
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

/// The Rust name that the macros turn back into this SysML name.
fn rust_name(sysml: &str) -> Res<String> {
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

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    let first = c.next().map(|f| f.to_ascii_lowercase());
    first.into_iter().chain(c).collect()
}

fn path_text(q: &ast::QualifiedName) -> String {
    let names: Vec<&str> = q.segments.iter().map(|s| s.value.as_str()).collect();
    names.join("::")
}

fn last_segment(q: &ast::QualifiedName) -> &str {
    q.segments.last().map_or("", |s| &s.value)
}

fn kind(node: &ActionNode) -> &'static str {
    match node {
        ActionNode::First(_) | ActionNode::Succession { .. } => "an order given by `first`",
        ActionNode::Guarded { .. } => "a step with a guard",
        ActionNode::Control { .. } => "fork, join, merge, decide or terminate",
        ActionNode::Accept { .. } => "`accept` in an action (a wait is a state)",
        ActionNode::Send { .. } => "a `send` without `to`",
        ActionNode::Perform { .. } => "an action with steps written in place",
        ActionNode::While { .. } => "a loop with `until`",
        _ => "a local without a value",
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

// ---- the text of an expression ----

fn parse_expr(text: &str) -> Res<Expr> {
    let parsed = parse_source(&format!("attribute x = {text};"));
    let member = parsed.unit.members.into_iter().next();
    match member.map(|m| m.kind) {
        Some(ast::MemberKind::Usage(u)) if parsed.diagnostics.is_empty() => u
            .value
            .map(|v| v.expr)
            .ok_or_else(|| format!("`{text}` is empty")),
        _ => Err(format!("`{text}` is not an expression")),
    }
}

fn print(e: &Expr) -> String {
    sysmlv2_syntax::print::print_expr_source(e, ast::Dialect::Sysml)
}

/// `new Beep(volume = 1.0)` -> `Beep` and its named values.
fn constructor(text: &str) -> Res<(String, Vec<(String, Expr)>)> {
    let ExprKind::Constructor { ty, args } = parse_expr(text)?.kind else {
        return Err(format!("`{text}` does not make an item with `new`"));
    };
    let TargetRef::Name(q) = &*ty else {
        return Err(format!("`{text}` has no simple type"));
    };
    let mut values = Vec::new();
    for a in args {
        let name = a.name.as_ref().map(last_segment).map(str::to_string);
        values.push((
            name.ok_or(format!("a value in `{text}` has no name"))?,
            a.value,
        ));
    }
    Ok((path_text(q), values))
}
