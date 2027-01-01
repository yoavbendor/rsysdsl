//! Lowering `.msysml` AST declarations and incremental patch ops into [`sysml_ir::Model`]
//! plus lightweight side tables for static guardrail checking.

use std::collections::BTreeMap;

use sysml_ir::names::last;
use sysml_ir::product_line::{PlMark, PlRole};
use sysml_ir::scope::Scoped;
use sysml_ir::{
    ActionDef, ActionNode, ActionUsage, AllocationUsage, AttributeUsage, BodyStep, CalcDef,
    CalcParam, ConnectionKind, ConnectionUsage, Formula, Import, InterfaceDef, InterfaceEnd,
    Involved, ItemDef, Model, Package, PackageMember, PartDef, PartUsage, PerformAction, PortDef,
    PortUsage, RefinementDependency, RequirementBinding, RequirementDef, SatisfyStmt, StateDef,
    StateUsage, SubjectDecl, TbdKind, TbdMark, TimedTrigger, Transition, TriggerKind, ValueKind,
    VariantPart,
};

use crate::ast::{
    ActionDecl, ActionLine, AttrDecl, AttrValue, CalcDecl, ConnectDecl, InterfaceDecl, ItemDecl,
    MicroScript, PartDecl, PkgItem, PkgMode, PkgStmt, PortDecl, RemovePatch, ReqDecl, SatisfyDecl,
    SetAttrPatch, StateDecl, TbdSpec, UnitSpec, VariationDecl,
};
use crate::check_types::usage_name;
use crate::diag::MicroDiagnostic;
use crate::infer::{CalcSig, CalcSigs};
use crate::parse_util::{is_truth, normalize_bool_ops};
use crate::subject::{condition, subject};

/// What a requirement has for those who plan with it: numbers without a unit that no `require` uses.
pub(crate) const RANKS: [&str; 4] = ["priority", "risk", "effort", "stability"];

/// A recorded Horn clause from `logic_rule`, `logic_fact`, or requirement `logic "..."`.
#[derive(Debug, Clone)]
pub(crate) struct LogicEntry {
    pub pkg: String,
    /// What a patch calls it; `id` is what a finding calls it.
    pub name: String,
    pub id: String,
    pub kind: &'static str,
    pub strength: String,
    pub text: String,
}

/// `exposes Battery.temperature;` in the requirement `req`.
#[derive(Debug, Clone)]
pub(crate) struct Exposed {
    pub pkg: String,
    pub req: String,
    pub path: Vec<String>,
}

/// Extra source-level metadata preserved for `rustc`-parity static checks before emission.
/// A package is given by its path, and so is the definition that is the key of a map.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProgramMeta {
    pub pkg_layers: BTreeMap<String, String>,
    pub logic: Vec<LogicEntry>,
    pub exposed: Vec<Exposed>,
    pub satisfy_ids: Vec<(String, String, usize, String)>, // (pkg, part, which satisfy, expected_id)
    pub tbd_with_default: Vec<(String, String, String)>,   // (pkg, owner, attr)
    pub bad_phases: Vec<(String, String, String)>,         // (pkg, owner, raw_phase)
    pub empty_tbd_reasons: Vec<(String, String, String)>,  // (pkg, owner, kind)
    pub numeric_no_unit: Vec<(String, String, String)>,    // (pkg, owner, attr)
    pub custom_units: Vec<(String, String, String, String)>, // (pkg, owner, attr, reason)
    pub calc_sigs: CalcSigs,
    pub pl_cores: BTreeMap<String, String>, // (def -> core_name)
    pub part_indep: BTreeMap<String, Vec<(String, String)>>, // (def -> [(a, b)])
    pub core_connect_paths: Vec<(String, String, String)>, // (pkg, owner, path without "core.")
}

impl ProgramMeta {
    /// Forgets the definitions for which `is_gone(package, name)` holds.
    fn forget(&mut self, is_gone: impl Fn(&str, &str) -> bool) {
        let keep = |pkg: &str, name: &str| !is_gone(pkg, name);
        let keep_path = |path: &str| {
            let name = last(path);
            let pkg = path
                .strip_suffix(name)
                .and_then(|s| s.strip_suffix("::"))
                .unwrap_or("");
            !is_gone(pkg, name)
        };
        self.logic.retain(|l| keep(&l.pkg, &l.name));
        self.exposed.retain(|e| keep(&e.pkg, &e.req));
        self.satisfy_ids.retain(|(p, n, ..)| keep(p, n));
        self.tbd_with_default.retain(|(p, n, _)| keep(p, n));
        self.bad_phases.retain(|(p, n, _)| keep(p, n));
        self.empty_tbd_reasons.retain(|(p, n, _)| keep(p, n));
        self.numeric_no_unit.retain(|(p, n, _)| keep(p, n));
        self.custom_units.retain(|(p, n, ..)| keep(p, n));
        self.core_connect_paths.retain(|(p, n, _)| keep(p, n));
        self.calc_sigs.retain(|path, _| keep_path(path));
        self.pl_cores.retain(|path, _| keep_path(path));
        self.part_indep.retain(|path, _| keep_path(path));
    }

    /// Forgets `member` of `package`: a package inside it goes with everything in it.
    fn forget_member(&mut self, package: &str, member: &str) {
        let path = format!("{package}::{member}");
        let inside = format!("{path}::");
        self.forget(|p, name| {
            p == package && name == member || p == path || p.starts_with(&inside)
        });
    }

    /// The same with the names that the definitions have in `scoped`, where each has its own.
    pub fn named_as_in(&self, scoped: &Scoped<'_>) -> Self {
        let named = |path: &str| {
            let new = scoped.name_of(path);
            if new == path { last(path) } else { new }.to_string()
        };
        let inner = |pkg: &str, name: &mut String| *name = named(&format!("{pkg}::{name}"));
        let mut out = self.clone();
        out.exposed
            .iter_mut()
            .for_each(|e| inner(&e.pkg, &mut e.req));
        out.satisfy_ids
            .iter_mut()
            .for_each(|e| inner(&e.0, &mut e.1));
        out.custom_units
            .iter_mut()
            .for_each(|e| inner(&e.0, &mut e.1));
        out.core_connect_paths
            .iter_mut()
            .for_each(|e| inner(&e.0, &mut e.1));
        out.calc_sigs = out
            .calc_sigs
            .into_iter()
            .map(|(k, v)| (named(&k), v))
            .collect();
        out.part_indep = out
            .part_indep
            .into_iter()
            .map(|(k, v)| (named(&k), v))
            .collect();
        out.pl_cores = out
            .pl_cores
            .into_iter()
            .map(|(k, v)| (named(&k), v))
            .collect();
        out
    }
}

/// Live lowered program: user packages + optional `sysml-std` flag + side metadata.
#[derive(Debug, Clone, Default)]
pub(crate) struct MicroProgram {
    pub use_std: bool,
    pub user_packages: Vec<Package>,
    pub meta: ProgramMeta,
}

impl MicroProgram {
    /// Build a complete `sysml_ir::Model` including `sysml-std` and ISO 26262 metadata when used.
    pub fn build_model(&self) -> Model {
        let mut pkgs = Vec::new();
        if self.use_std {
            pkgs.extend(sysml_std::std_packages());
        }
        if self.needs_iso26262() {
            pkgs.push(sysml_ir::iso26262_metadata_package());
        }
        pkgs.extend(self.user_packages.iter().cloned());
        crate::inherit_types::inherit_types(&mut pkgs);
        Model::new(pkgs)
    }

    fn needs_iso26262(&self) -> bool {
        self.user_packages.iter().any(|p| has(p, &is_about_safety))
    }

    /// Apply a parsed `.msysml` script (full declaration or incremental patch).
    pub fn apply_script(&mut self, script: &MicroScript) -> Vec<MicroDiagnostic> {
        let mut diags = Vec::new();
        if script.use_std {
            self.use_std = true;
        }
        for item in &script.items {
            let crate::ast::ScriptItem::Pkg(stmt) = item;
            self.apply_pkg(stmt, &mut diags);
        }
        diags
    }

    fn apply_pkg(&mut self, stmt: &PkgStmt, diags: &mut Vec<MicroDiagnostic>) {
        if stmt.mode == PkgMode::Patch {
            if let Some(idx) = self.user_packages.iter().position(|p| p.name == stmt.name) {
                let mut pkg = self.user_packages[idx].clone();
                if let Some(layer) = &stmt.layer {
                    self.meta
                        .pkg_layers
                        .insert(stmt.name.clone(), layer.clone());
                }
                if stmt.doc.is_some() {
                    pkg.doc = stmt.doc.clone();
                }
                self.apply_pkg_items(&mut pkg, &stmt.items, true, diags);
                self.user_packages[idx] = pkg;
                return;
            }
            diags.push(MicroDiagnostic::error(
                "unknown_package",
                &stmt.name,
                format!("cannot patch unknown package `{}`", stmt.name),
                format!(
                    "declare `pkg {} {{ ... }}` or use `upsert pkg {} {{ ... }}`",
                    stmt.name, stmt.name
                ),
            ));
            return;
        }
        if let Some(layer) = &stmt.layer {
            self.meta
                .pkg_layers
                .insert(stmt.name.clone(), layer.clone());
        }
        let existing = self.user_packages.iter().position(|p| p.name == stmt.name);
        if stmt.mode == PkgMode::Declare || existing.is_none() {
            let mut pkg = new_package(stmt, self.use_std);
            let inside = format!("{}::", stmt.name);
            self.meta
                .forget(|p, _| p == stmt.name || p.starts_with(&inside));
            self.apply_pkg_items(&mut pkg, &stmt.items, false, diags);
            match existing {
                Some(idx) => self.user_packages[idx] = pkg,
                None => self.user_packages.push(pkg),
            }
        } else if let Some(idx) = existing {
            let mut pkg = self.user_packages[idx].clone();
            pkg.is_library |= stmt.is_library;
            if stmt.doc.is_some() {
                pkg.doc = stmt.doc.clone();
            }
            self.apply_pkg_items(&mut pkg, &stmt.items, true, diags);
            self.user_packages[idx] = pkg;
        }
    }

    fn apply_pkg_items(
        &mut self,
        pkg: &mut Package,
        items: &[PkgItem],
        is_patch: bool,
        diags: &mut Vec<MicroDiagnostic>,
    ) {
        let pkg_name = pkg.name.clone();
        if is_patch {
            self.clear_pkg_meta_for_items(&pkg_name, items);
        }
        for item in items {
            apply_one_pkg_item(pkg, &pkg_name, item, &mut self.meta, diags);
        }
        ensure_needed_imports(pkg);
    }

    /// What is declared again is no longer what it was.
    fn clear_pkg_meta_for_items(&mut self, pkg_name: &str, items: &[PkgItem]) {
        for item in items {
            let logic = match item {
                PkgItem::LogicClause(c) => Some(c.id.as_str()),
                _ => None,
            };
            if let Some(name) = logic.or_else(|| item.name()) {
                self.meta.forget_member(pkg_name, name);
            }
        }
    }
}

pub(crate) fn apply_one_pkg_item(
    pkg: &mut Package,
    pkg_name: &str,
    item: &PkgItem,
    meta: &mut ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    if crate::lower_ir_ext::apply_ext_pkg_item(pkg, pkg_name, item, meta, diags) {
        return;
    }
    match item {
        PkgItem::Import(target) => {
            let clean = target.strip_suffix("::*").unwrap_or(target);
            if pkg.imports.iter().all(|i| i.target != clean) {
                pkg.imports.push(Import::private_star(clean));
            }
        }
        PkgItem::Port(d) => {
            upsert_member(pkg, PackageMember::PortDef(lower_port(d, pkg_name, meta)));
        }
        PkgItem::Item(d) => {
            upsert_member(pkg, PackageMember::ItemDef(lower_item(d, pkg_name, meta)));
        }
        PkgItem::Interface(d) => {
            let def = lower_interface(d, pkg_name, meta);
            upsert_member(pkg, PackageMember::InterfaceDef(def));
        }
        PkgItem::Part(d) => {
            upsert_member(pkg, PackageMember::PartDef(lower_part(d, pkg_name, meta)));
        }
        PkgItem::Variation(d) => {
            upsert_member(pkg, PackageMember::PartDef(lower_variation(d)));
        }
        other => apply_behavior_or_patch(pkg, pkg_name, other, meta, diags),
    }
}

fn apply_behavior_or_patch(
    pkg: &mut Package,
    pkg_name: &str,
    item: &PkgItem,
    meta: &mut ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    match item {
        PkgItem::Req(d) => {
            let def = lower_req(d, pkg_name, meta);
            upsert_member(pkg, PackageMember::RequirementDef(def));
        }
        PkgItem::Concern(d) => {
            let def = lower_req(d, pkg_name, meta);
            upsert_member(pkg, PackageMember::ConcernDef(def));
        }
        PkgItem::Calc(d) => {
            upsert_member(pkg, PackageMember::CalcDef(lower_calc(d, pkg_name, meta)));
        }
        PkgItem::Action(d) => {
            upsert_member(pkg, PackageMember::ActionDef(lower_action(d)));
        }
        PkgItem::State(d) => {
            let def = lower_state(d, pkg_name, meta);
            upsert_member(pkg, PackageMember::StateDef(def));
        }
        PkgItem::LogicClause(c) => {
            meta.logic.push(LogicEntry {
                pkg: pkg_name.into(),
                name: c.id.clone(),
                id: c.id.clone(),
                kind: if c.is_rule { "rule" } else { "fact" },
                strength: "required".into(),
                text: c.text.clone(),
            });
        }
        PkgItem::SetAttr(patch) => apply_set_attr(pkg, patch, meta, diags),
        PkgItem::Remove(rem) => apply_remove(pkg, rem, meta, diags),
        _ => {}
    }
}

pub(crate) fn new_package(stmt: &PkgStmt, use_std: bool) -> Package {
    let mut imports = vec![
        Import::private_star("ScalarValues"),
        Import::private_star("SI"),
    ];
    if use_std {
        for std_pkg in [
            "SysmlStdFlows",
            "SysmlStdComms",
            "SysmlStdPower",
            "SysmlStdMechanics",
            "SysmlStdElectronics",
            "SysmlStdHmi",
        ] {
            imports.push(Import::private_star(std_pkg));
        }
    }
    Package {
        name: stmt.name.clone(),
        is_library: stmt.is_library,
        doc: stmt.doc.clone(),
        imports,
        ..Default::default()
    }
}

/// Whether there is such a member in the package, or in one inside it.
fn has(pkg: &Package, is_it: &dyn Fn(&PackageMember) -> bool) -> bool {
    pkg.members.iter().any(|m| match m {
        PackageMember::Package(inner) => has(inner, is_it),
        other => is_it(other),
    })
}

/// Whether SysML writes it with the words of ISO 26262.
fn is_about_safety(m: &PackageMember) -> bool {
    match m {
        PackageMember::RequirementDef(r) => r.safety_goal.is_some(),
        PackageMember::PartDef(p) => !p.fmea.is_empty() || !p.asil_decompositions.is_empty(),
        _ => false,
    }
}

fn ensure_needed_imports(pkg: &mut Package) {
    let has_safety = has(pkg, &is_about_safety);
    let has_rationale = has(pkg, &|m| match m {
        PackageMember::RequirementDef(r) => r.rationale.is_some() || !r.refinements.is_empty(),
        _ => false,
    });
    if has_safety && pkg.imports.iter().all(|i| i.target != "ISO26262Metadata") {
        pkg.imports.push(Import::private_star("ISO26262Metadata"));
    }
    if has_rationale && pkg.imports.iter().all(|i| i.target != "ModelingMetadata") {
        pkg.imports.push(Import::private_star("ModelingMetadata"));
    }
}

fn member_name(m: &PackageMember) -> Option<&str> {
    match m {
        PackageMember::Package(x) => Some(&x.name),
        PackageMember::PartDef(x) => Some(&x.name),
        PackageMember::PortDef(x) => Some(&x.name),
        PackageMember::ItemDef(x) => Some(&x.name),
        PackageMember::EnumDef(x) => Some(&x.name),
        PackageMember::AttributeDef(x) => Some(&x.name),
        PackageMember::InterfaceDef(x) => Some(&x.name),
        PackageMember::ConnectionDef(x) => Some(&x.name),
        PackageMember::FlowDef(x) => Some(&x.name),
        PackageMember::RequirementDef(x) | PackageMember::ConcernDef(x) => Some(&x.name),
        PackageMember::VerificationDef(x) => Some(&x.name),
        PackageMember::AnalysisDef(x) => Some(&x.name),
        PackageMember::CalcDef(x) => Some(&x.name),
        PackageMember::ActionDef(x) => Some(&x.name),
        PackageMember::StateDef(x) => Some(&x.name),
        PackageMember::ViewDef(x) => Some(&x.name),
        PackageMember::ViewUsage(x) => Some(&x.name),
        PackageMember::MetadataDef(x) => Some(&x.name),
        PackageMember::PartUsage(x) => x.name.as_deref(),
        PackageMember::FlowUsage(x) => x.name.as_deref(),
        _ => None,
    }
}

/// Puts `member` in the place of the one with its name. What has no name is there once.
pub(crate) fn upsert_member(pkg: &mut Package, member: PackageMember) {
    if let Some(name) = member_name(&member) {
        if let Some(pos) = pkg
            .members
            .iter()
            .position(|m| member_name(m) == Some(name))
        {
            pkg.members[pos] = member;
            return;
        }
    }
    if !pkg.members.contains(&member) {
        pkg.members.push(member);
    }
}

fn lower_tbd(
    spec: &TbdSpec,
    kind: TbdKind,
    pkg: &str,
    owner: &str,
    meta: &mut ProgramMeta,
) -> TbdMark {
    if spec.reason.trim().is_empty() {
        meta.empty_tbd_reasons
            .push((pkg.into(), owner.into(), kind.as_str().into()));
    }
    if let Some(raw) = &spec.raw_phase {
        if sysml_ir::TbdPhase::parse(raw).is_none() {
            meta.bad_phases
                .push((pkg.into(), owner.into(), raw.clone()));
        }
    }
    TbdMark {
        kind,
        reason: spec.reason.clone(),
        owner: spec.owner.clone(),
        resolve_by: spec.resolve_by,
    }
}

fn lower_attr_unit(
    a: &AttrDecl,
    pkg: &str,
    owner: &str,
    meta: &mut ProgramMeta,
    tbd: &mut Vec<TbdMark>,
) -> Option<String> {
    let unit = match &a.unit {
        Some(UnitSpec::Symbol(s)) => Some(s.clone()),
        Some(UnitSpec::Dimensionless) => None,
        Some(UnitSpec::Tbd(spec)) => {
            tbd.push(lower_tbd(spec, TbdKind::Unit, pkg, owner, meta));
            None
        }
        None => {
            let is_num = matches!(
                &a.value,
                AttrValue::Expr(e) if e.starts_with(|c: char| c.is_ascii_digit() || c == '-')
            );
            let is_num_ty = a
                .type_name
                .as_deref()
                .is_none_or(|t| t == "Real" || t == "Integer");
            if (is_num || matches!(a.value, AttrValue::Tbd(_))) && is_num_ty {
                meta.numeric_no_unit
                    .push((pkg.into(), owner.into(), a.name.clone()));
            }
            None
        }
    };
    if let Some(reason) = &a.custom_unit {
        meta.custom_units
            .push((pkg.into(), owner.into(), a.name.clone(), reason.clone()));
        tbd.push(TbdMark::new(TbdKind::CustomUnit, reason.clone()));
    }
    unit
}

/// The type of an attribute that says none, and nothing if it is that of what it redefines.
fn type_of(a: &AttrDecl) -> Option<&'static str> {
    match &a.value {
        AttrValue::Expr(e) if is_truth(e) => Some("Boolean"),
        _ if a.redefines => None,
        AttrValue::Expr(e) if e.starts_with('"') => Some("String"),
        _ => Some("Real"),
    }
}

pub(crate) fn lower_attr(
    a: &AttrDecl,
    pkg: &str,
    owner: &str,
    meta: &mut ProgramMeta,
) -> AttributeUsage {
    let mut tbd = Vec::new();
    let (value, value_kind) = match &a.value {
        AttrValue::None => (None, ValueKind::Bound),
        AttrValue::Expr(e) => (Some(Formula::from(e.as_str())), ValueKind::Default),
        AttrValue::Tbd(spec) => {
            tbd.push(lower_tbd(spec, TbdKind::Value, pkg, owner, meta));
            (None, ValueKind::Bound)
        }
        AttrValue::TbdWithDefault(spec, def) => {
            meta.tbd_with_default
                .push((pkg.into(), owner.into(), a.name.clone()));
            tbd.push(lower_tbd(spec, TbdKind::Value, pkg, owner, meta));
            (Some(Formula::from(def.as_str())), ValueKind::Default)
        }
    };
    let unit = lower_attr_unit(a, pkg, owner, meta, &mut tbd);
    let (name, redefines) = if a.redefines {
        (None, vec![a.name.clone()])
    } else {
        (Some(a.name.clone()), Vec::new())
    };
    AttributeUsage {
        name,
        redefines,
        direction: a.direction,
        is_private: a.is_private,
        type_name: a
            .type_name
            .clone()
            .or_else(|| type_of(a).map(str::to_string)),
        value,
        value_kind,
        unit,
        doc: a.doc.clone(),
        is_evidence: a.is_evidence,
        tbd,
        budget_role: a.budget_role,
        budget_aggregate: a.budget_aggregate,
        ..Default::default()
    }
}

fn lower_port(d: &PortDecl, pkg: &str, meta: &mut ProgramMeta) -> PortDef {
    let items = d
        .items
        .iter()
        .map(|it| sysml_ir::DirectedItem {
            direction: Some(it.direction),
            name: it.name.clone(),
            type_name: it.type_name.clone(),
            redefines: if it.redefines {
                vec![it.name.clone()]
            } else {
                vec![]
            },
            ..Default::default()
        })
        .collect();
    PortDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        is_symmetric: d.is_symmetric,
        specializes: d.specializes.clone(),
        doc: d.doc.clone(),
        items,
        attributes: d
            .attrs
            .iter()
            .map(|a| lower_attr(a, pkg, &d.name, meta))
            .collect(),
        tbd: d
            .tbd
            .iter()
            .map(|t| lower_tbd(t, TbdKind::Element, pkg, &d.name, meta))
            .collect(),
    }
}

fn lower_item(d: &ItemDecl, pkg: &str, meta: &mut ProgramMeta) -> ItemDef {
    ItemDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        specializes: d.specializes.clone(),
        doc: d.doc.clone(),
        attributes: d
            .attrs
            .iter()
            .map(|a| lower_attr(a, pkg, &d.name, meta))
            .collect(),
        tbd: d
            .tbd
            .iter()
            .map(|t| lower_tbd(t, TbdKind::Element, pkg, &d.name, meta))
            .collect(),
    }
}

fn lower_interface(d: &InterfaceDecl, pkg: &str, meta: &mut ProgramMeta) -> InterfaceDef {
    InterfaceDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        specializes: d.specializes.clone(),
        doc: d.doc.clone(),
        ends: d
            .ends
            .iter()
            .map(|e| InterfaceEnd {
                name: e.name.clone(),
                type_name: e.type_name.clone(),
                conjugated: e.conjugated,
                multiplicity: None,
            })
            .collect(),
        attributes: d
            .attrs
            .iter()
            .map(|a| lower_attr(a, pkg, &d.name, meta))
            .collect(),
        tbd: d
            .tbd
            .iter()
            .map(|t| lower_tbd(t, TbdKind::Element, pkg, &d.name, meta))
            .collect(),
    }
}

/// `FanA` alone is a variant `fanA : FanA`: with the name of its type, SysML would take it for its
/// own type.
fn variant_name(name: &str, type_name: &str) -> String {
    let mut letters = name.chars();
    match letters.next() {
        Some(first) if name == type_name => first.to_lowercase().chain(letters).collect(),
        _ => name.to_string(),
    }
}

fn lower_variation(d: &VariationDecl) -> PartDef {
    PartDef {
        name: d.name.clone(),
        is_variation: true,
        specializes: vec![d.base.clone()],
        doc: d.doc.clone(),
        variants: d
            .variants
            .iter()
            .map(|(n, ty)| VariantPart {
                name: variant_name(n, ty),
                type_name: ty.clone(),
                doc: None,
            })
            .collect(),
        ..Default::default()
    }
}

fn part_pl_specializes(d: &PartDecl, pkg: &str, meta: &mut ProgramMeta) -> Vec<String> {
    let path = format!("{pkg}::{}", d.name);
    let mut specializes = d.specializes.clone();
    if let Some(base) = &d.variant_of {
        if !specializes.contains(base) {
            specializes.push(base.clone());
        }
    }
    if let Some(core) = &d.core {
        meta.pl_cores.insert(path.clone(), core.clone());
        if !specializes.contains(core) {
            specializes.push(core.clone());
        }
    }
    if matches!(d.pl_role, Some(PlRole::Product)) {
        for feat in &d.features {
            if !specializes.contains(feat) {
                specializes.push(feat.clone());
            }
        }
    }
    if !d.independent.is_empty() {
        meta.part_indep.insert(path, d.independent.clone());
    }
    specializes
}

fn lower_ports(d: &PartDecl) -> Vec<PortUsage> {
    d.ports
        .iter()
        .map(|p| PortUsage {
            name: p.name.clone(),
            type_name: p.type_name.clone().unwrap_or_default(),
            conjugated: p.conjugated,
            redefines: if p.redefines {
                vec![p.name.clone()]
            } else {
                vec![]
            },
            multiplicity: p.multiplicity.clone(),
            doc: p.doc.clone(),
            ..Default::default()
        })
        .collect()
}

fn populate_part_extras(part: &mut PartDef, d: &PartDecl, pkg: &str, meta: &mut ProgramMeta) {
    part.flows = d
        .flows
        .iter()
        .map(crate::lower_ir_ext::lower_flow_usage)
        .collect();
    part.bindings = d
        .bindings
        .iter()
        .map(|(l, r)| crate::lower_ir_ext::lower_binding(l, r))
        .collect();
    for p in &d.portions {
        let portion = crate::lower_ir_ext::lower_portion(p);
        part.parts.push(PartUsage {
            name: Some(p.name.clone()),
            type_names: vec![p.type_name.clone()],
            portions: vec![portion],
            ..Default::default()
        });
    }
    part.performs = d
        .performs
        .iter()
        .map(|a| PerformAction {
            action_type: Some(a.clone()),
            ..Default::default()
        })
        .collect();
    populate_part_links_and_safety(part, d, pkg, meta);
}

fn populate_part_links_and_safety(
    part: &mut PartDef,
    d: &PartDecl,
    pkg: &str,
    meta: &mut ProgramMeta,
) {
    part.connections = d
        .connects
        .iter()
        .map(|c| lower_connect(c, pkg, &d.name, meta))
        .collect();
    part.allocations = d
        .allocates
        .iter()
        .map(|(f, t)| AllocationUsage {
            name: None,
            from: f.clone(),
            to: t.clone(),
            doc: None,
        })
        .collect();
    part.exhibit_states = d
        .exhibits
        .iter()
        .map(|s| StateUsage {
            name: format!("{}State", s.to_ascii_lowercase()),
            type_name: Some(s.clone()),
            is_exhibit: true,
            ..Default::default()
        })
        .collect();
    part.satisfies = d
        .satisfies
        .iter()
        .enumerate()
        .map(|(i, s)| lower_satisfy(s, pkg, &d.name, i, meta))
        .collect();
    let denied = d.not_satisfied.iter();
    part.not_satisfied = denied.map(satisfaction).collect();
    part.asil_decompositions = d
        .asil_decomps
        .iter()
        .map(|a| sysml_ir::AsilDecompositionMeta {
            goal: a.goal.clone(),
            left_part: a.left_part.clone(),
            left_asil: a.left_asil.clone(),
            right_part: a.right_part.clone(),
            right_asil: a.right_asil.clone(),
        })
        .collect();
}

fn lower_part(d: &PartDecl, pkg: &str, meta: &mut ProgramMeta) -> PartDef {
    let specializes = part_pl_specializes(d, pkg, meta);
    let pl = d.pl_role.map(|role| PlMark {
        role,
        variant_of: d.variant_of.clone(),
        requires: d.requires.clone(),
        excludes: d.excludes.clone(),
    });
    let attributes = d
        .attrs
        .iter()
        .map(|a| lower_attr(a, pkg, &d.name, meta))
        .collect();
    let tbd = d
        .tbd
        .iter()
        .map(|t| lower_tbd(t, TbdKind::Element, pkg, &d.name, meta))
        .collect();
    let mut part = PartDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        is_individual: d.is_individual,
        doc: d.doc.clone(),
        specializes,
        attributes,
        parts: lower_part_usages(d),
        ports: lower_ports(d),
        fmea: d.fmea.clone(),
        tbd,
        pl,
        ..Default::default()
    };
    populate_part_extras(&mut part, d, pkg, meta);
    part
}

fn lower_part_usages(d: &PartDecl) -> Vec<PartUsage> {
    let mut parts: Vec<PartUsage> = d
        .parts
        .iter()
        .map(crate::lower_ir_ext::lower_one_part_usage)
        .collect();
    for (usage, variant) in &d.adapts {
        parts.push(PartUsage {
            type_names: vec![variant.clone()],
            redefines: vec![usage.clone()],
            ..Default::default()
        });
    }
    parts
}

fn lower_connect(
    c: &ConnectDecl,
    pkg: &str,
    owner: &str,
    meta: &mut ProgramMeta,
) -> ConnectionUsage {
    let strip_core = |p: &str, meta: &mut ProgramMeta| -> String {
        if let Some(rest) = p.strip_prefix("core.") {
            meta.core_connect_paths
                .push((pkg.into(), owner.into(), rest.into()));
            rest.to_string()
        } else {
            p.to_string()
        }
    };
    let from = strip_core(&c.from, meta);
    let to = strip_core(&c.to, meta);
    ConnectionUsage {
        kind: if c.via.is_some() {
            ConnectionKind::Interface
        } else {
            ConnectionKind::Connection
        },
        name: c.name.clone(),
        type_name: c.via.clone(),
        from: Some(from),
        to: Some(to),
        tbd: c
            .tbd
            .iter()
            .map(|t| lower_tbd(t, TbdKind::Channel, pkg, owner, meta))
            .collect(),
        ..Default::default()
    }
}

fn lower_satisfy(
    s: &SatisfyDecl,
    pkg: &str,
    owner: &str,
    index: usize,
    meta: &mut ProgramMeta,
) -> SatisfyStmt {
    if let Some(id) = &s.id {
        meta.satisfy_ids
            .push((pkg.into(), owner.into(), index, id.clone()));
    }
    satisfaction(s)
}

fn satisfaction(s: &SatisfyDecl) -> SatisfyStmt {
    SatisfyStmt {
        asserted: true,
        is_typed: true,
        name: None,
        requirement: s.req.clone(),
        by: s.by.clone(),
        bindings: s
            .bindings
            .iter()
            .map(|b| RequirementBinding {
                attribute: b.attr.clone(),
                value: b.expr.as_deref().map(Formula::from),
                total: b.total,
            })
            .collect(),
    }
}

/// SysML has no word for `exposes`: there the text of the requirement says it.
fn with_exposed(d: &ReqDecl) -> Option<String> {
    if d.exposes.is_empty() {
        return d.doc.clone();
    }
    let named: Vec<_> = d
        .exposes
        .iter()
        .map(|p| format!("`{}`", p.join(".")))
        .collect();
    let said = format!("To be seen from outside: {}.", named.join(", "));
    Some(
        d.doc
            .iter()
            .chain([&said])
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn lower_involved(d: &ReqDecl) -> Involved {
    let decl = |name: &str, ty: &String| SubjectDecl {
        name: name.to_string(),
        type_name: ty.clone(),
    };
    let named = |list: &[(String, String)]| list.iter().map(|(n, ty)| decl(n, ty)).collect();
    Involved {
        stakeholders: named(&d.stakeholders),
        actors: named(&d.actors),
        concerns: d.concerns.iter().map(|ty| decl("", ty)).collect(),
    }
}

/// `attr priority = 1` needs no unit.
fn lower_req_attr(a: &AttrDecl, pkg: &str, owner: &str, meta: &mut ProgramMeta) -> AttributeUsage {
    let is_rank = RANKS.contains(&a.name.as_str()) && a.unit.is_none();
    let unit = is_rank.then_some(UnitSpec::Dimensionless);
    let ranked = unit.map(|unit| AttrDecl {
        unit: Some(unit),
        ..a.clone()
    });
    lower_attr(ranked.as_ref().unwrap_or(a), pkg, owner, meta)
}

fn lower_req(d: &ReqDecl, pkg: &str, meta: &mut ProgramMeta) -> RequirementDef {
    for line in &d.logic_lines {
        meta.logic.push(LogicEntry {
            pkg: pkg.into(),
            name: d.name.clone(),
            id: d.id.clone().unwrap_or_else(|| d.name.clone()),
            kind: "requirement",
            strength: d.strength.clone().unwrap_or_else(|| "required".into()),
            text: line.clone(),
        });
    }
    meta.exposed.extend(d.exposes.iter().map(|path| Exposed {
        pkg: pkg.into(),
        req: d.name.clone(),
        path: path.clone(),
    }));
    let conditions = |list: &[String]| {
        let read = |e: &String| condition(&normalize_bool_ops(e), d.subject.as_ref());
        list.iter().map(read).collect()
    };
    let refines = |parent: &String| RefinementDependency {
        client: d.name.clone(),
        supplier: parent.clone(),
    };
    RequirementDef {
        involved: lower_involved(d),
        refinements: d.refines.iter().map(refines).collect(),
        short_name: d.id.clone(),
        name: d.name.clone(),
        specializes: d.specializes.clone(),
        subject: d.subject.as_deref().map(subject),
        doc: with_exposed(d),
        rationale: d.rationale.clone(),
        safety_goal: d.safety_goal.clone(),
        attributes: d
            .attrs
            .iter()
            .map(|a| lower_req_attr(a, pkg, &d.name, meta))
            .collect(),
        require_constraints: conditions(&d.requires),
        assume_constraints: conditions(&d.assumes),
        tbd: d
            .tbd
            .iter()
            .map(|t| lower_tbd(t, TbdKind::Element, pkg, &d.name, meta))
            .collect(),
        ..Default::default()
    }
}

fn lower_calc(d: &CalcDecl, pkg: &str, meta: &mut ProgramMeta) -> CalcDef {
    let sig = CalcSig {
        params: d.params.clone(),
        returns: d.return_unit.clone(),
    };
    meta.calc_sigs.insert(format!("{pkg}::{}", d.name), sig);
    CalcDef {
        name: d.name.clone(),
        doc: d.doc.clone(),
        params: d
            .params
            .iter()
            .map(|(n, u)| CalcParam {
                name: n.clone(),
                type_name: "Real".into(),
                unit: Some(u.clone()),
                ..Default::default()
            })
            .collect(),
        locals: d
            .locals
            .iter()
            .map(|(n, e)| sysml_ir::CalcLocal {
                name: n.clone(),
                expr: Formula::from(e.as_str()),
            })
            .collect(),
        return_name: "result".into(),
        return_type: "Real".into(),
        return_unit: Some(d.return_unit.clone()),
        result_expr: Formula::from(d.body.as_str()),
        rate_of: d.rate_of.clone(),
        ..Default::default()
    }
}

fn lower_action_line(line: &ActionLine) -> BodyStep {
    let node = match line {
        ActionLine::Step { name, doc } => ActionNode::Perform(Box::new(ActionUsage {
            name: name.clone(),
            doc: doc.clone(),
            ..Default::default()
        })),
        ActionLine::Assign { target, value } => ActionNode::Assign {
            target: target.clone().into(),
            value: Formula::from(value.as_str()),
        },
    };
    BodyStep {
        is_then: true,
        node,
    }
}

fn lower_action(d: &ActionDecl) -> ActionDef {
    let mut body: Vec<BodyStep> = d.lines.iter().map(lower_action_line).collect();
    // Steps are a sequence with a begin and an end; assignments alone need neither.
    if d.lines.iter().any(|l| matches!(l, ActionLine::Step { .. })) {
        let start = ActionNode::First("start".into());
        let done = ActionNode::Succession {
            source: None,
            target: "done".into(),
        };
        let marker = |node| BodyStep {
            is_then: false,
            node,
        };
        body.insert(0, marker(start));
        body.push(marker(done));
    } else if let Some(first) = body.first_mut() {
        first.is_then = false;
    }
    let params = d
        .subject_param
        .iter()
        .map(|p| AttributeUsage {
            name: Some(p.name.clone()),
            type_name: Some(p.type_name.clone()),
            direction: Some(match p.read_only {
                true => sysml_ir::Direction::In,
                false => sysml_ir::Direction::InOut,
            }),
            ..Default::default()
        })
        .collect();
    ActionDef {
        name: d.name.clone(),
        doc: d.doc.clone(),
        params,
        body,
        ..Default::default()
    }
}

fn empty_action_usage(name: &Option<String>) -> Option<ActionUsage> {
    typed_action(name.clone()?)
}

/// `action : Heat`
pub(crate) fn typed_action(type_name: String) -> Option<ActionUsage> {
    Some(ActionUsage {
        type_name: Some(type_name),
        ..Default::default()
    })
}

fn lower_state_transitions(d: &StateDecl) -> Vec<Transition> {
    d.transitions
        .iter()
        .map(|t| {
            let timing = if let Some(expr) = &t.after_expr {
                let full = match &t.after_unit {
                    Some(u) => format!("{expr} [{u}]"),
                    None => expr.clone(),
                };
                Some(TimedTrigger::new(TriggerKind::After, full))
            } else {
                t.when_expr.as_deref().map(|w| {
                    let norm = normalize_bool_ops(w).replace("subject.", "target.");
                    TimedTrigger::new(TriggerKind::When, norm)
                })
            };
            Transition {
                source: t.from.clone(),
                target: t.to.clone(),
                trigger: t.trigger.clone(),
                timing,
                guard: t.guard.as_deref().map(|g| {
                    let norm = normalize_bool_ops(g).replace("subject.", "target.");
                    Formula::from(norm.as_str())
                }),
                effect: t.effect.clone(),
                ..Default::default()
            }
        })
        .collect()
}

fn lower_state(d: &StateDecl, pkg: &str, meta: &mut ProgramMeta) -> StateDef {
    let states = d
        .modes
        .iter()
        .map(|m| StateUsage {
            name: m.name.clone(),
            entry_action: empty_action_usage(&m.entry),
            do_action: empty_action_usage(&m.do_action),
            exit_action: empty_action_usage(&m.exit),
            ..Default::default()
        })
        .collect();
    let transitions = lower_state_transitions(d);
    StateDef {
        name: d.name.clone(),
        doc: d.doc.clone(),
        subject_type: d.subject.clone(),
        initial_state: d.initial.clone(),
        states,
        transitions,
        tbd: d
            .tbd
            .iter()
            .map(|t| lower_tbd(t, TbdKind::Element, pkg, &d.name, meta))
            .collect(),
        ..Default::default()
    }
}

fn find_def_attrs_mut<'a>(
    pkg: &'a mut Package,
    target_def: &str,
) -> Option<&'a mut Vec<AttributeUsage>> {
    let target = pkg
        .members
        .iter_mut()
        .find(|m| member_name(m) == Some(target_def))?;
    match target {
        PackageMember::PartDef(p) => Some(&mut p.attributes),
        PackageMember::RequirementDef(r) => Some(&mut r.attributes),
        PackageMember::PortDef(p) => Some(&mut p.attributes),
        PackageMember::ItemDef(i) => Some(&mut i.attributes),
        _ => None,
    }
}

fn apply_attr_patch_value(
    attr: &mut AttributeUsage,
    patch: &SetAttrPatch,
    pkg_name: &str,
    meta: &mut ProgramMeta,
) {
    match &patch.value {
        AttrValue::Expr(e) => {
            attr.value = Some(Formula::from(e.as_str()));
            attr.value_kind = ValueKind::Default;
            attr.tbd.retain(|t| t.kind != TbdKind::Value);
        }
        AttrValue::Tbd(spec) => {
            attr.value = None;
            attr.tbd.retain(|t| t.kind != TbdKind::Value);
            attr.tbd.push(lower_tbd(
                spec,
                TbdKind::Value,
                pkg_name,
                &patch.target_def,
                meta,
            ));
        }
        // `set` takes no `default`.
        AttrValue::TbdWithDefault(..) | AttrValue::None => {}
    }
}

fn apply_set_attr(
    pkg: &mut Package,
    patch: &SetAttrPatch,
    meta: &mut ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let pkg_name = pkg.name.clone();
    let Some(attrs) = find_def_attrs_mut(pkg, &patch.target_def) else {
        diags.push(MicroDiagnostic::error(
            "unknown_target",
            format!("{}::{}", pkg_name, patch.target_def),
            format!(
                "cannot `set`: definition `{}` not found in package `{}`",
                patch.target_def, pkg_name
            ),
            "declare the part/requirement first or check the package name",
        ));
        return;
    };
    let Some(attr) = attrs
        .iter_mut()
        .find(|a| a.known_as() == Some(patch.attr_name.as_str()))
    else {
        diags.push(MicroDiagnostic::error(
            "unknown_attribute",
            format!("{}::{}::{}", pkg_name, patch.target_def, patch.attr_name),
            format!(
                "`{}` has no attribute `{}` to set",
                patch.target_def, patch.attr_name
            ),
            "use an existing attribute name or `upsert` the definition with the new attribute",
        ));
        return;
    };
    apply_attr_patch_value(attr, patch, &pkg_name, meta);
    if let Some(unit) = &patch.unit {
        let is_about_unit = |kind| matches!(kind, TbdKind::Unit | TbdKind::CustomUnit);
        attr.tbd.retain(|t| !is_about_unit(t.kind));
        attr.unit = match unit {
            UnitSpec::Symbol(s) => Some(s.clone()),
            UnitSpec::Dimensionless => None,
            UnitSpec::Tbd(spec) => {
                attr.tbd.push(lower_tbd(
                    spec,
                    TbdKind::Unit,
                    &pkg_name,
                    &patch.target_def,
                    meta,
                ));
                None
            }
        };
    }
}

fn apply_remove(
    pkg: &mut Package,
    rem: &RemovePatch,
    meta: &mut ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let target = rem.target_def.as_str();
    let Some(member) = &rem.member else {
        let is_it = |m: &PackageMember| member_name(m) == Some(target);
        let is_logic = |l: &LogicEntry| l.pkg == pkg.name && l.name == target;
        if !pkg.members.iter().any(is_it) && !meta.logic.iter().any(is_logic) {
            diags.push(MicroDiagnostic::error(
                "unknown_target",
                format!("{}::{target}", pkg.name),
                format!("cannot `remove`: `{target}` not found"),
                "check the definition name",
            ));
        }
        pkg.members.retain(|m| !is_it(m));
        meta.forget_member(&pkg.name, target);
        return;
    };
    if !remove_member(pkg, &rem.target_def, member) {
        let path = format!("{}.{member}", rem.target_def);
        diags.push(MicroDiagnostic::error(
            "unknown_target",
            format!("{}::{}", pkg.name, rem.target_def),
            format!("cannot `remove`: `{path}` not found"),
            "check the name; of a requirement or an item, only an attribute can be removed",
        ));
    }
}

/// False if there is no such member.
fn remove_member(pkg: &mut Package, owner: &str, member: &str) -> bool {
    let is_owner = |m: &&mut PackageMember| member_name(m) == Some(owner);
    let mut found = false;
    let mut keep = |name: Option<&str>| {
        let is_it = name == Some(member);
        found |= is_it;
        !is_it
    };
    if let Some(PackageMember::PartDef(p)) = pkg.members.iter_mut().find(is_owner) {
        p.parts.retain(|c| keep(usage_name(c)));
        p.ports.retain(|port| keep(Some(&port.name)));
        p.connections.retain(|c| keep(c.name.as_deref()));
    }
    if let Some(attributes) = find_def_attrs_mut(pkg, owner) {
        attributes.retain(|a| keep(a.known_as()));
    }
    found
}
