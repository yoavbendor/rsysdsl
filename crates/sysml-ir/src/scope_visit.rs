//! Every place in a model that holds the name of a definition, for [`crate::scope`].

use crate::names::last_bare;
use crate::scope::join;
use crate::*;
use std::collections::BTreeSet;

/// A place in a model that names definitions.
pub(crate) enum Place<'m> {
    /// The name a definition gets.
    Definition(&'m mut String),
    /// The name of a definition, or a path of features that begins with one.
    Reference(&'m mut String),
    Formula(&'m mut Formula),
}

/// Calls `f` with each place, and the package or definition around it.
pub(crate) fn visit(model: &mut Model, f: &mut dyn FnMut(&str, Place)) {
    for p in &mut model.packages {
        visit_package(p, f);
    }
}

fn visit_package(package: &mut Package, f: &mut dyn FnMut(&str, Place)) {
    let scope = String::new();
    Visitor { scope, f }.package(package);
}

impl Package {
    /// Every formula in the package, and the path of the definition or package it is in.
    pub fn formulas(&self) -> Vec<(String, Formula)> {
        let mut formulas = Vec::new();
        self.clone().for_each_formula(&mut |scope, f| {
            formulas.push((scope.to_string(), std::mem::take(f)));
        });
        formulas
    }

    /// The last name, as [`last_bare`] cuts it, of everything that the package names: types, what an
    /// action sends or waits for, names in formulas. Not what it declares or imports.
    pub fn names_used(&self) -> BTreeSet<String> {
        let mut used = BTreeSet::new();
        visit_package(&mut self.clone(), &mut |_, place| match place {
            Place::Definition(_) => {}
            Place::Reference(name) => {
                used.insert(last_bare(name).to_string());
            }
            Place::Formula(formula) => {
                let names = formula.names();
                used.extend(names.iter().map(|n| last_bare(n.text).to_string()));
            }
        });
        used
    }

    /// Calls `change` with every formula in the package, and the path of what it is in.
    pub fn for_each_formula(&mut self, change: &mut dyn FnMut(&str, &mut Formula)) {
        visit_package(self, &mut |scope, place| match place {
            Place::Formula(f) if !f.trim().is_empty() => change(scope, f),
            _ => {}
        });
    }
}

struct Visitor<'f> {
    scope: String,
    f: &'f mut dyn FnMut(&str, Place),
}

impl Visitor<'_> {
    fn definition(&mut self, name: &mut String) {
        (self.f)(&self.scope, Place::Definition(name));
    }

    fn refs<'a>(&mut self, names: impl IntoIterator<Item = &'a mut String>) {
        for name in names {
            (self.f)(&self.scope, Place::Reference(name));
        }
    }

    fn formulas<'a>(&mut self, formulas: impl IntoIterator<Item = &'a mut Formula>) {
        for formula in formulas {
            (self.f)(&self.scope, Place::Formula(formula));
        }
    }

    /// Visits what is inside the package or definition `name`.
    fn inside(&mut self, name: &str, body: impl FnOnce(&mut Self)) {
        let inner = join(&self.scope, name);
        let outer = std::mem::replace(&mut self.scope, inner);
        body(self);
        self.scope = outer;
    }

    fn package(&mut self, p: &mut Package) {
        let name = p.name.clone();
        self.inside(&name, |v| p.members.iter_mut().for_each(|m| v.member(m)));
    }

    fn member(&mut self, m: &mut PackageMember) {
        match m {
            PackageMember::Package(p) => self.package(p),
            PackageMember::PartDef(d) => self.part_def(d),
            PackageMember::PartUsage(u) => self.part(u),
            PackageMember::PortDef(d) => {
                self.definition(&mut d.name);
                self.refs(&mut d.specializes);
                self.items(&mut d.items);
                self.attributes(&mut d.attributes);
            }
            PackageMember::InterfaceDef(d) => {
                self.definition(&mut d.name);
                self.refs(&mut d.specializes);
                self.attributes(&mut d.attributes);
                self.refs(d.ends.iter_mut().map(|e| &mut e.type_name));
            }
            PackageMember::ConnectionDef(d) => {
                self.definition(&mut d.name);
                self.refs(&mut d.specializes);
                self.attributes(&mut d.attributes);
                self.refs(d.ends.iter_mut().map(|e| &mut e.type_name));
            }
            PackageMember::ItemDef(d) => {
                self.definition(&mut d.name);
                self.refs(&mut d.specializes);
                self.attributes(&mut d.attributes);
            }
            PackageMember::EnumDef(d) => self.definition(&mut d.name),
            PackageMember::AttributeDef(d) => self.attribute_def(d),
            PackageMember::AttributeUsage(a) => self.attributes(std::slice::from_mut(a)),
            PackageMember::MetadataDef(d) => {
                self.definition(&mut d.name);
                self.refs(&mut d.specializes);
                self.attributes(&mut d.attributes);
            }
            PackageMember::FlowDef(d) => {
                self.definition(&mut d.name);
                self.refs(&mut d.specializes);
                self.attributes(&mut d.attributes);
            }
            PackageMember::FlowUsage(u) => self.flows(std::slice::from_mut(u)),
            PackageMember::Allocation(a) => self.allocations(std::slice::from_mut(a)),
            _ => self.other_member(m),
        }
    }

    /// The members that are not structure.
    fn other_member(&mut self, m: &mut PackageMember) {
        match m {
            PackageMember::ActionDef(d) => self.action_def(d),
            PackageMember::StateDef(d) => self.state_def(d),
            PackageMember::RequirementDef(d) | PackageMember::ConcernDef(d) => {
                self.requirement_def(d);
            }
            PackageMember::RequirementUsage(u) => {
                self.definition(&mut u.name);
                self.requirement(u);
            }
            PackageMember::VerificationDef(d) => {
                self.definition(&mut d.name);
                self.subject(&mut d.subject);
                self.verifies(&mut d.verifies);
                self.formulas(&mut d.pass_if);
            }
            PackageMember::CalcDef(d) | PackageMember::CalcUsage(d) => self.calc(d),
            PackageMember::AnalysisDef(d) => {
                self.definition(&mut d.name);
                self.refs(&mut d.specializes);
                self.subject(&mut d.subject);
                self.analysis_params(&mut d.params);
                self.formulas(&mut d.assert_constraints);
            }
            PackageMember::AnalysisUsage(u) => {
                self.refs(&mut u.type_name);
                self.subject(&mut u.subject);
                self.analysis_params(&mut u.params);
                self.formulas(&mut u.assert_constraints);
            }
            PackageMember::ViewUsage(v) => self.refs(&mut v.type_name),
            PackageMember::ViewDef(v) => {
                self.definition(&mut v.name);
                self.refs(&mut v.specializes);
            }
            PackageMember::Satisfy(s) | PackageMember::NotSatisfy(s) => {
                self.satisfies(std::slice::from_mut(s));
            }
            PackageMember::Derivation(d) => {
                self.refs([&mut d.original]);
                self.refs(&mut d.derived);
            }
            _ => {}
        }
    }

    fn part_def(&mut self, d: &mut PartDef) {
        let name = d.name.clone();
        self.definition(&mut d.name);
        self.refs(&mut d.specializes);
        if let Some(pl) = &mut d.pl {
            self.refs(&mut pl.variant_of);
            self.refs(&mut pl.requires);
            self.refs(&mut pl.excludes);
        }
        self.inside(&name, |v| {
            d.attribute_defs.iter_mut().for_each(|a| v.attribute_def(a));
            d.enum_defs
                .iter_mut()
                .for_each(|e| v.definition(&mut e.name));
            v.attributes(&mut d.attributes);
            d.parts.iter_mut().for_each(|p| v.part(p));
            v.refs(d.variants.iter_mut().map(|x| &mut x.type_name));
            v.ports(&mut d.ports);
            v.items(&mut d.items);
            v.performs(&mut d.performs);
            v.connections(&mut d.connections);
            v.allocations(&mut d.allocations);
            d.exhibit_states.iter_mut().for_each(|s| v.state(s));
            d.requirements.iter_mut().for_each(|r| v.requirement(r));
            v.satisfies(&mut d.satisfies);
            v.satisfies(&mut d.not_satisfied);
            v.verifies(&mut d.verifies);
            v.refinements(&mut d.refinements);
            for a in &mut d.asil_decompositions {
                v.refs([&mut a.goal, &mut a.left_part, &mut a.right_part]);
            }
            v.flows(&mut d.flows);
            v.metadata(&mut d.metadata);
            v.formulas(d.bindings.iter_mut().flat_map(|b| [&mut b.lhs, &mut b.rhs]));
        });
    }

    fn part(&mut self, u: &mut PartUsage) {
        self.refs(&mut u.type_names);
        self.formulas(&mut u.default_value);
        self.attributes(&mut u.attributes);
        u.nested_parts.iter_mut().for_each(|p| self.part(p));
        self.ports(&mut u.ports);
        self.items(&mut u.items);
        self.performs(&mut u.performs);
        self.connections(&mut u.connections);
        u.requirements.iter_mut().for_each(|r| self.requirement(r));
        u.portions.iter_mut().for_each(|p| self.portion(p));
        self.flows(&mut u.flows);
        self.formulas(u.bindings.iter_mut().flat_map(|b| [&mut b.lhs, &mut b.rhs]));
        self.allocations(&mut u.allocations);
        self.satisfies(&mut u.satisfies);
        self.satisfies(&mut u.not_satisfied);
        self.metadata(&mut u.metadata);
    }

    fn metadata(&mut self, metadata: &mut [MetadataUsage]) {
        for m in metadata {
            self.refs([&mut m.type_name]);
            self.formulas(m.values.iter_mut().map(|(_, value)| value));
        }
    }

    fn portion(&mut self, p: &mut PortionUsage) {
        self.refs(&mut p.type_names);
        self.formulas(&mut p.assert_constraints);
        self.attributes(&mut p.attributes);
        p.parts.iter_mut().for_each(|x| self.part(x));
        self.performs(&mut p.performs);
        p.portions.iter_mut().for_each(|x| self.portion(x));
    }

    fn attribute_def(&mut self, d: &mut AttributeDef) {
        self.definition(&mut d.name);
        self.refs(&mut d.specializes);
        self.attributes(&mut d.attributes);
    }

    fn attributes(&mut self, attributes: &mut [AttributeUsage]) {
        for a in attributes {
            self.refs(&mut a.type_name);
            self.formulas(&mut a.value);
            self.attributes(&mut a.nested_attributes);
        }
    }

    fn ports(&mut self, ports: &mut [PortUsage]) {
        for p in ports {
            self.refs([&mut p.type_name]);
            self.attributes(&mut p.attributes);
        }
    }

    fn items(&mut self, items: &mut [DirectedItem]) {
        self.refs(items.iter_mut().map(|i| &mut i.type_name));
    }

    fn flows(&mut self, flows: &mut [FlowUsage]) {
        for u in flows {
            self.refs(&mut u.item_type);
            self.refs(&mut u.type_name);
            self.attributes(&mut u.attributes);
        }
    }

    fn connections(&mut self, connections: &mut [ConnectionUsage]) {
        for c in connections {
            self.refs(&mut c.type_name);
            self.attributes(&mut c.attributes);
        }
    }

    fn allocations(&mut self, allocations: &mut [AllocationUsage]) {
        self.refs(
            allocations
                .iter_mut()
                .flat_map(|a| [&mut a.from, &mut a.to]),
        );
    }

    fn refinements(&mut self, refinements: &mut [RefinementDependency]) {
        for r in refinements {
            self.refs([&mut r.client, &mut r.supplier]);
        }
    }

    fn satisfies(&mut self, satisfies: &mut [SatisfyStmt]) {
        for s in satisfies {
            self.refs([&mut s.requirement]);
            self.refs(&mut s.by);
            self.formulas(s.bindings.iter_mut().filter_map(|b| b.value.as_mut()));
        }
    }

    fn verifies(&mut self, verifies: &mut [VerifyStmt]) {
        for s in verifies {
            self.refs([&mut s.requirement]);
            self.refs(&mut s.by);
        }
    }

    fn subject(&mut self, subject: &mut Option<SubjectDecl>) {
        self.refs(subject.iter_mut().map(|s| &mut s.type_name));
    }

    fn requirement_def(&mut self, d: &mut RequirementDef) {
        self.definition(&mut d.name);
        self.refs(&mut d.specializes);
        self.subject(&mut d.subject);
        self.attributes(&mut d.attributes);
        self.formulas(&mut d.require_constraints);
        self.formulas(&mut d.assume_constraints);
        self.refinements(&mut d.refinements);
        let involved = &mut d.involved;
        let people = involved.stakeholders.iter_mut().chain(&mut involved.actors);
        let all = people.chain(&mut involved.concerns);
        self.refs(all.map(|s| &mut s.type_name));
        d.nested_requirements
            .iter_mut()
            .for_each(|r| self.requirement(r));
    }

    fn requirement(&mut self, u: &mut RequirementUsage) {
        self.refs(&mut u.type_name);
        self.subject(&mut u.subject);
        self.attributes(&mut u.attributes);
        u.nested_requirements
            .iter_mut()
            .for_each(|r| self.requirement(r));
        self.satisfies(&mut u.satisfies);
        self.verifies(&mut u.verifies);
    }

    fn calc(&mut self, d: &mut CalcDef) {
        let name = d.name.clone();
        self.definition(&mut d.name);
        self.refs(&mut d.type_name);
        self.refs(d.params.iter_mut().map(|p| &mut p.type_name));
        self.inside(&name, |v| {
            v.formulas(d.locals.iter_mut().map(|l| &mut l.expr));
            v.formulas([&mut d.result_expr]);
            v.formulas(d.params.iter_mut().filter_map(|p| p.value.as_mut()));
        });
        self.refs([&mut d.return_type]);
        self.refs(&mut d.rate_of);
    }

    fn analysis_params(&mut self, params: &mut [AnalysisParam]) {
        for p in params {
            self.refs(&mut p.type_name);
            self.formulas(&mut p.value);
        }
    }

    fn action_def(&mut self, d: &mut ActionDef) {
        self.definition(&mut d.name);
        self.refs(&mut d.specializes);
        self.attributes(&mut d.params);
        self.refinements(&mut d.refinements);
        self.body(&mut d.body);
    }

    fn action(&mut self, u: &mut ActionUsage) {
        self.refs(&mut u.references);
        self.refs(&mut u.type_name);
        self.formulas(u.arguments.iter_mut().map(|a| &mut a.value));
        self.body(&mut u.body);
    }

    fn performs(&mut self, performs: &mut [PerformAction]) {
        for p in performs {
            self.refs(&mut p.action_type);
            self.refs(&mut p.references);
            p.detail.iter_mut().for_each(|d| self.action(d));
        }
    }

    fn body(&mut self, body: &mut [BodyStep]) {
        for step in body {
            self.node(&mut step.node);
        }
    }

    fn node(&mut self, node: &mut ActionNode) {
        match node {
            ActionNode::First(_) | ActionNode::Succession { .. } | ActionNode::Control { .. } => {}
            ActionNode::Guarded { condition, .. } => self.formulas(condition),
            ActionNode::Local {
                type_name, value, ..
            } => {
                self.refs(type_name);
                self.formulas(value);
            }
            ActionNode::Assign { target, value } => self.formulas([target, value]),
            ActionNode::If {
                condition,
                then_body,
                else_body,
            } => {
                self.formulas([condition]);
                self.body(then_body);
                else_body.iter_mut().for_each(|b| self.body(b));
            }
            ActionNode::While {
                condition,
                body,
                until,
            } => {
                self.formulas(condition);
                self.body(body);
                self.formulas(until);
            }
            ActionNode::For { sequence, body, .. } => {
                self.formulas([sequence]);
                self.body(body);
            }
            ActionNode::Send { payload, via, to } => {
                self.formulas([payload, via, to].into_iter().flatten());
            }
            ActionNode::Accept {
                item_type,
                trigger,
                via,
                ..
            } => {
                self.refs(item_type);
                self.formulas(via);
                self.formulas(trigger.iter_mut().map(|t| &mut t.expr));
            }
            ActionNode::Perform(usage) => self.action(usage),
        }
    }

    fn state_def(&mut self, d: &mut StateDef) {
        self.definition(&mut d.name);
        self.refs(&mut d.specializes);
        self.refs(&mut d.subject_type);
        for a in [&mut d.entry_action, &mut d.do_action, &mut d.exit_action] {
            a.iter_mut().for_each(|a| self.action(a));
        }
        d.states.iter_mut().for_each(|s| self.state(s));
        self.transitions(&mut d.transitions);
    }

    fn state(&mut self, u: &mut StateUsage) {
        self.refs(&mut u.type_name);
        for a in [&mut u.entry_action, &mut u.do_action, &mut u.exit_action] {
            a.iter_mut().for_each(|a| self.action(a));
        }
        u.states.iter_mut().for_each(|s| self.state(s));
        self.transitions(&mut u.transitions);
    }

    fn transitions(&mut self, transitions: &mut [Transition]) {
        for t in transitions {
            self.refs(&mut t.trigger);
            self.formulas(t.timing.iter_mut().map(|t| &mut t.expr));
            self.formulas(&mut t.guard);
            self.refs(&mut t.effect);
            t.effect_action.iter_mut().for_each(|a| self.action(a));
        }
    }
}
