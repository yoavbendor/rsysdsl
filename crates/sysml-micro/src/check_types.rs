//! Symbol index plus unit, TBD, specialization, redefinition, and variation checks.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use sysml_core::units::{check_unit, DimVal, UnitCheck};
use sysml_ir::names::{closest, last, owner_and_name};
use sysml_ir::{
    ActionDef, AttributeUsage, BudgetRole, CalcDef, InterfaceDef, ItemDef, Model, Package,
    PackageMember, PartDef, PartUsage, PortDef, RequirementDef, StateDef, VerificationDef,
};

use crate::check_exprs::number;
use crate::diag::MicroDiagnostic;
use crate::infer::unit_named;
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
    pub items: BTreeMap<String, &'a ItemDef>,
    /// What the user wrote, with the path of its package.
    pub user_parts: Vec<(String, &'a PartDef)>,
    pub user_reqs: Vec<(String, &'a RequirementDef)>,
    pub user_tests: Vec<(String, &'a VerificationDef)>,
    pub user_states: Vec<(String, &'a StateDef)>,
    pub user_ports: Vec<(String, &'a PortDef)>,
    pub user_items: Vec<(String, &'a ItemDef)>,
    pub user_calcs: Vec<(String, &'a CalcDef)>,
    pub user_actions: Vec<(String, &'a ActionDef)>,
    /// Requirements that a verification case or another part of the model says to verify.
    pub verified: BTreeSet<&'a str>,
    /// Each enumeration with its values.
    enums: BTreeMap<&'a str, &'a [String]>,
}

/// Whether the user wrote the package, also one that is a `library`.
pub(crate) fn is_users(package: &Package) -> bool {
    let without_mark = Package {
        name: package.name.clone(),
        ..Default::default()
    };
    !without_mark.comes_with_the_tool()
}

/// The unit that `a` says; `1` for a plain number, and none if it says nothing about its quantity.
pub(crate) fn unit_said(a: &AttributeUsage) -> Option<&str> {
    let is_number = a.tbd.is_empty() && a.value.as_ref().is_some_and(|v| number(v).is_some());
    a.unit.as_deref().or(is_number.then_some("1"))
}

impl<'a> SymIndex<'a> {
    pub fn build(model: &'a Model) -> Self {
        let mut idx = Self::default();
        for pkg in &model.packages {
            let is_user = is_users(pkg);
            idx.insert_package(pkg.name.clone(), pkg, is_user);
        }
        idx
    }

    fn insert_package(&mut self, path: String, pkg: &'a Package, is_user: bool) {
        for m in &pkg.members {
            if let PackageMember::Package(sub) = m {
                self.insert_package(format!("{path}::{}", sub.name), sub, is_user);
            }
            if is_user {
                self.insert_user_member(&path, m);
            }
            self.insert_member(m);
        }
    }

    fn insert_user_member(&mut self, path: &str, m: &'a PackageMember) {
        let path = path.to_string();
        let verifies = match m {
            PackageMember::PartDef(d) => &d.verifies[..],
            PackageMember::VerificationDef(d) => &d.verifies,
            _ => &[],
        };
        let names = verifies.iter().map(|v| last(&v.requirement));
        self.verified.extend(names);
        match m {
            PackageMember::PartDef(d) => self.user_parts.push((path, d)),
            PackageMember::RequirementDef(d) => self.user_reqs.push((path, d)),
            PackageMember::VerificationDef(d) => self.user_tests.push((path, d)),
            PackageMember::StateDef(d) => self.user_states.push((path, d)),
            PackageMember::PortDef(d) => self.user_ports.push((path, d)),
            PackageMember::ItemDef(d) => self.user_items.push((path, d)),
            PackageMember::CalcDef(d) => self.user_calcs.push((path, d)),
            PackageMember::ActionDef(d) => self.user_actions.push((path, d)),
            _ => {}
        }
    }

    fn insert_member(&mut self, m: &'a PackageMember) {
        match m {
            PackageMember::PartDef(p) => {
                self.kinds.insert(p.name.clone(), DefKind::Part);
                self.parts.insert(p.name.clone(), p);
            }
            PackageMember::PortDef(p) => {
                self.kinds.insert(p.name.clone(), DefKind::Port);
                self.ports.insert(p.name.clone(), p);
            }
            PackageMember::ItemDef(i) => {
                self.kinds.insert(i.name.clone(), DefKind::Item);
                self.items.insert(i.name.clone(), i);
            }
            PackageMember::InterfaceDef(i) => {
                self.kinds.insert(i.name.clone(), DefKind::Interface);
                self.interfaces.insert(i.name.clone(), i);
            }
            PackageMember::RequirementDef(r) => {
                self.kinds.insert(r.name.clone(), DefKind::Requirement);
                self.reqs.insert(r.name.clone(), r);
            }
            PackageMember::ActionDef(a) => {
                self.kinds.insert(a.name.clone(), DefKind::Action);
            }
            PackageMember::StateDef(s) => {
                self.kinds.insert(s.name.clone(), DefKind::State);
                self.states.insert(s.name.clone(), s);
            }
            PackageMember::CalcDef(c) => {
                self.kinds.insert(c.name.clone(), DefKind::Calc);
            }
            PackageMember::EnumDef(e) => {
                self.enums.insert(&e.name, &e.variants);
            }
            _ => {}
        }
    }

    /// Whether `name` is a value of an enumeration: `Mode::Off`.
    pub fn is_choice(&self, name: &str) -> bool {
        owner_and_name(name).is_some_and(|(of, value)| {
            let values = self.enums.get(last(of));
            values.is_some_and(|values| values.iter().any(|v| v == value))
        })
    }

    /// The value of an enumeration that `name` most likely stands for: `Mode::Off` for `Off`.
    pub fn choice_meant(&self, name: &str) -> Option<String> {
        let name = last(name);
        let all = || {
            let of = self.enums.iter();
            of.flat_map(|(of, values)| values.iter().map(move |v| (*of, v.as_str())))
        };
        let near = closest(name, all().map(|(_, value)| value));
        let named = |wanted: &str| all().find(|(_, value)| *value == wanted);
        let (of, value) = named(name).or_else(|| named(near?))?;
        Some(format!("{of}::{value}"))
    }

    pub fn kind_of(&self, name: &str) -> Option<DefKind> {
        self.kinds
            .get(name)
            .or_else(|| self.kinds.get(last(name)))
            .copied()
    }

    /// Whether the attribute of a part is a number, as far as its type says.
    fn is_number(&self, part: &str, attr: &str) -> bool {
        let of = self.part(part).map_or(&[][..], |p| &p.attributes);
        let found = of.iter().find(|a| a.known_as() == Some(attr));
        let named = found.and_then(|a| a.type_name.as_deref());
        matches!(named, None | Some("Real" | "Integer"))
    }

    pub fn part(&self, name: &str) -> Option<&'a PartDef> {
        self.parts
            .get(name)
            .or_else(|| self.parts.get(last(name)))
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

    /// The definition `name` and what it specializes, nearest first.
    pub fn lineage(&self, name: &str) -> Vec<&'a PartDef> {
        let mut out: Vec<&'a PartDef> = Vec::new();
        let mut next: VecDeque<&str> = VecDeque::from([last(name)]);
        while let Some(def) = next.pop_front().map(|n| self.part(n)) {
            let Some(def) = def else { continue };
            if out.iter().any(|d| d.name == def.name) {
                continue;
            }
            out.push(def);
            next.extend(def.specializes.iter().map(|b| last(b)));
        }
        out
    }

    /// The unit of the value `path` (`motor.power`) of the part `name`, `""` if it has none.
    pub fn value_unit<S: AsRef<str>>(&self, name: &str, path: &[S]) -> Option<&'a str> {
        let declared = self.declared(name, path);
        declared.first()?;
        let with_unit = declared.iter().find_map(|a| a.unit.as_deref());
        let unit = with_unit.or_else(|| declared.iter().find_map(|a| unit_said(a)));
        Some(unit.unwrap_or_default())
    }

    /// The type of the same value.
    pub fn value_type<S: AsRef<str>>(&self, name: &str, path: &[S]) -> Option<&'a str> {
        // A redefinition says `Real` when it names no type.
        self.declared(name, path).last()?.type_name.as_deref()
    }

    /// The declarations of a value: the newest redefinition first.
    fn declared<S: AsRef<str>>(&self, name: &str, path: &[S]) -> Vec<&'a AttributeUsage> {
        self.find_declared(name, path).unwrap_or_default()
    }

    fn find_declared<S: AsRef<str>>(
        &self,
        name: &str,
        path: &[S],
    ) -> Option<Vec<&'a AttributeUsage>> {
        let (value, parts) = path.split_last()?;
        let mut owner = name;
        for part in parts {
            owner = self.child_part_type(owner, part.as_ref())?;
        }
        let lineage = self.lineage(owner);
        let all = lineage.iter().flat_map(|d| &d.attributes);
        Some(
            all.filter(|a| a.known_as() == Some(value.as_ref()))
                .collect(),
        )
    }

    /// The parts that each instance of `name` owns at least one of: with those it inherits.
    pub fn owned_parts(&self, name: &str) -> Vec<&'a PartUsage> {
        let mut out: Vec<&'a PartUsage> = Vec::new();
        for part in self.lineage(name).into_iter().flat_map(|d| &d.parts) {
            let key = usage_name(part);
            if key.is_none() || out.iter().all(|p| usage_name(p) != key) {
                out.push(part);
            }
        }
        out.retain(|p| !p.is_ref && p.portions.is_empty() && at_least_one(p));
        out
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

/// The name that a part usage is known by, also where it is redefined.
pub(crate) fn usage_name(part: &PartUsage) -> Option<&str> {
    let redefined = part.redefines.first().map(String::as_str);
    part.name.as_deref().or(redefined)
}

fn at_least_one(part: &PartUsage) -> bool {
    let Some(m) = &part.multiplicity else {
        return true;
    };
    let lower = m.lower.as_deref().unwrap_or(&m.upper);
    !matches!(lower.trim(), "*" | "0")
}

pub(crate) fn check_units_and_tbds(
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let custom_set = check_meta_tbds(idx, meta, diags);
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
    for (pkg, i) in &idx.user_items {
        for a in &i.attributes {
            check_one_attr(pkg, &i.name, a, &custom_set, diags);
        }
    }
}

fn check_meta_tbds<'a>(
    idx: &SymIndex<'_>,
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
    let numbers = meta.numeric_no_unit.iter();
    for (pkg, owner, attr) in numbers.filter(|(_, owner, attr)| idx.is_number(owner, attr)) {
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
    }
    if let (Some(role), Some(unit)) = (a.budget_role, unit_said(a)) {
        check_role_dim(pkg, owner, name, role, unit, diags);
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
        check_redefinitions(idx, pkg, p, diags);
        check_contained(idx, pkg, p, diags);
    }
    check_variations(idx, diags);
}

/// What a part inherits and declares again, without `:>>`, would be there twice.
fn check_inherited_twice(
    pkg: &str,
    p: &PartDef,
    inherited: &BTreeSet<String>,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let attrs = p.attributes.iter().filter_map(|a| a.name.as_ref());
    let new = |x: &&PartUsage| x.name.as_ref().is_some_and(|n| !x.redefines.contains(n));
    let parts = p.parts.iter().filter(new).filter_map(|x| x.name.as_ref());
    for name in attrs.chain(parts).filter(|n| inherited.contains(*n)) {
        diags.push(MicroDiagnostic::error(
            "inherited_twice",
            format!("{pkg}::{}::{name}", p.name),
            format!(
                "`{}` inherits `{name}` already, and declares another one",
                p.name
            ),
            format!("write `:>> {name}` to give the inherited one its value, or use another name"),
        ));
    }
}

fn check_redefinitions(
    idx: &SymIndex<'_>,
    pkg: &str,
    p: &PartDef,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let inherited = idx.ancestor_features(p);
    check_inherited_twice(pkg, p, &inherited, diags);
    for a in &p.attributes {
        for r in &a.redefines {
            let elem = format!("{pkg}::{}::{r}", p.name);
            if !inherited.contains(r) {
                diags.push(MicroDiagnostic::error(
                    "bad_redefines_field",
                    elem,
                    format!(
                        "`:>> {r}` on `{}` does not match any inherited attribute",
                        p.name
                    ),
                    "check the parent's attribute name or remove `:>>`",
                ));
                continue;
            }
            let of_base = |b: &String| idx.value_unit(b, std::slice::from_ref(r));
            let before = p.specializes.iter().find_map(of_base);
            let (Some(before), Some(now)) = (before, unit_said(a)) else {
                continue;
            };
            if !unit_named(Some(before)).compatible(DimVal::from_unit(now)) {
                diags.push(MicroDiagnostic::error(
                    "bad_redefinition_unit",
                    elem,
                    format!("`{r}` is inherited in [{before}] and redefined in [{now}], which is another quantity"),
                    format!("give the new value in `[{before}]`, or declare it under another name"),
                ));
            }
        }
    }
}

/// The parts of a part: of types that exist, and not the part itself.
fn check_contained(idx: &SymIndex<'_>, pkg: &str, p: &PartDef, diags: &mut Vec<MicroDiagnostic>) {
    let elem = format!("{pkg}::{}", p.name);
    for ty in p.parts.iter().filter_map(|c| c.type_names.first()) {
        if idx.kind_of(ty) != Some(DefKind::Part) {
            diags.push(MicroDiagnostic::error(
                "unknown_type",
                &elem,
                format!("part usage type `{ty}` is not a declared part/module"),
                format!("declare `part {ty}` or import its package"),
            ));
        }
    }
    let types_in = |name: &str| -> Vec<String> {
        let parts = idx.owned_parts(name).into_iter();
        let types = parts.filter_map(|c| c.type_names.first());
        types.map(|t| last(t).to_string()).collect()
    };
    let mut next = types_in(&p.name);
    let mut seen = BTreeSet::new();
    while let Some(inner) = next.pop() {
        if inner == p.name {
            diags.push(MicroDiagnostic::error(
                "containment_cycle",
                elem,
                format!("each `{inner}` contains another `{inner}`, without end"),
                "remove one of the parts of the circle, or make it optional: `part next : Node[0..1]`",
            ));
            return;
        }
        if seen.insert(inner.clone()) {
            next.extend(types_in(&inner));
        }
    }
}

fn check_variations(idx: &SymIndex<'_>, diags: &mut Vec<MicroDiagnostic>) {
    for (pkg, p) in idx.user_parts.iter().filter(|(_, p)| p.is_variation) {
        let Some(base) = p.specializes.first() else {
            continue;
        };
        for v in &p.variants {
            let (vname, vt) = (&p.name, &v.type_name);
            if !idx.specializes_or_eq(vt, base) {
                diags.push(MicroDiagnostic::error(
                    "bad_variation_member",
                    format!("{pkg}::{vname}::{}", v.name),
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
