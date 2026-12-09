//! Canonical element listing over the IR.
//!
//! Flattens a `sysml_ir::Model` into one [`Element`] per model element, identified by its
//! qualified path (`Pkg::Sub::Owner::member`). Standard-library packages (`SysmlStd*`, library
//! packages) and the TBD / custom-unit metadata packages are not listed. The listing is the
//! basis for `rsysdsl diff` and its recall mode (`crates/sysml-emit/src/model_diff.rs`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sysml_ir::{
    ActionDef, AllocationUsage, AnalysisDef, AnalysisUsage, AttributeDef, AttributeUsage,
    BindingUsage, CalcDef, ConnectionDef, ConnectionUsage, EnumDef, FlowDef, FlowUsage,
    InterfaceDef, ItemDef, MetadataDef, Model, Multiplicity, Package, PackageMember, PartDef,
    PartUsage, PortDef, PortUsage, RequirementDef, RequirementUsage, SatisfyStmt, StateDef,
    VerificationDef, VerifyStmt, ViewUsage, CUSTOM_UNIT_METADATA_PACKAGE, TBD_METADATA_PACKAGE,
};

use crate::emit_cli::is_sysml_std_package;
use crate::roles::base_scale;

/// One model element in canonical form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Element {
    /// Qualified path, unique within the model (`#2`, `#3`, ... suffixes break ties).
    pub path: String,
    /// Snake-case element kind (`part_def`, `attribute`, `connection`, ...).
    pub kind: String,
    pub type_name: Option<String>,
    pub multiplicity: Option<String>,
    /// Whitespace-normalised value (`default_value` for parts).
    pub value: Option<String>,
    pub unit: Option<String>,
    /// `value` scaled to SI base units, when `value` is numeric and `unit` is known.
    pub value_si: Option<f64>,
    /// Whitespace-normalised documentation text.
    pub doc: Option<String>,
    /// The element carries at least one TBD mark.
    pub tbd: bool,
    /// Path of the owning element (`None` for top-level packages).
    pub parent: Option<String>,
}

/// An [`Element`] plus, for relationship elements, the two endpoints as written in the model.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub element: Element,
    pub ends: Option<(String, String)>,
}

/// Canonical element listing, sorted by path.
pub fn list_elements(model: &Model) -> Vec<Element> {
    list_with_ends(model)
        .into_iter()
        .map(|l| l.element)
        .collect()
}

/// Same as [`list_elements`], keeping relationship endpoints.
pub fn list_with_ends(model: &Model) -> Vec<Listed> {
    let mut walker = Walker::default();
    for pkg in &model.packages {
        walker.package(pkg, None);
    }
    walker
        .rows
        .sort_by(|a, b| a.element.path.cmp(&b.element.path));
    walker.rows
}

/// Scale factor from `unit` to SI base units. `None` when the unit is not known here.
/// A missing unit is dimensionless and scales by 1.
pub fn unit_scale(unit: Option<&str>) -> Option<f64> {
    let u = match unit.map(str::trim) {
        None => return Some(1.0),
        Some("") => return Some(1.0),
        Some(u) => u,
    };
    if let Some(s) = base_scale(Some(u)) {
        return Some(s);
    }
    Some(match u {
        "m" | "Hz" | "V" | "A" | "N" | "Pa" => 1.0,
        "km" => 1e3,
        "cm" => 1e-2,
        "mm" => 1e-3,
        "um" | "µm" => 1e-6,
        "kHz" => 1e3,
        "MHz" => 1e6,
        "GHz" => 1e9,
        "mV" => 1e-3,
        "kV" => 1e3,
        "mA" => 1e-3,
        "kN" => 1e3,
        "kPa" => 1e3,
        "MPa" => 1e6,
        "ms" => 1e-3,
        "us" | "µs" => 1e-6,
        "ns" => 1e-9,
        "mW" => 1e-3,
        "MW" => 1e6,
        "Wh" => 3600.0,
        "kWh" => 3.6e6,
        "mg" => 1e-6,
        "t" => 1e3,
        _ => return None,
    })
}

/// `value` (a numeric literal) in SI base units; `None` when not numeric or unit unknown.
pub fn value_si(value: Option<&str>, unit: Option<&str>) -> Option<f64> {
    let v: f64 = value?.trim().parse().ok()?;
    if !v.is_finite() {
        return None;
    }
    Some(v * unit_scale(unit)?)
}

fn normalise(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean(s: Option<&str>) -> Option<String> {
    s.map(normalise).filter(|s| !s.is_empty())
}

fn joined(v: &[String]) -> Option<String> {
    clean(Some(&v.join(",")))
}

fn render_mult(m: &Option<Multiplicity>) -> Option<String> {
    m.as_ref().map(Multiplicity::render)
}

fn is_skipped_package(pkg: &Package) -> bool {
    pkg.is_library
        || is_sysml_std_package(pkg)
        || pkg.name == TBD_METADATA_PACKAGE
        || pkg.name == CUSTOM_UNIT_METADATA_PACKAGE
}

fn attr_name(a: &AttributeUsage) -> String {
    a.name
        .as_deref()
        .map(normalise)
        .filter(|n| !n.is_empty())
        .or_else(|| a.redefines.first().map(|r| normalise(r)))
        .or_else(|| a.short_name.as_deref().map(normalise))
        .or_else(|| a.type_name.as_deref().map(normalise))
        .unwrap_or_else(|| "_".to_string())
}

#[derive(Default)]
struct Draft {
    kind: &'static str,
    name: String,
    type_name: Option<String>,
    multiplicity: Option<String>,
    value: Option<String>,
    unit: Option<String>,
    doc: Option<String>,
    tbd: bool,
    ends: Option<(String, String)>,
}

fn draft(kind: &'static str, name: impl Into<String>) -> Draft {
    Draft {
        kind,
        name: normalise(&name.into()),
        ..Default::default()
    }
}

#[derive(Default)]
struct Walker {
    rows: Vec<Listed>,
    taken: BTreeSet<String>,
}

impl Walker {
    /// Append an element under `parent` and return its final (unique) path.
    fn push(&mut self, parent: Option<&str>, d: Draft) -> String {
        let raw = match parent {
            Some(p) => format!("{p}::{}", d.name),
            None => d.name.clone(),
        };
        let path = self.unique(raw);
        let value_si = value_si(d.value.as_deref(), d.unit.as_deref());
        self.rows.push(Listed {
            element: Element {
                path: path.clone(),
                kind: d.kind.to_string(),
                type_name: d.type_name,
                multiplicity: d.multiplicity,
                value: d.value,
                unit: d.unit,
                value_si,
                doc: d.doc,
                tbd: d.tbd,
                parent: parent.map(str::to_string),
            },
            ends: d.ends,
        });
        path
    }

    fn unique(&mut self, raw: String) -> String {
        if self.taken.insert(raw.clone()) {
            return raw;
        }
        let mut n = 2;
        loop {
            let candidate = format!("{raw}#{n}");
            if self.taken.insert(candidate.clone()) {
                return candidate;
            }
            n += 1;
        }
    }

    fn package(&mut self, pkg: &Package, parent: Option<&str>) {
        if is_skipped_package(pkg) {
            return;
        }
        let mut d = draft("package", &pkg.name);
        d.doc = clean(pkg.doc.as_deref());
        let path = self.push(parent, d);
        for m in &pkg.members {
            self.member(m, Some(&path));
        }
    }

    fn member(&mut self, m: &PackageMember, parent: Option<&str>) {
        match m {
            PackageMember::Package(p) => self.package(p, parent),
            PackageMember::PartDef(p) => self.part_def(p, parent),
            PackageMember::PartUsage(p) => self.part_usage(p, parent),
            PackageMember::PortDef(p) => self.port_def(p, parent),
            PackageMember::InterfaceDef(i) => self.interface_def(i, parent),
            PackageMember::ConnectionDef(c) => self.connection_def(c, parent),
            PackageMember::ItemDef(i) => self.item_def(i, parent),
            PackageMember::EnumDef(e) => self.enum_def(e, parent),
            PackageMember::AttributeDef(a) => self.attribute_def(a, parent),
            PackageMember::ActionDef(a) => self.action_def(a, parent),
            PackageMember::StateDef(s) => self.state_def(s, parent),
            PackageMember::RequirementDef(r) => self.requirement_def(r, parent),
            PackageMember::RequirementUsage(r) => self.requirement_usage(r, parent),
            PackageMember::VerificationDef(v) => self.verification_def(v, parent),
            PackageMember::CalcDef(c) => self.calc_def(c, parent),
            PackageMember::CalcUsage(c) => self.calc_usage(c, parent),
            PackageMember::AnalysisDef(a) => self.analysis_def(a, parent),
            PackageMember::AnalysisUsage(a) => self.analysis_usage(a, parent),
            PackageMember::AttributeUsage(a) => {
                self.attribute(a, parent);
            }
            PackageMember::ViewUsage(v) => self.view(v, parent),
            PackageMember::MetadataDef(m) => self.metadata_def(m, parent),
            PackageMember::Satisfy(s) => self.satisfy(s, parent),
            PackageMember::FlowDef(f) => self.flow_def(f, parent),
            PackageMember::FlowUsage(f) => self.flow(f, parent),
            PackageMember::Allocation(a) => self.allocation(a, parent),
        }
    }

    fn attribute(&mut self, a: &AttributeUsage, parent: Option<&str>) -> String {
        let mut d = draft("attribute", attr_name(a));
        d.type_name = clean(a.type_name.as_deref());
        d.multiplicity = render_mult(&a.multiplicity);
        d.value = clean(a.value.as_deref());
        d.unit = clean(a.unit.as_deref());
        d.doc = clean(a.doc.as_deref());
        d.tbd = !a.tbd.is_empty();
        let path = self.push(parent, d);
        for n in &a.nested_attributes {
            self.attribute(n, Some(&path));
        }
        path
    }

    fn attributes(&mut self, attrs: &[AttributeUsage], path: &str) {
        for a in attrs {
            self.attribute(a, Some(path));
        }
    }

    fn attribute_def(&mut self, a: &AttributeDef, parent: Option<&str>) {
        let mut d = draft("attribute_def", &a.name);
        d.type_name = joined(&a.specializes);
        d.doc = clean(a.doc.as_deref());
        let path = self.push(parent, d);
        self.attributes(&a.attributes, &path);
    }

    fn part_def(&mut self, p: &PartDef, parent: Option<&str>) {
        let mut d = draft("part_def", &p.name);
        d.type_name = joined(&p.specializes);
        d.doc = clean(p.doc.as_deref());
        d.tbd = !p.tbd.is_empty();
        let path = self.push(parent, d);
        let owner = Some(path.as_str());
        self.attributes(&p.attributes, &path);
        for ad in &p.attribute_defs {
            self.attribute_def(ad, owner);
        }
        for e in &p.enum_defs {
            self.enum_def(e, owner);
        }
        for part in &p.parts {
            self.part_usage(part, owner);
        }
        for port in &p.ports {
            self.port_usage(port, owner);
        }
        for c in &p.connections {
            self.connection(c, owner);
        }
        for f in &p.flows {
            self.flow(f, owner);
        }
        for b in &p.bindings {
            self.binding(b, owner);
        }
        for al in &p.allocations {
            self.allocation(al, owner);
        }
        for r in &p.requirements {
            self.requirement_usage(r, owner);
        }
        for s in &p.satisfies {
            self.satisfy(s, owner);
        }
        for v in &p.verifies {
            self.verify(v, owner);
        }
    }

    fn part_usage(&mut self, p: &PartUsage, parent: Option<&str>) {
        let name = p
            .name
            .as_deref()
            .map(normalise)
            .filter(|n| !n.is_empty())
            .or_else(|| p.redefines.first().map(|r| normalise(r)))
            .or_else(|| p.type_names.first().map(|t| normalise(t)))
            .unwrap_or_else(|| "_".to_string());
        let mut d = draft("part", name);
        d.type_name = joined(&p.type_names);
        d.multiplicity = render_mult(&p.multiplicity);
        d.value = clean(p.default_value.as_deref());
        d.doc = clean(p.doc.as_deref());
        d.tbd = !p.tbd.is_empty();
        let path = self.push(parent, d);
        let owner = Some(path.as_str());
        self.attributes(&p.attributes, &path);
        for nested in &p.nested_parts {
            self.part_usage(nested, owner);
        }
        for port in &p.ports {
            self.port_usage(port, owner);
        }
        for c in &p.connections {
            self.connection(c, owner);
        }
        for f in &p.flows {
            self.flow(f, owner);
        }
        for b in &p.bindings {
            self.binding(b, owner);
        }
        for al in &p.allocations {
            self.allocation(al, owner);
        }
        for r in &p.requirements {
            self.requirement_usage(r, owner);
        }
        for s in &p.satisfies {
            self.satisfy(s, owner);
        }
    }

    fn port_usage(&mut self, p: &PortUsage, parent: Option<&str>) {
        let mut d = draft("port", &p.name);
        d.type_name = clean(Some(&p.type_name));
        d.multiplicity = render_mult(&p.multiplicity);
        d.doc = clean(p.doc.as_deref());
        d.tbd = !p.tbd.is_empty();
        let path = self.push(parent, d);
        self.attributes(&p.attributes, &path);
    }

    fn port_def(&mut self, p: &PortDef, parent: Option<&str>) {
        let mut d = draft("port_def", &p.name);
        d.type_name = joined(&p.specializes);
        d.doc = clean(p.doc.as_deref());
        d.tbd = !p.tbd.is_empty();
        let path = self.push(parent, d);
        self.attributes(&p.attributes, &path);
    }

    fn interface_def(&mut self, i: &InterfaceDef, parent: Option<&str>) {
        let mut d = draft("interface_def", &i.name);
        d.type_name = joined(&i.specializes);
        d.doc = clean(i.doc.as_deref());
        d.tbd = !i.tbd.is_empty();
        let path = self.push(parent, d);
        self.attributes(&i.attributes, &path);
    }

    fn connection_def(&mut self, c: &ConnectionDef, parent: Option<&str>) {
        let mut d = draft("connection_def", &c.name);
        d.type_name = joined(&c.specializes);
        d.doc = clean(c.doc.as_deref());
        self.push(parent, d);
    }

    fn item_def(&mut self, i: &ItemDef, parent: Option<&str>) {
        let mut d = draft("item_def", &i.name);
        d.type_name = joined(&i.specializes);
        d.doc = clean(i.doc.as_deref());
        d.tbd = !i.tbd.is_empty();
        let path = self.push(parent, d);
        self.attributes(&i.attributes, &path);
    }

    fn enum_def(&mut self, e: &EnumDef, parent: Option<&str>) {
        let mut d = draft("enum_def", &e.name);
        d.value = clean(Some(&e.variants.join(", ")));
        d.doc = clean(e.doc.as_deref());
        self.push(parent, d);
    }

    fn action_def(&mut self, a: &ActionDef, parent: Option<&str>) {
        let mut d = draft("action_def", &a.name);
        d.type_name = joined(&a.specializes);
        d.doc = clean(a.doc.as_deref());
        self.push(parent, d);
    }

    fn state_def(&mut self, s: &StateDef, parent: Option<&str>) {
        let mut d = draft("state_def", &s.name);
        d.type_name = joined(&s.specializes);
        d.doc = clean(s.doc.as_deref());
        d.tbd = !s.tbd.is_empty();
        self.push(parent, d);
    }

    fn requirement_def(&mut self, r: &RequirementDef, parent: Option<&str>) {
        let mut d = draft("requirement_def", &r.name);
        d.type_name = joined(&r.specializes);
        d.doc = clean(r.doc.as_deref());
        d.tbd = !r.tbd.is_empty();
        let path = self.push(parent, d);
        self.attributes(&r.attributes, &path);
        for n in &r.nested_requirements {
            self.requirement_usage(n, Some(&path));
        }
    }

    fn requirement_usage(&mut self, r: &RequirementUsage, parent: Option<&str>) {
        let mut d = draft("requirement", &r.name);
        d.type_name = clean(r.type_name.as_deref());
        d.multiplicity = render_mult(&r.multiplicity);
        d.doc = clean(r.doc.as_deref());
        let path = self.push(parent, d);
        self.attributes(&r.attributes, &path);
        for n in &r.nested_requirements {
            self.requirement_usage(n, Some(&path));
        }
        for s in &r.satisfies {
            self.satisfy(s, Some(&path));
        }
        for v in &r.verifies {
            self.verify(v, Some(&path));
        }
    }

    fn verification_def(&mut self, v: &VerificationDef, parent: Option<&str>) {
        let mut d = draft("verification_def", &v.name);
        d.doc = clean(v.doc.as_deref());
        let path = self.push(parent, d);
        for vs in &v.verifies {
            self.verify(vs, Some(&path));
        }
    }

    fn calc_def(&mut self, c: &CalcDef, parent: Option<&str>) {
        let mut d = draft("calc_def", &c.name);
        d.doc = clean(c.doc.as_deref());
        self.push(parent, d);
    }

    fn calc_usage(&mut self, c: &CalcDef, parent: Option<&str>) {
        let mut d = draft("calc_usage", &c.name);
        d.doc = clean(c.doc.as_deref());
        self.push(parent, d);
    }

    fn analysis_def(&mut self, a: &AnalysisDef, parent: Option<&str>) {
        let mut d = draft("analysis_def", &a.name);
        d.type_name = joined(&a.specializes);
        d.doc = clean(a.doc.as_deref());
        self.push(parent, d);
    }

    fn analysis_usage(&mut self, a: &AnalysisUsage, parent: Option<&str>) {
        let mut d = draft("analysis", &a.name);
        d.type_name = clean(a.type_name.as_deref());
        d.doc = clean(a.doc.as_deref());
        self.push(parent, d);
    }

    fn metadata_def(&mut self, m: &MetadataDef, parent: Option<&str>) {
        let mut d = draft("metadata_def", &m.name);
        d.doc = clean(m.doc.as_deref());
        let path = self.push(parent, d);
        self.attributes(&m.attributes, &path);
    }

    fn view(&mut self, v: &ViewUsage, parent: Option<&str>) {
        let mut d = draft("view", &v.name);
        d.type_name = clean(v.type_name.as_deref());
        d.doc = clean(v.doc.as_deref());
        self.push(parent, d);
    }

    fn satisfy(&mut self, s: &SatisfyStmt, parent: Option<&str>) {
        let req = normalise(&s.requirement);
        let by = s.by.as_deref().map(normalise).unwrap_or_default();
        let name = if by.is_empty() {
            format!("satisfy({req})")
        } else {
            format!("satisfy({req} by {by})")
        };
        let mut d = draft("satisfy", name);
        d.ends = Some((req, by));
        self.push(parent, d);
    }

    fn verify(&mut self, v: &VerifyStmt, parent: Option<&str>) {
        let req = normalise(&v.requirement);
        let by = v.by.as_deref().map(normalise).unwrap_or_default();
        let name = if by.is_empty() {
            format!("verify({req})")
        } else {
            format!("verify({req} by {by})")
        };
        let mut d = draft("verify", name);
        d.ends = Some((req, by));
        self.push(parent, d);
    }

    fn flow_def(&mut self, f: &FlowDef, parent: Option<&str>) {
        let mut d = draft("flow_def", &f.name);
        d.type_name = joined(&f.specializes);
        d.doc = clean(f.doc.as_deref());
        let path = self.push(parent, d);
        self.attributes(&f.attributes, &path);
    }

    fn flow(&mut self, f: &FlowUsage, parent: Option<&str>) {
        let from = f.from.as_deref().map(normalise).unwrap_or_default();
        let to = f.to.as_deref().map(normalise).unwrap_or_default();
        let name = match f.name.as_deref().map(normalise).filter(|n| !n.is_empty()) {
            Some(n) => n,
            None => format!("flow({from}->{to})"),
        };
        let mut d = draft("flow", name);
        d.type_name = clean(f.type_name.as_deref()).or_else(|| clean(f.item_type.as_deref()));
        d.multiplicity = render_mult(&f.multiplicity);
        d.doc = clean(f.doc.as_deref());
        d.ends = Some((from, to));
        let path = self.push(parent, d);
        self.attributes(&f.attributes, &path);
    }

    fn binding(&mut self, b: &BindingUsage, parent: Option<&str>) {
        let lhs = normalise(&b.lhs);
        let rhs = normalise(&b.rhs);
        let name = match b.name.as_deref().map(normalise).filter(|n| !n.is_empty()) {
            Some(n) => n,
            None => format!("bind({lhs}={rhs})"),
        };
        let mut d = draft("binding", name);
        d.ends = Some((lhs, rhs));
        self.push(parent, d);
    }

    fn connection(&mut self, c: &ConnectionUsage, parent: Option<&str>) {
        let from = c.from.as_deref().map(normalise).unwrap_or_default();
        let to = c.to.as_deref().map(normalise).unwrap_or_default();
        let name = match c.name.as_deref().map(normalise).filter(|n| !n.is_empty()) {
            Some(n) => n,
            None => format!("connect({from}->{to})"),
        };
        let mut d = draft("connection", name);
        d.type_name = clean(c.type_name.as_deref());
        d.multiplicity = render_mult(&c.multiplicity);
        d.doc = clean(c.doc.as_deref());
        d.tbd = !c.tbd.is_empty();
        d.ends = Some((from, to));
        let path = self.push(parent, d);
        self.attributes(&c.attributes, &path);
    }

    fn allocation(&mut self, a: &AllocationUsage, parent: Option<&str>) {
        let from = normalise(&a.from);
        let to = normalise(&a.to);
        let name = match a.name.as_deref().map(normalise).filter(|n| !n.is_empty()) {
            Some(n) => n,
            None => format!("allocate({from}->{to})"),
        };
        let mut d = draft("allocation", name);
        d.doc = clean(a.doc.as_deref());
        d.ends = Some((from, to));
        self.push(parent, d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attr(name: &str, value: &str, unit: &str) -> AttributeUsage {
        AttributeUsage {
            name: Some(name.to_string()),
            value: Some(value.to_string()),
            unit: Some(unit.to_string()),
            ..Default::default()
        }
    }

    fn model_with(members: Vec<PackageMember>) -> Model {
        Model::new(vec![Package {
            name: "Pkg".to_string(),
            members,
            ..Default::default()
        }])
    }

    #[test]
    fn paths_are_qualified_and_sorted() {
        let model = model_with(vec![
            PackageMember::PartDef(PartDef {
                name: "Zeta".into(),
                attributes: vec![attr("mass", "5", "kg")],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Alpha".into(),
                ..Default::default()
            }),
        ]);
        let els = list_elements(&model);
        let paths: Vec<&str> = els.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["Pkg", "Pkg::Alpha", "Pkg::Zeta", "Pkg::Zeta::mass"]
        );
        assert_eq!(els[3].parent.as_deref(), Some("Pkg::Zeta"));
        assert_eq!(els[3].value_si, Some(5.0));
    }

    #[test]
    fn library_and_std_packages_are_skipped() {
        let model = Model::new(vec![
            Package {
                name: "SysmlStdFlows".into(),
                is_library: true,
                ..Default::default()
            },
            Package {
                name: "TbdMetadata".into(),
                ..Default::default()
            },
            Package {
                name: "CustomUnitMetadata".into(),
                ..Default::default()
            },
            Package {
                name: "User".into(),
                ..Default::default()
            },
        ]);
        let paths: Vec<String> = list_elements(&model).into_iter().map(|e| e.path).collect();
        assert_eq!(paths, vec!["User".to_string()]);
    }

    #[test]
    fn anonymous_redefines_and_relationships_get_synthetic_names() {
        let model = model_with(vec![PackageMember::PartDef(PartDef {
            name: "Bus".into(),
            attributes: vec![AttributeUsage {
                redefines: vec!["mass".into()],
                value: Some("2".into()),
                unit: Some("kg".into()),
                ..Default::default()
            }],
            connections: vec![ConnectionUsage {
                from: Some("a.p".into()),
                to: Some("b.q".into()),
                ..Default::default()
            }],
            ..Default::default()
        })]);
        let paths: Vec<String> = list_elements(&model).into_iter().map(|e| e.path).collect();
        assert!(paths.contains(&"Pkg::Bus::mass".to_string()));
        assert!(paths.contains(&"Pkg::Bus::connect(a.p->b.q)".to_string()));
    }

    #[test]
    fn duplicate_paths_get_hash_suffixes_in_walk_order() {
        let model = model_with(vec![
            PackageMember::PartUsage(PartUsage {
                name: Some("p".into()),
                ..Default::default()
            }),
            PackageMember::PartUsage(PartUsage {
                name: Some("p".into()),
                ..Default::default()
            }),
            PackageMember::PartUsage(PartUsage {
                name: Some("p".into()),
                ..Default::default()
            }),
        ]);
        let paths: Vec<String> = list_elements(&model).into_iter().map(|e| e.path).collect();
        assert_eq!(paths, vec!["Pkg", "Pkg::p", "Pkg::p#2", "Pkg::p#3"]);
    }

    #[test]
    fn unit_scaling_and_unknown_units() {
        assert_eq!(value_si(Some("1"), Some("kg")), Some(1.0));
        assert_eq!(value_si(Some("1000"), Some("g")), Some(1.0));
        assert_eq!(value_si(Some("2"), Some("km")), Some(2000.0));
        assert_eq!(value_si(Some("1"), Some("furlong")), None);
        assert_eq!(value_si(Some("abc"), Some("kg")), None);
        assert_eq!(value_si(Some("7"), None), Some(7.0));
        assert_eq!(value_si(Some("inf"), None), None);
    }

    #[test]
    fn tbd_and_doc_are_captured() {
        let model = model_with(vec![PackageMember::PartDef(PartDef {
            name: "X".into(),
            doc: Some("  a \n  b ".into()),
            tbd: vec![sysml_ir::TbdMark::new(sysml_ir::TbdKind::Value, "later")],
            ..Default::default()
        })]);
        let els = list_elements(&model);
        let x = els.iter().find(|e| e.path == "Pkg::X").unwrap();
        assert!(x.tbd);
        assert_eq!(x.doc.as_deref(), Some("a b"));
    }

    #[test]
    fn multiplicity_renders_in_listing() {
        let model = model_with(vec![PackageMember::PartUsage(PartUsage {
            name: Some("wheel".into()),
            type_names: vec!["Wheel".into()],
            multiplicity: Some(Multiplicity::new(Some("1"), "*")),
            ..Default::default()
        })]);
        let els = list_elements(&model);
        let w = els.iter().find(|e| e.path == "Pkg::wheel").unwrap();
        assert_eq!(w.kind, "part");
        assert_eq!(w.type_name.as_deref(), Some("Wheel"));
        assert_eq!(w.multiplicity.as_deref(), Some("[1..*]"));
    }
}
