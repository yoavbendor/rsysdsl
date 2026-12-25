//! ISO 26262 metadata of parts and requirements as the attributes of the Rust DSL.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::{
    AsilDecompositionMeta, FmeaEntry, Model, Package, PackageMember, PartDef, SafetyGoalMeta,
};

use crate::types::{join, Types};

/// What an annotation of one definition needs to know of the others.
pub(crate) struct Safety<'a> {
    types: &'a Types,
    /// Requirement id (or name, without one) -> [`Types::key`] of the definition.
    requirements: BTreeMap<&'a str, String>,
    /// Pairs of keys that a decomposition declares independent, both ways.
    independent: BTreeMap<&'a str, BTreeSet<&'a str>>,
    keys: BTreeMap<*const PartDef, String>,
}

impl<'a> Safety<'a> {
    pub fn new(model: &'a Model, types: &'a Types) -> Self {
        let mut all = Self {
            types,
            requirements: BTreeMap::new(),
            independent: BTreeMap::new(),
            keys: BTreeMap::new(),
        };
        model.packages.iter().for_each(|p| all.add(p, ""));
        all
    }

    fn add(&mut self, pkg: &'a Package, scope: &str) {
        let scope = join(scope, &pkg.name);
        for m in &pkg.members {
            match m {
                PackageMember::RequirementDef(r) => {
                    let id = r.short_name.as_deref().unwrap_or(&r.name);
                    let key = self.types.own_key(&scope, &r.name);
                    self.requirements.insert(id, key);
                }
                PackageMember::PartDef(p) => {
                    self.keys.insert(p, self.types.own_key(&scope, &p.name));
                    for d in &p.asil_decompositions {
                        let [left, right] =
                            [&d.left_part, &d.right_part].map(|p| self.types.key(p));
                        self.independent.entry(left).or_default().insert(right);
                        self.independent.entry(right).or_default().insert(left);
                    }
                }
                PackageMember::Package(sub) => self.add(sub, &scope),
                _ => {}
            }
        }
    }

    /// The attributes of a part, and what has none.
    pub fn part(&self, p: &PartDef) -> (Vec<String>, Vec<&'static str>) {
        let key = self.keys.get(&std::ptr::from_ref(p));
        let independent = key.and_then(|k| self.independent.get(k.as_str()));
        let mut lines: Vec<String> = (independent.into_iter().flatten())
            .map(|other| format!("#[sysml::independent({})]", self.types.rust(other)))
            .collect();
        let mut gaps = Vec::new();
        for line in p.fmea.iter().map(fmea) {
            line.map_or_else(|why| gaps.push(why), |l| lines.push(l));
        }
        for line in p.asil_decompositions.iter().map(|d| self.decomposition(d)) {
            line.map_or_else(|why| gaps.push(why), |l| lines.push(l));
        }
        (lines, gaps)
    }

    fn decomposition(&self, d: &AsilDecompositionMeta) -> Result<String, &'static str> {
        let goal = self.requirements.get(d.goal.as_str());
        let goal = goal.ok_or("the safety goal is not in the model")?;
        Ok(format!(
            "#[sysml::asil_decompose(goal = {}, left = {}, left_asil = {}, right = {}, right_asil = {})]",
            self.types.rust(goal),
            self.types.rust(&d.left_part),
            asil(&d.left_asil)?,
            self.types.rust(&d.right_part),
            asil(&d.right_asil)?,
        ))
    }
}

/// The type of an ASIL label.
fn asil(label: &str) -> Result<&'static str, &'static str> {
    Ok(match label {
        "QM" => "Qm",
        "ASIL_A" => "AsilA",
        "ASIL_B" => "AsilB",
        "ASIL_C" => "AsilC",
        "ASIL_D" => "AsilD",
        _ => return Err("not an ASIL"),
    })
}

fn fmea(f: &FmeaEntry) -> Result<String, &'static str> {
    let ratings = [f.severity, f.occurrence, f.detection];
    if ratings.iter().any(|r| !(1..=10).contains(r)) {
        return Err("a rating outside 1..=10");
    }
    let level = f
        .asil
        .iter()
        .map(|a| format!(", asil = {a:?}"))
        .collect::<String>();
    Ok(format!(
        "#[sysml::fmea(failure_mode = {:?}, effect = {:?}, severity = {}, occurrence = {}, detection = {}{level})]",
        f.failure_mode, f.effect, f.severity, f.occurrence, f.detection,
    ))
}

/// `#[sysml::safety_goal(..)]`
pub(crate) fn goal(g: &SafetyGoalMeta) -> Result<String, &'static str> {
    let ftti = g
        .ftti_ms
        .map(|ms| format!(", ftti_ms = {ms}"))
        .unwrap_or_default();
    let level = asil(&g.asil)?;
    Ok(format!(
        "#[sysml::safety_goal(asil = {level}, safe_state = {:?}{ftti})]",
        g.safe_state
    ))
}

/// Writes the package of the definitions.
pub(crate) const METADATA_PACKAGE_FN: &str = "iso26262_metadata_package";

/// The package that `sysml_ir::iso26262_metadata_package()` writes.
pub(crate) fn is_metadata_package(pkg: &Package) -> bool {
    fn names(p: &Package) -> Vec<Option<&str>> {
        let members = p.members.iter();
        members
            .map(|m| match m {
                PackageMember::MetadataDef(d) => Some(d.name.as_str()),
                _ => None,
            })
            .collect()
    }
    let standard = sysml_ir::iso26262_metadata_package();
    pkg.name == standard.name && names(pkg) == names(&standard)
}
