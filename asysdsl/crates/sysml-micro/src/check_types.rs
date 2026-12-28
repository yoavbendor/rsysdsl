//! Symbol index plus unit, TBD, specialization, redefinition, and variation checks.

use std::collections::{BTreeMap, BTreeSet};

use sysml_core::units::{check_unit, DimVal, UnitCheck};
use sysml_ir::names::last;
use sysml_ir::{
    AttributeUsage, BudgetRole, InterfaceDef, Model, PackageMember, PartDef, PortDef,
    RequirementDef, StateDef,
};

use crate::diag::MicroDiagnostic;
use crate::lower::ProgramMeta;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DefKind {
    Part,
    Port,
    Item,
    Interface,
    Requirement,
    Action,
    State,
    Calc,
}

impl DefKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Part => "part",
            Self::Port => "port",
            Self::Item => "item",
            Self::Interface => "interface",
            Self::Requirement => "requirement",
            Self::Action => "action",
            Self::State => "state",
            Self::Calc => "calc",
        }
    }
}

/// Unified lookup index across user packages and `sysml-std` packages.
#[derive(Default)]
pub(crate) struct SymIndex<'a> {
    pub kinds: BTreeMap<String, DefKind>,
    pub parts: BTreeMap<String, &'a PartDef>,
    pub ports: BTreeMap<String, &'a PortDef>,
    pub interfaces: BTreeMap<String, &'a InterfaceDef>,
    pub reqs: BTreeMap<String, &'a RequirementDef>,
    pub states: BTreeMap<String, &'a StateDef>,
    pub actions: BTreeSet<String>,
    pub calcs: BTreeSet<String>,
    pub pkg_of_part: BTreeMap<String, &'a str>,
    pub user_parts: Vec<(&'a str, &'a PartDef)>,
    pub user_reqs: Vec<(&'a str, &'a RequirementDef)>,
    pub user_states: Vec<(&'a str, &'a StateDef)>,
    pub user_ports: Vec<(&'a str, &'a PortDef)>,
    pub user_interfaces: Vec<(&'a str, &'a InterfaceDef)>,
}

impl<'a> SymIndex<'a> {
    pub fn build(model: &'a Model) -> Self {
        let mut idx = Self::default();
        for pkg in &model.packages {
            let is_user = !pkg.comes_with_the_tool();
            for m in &pkg.members {
                idx.insert_member(&pkg.name, m, is_user);
            }
        }
        idx
    }

    fn insert_member(&mut self, pkg: &'a str, m: &'a PackageMember, is_user: bool) {
        match m {
            PackageMember::PartDef(p) => {
                self.kinds.insert(p.name.clone(), DefKind::Part);
                self.parts.insert(p.name.clone(), p);
                self.pkg_of_part.insert(p.name.clone(), pkg);
                if is_user {
                    self.user_parts.push((pkg, p));
                }
            }
            PackageMember::PortDef(p) => {
                self.kinds.insert(p.name.clone(), DefKind::Port);
                self.ports.insert(p.name.clone(), p);
                if is_user {
                    self.user_ports.push((pkg, p));
                }
            }
            PackageMember::ItemDef(i) => {
                self.kinds.insert(i.name.clone(), DefKind::Item);
            }
            PackageMember::InterfaceDef(i) => {
                self.kinds.insert(i.name.clone(), DefKind::Interface);
                self.interfaces.insert(i.name.clone(), i);
                if is_user {
                    self.user_interfaces.push((pkg, i));
                }
            }
            PackageMember::RequirementDef(r) => {
                self.kinds.insert(r.name.clone(), DefKind::Requirement);
                self.reqs.insert(r.name.clone(), r);
                if is_user {
                    self.user_reqs.push((pkg, r));
                }
            }
            PackageMember::ActionDef(a) => {
                self.kinds.insert(a.name.clone(), DefKind::Action);
                self.actions.insert(a.name.clone());
            }
            PackageMember::StateDef(s) => {
                self.kinds.insert(s.name.clone(), DefKind::State);
                self.states.insert(s.name.clone(), s);
                if is_user {
                    self.user_states.push((pkg, s));
                }
            }
            PackageMember::CalcDef(c) => {
                self.kinds.insert(c.name.clone(), DefKind::Calc);
                self.calcs.insert(c.name.clone());
            }
            PackageMember::Package(sub) => {
                for inner in &sub.members {
                    self.insert_member(&sub.name, inner, is_user);
                }
            }
            _ => {}
        }
    }

    pub fn kind_of(&self, name: &str) -> Option<DefKind> {
        self.kinds
            .get(name)
            .or_else(|| self.kinds.get(last(name)))
            .copied()
    }

    pub fn part(&self, name: &str) -> Option<&'a PartDef> {
        self.parts
            .get(name)
            .or_else(|| self.parts.get(last(name)))
            .copied()
    }

    pub fn port(&self, name: &str) -> Option<&'a PortDef> {
        self.ports
            .get(name)
            .or_else(|| self.ports.get(last(name)))
            .copied()
    }

    pub fn interface(&self, name: &str) -> Option<&'a InterfaceDef> {
        self.interfaces
            .get(name)
            .or_else(|| self.interfaces.get(last(name)))
            .copied()
    }

    pub fn req(&self, name: &str) -> Option<&'a RequirementDef> {
        self.reqs
            .get(name)
            .or_else(|| self.reqs.get(last(name)))
            .copied()
    }

    pub fn specializes_or_eq(&self, sub: &str, base: &str) -> bool {
        let (sub_s, base_s) = (last(sub), last(base));
        if sub_s == base_s {
            return true;
        }
        let mut seen = BTreeSet::new();
        self.walk_bases(sub_s, base_s, &mut seen)
    }

    fn walk_bases(&self, cur: &str, target: &str, seen: &mut BTreeSet<String>) -> bool {
        if !seen.insert(cur.to_string()) {
            return false;
        }
        let Some(p) = self.part(cur) else {
            return false;
        };
        for b in &p.specializes {
            let bs = last(b);
            if bs == target || self.walk_bases(bs, target, seen) {
                return true;
            }
        }
        false
    }

    /// Collect all attribute units visible on a part, walking its specialization chain.
    pub fn part_attr_units(&self, part_name: &str) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let mut seen = BTreeSet::new();
        self.collect_attr_units(last(part_name), &mut out, &mut seen);
        out
    }

    fn collect_attr_units(
        &self,
        cur: &str,
        out: &mut BTreeMap<String, String>,
        seen: &mut BTreeSet<String>,
    ) {
        if !seen.insert(cur.to_string()) {
            return;
        }
        let Some(p) = self.part(cur) else { return };
        for base in &p.specializes {
            self.collect_attr_units(last(base), out, seen);
        }
        for a in &p.attributes {
            if let Some(name) = a.known_as() {
                if let Some(u) = &a.unit {
                    out.insert(name.to_string(), u.clone());
                } else {
                    out.entry(name.to_string()).or_default();
                }
            }
        }
    }

    /// Resolve a direct or inherited child part usage type on `part_name`.
    pub fn child_part_type(&self, part_name: &str, usage: &str) -> Option<&'a str> {
        let mut seen = BTreeSet::new();
        self.find_child_type(last(part_name), usage, &mut seen)
    }

    fn find_child_type(
        &self,
        cur: &str,
        usage: &str,
        seen: &mut BTreeSet<String>,
    ) -> Option<&'a str> {
        if !seen.insert(cur.to_string()) {
            return None;
        }
        let p = self.part(cur)?;
        for child in &p.parts {
            if child.name.as_deref() == Some(usage) || child.redefines.iter().any(|r| r == usage) {
                if let Some(ty) = child.type_names.first() {
                    return Some(ty.as_str());
                }
            }
        }
        for base in &p.specializes {
            if let Some(ty) = self.find_child_type(last(base), usage, seen) {
                return Some(ty);
            }
        }
        None
    }

    /// Resolve a direct or inherited port usage `(type_name, conjugated)` on `part_name`.
    pub fn port_usage_info(&self, part_name: &str, port_name: &str) -> Option<(&'a str, bool)> {
        let mut seen = BTreeSet::new();
        self.find_port_info(last(part_name), port_name, &mut seen)
    }

    fn find_port_info(
        &self,
        cur: &str,
        port_name: &str,
        seen: &mut BTreeSet<String>,
    ) -> Option<(&'a str, bool)> {
        if !seen.insert(cur.to_string()) {
            return None;
        }
        let p = self.part(cur)?;
        if let Some(pt) = p.ports.iter().find(|pt| pt.name == port_name) {
            if !pt.type_name.is_empty() {
                return Some((pt.type_name.as_str(), pt.conjugated));
            }
        }
        for base in &p.specializes {
            if let Some(found) = self.find_port_info(last(base), port_name, seen) {
                return Some(found);
            }
        }
        None
    }

    /// Collect all ancestor attribute, part, and port names on `part_name` (excluding self).
    pub fn ancestor_features(&self, p: &PartDef) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for b in &p.specializes {
            self.collect_features(last(b), &mut out, &mut seen);
        }
        out
    }

    fn collect_features(&self, cur: &str, out: &mut BTreeSet<String>, seen: &mut BTreeSet<String>) {
        if !seen.insert(cur.to_string()) {
            return;
        }
        let Some(p) = self.part(cur) else { return };
        for a in &p.attributes {
            if let Some(n) = a.known_as() {
                out.insert(n.to_string());
            }
        }
        for c in &p.parts {
            if let Some(n) = &c.name {
                out.insert(n.clone());
            }
        }
        for pt in &p.ports {
            out.insert(pt.name.clone());
        }
        for b in &p.specializes {
            self.collect_features(last(b), out, seen);
        }
    }
}

pub(crate) fn check_units_and_tbds(
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let custom_set = check_meta_tbds(meta, diags);
    for (pkg, p) in &idx.user_parts {
        for a in &p.attributes {
            check_one_attr(pkg, &p.name, a, &custom_set, diags);
        }
    }
    for (pkg, r) in &idx.user_reqs {
        for a in &r.attributes {
            check_one_attr(pkg, &r.name, a, &custom_set, diags);
        }
    }
}

fn check_meta_tbds<'a>(
    meta: &'a ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) -> BTreeSet<(&'a str, &'a str, &'a str)> {
    for (pkg, owner, attr) in &meta.tbd_with_default {
        diags.push(MicroDiagnostic::error(
            "bad_tbd_value_with_default",
            format!("{pkg}::{owner}::{attr}"),
            format!("attribute `{attr}` has both `TBD(...)` and a concrete default"),
            "remove `default ...` or replace `TBD(...)` with the sourced value",
        ));
    }
    for (pkg, owner, kind) in &meta.empty_tbd_reasons {
        diags.push(MicroDiagnostic::error(
            "bad_tbd_no_reason",
            format!("{pkg}::{owner}"),
            format!("TBD ({kind}) has an empty reason"),
            "provide a non-empty reason: `TBD(\"supplier open\", by: preliminary)`",
        ));
    }
    for (pkg, owner, phase) in &meta.bad_phases {
        diags.push(MicroDiagnostic::error(
            "bad_tbd_marker",
            format!("{pkg}::{owner}"),
            format!("unknown TBD `by:` phase `{phase}`"),
            "use one of: concept, preliminary, detailed, release",
        ));
    }
    for (pkg, owner, attr) in &meta.numeric_no_unit {
        diags.push(MicroDiagnostic::error(
            "missing_unit",
            format!("{pkg}::{owner}::{attr}"),
            format!("numeric attribute `{attr}` has no unit declaration"),
            "append `[unit]` (e.g. `[kg]`, `[W]`, `[s]`), `[1]` for dimensionless, or `[TBD(\"reason\")]`",
        ));
    }
    let mut custom_set = BTreeSet::new();
    for (pkg, owner, attr, reason) in &meta.custom_units {
        custom_set.insert((pkg.as_str(), owner.as_str(), attr.as_str()));
        if reason.trim().is_empty() {
            diags.push(MicroDiagnostic::error(
                "bad_tbd_no_reason",
                format!("{pkg}::{owner}::{attr}"),
                "@custom_unit needs a non-empty reason",
                "write `@custom_unit(\"why this unit is outside SI\")`",
            ));
        }
    }
    custom_set
}

fn check_one_attr(
    pkg: &str,
    owner: &str,
    a: &AttributeUsage,
    custom_set: &BTreeSet<(&str, &str, &str)>,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let name = a.known_as().unwrap_or("<attr>");
    if let Some(u) = &a.unit {
        let is_custom = custom_set.contains(&(pkg, owner, name));
        if !is_custom {
            match check_unit(u) {
                UnitCheck::Ok(_) | UnitCheck::BareOne => {}
                UnitCheck::NotInOmg(def) => {
                    diags.push(MicroDiagnostic::error(
                        "bad_unit_not_in_omg",
                        format!("{pkg}::{owner}::{name}"),
                        format!("unit `{u}` is not in the OMG SI library"),
                        format!("use `{}` and convert the value", def.use_instead),
                    ));
                }
                UnitCheck::Unknown => {
                    diags.push(MicroDiagnostic::error(
                        "bad_unit_symbol",
                        format!("{pkg}::{owner}::{name}"),
                        format!("unknown unit symbol `{u}`"),
                        "use an SI unit (e.g. `m`, `kg`, `s`, `W`, `V`, `K`) or add `@custom_unit(\"reason\")`",
                    ));
                }
            }
        }
        if let Some(role) = a.budget_role {
            check_role_dim(pkg, owner, name, role, u, diags);
        }
    }
}

fn check_role_dim(
    pkg: &str,
    owner: &str,
    attr: &str,
    role: BudgetRole,
    unit: &str,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let expected = match role {
        BudgetRole::Mass => "kg",
        BudgetRole::Power | BudgetRole::WasteHeat => "W",
        BudgetRole::Latency => "s",
        BudgetRole::Efficiency | BudgetRole::Cost | BudgetRole::None => return,
    };
    let (actual_d, exp_d) = (DimVal::from_unit(unit), DimVal::from_unit(expected));
    if !actual_d.unit.dim.eq(exp_d.unit.dim) {
        diags.push(MicroDiagnostic::error(
            "bad_budget_role_dimension",
            format!("{pkg}::{owner}::{attr}"),
            format!(
                "@role({}) expects dimension compatible with `{expected}`, got `{unit}`",
                role.as_str()
            ),
            format!("change unit to `{expected}` or fix `@role(...)`"),
        ));
    }
}

pub(crate) fn check_types_and_specializations(
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    for (pkg, p) in &idx.user_parts {
        check_part_specs(idx, pkg, p, diags);
        if p.specializes.iter().any(|b| last(b) == p.name) || has_cycle(idx, &p.name) {
            diags.push(MicroDiagnostic::error(
                "specialization_cycle",
                format!("{pkg}::{}", p.name),
                format!("part `{}` has a cyclic specialization chain", p.name),
                "remove the circular `:>` inheritance",
            ));
        }
        let anc = idx.ancestor_features(p);
        for a in &p.attributes {
            for r in &a.redefines {
                if !anc.contains(r) {
                    diags.push(MicroDiagnostic::error(
                        "bad_redefines_field",
                        format!("{pkg}::{}::{r}", p.name),
                        format!(
                            "`:>> {r}` on `{}` does not match any inherited attribute",
                            p.name
                        ),
                        "check the parent's attribute name or remove `:>>`",
                    ));
                }
            }
        }
        for c in &p.parts {
            if let Some(ty) = c.type_names.first() {
                if idx.kind_of(ty) != Some(DefKind::Part) {
                    diags.push(MicroDiagnostic::error(
                        "unknown_type",
                        format!("{pkg}::{}", p.name),
                        format!("part usage type `{ty}` is not a declared part/module"),
                        format!("declare `part {ty}` or import its package"),
                    ));
                }
            }
        }
    }
    for (vname, (base, variants)) in &meta.variation_bases {
        for (vn, vt) in variants {
            if !idx.specializes_or_eq(vt, base) {
                diags.push(MicroDiagnostic::error(
                    "bad_variation_member",
                    format!("{vname}::{vn}"),
                    format!("variant `{vt}` in variation `{vname}` does not specialize `{base}`"),
                    format!("add `:>` `{base}` to `{vt}`"),
                ));
            }
        }
    }
}

fn check_part_specs(idx: &SymIndex<'_>, pkg: &str, p: &PartDef, diags: &mut Vec<MicroDiagnostic>) {
    for base in &p.specializes {
        match idx.kind_of(base) {
            Some(DefKind::Part) => {}
            Some(other) => diags.push(MicroDiagnostic::error(
                "bad_specialization_kind",
                format!("{pkg}::{}", p.name),
                format!(
                    "part `{}` cannot specialize {} `{base}`",
                    p.name,
                    other.label()
                ),
                "specialize a `part` (or `module`/`core`/`feature`) definition instead",
            )),
            None => diags.push(MicroDiagnostic::error(
                "unknown_type",
                format!("{pkg}::{}", p.name),
                format!("part `{}` specializes unknown base `{base}`", p.name),
                format!("declare `{base}` or import the package that defines it"),
            )),
        }
    }
}

fn has_cycle(idx: &SymIndex<'_>, start: &str) -> bool {
    let mut stack: Vec<&str> = idx
        .part(start)
        .map(|p| p.specializes.iter().map(|s| last(s)).collect())
        .unwrap_or_default();
    let mut seen = BTreeSet::new();
    while let Some(cur) = stack.pop() {
        if cur == start {
            return true;
        }
        if !seen.insert(cur) {
            continue;
        }
        if let Some(p) = idx.part(cur) {
            for b in &p.specializes {
                stack.push(last(b));
            }
        }
    }
    false
}
