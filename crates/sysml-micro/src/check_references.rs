//! Names of nothing: every name that a part, port, state or import uses has to be declared. The audit of
//! the SysML text finds them too, but slower, not in the playground, and in words of SysML.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::names::{closest, last};
use sysml_ir::scope::out_of_sight;
use sysml_ir::{
    ActionNode, InterfaceDef, Model, Package, PackageMember, PartDef, RequirementDef, SatisfyStmt,
    StateDef,
};

use crate::check_types::{is_users, SymIndex};
use crate::diag::MicroDiagnostic;

/// The packages of the official library of SysML.
const LIBRARY: &str = "Actions Allocations AnalysisCases AnalysisTooling Attributes Base \
    BaseFunctions BooleanFunctions Calculations Cases CausationConnections CauseAndEffect Clocks \
    CollectionFunctions Collections ComplexFunctions Connections Constraints ControlFunctions \
    ControlPerformances DataFunctions DerivationConnections FeatureReferencingPerformances Flows \
    ISQ ISQAcoustics ISQAtomicNuclear ISQBase ISQCharacteristicNumbers ISQChemistryMolecular \
    ISQCondensedMatter ISQElectromagnetism ISQInformation ISQLight ISQMechanics ISQSpaceTime \
    ISQThermodynamics ImageMetadata IntegerFunctions Interfaces Items KerML Links \
    MeasurementRefCalculations MeasurementReferences Metadata Metaobjects ModelingMetadata \
    NaturalFunctions NumericalFunctions Objects Observation OccurrenceFunctions Occurrences \
    ParametersOfInterestMetadata Parts Performances Ports Quantities QuantityCalculations \
    RationalFunctions RealFunctions RequirementDerivation Requirements RiskMetadata SI SIPrefixes \
    SampledFunctions ScalarFunctions ScalarValues SequenceFunctions ShapeItems SpatialFrames \
    SpatialItems StandardViewDefinitions StatePerformances StateSpaceRepresentation States \
    StringFunctions SysML TensorCalculations Time TradeStudies TransitionPerformances Transfers \
    TrigFunctions Triggers USCustomaryUnits UseCases VectorCalculations VectorFunctions \
    VectorValues VerificationCases Views";

/// The definitions of a model by name, each with the word it is declared with.
struct Known<'a> {
    words: BTreeMap<&'a str, &'static str>,
    packages: BTreeSet<&'a str>,
}

pub(crate) fn check_references(
    idx: &SymIndex<'_>,
    model: &Model,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let mut known = Known {
        words: BTreeMap::new(),
        packages: BTreeSet::new(),
    };
    model.packages.iter().for_each(|p| known.add(p));
    let mut check = Check { idx, known, diags };
    for unseen in out_of_sight(model) {
        let (name, package) = (unseen.name, unseen.package);
        if check.known.words.get(last(&name)) == Some(&"req") {
            continue; // `satisfy` is written with the full name of the requirement.
        }
        let problem = format!("`{name}` is declared in `{package}`, which is not imported here");
        check.refuse(&unseen.scope, problem, format!("add `import {package}::*`"));
    }
    for p in model.packages.iter().filter(|p| is_users(p)) {
        check.package(p, &p.name);
    }
}

impl<'a> Known<'a> {
    fn add(&mut self, package: &'a Package) {
        self.packages.insert(&package.name);
        for m in &package.members {
            match m {
                PackageMember::Package(p) => self.add(p),
                _ => self.words.extend(word_of(m)),
            }
        }
    }
}

fn word_of(m: &PackageMember) -> Option<(&str, &'static str)> {
    Some(match m {
        PackageMember::PartDef(d) => (&d.name, "part"),
        PackageMember::PortDef(d) => (&d.name, "port"),
        PackageMember::ItemDef(d) => (&d.name, "item"),
        PackageMember::InterfaceDef(d) => (&d.name, "interface"),
        PackageMember::ActionDef(d) => (&d.name, "action"),
        PackageMember::StateDef(d) => (&d.name, "state"),
        PackageMember::RequirementDef(d) => (&d.name, "req"),
        PackageMember::ConcernDef(d) => (&d.name, "concern"),
        PackageMember::EnumDef(d) => (&d.name, "enum"),
        PackageMember::AttributeDef(d) => (&d.name, "attr def"),
        _ => return None,
    })
}

struct Check<'a, 'd> {
    idx: &'a SymIndex<'a>,
    known: Known<'a>,
    diags: &'d mut Vec<MicroDiagnostic>,
}

impl Check<'_, '_> {
    /// Refuses `name` in `element` unless it is declared with one of `words`; the first is the usual one.
    fn declared(&mut self, element: &str, how: &str, name: &str, words: &[&'static str]) {
        let word = self.known.words.get(last(name)).copied();
        if word.is_some_and(|w| words.contains(&w)) {
            return;
        }
        let wanted = words[0];
        let problem = match word {
            Some(word) => format!("{how} `{name}`, which is declared as `{word}`, not `{wanted}`"),
            None => format!("{how} `{name}`, but no `{wanted}` has that name"),
        };
        let fitting = self.known.words.iter().filter(|(_, w)| words.contains(w));
        let fix = match closest(last(name), fitting.map(|(name, _)| *name)) {
            Some(meant) => format!("did you mean `{meant}`?"),
            None => format!("declare `{wanted} {name}`, or correct the name"),
        };
        self.refuse(element, problem, fix);
    }

    fn refuse(&mut self, element: &str, problem: String, fix: String) {
        self.diags.push(MicroDiagnostic::error(
            "unknown_name",
            element,
            problem,
            fix,
        ));
    }

    fn package(&mut self, p: &Package, path: &str) {
        for import in &p.imports {
            self.import(path, &import.target);
        }
        for m in &p.members {
            let element = |name: &str| format!("{path}::{name}");
            match m {
                PackageMember::Package(p) => self.package(p, &element(&p.name)),
                PackageMember::PartDef(d) => self.part(&element(&d.name), d),
                PackageMember::StateDef(d) => self.state(&element(&d.name), d),
                PackageMember::InterfaceDef(d) => self.interface(&element(&d.name), d),
                PackageMember::PortDef(d) => {
                    for item in &d.items {
                        self.carried(&element(&d.name), &item.name, &item.type_name);
                    }
                }
                PackageMember::RequirementDef(d) | PackageMember::ConcernDef(d) => {
                    self.requirement(&element(&d.name), d);
                }
                PackageMember::ItemDef(d) => {
                    for base in &d.specializes {
                        self.declared(&element(&d.name), "it specializes", base, &["item", "part"]);
                    }
                }
                _ => {}
            }
        }
    }

    fn import(&mut self, element: &str, target: &str) {
        let own = &self.known.packages;
        let root = target.split("::").next().unwrap_or(target);
        if own.contains(last(target)) || LIBRARY.split_whitespace().any(|p| p == root) {
            return;
        }
        let fix = match closest(target, own.iter().copied()) {
            _ if own.contains(root) => format!("import the whole package: `import {root}::*`"),
            Some(meant) => format!("did you mean `import {meant}::*`?"),
            None => "declare the package in this file, or remove the import".into(),
        };
        let problem = format!("it imports `{target}`, but no package has that name");
        self.refuse(element, problem, fix);
    }

    fn requirement(&mut self, element: &str, d: &RequirementDef) {
        if let Some(subject) = &d.subject {
            let words = ["part", "item", "action", "state", "port", "interface"];
            self.declared(element, "it is about", &subject.type_name, &words);
        }
        for (word, s) in d.involved.all() {
            let how = format!("its {word} is");
            let words: &[_] = match word {
                "concern" => &["concern"],
                _ => &["part", "item"],
            };
            self.declared(element, &how, &s.type_name, words);
        }
        for parent in d.refinements.iter().map(|r| &r.supplier) {
            self.declared(element, "it refines", parent, &["req"]);
        }
        let others = self.idx.user_reqs.iter().map(|(_, r)| *r);
        let known: BTreeMap<&str, &RequirementDef> = others.map(|r| (last(&r.name), r)).collect();
        let (mut next, mut seen) = (vec![d], BTreeSet::new());
        while let Some(r) = next.pop() {
            let parents = r.refinements.iter();
            let parents = parents.filter_map(|p| known.get(last(&p.supplier)));
            next.extend(parents.filter(|p| seen.insert(&p.name)));
        }
        if seen.contains(&d.name) {
            let first = |name: &&&String| **name < &d.name;
            if seen.iter().find(first).is_none() {
                self.diags.push(MicroDiagnostic::error(
                    "refines_loop",
                    element,
                    format!("`{}` comes from itself, through what it refines", d.name),
                    "remove one `refines`: the one from the higher to the lower level",
                ));
            }
        }
    }

    /// What flows through a port: an item, or a value of a library type.
    fn carried(&mut self, element: &str, name: &str, type_name: &str) {
        let is_value = last(type_name).ends_with("Value")
            || ["Real", "Integer", "Natural", "Boolean", "String"].contains(&last(type_name));
        if !is_value {
            let how = format!("`{name}` carries");
            let words = ["item", "part", "attr def", "enum"];
            self.declared(element, &how, type_name, &words);
        }
    }

    fn interface(&mut self, element: &str, d: &InterfaceDef) {
        for base in &d.specializes {
            self.declared(element, "it specializes", base, &["interface"]);
        }
        if d.ends.len() == 1 {
            let problem = format!("`{}` has one end, and a connection has two", d.name);
            self.refuse(
                element,
                problem,
                "declare the second one: `end sink : ~Port`".into(),
            );
        }
        for end in &d.ends {
            let how = format!("the end `{}` is a", end.name);
            self.declared(element, &how, &end.type_name, &["port"]);
        }
    }

    fn state(&mut self, element: &str, d: &StateDef) {
        if let Some(subject) = &d.subject_type {
            self.declared(element, "it is a state of", subject, &["part"]);
        }
        for event in d.transitions.iter().filter_map(|t| t.trigger.as_ref()) {
            self.declared(
                element,
                "it waits for",
                event,
                &["item", "attr def", "enum"],
            );
        }
    }

    fn part(&mut self, element: &str, d: &PartDef) {
        for state in d.exhibit_states.iter().filter_map(|s| s.type_name.as_ref()) {
            self.declared(element, "it exhibits", state, &["state"]);
        }
        for action in d.performs.iter().filter_map(|p| p.action_type.as_ref()) {
            self.declared(element, "it performs", action, &["action"]);
        }
        let excluded =
            d.pl.iter()
                .flat_map(|pl| pl.requires.iter().chain(&pl.excludes));
        for feature in excluded {
            self.declared(element, "it names the feature", feature, &["part"]);
        }
        for denied in &d.not_satisfied {
            let req = &denied.requirement;
            self.declared(element, "it does not satisfy", req, &["req"]);
            let is_said = |s: &SatisfyStmt| s.requirement == *req && s.by == denied.by;
            if d.satisfies.iter().any(is_said) {
                self.diags.push(MicroDiagnostic::error(
                    "satisfied_and_not",
                    element,
                    format!("it says both `satisfy {req}` and `not satisfy {req}`"),
                    "remove the one that is not true",
                ));
            }
        }
        for satisfy in d.satisfies.iter().chain(&d.not_satisfied) {
            if let Some(by) = &satisfy.by {
                self.feature(element, d, by);
                self.whose_values(element, d, satisfy, by);
            }
        }
        for a in &d.allocations {
            self.step(element, d, &a.from);
            self.part_of(element, d, &a.to);
        }
    }

    /// What one part satisfies is not shown by a value of another.
    fn whose_values(&mut self, element: &str, d: &PartDef, satisfy: &SatisfyStmt, by: &str) {
        let first = |path: &str| path.split('.').next().unwrap_or_default().to_string();
        for binding in &satisfy.bindings {
            let Some(value) = &binding.value else {
                continue;
            };
            let whose = first(value.as_str());
            let Some(kind) = self.idx.child_part_type(&d.name, &whose) else {
                continue;
            };
            if whose != first(by) && !self.idx.specializes_or_eq(kind, last(by)) {
                let (req, name) = (&satisfy.requirement, &binding.attribute);
                self.diags.push(MicroDiagnostic::warning(
                    "value_of_another",
                    element,
                    format!("`{by}` satisfies `{req}`, but `{name}` is a value of `{whose}`"),
                    format!("write `by {whose}`, or bind a value of `{by}`"),
                ));
            }
        }
    }

    /// `path` is a part in `d`, or a definition.
    fn feature(&mut self, element: &str, d: &PartDef, path: &str) {
        let word = self.known.words.get(last(path));
        if !word.is_some_and(|w| ["part", "action", "item"].contains(w)) {
            self.part_of(element, d, path);
        }
    }

    /// `path` is a part in `d`, or a port of one.
    fn part_of(&mut self, element: &str, d: &PartDef, path: &str) {
        if self.is_feature(d, path) {
            return;
        }
        let lineage = self.idx.lineage(&d.name);
        let parts = lineage.iter().flat_map(|d| &d.parts);
        let names = parts.filter_map(|p| p.name.as_deref());
        let fix = match closest(path, names) {
            Some(meant) => format!("did you mean `{meant}`?"),
            None => format!(
                "declare `part {path} : ...` in `{}`, or correct the name",
                d.name
            ),
        };
        let problem = format!("`{}` has no part `{path}`", d.name);
        self.refuse(element, problem, fix);
    }

    fn is_feature(&self, d: &PartDef, path: &str) -> bool {
        let mut owner = d.name.as_str();
        for name in path.split('.') {
            match self.idx.child_part_type(owner, name) {
                Some(next) => owner = next,
                // The last one can be a port of the part.
                None => {
                    return path.ends_with(name) && self.idx.port_usage_info(owner, name).is_some()
                }
            }
        }
        true
    }

    /// What is allocated: `Action.step`, an action, or a part.
    fn step(&mut self, element: &str, d: &PartDef, path: &str) {
        let (action, step) = path.split_once('.').unwrap_or((path, ""));
        let user_actions = self.idx.user_actions.iter().map(|(_, a)| a);
        let Some(action) = user_actions.into_iter().find(|a| a.name == last(action)) else {
            return self.feature(element, d, path);
        };
        let steps = action.body.iter().filter_map(|s| match &s.node {
            ActionNode::Perform(step) => Some(step.name.as_str()),
            _ => None,
        });
        let steps: Vec<_> = steps.collect();
        if step.is_empty() || steps.contains(&step) {
            return;
        }
        let fix = match closest(step, steps) {
            Some(meant) => format!("did you mean `{meant}`?"),
            None => format!("declare `step {step}` in `{}`", action.name),
        };
        let problem = format!("the action `{}` has no step `{step}`", action.name);
        self.refuse(element, problem, fix);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    fn names_in(dir: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).expect("the library") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                names_in(&path, out);
            } else if path
                .extension()
                .is_some_and(|e| e == "sysml" || e == "kerml")
            {
                out.extend(path.file_stem().map(|s| s.to_string_lossy().into_owned()));
            }
        }
    }

    #[test]
    fn every_package_of_the_library_can_be_imported() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut there = BTreeSet::new();
        names_in(
            &root.join("../../third_party/omg/sysml.library"),
            &mut there,
        );
        let listed: BTreeSet<_> = super::LIBRARY
            .split_whitespace()
            .map(String::from)
            .collect();
        assert_eq!(listed, there);
    }
}
