//! Requirement change-impact ("blast radius") analysis (`rsysdsl blast-radius --req <ID>`).
//!
//! Traverses direct traceability links (satisfy, design/budget bindings, upstream/downstream
//! refinements, verification cases, allocated `perform action`s) and 1-hop architectural,
//! allocation, state-machine, ISO 26262 safety, and product-line impacts across a `sysml_ir::Model`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_ir::names::{last, last_bare, written};
use sysml_ir::{
    AllocationUsage, BudgetRole, Model, Package, PackageMember, PartDef, PartUsage, PerformAction,
    PlRole, RequirementDef, RequirementUsage, SatisfyStmt, StateDef, VerificationDef, VerifyStmt,
};

use crate::logic_lines::{extract_logic_lines, extract_logic_symbols};
use crate::roles::{AttrValue, RoleIndex};
use sysml_ir::products::PlIndex;

mod index;
mod reach;
mod search;
use index::*;
use reach::Reach;
use search::search;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BoundTarget {
    pub part: String,
    pub req_attr: String,
    pub design_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BudgetBinding {
    pub part: String,
    pub req_attr: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ConnectedNeighbor {
    pub via_assembly: String,
    pub connection: String,
    pub from_part: String,
    pub to_part: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlastRadiusReport {
    pub model: String,
    pub query: String,
    pub found: bool,
    /// Populated when `query` matched 2+ requirements across packages (`found` is `false`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambiguous_matches: Vec<String>,
    pub req_id: Option<String>,
    pub req_name: Option<String>,
    pub package: Option<String>,
    /// `true` when at least one `bind(...)` design binding or `verify` link connects this
    /// requirement to the design or test suite; `false` indicates a "paper satisfy" / 0 design blast radius.
    pub design_coupled: bool,
    pub total_impacted_elements: usize,
    // Direct
    pub satisfied_by: Vec<String>,
    pub bound_attributes: Vec<BoundTarget>,
    pub budget_bindings: Vec<BudgetBinding>,
    /// Sub-parts/attributes under bound `budget(role)` assemblies that contribute to that role.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub budget_contributors: Vec<String>,
    pub refines_upstream: Vec<String>,
    pub refined_by_downstream: Vec<String>,
    pub verified_by: Vec<String>,
    pub allocated_actions: Vec<String>,
    // 1-hop architectural & safety impact
    pub connected_neighbors: Vec<ConnectedNeighbor>,
    pub allocated_peers: Vec<String>,
    pub affected_states: Vec<String>,
    pub affected_safety: Vec<String>,
    pub affected_products: Vec<String>,
    /// `Logic: ...` statements declared via `#[sysml::require_logic("...")]` on this requirement
    /// (and its transitive downstream refinements).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logic_statements: Vec<String>,
    /// Other requirements sharing at least one `#[sysml::require_logic]` predicate or constant term.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logically_coupled_requirements: Vec<String>,
    pub notes: Vec<String>,
}

/// Compute deterministic requirement change-impact ("blast radius") analysis across `model`.
pub fn compute_blast_radius(
    model_name: impl Into<String>,
    model: &Model,
    req_query: &str,
) -> BlastRadiusReport {
    sysml_ir::scope::analyze(model, |model| blast_radius(model_name, model, req_query))
}

fn blast_radius(
    model_name: impl Into<String>,
    model: &Model,
    req_query: &str,
) -> BlastRadiusReport {
    let idx = index_model(model);
    let report = BlastRadiusReport {
        model: model_name.into(),
        query: req_query.to_string(),
        ..Default::default()
    };
    match find_target_reqs(&idx, req_query)[..] {
        [] => {
            let note = format!(
                "Requirement `{req_query}` was not found in non-library packages of `{}`.",
                report.model
            );
            BlastRadiusReport {
                notes: vec![note],
                ..report
            }
        }
        [target] => impact(model, &idx, target, report),
        ref several => {
            let matches = several.iter().map(|i| idx.reqs[*i].key());
            ambiguous(listed(matches.collect()), report)
        }
    }
}

/// `Package::Name` of each requirement of `model` that a user can mean by `query`.
pub(crate) fn requirements_called(model: &Model, query: &str) -> Vec<String> {
    let idx = index_model(model);
    let found = find_target_reqs(&idx, query);
    found.into_iter().map(|i| idx.reqs[i].key()).collect()
}

/// The requirements of `model` that refine, specialize or are derived from another, each with that
/// one: `Package::Name` of both.
pub(crate) fn direct_refinements(model: &Model) -> BTreeSet<(String, String)> {
    let idx = index_model(model);
    let key = |i: usize| idx.reqs[i].key();
    let of = |(i, by): (usize, &BTreeSet<usize>)| {
        let pairs = by.iter().map(|b| (key(*b), key(i)));
        pairs.collect::<Vec<_>>()
    };
    idx.refined_by.iter().enumerate().flat_map(of).collect()
}

/// What the gates of the audit ask about a requirement.
#[derive(Clone, Copy, Default)]
pub(crate) struct Coupling {
    /// Something says that it satisfies it.
    pub is_satisfied: bool,
    /// Something says `not satisfy`.
    pub is_denied: bool,
    /// As [`BlastRadiusReport::design_coupled`].
    pub is_coupled: bool,
    pub is_refined: bool,
}

/// By `Package::Name`: the [`Coupling`] of every requirement of `model`, whose names are unique.
pub(crate) fn couplings(model: &Model) -> BTreeMap<String, Coupling> {
    let idx = index_model(model);
    let hits = search(&idx, |_| true, &part_types(&idx));
    let denied = idx.denied();
    let of = |(i, req): (usize, &Requirement<'_>)| {
        let targets = with_refinements(&idx, i);
        let coupling = Coupling {
            is_satisfied: hits.satisfied.contains(&i),
            is_denied: denied.contains(&i),
            is_coupled: targets.iter().any(|t| hits.coupled.contains(t)),
            is_refined: targets.len() > 1,
        };
        (req.key(), coupling)
    };
    idx.reqs.iter().enumerate().map(of).collect()
}

fn ambiguous(names: Vec<String>, report: BlastRadiusReport) -> BlastRadiusReport {
    let note = format!(
        "ambiguous requirement query `{}` matched {} requirements ({}); disambiguate with `<Package>::<Name>` or a unique requirement ID",
        report.query,
        names.len(),
        names.join(", ")
    );
    BlastRadiusReport {
        ambiguous_matches: names,
        notes: vec![note],
        ..report
    }
}

fn listed<T>(set: BTreeSet<T>) -> Vec<T> {
    set.into_iter().collect()
}

/// Everything that a change of `target` reaches.
fn impact(
    model: &Model,
    idx: &IndexedModel<'_>,
    target: usize,
    report: BlastRadiusReport,
) -> BlastRadiusReport {
    let part_types = part_types(idx);
    let targets = with_refinements(idx, target);
    let hits = search(idx, |i| targets.contains(&i), &part_types);
    let reach = Reach::new(idx, &hits.part_defs, &part_types);
    let (logic_statements, logically_coupled) = logic(idx, &targets);
    let refinements = targets[1..].iter().map(|t| idx.reqs[*t].def.name.clone());
    let number = target;
    let target = &idx.reqs[target];
    let id = target.def.short_name.as_ref().unwrap_or(&target.def.name);
    let mut report = BlastRadiusReport {
        found: true,
        req_id: Some(id.clone()),
        req_name: Some(target.def.name.clone()),
        package: Some(target.qpkg.to_string()),
        budget_contributors: listed(reach.budgets(model, &hits.budget_bindings)),
        satisfied_by: listed(hits.satisfied_by),
        bound_attributes: listed(hits.bound_attributes),
        budget_bindings: listed(hits.budget_bindings),
        refines_upstream: listed(upstream(idx, number)),
        refined_by_downstream: listed(refinements.collect()),
        verified_by: listed(hits.verified_by),
        allocated_actions: listed(reach.actions()),
        connected_neighbors: listed(reach.neighbors()),
        allocated_peers: listed(reach.allocations()),
        affected_states: listed(reach.states()),
        affected_safety: listed(reach.safety(target.def)),
        affected_products: listed(reach.products(model)),
        logic_statements,
        logically_coupled_requirements: listed(logically_coupled),
        ..report
    };
    report.count();
    report
}

impl BlastRadiusReport {
    /// Fills in the total, and says so when nothing but a statement links the requirement.
    fn count(&mut self) {
        self.total_impacted_elements = [
            self.satisfied_by.len(),
            self.bound_attributes.len(),
            self.budget_bindings.len(),
            self.budget_contributors.len(),
            self.refines_upstream.len(),
            self.refined_by_downstream.len(),
            self.verified_by.len(),
            self.allocated_actions.len(),
            self.connected_neighbors.len(),
            self.allocated_peers.len(),
            self.affected_states.len(),
            self.affected_safety.len(),
            self.affected_products.len(),
            self.logically_coupled_requirements.len(),
        ]
        .iter()
        .sum();
        self.design_coupled = !self.bound_attributes.is_empty()
            || !self.budget_bindings.is_empty()
            || !self.verified_by.is_empty();
        if !self.design_coupled {
            self.notes.push(
                "Zero design or verification coupling (\"paper satisfy\"): no `bind(...)` attribute/budget bindings and no `verify` link connect this requirement to design values or test cases."
                    .to_string(),
            );
        }
    }
}

/// The requirements that `target` refines or specializes.
fn upstream(idx: &IndexedModel<'_>, number: usize) -> BTreeSet<String> {
    let target = idx.reqs[number].def;
    let is_own = |client: &str| {
        let name = last_bare(client);
        client.trim().is_empty()
            || name == target.name
            || target.short_name.as_deref() == Some(name)
    };
    let refined = target.refinements.iter().filter(|r| is_own(&r.client));
    let refined = refined.map(|r| r.supplier.clone());
    let derived = idx.originals(number).into_iter();
    let known = target.specializes.iter().cloned();
    refined.chain(known).chain(derived).collect()
}

/// The type of each part of a package.
fn part_types(idx: &IndexedModel<'_>) -> Names {
    let type_of = |pu: &PartUsage| {
        let ty = last_bare(pu.type_names.first()?);
        Some((pu.name.clone()?, ty.to_string()))
    };
    let parts = idx.pkg_part_usages.iter();
    parts.filter_map(|(_, pu)| type_of(pu)).collect()
}

/// `target`, then the requirements that refine it, directly or through others.
fn with_refinements(idx: &IndexedModel<'_>, target: usize) -> Vec<usize> {
    let mut seen = BTreeSet::from([target]);
    let mut out = vec![target];
    let mut next = 0;
    while let Some(&cur) = out.get(next) {
        next += 1;
        out.extend(idx.refined_by[cur].iter().filter(|i| seen.insert(**i)));
    }
    out
}

/// The `Logic:` lines of the requirements, and the others that share a word with those.
fn logic(idx: &IndexedModel<'_>, targets: &[usize]) -> (Vec<String>, BTreeSet<String>) {
    let lines = |def: &RequirementDef| extract_logic_lines(def.doc.as_deref());
    let statements = listed(
        targets
            .iter()
            .flat_map(|t| lines(idx.reqs[*t].def))
            .collect(),
    );
    let (predicates, terms) = extract_logic_symbols(&statements);
    let mut coupled = BTreeSet::new();
    for (i, Requirement { def: other, .. }) in idx.reqs.iter().enumerate() {
        let (its_predicates, its_terms) = extract_logic_symbols(&lines(other));
        let shares = !predicates.is_disjoint(&its_predicates) || !terms.is_disjoint(&its_terms);
        if shares && !targets.contains(&i) {
            coupled.insert(match &other.short_name {
                Some(short) => format!("{short} ({})", other.name),
                None => other.name.clone(),
            });
        }
    }
    (statements, coupled)
}

/// Render a human-readable Markdown summary of a [`BlastRadiusReport`].
pub fn render_blast_radius_markdown(report: &BlastRadiusReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Blast Radius — `{}` (`{}`)\n",
        report.query, report.model
    );
    if !report.found {
        let _ = writeln!(out, "- **Status:** NOT FOUND");
        for note in &report.notes {
            let _ = writeln!(out, "- **Note:** {note}");
        }
        if !report.ambiguous_matches.is_empty() {
            let _ = writeln!(out, "\n## Ambiguous Matches\n");
            for m in &report.ambiguous_matches {
                let _ = writeln!(out, "- `{m}`");
            }
        }
        return out;
    }

    let req_id = report.req_id.as_deref().unwrap_or("—");
    let req_name = report.req_name.as_deref().unwrap_or("—");
    let pkg = report.package.as_deref().unwrap_or("—");
    let coupling = if report.design_coupled {
        "yes"
    } else {
        "no (paper satisfy)"
    };
    let _ = writeln!(
        out,
        "- **Requirement:** `{req_id}` (`{req_name}`) in `{pkg}`"
    );
    let _ = writeln!(out, "- **Design/Test Coupled:** **{coupling}**");
    let _ = writeln!(
        out,
        "- **Total Impacted Elements:** {}\n",
        report.total_impacted_elements
    );

    let write_list = |out: &mut String, heading: &str, items: &[String]| {
        if !items.is_empty() {
            let _ = writeln!(out, "## {heading}\n");
            for item in items {
                let _ = writeln!(out, "- `{item}`");
            }
            out.push('\n');
        }
    };

    write_list(&mut out, "Satisfied By", &report.satisfied_by);

    if !report.bound_attributes.is_empty() {
        let _ = writeln!(out, "## Bound Design Attributes\n");
        for b in &report.bound_attributes {
            let _ = writeln!(
                out,
                "- `{}`: `{}` = `{}`",
                b.part, b.req_attr, b.design_path
            );
        }
        out.push('\n');
    }
    if !report.budget_bindings.is_empty() {
        let _ = writeln!(out, "## Budget Bindings\n");
        for b in &report.budget_bindings {
            let _ = writeln!(
                out,
                "- `{}`: `{}` = `budget({})`",
                b.part, b.req_attr, b.role
            );
        }
        out.push('\n');
    }

    write_list(&mut out, "Budget Contributors", &report.budget_contributors);
    write_list(&mut out, "Refines (Upstream)", &report.refines_upstream);
    write_list(
        &mut out,
        "Refined By (Downstream)",
        &report.refined_by_downstream,
    );
    write_list(&mut out, "Verified By", &report.verified_by);
    write_list(&mut out, "Allocated Actions", &report.allocated_actions);

    if !report.connected_neighbors.is_empty() {
        let _ = writeln!(out, "## Connected Neighbors (1-Hop)\n");
        for c in &report.connected_neighbors {
            let _ = writeln!(
                out,
                "- `{}` (`{}`): `{}` -> `{}`",
                c.via_assembly, c.connection, c.from_part, c.to_part
            );
        }
        out.push('\n');
    }

    write_list(&mut out, "Allocated Peers", &report.allocated_peers);
    write_list(&mut out, "Affected State Machines", &report.affected_states);
    write_list(
        &mut out,
        "Affected Safety Artifacts",
        &report.affected_safety,
    );
    write_list(&mut out, "Affected Products", &report.affected_products);
    write_list(&mut out, "Logic Statements", &report.logic_statements);
    write_list(
        &mut out,
        "Logically Coupled Requirements",
        &report.logically_coupled_requirements,
    );

    if !report.notes.is_empty() {
        let _ = writeln!(out, "## Notes\n");
        for note in &report.notes {
            let _ = writeln!(out, "- {note}");
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_ir::{
        BudgetRole, ConnectionKind, ConnectionUsage, FmeaEntry, PerformAction, PlMark,
        RefinementDependency, RequirementBinding, SafetyGoalMeta, StateUsage, VerifyStmt,
    };

    fn full_impact_model() -> Model {
        let pkg = Package {
            name: "BrakeSys".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-PARENT".to_string()),
                    name: "ParentSafetyReq".to_string(),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-BRK-1".to_string()),
                    name: "BrakeLatencyReq".to_string(),
                    safety_goal: Some(SafetyGoalMeta {
                        asil: "AsilD".to_string(),
                        safe_state: "EngageMechBrake".to_string(),
                        ftti_ms: Some(10),
                    }),
                    refinements: vec![RefinementDependency {
                        client: "BrakeLatencyReq".to_string(),
                        supplier: "ParentSafetyReq".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-BRK-CHILD".to_string()),
                    name: "ActuatorStepReq".to_string(),
                    refinements: vec![RefinementDependency {
                        client: "ActuatorStepReq".to_string(),
                        supplier: "REQ-BRK-1".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "BrakeControllerBase".to_string(),
                    is_abstract: true,
                    pl: Some(PlMark::new(PlRole::Module)),
                    satisfies: vec![SatisfyStmt {
                        asserted: true,
                        is_typed: true,
                        name: None,
                        requirement: "BrakeLatencyReq".to_string(),
                        by: None,
                        bindings: vec![
                            RequirementBinding {
                                attribute: "actualLatencyS".to_string(),
                                value: Some("ecu.latency".into()),
                                total: None,
                            },
                            RequirementBinding {
                                attribute: "totalMassKg".to_string(),
                                value: None,
                                total: Some(BudgetRole::Mass),
                            },
                        ],
                    }],
                    performs: vec![PerformAction {
                        name: Some("brake".to_string()),
                        action_type: Some("ApplyBrakeTorque".to_string()),
                        ..Default::default()
                    }],
                    fmea: vec![FmeaEntry {
                        failure_mode: "OpenCircuit".to_string(),
                        effect: "LossOfBraking".to_string(),
                        severity: 10,
                        occurrence: 2,
                        detection: 2,
                        asil: Some("AsilD".to_string()),
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "BrakeControllerPro".to_string(),
                    specializes: vec!["BrakeControllerBase".to_string()],
                    pl: Some(PlMark {
                        role: PlRole::ModuleVariant,
                        variant_of: Some("BrakeControllerBase".to_string()),
                        requires: Vec::new(),
                        excludes: Vec::new(),
                    }),
                    exhibit_states: vec![StateUsage {
                        name: "mode".to_string(),
                        type_name: Some("BrakeControllerMode".to_string()),
                        is_exhibit: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "WheelSensor".to_string(),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "BrakeEcuHw".to_string(),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "ChassisSubsystem".to_string(),
                    parts: vec![
                        PartUsage {
                            name: Some("ctrl".to_string()),
                            type_names: vec!["BrakeControllerPro".to_string()],
                            ..Default::default()
                        },
                        PartUsage {
                            name: Some("sensor".to_string()),
                            type_names: vec!["WheelSensor".to_string()],
                            ..Default::default()
                        },
                        PartUsage {
                            name: Some("ecuHw".to_string()),
                            type_names: vec!["BrakeEcuHw".to_string()],
                            ..Default::default()
                        },
                    ],
                    connections: vec![ConnectionUsage {
                        kind: ConnectionKind::Interface,
                        name: Some("sensorToCtrl".to_string()),
                        from: Some("sensor.out".to_string()),
                        to: Some("ctrl.in".to_string()),
                        ..Default::default()
                    }],
                    allocations: vec![AllocationUsage {
                        name: Some("ctrlToEcu".to_string()),
                        from: "ctrl".to_string(),
                        to: "ecuHw".to_string(),
                        doc: None,
                    }],
                    ..Default::default()
                }),
                PackageMember::StateDef(StateDef {
                    name: "BrakeControllerMode".to_string(),
                    subject_type: Some("BrakeControllerPro".to_string()),
                    ..Default::default()
                }),
                PackageMember::StateDef(StateDef {
                    name: "ChassisSupervisorState".to_string(),
                    subject_type: Some("ChassisSubsystem".to_string()),
                    ..Default::default()
                }),
                PackageMember::VerificationDef(VerificationDef {
                    name: "VerifyBrakeLatencyHil".to_string(),
                    verifies: vec![VerifyStmt {
                        requirement: "REQ-BRK-1".to_string(),
                        by: None,
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "PlatformCore".to_string(),
                    pl: Some(PlMark::new(PlRole::Core)),
                    parts: vec![PartUsage {
                        name: Some("ctrl".to_string()),
                        type_names: vec!["BrakeControllerBase".to_string()],
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "SedanProduct".to_string(),
                    specializes: vec!["PlatformCore".to_string()],
                    pl: Some(PlMark::new(PlRole::Product)),
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };
        Model::new(vec![pkg])
    }

    #[test]
    fn full_impact_graph_collects_direct_and_1hop_layers() {
        let model = full_impact_model();
        let report = compute_blast_radius("brake_sys", &model, "req-brk-1");
        assert!(report.found);
        assert_eq!(report.req_id.as_deref(), Some("REQ-BRK-1"));
        assert_eq!(report.req_name.as_deref(), Some("BrakeLatencyReq"));
        assert_eq!(report.package.as_deref(), Some("BrakeSys"));
        assert!(report.design_coupled);
        assert_eq!(report.satisfied_by, vec!["BrakeControllerBase"]);
        assert_eq!(
            report.bound_attributes,
            vec![BoundTarget {
                part: "BrakeControllerBase".to_string(),
                req_attr: "actualLatencyS".to_string(),
                design_path: "ecu.latency".to_string(),
            }]
        );
        assert_eq!(
            report.budget_bindings,
            vec![BudgetBinding {
                part: "BrakeControllerBase".to_string(),
                req_attr: "totalMassKg".to_string(),
                role: "mass".to_string(),
            }]
        );
        assert_eq!(report.refines_upstream, vec!["ParentSafetyReq"]);
        assert_eq!(report.refined_by_downstream, vec!["ActuatorStepReq"]);
        assert_eq!(report.verified_by, vec!["VerifyBrakeLatencyHil"]);
        assert_eq!(report.allocated_actions, vec!["ApplyBrakeTorque"]);
        assert_eq!(
            report.connected_neighbors,
            vec![ConnectedNeighbor {
                via_assembly: "ChassisSubsystem".to_string(),
                connection: "sensorToCtrl".to_string(),
                from_part: "WheelSensor".to_string(),
                to_part: "BrakeControllerPro".to_string(),
            }]
        );
        assert_eq!(report.allocated_peers, vec!["ctrl -> ecuHw"]);
        assert_eq!(
            report.affected_states,
            vec!["BrakeControllerMode", "ChassisSupervisorState"]
        );
        assert_eq!(
            report.affected_safety,
            vec![
                "FMEA(BrakeControllerBase::OpenCircuit) -> LossOfBraking [RPN=40]",
                "SafetyGoal(AsilD) [safe_state=EngageMechBrake]",
            ]
        );
        assert_eq!(report.affected_products, vec!["SedanProduct"]);
        assert!(report.total_impacted_elements >= 13);
        assert!(report.notes.is_empty());

        let md = render_blast_radius_markdown(&report);
        assert!(md.contains("REQ-BRK-1"));
        assert!(md.contains("SedanProduct"));
    }

    /// The short answer for all requirements at once is the one of the report for each of them.
    #[test]
    fn couplings_agree_with_the_reports() {
        let text = "package P {
            requirement def Bound { attribute m; } requirement def Tested; requirement def Loose;
            requirement def <'R-1'> Refined;
            requirement def Child { #refinement dependency Child to 'R-1'; }
            requirement def Grandchild { #refinement dependency Grandchild to Child; }
            requirement def Special :> Loose; requirement def Total { attribute m; }
            requirement used : Tested;
            part def Q { attribute a = 1;
                satisfy requirement : Bound { attribute :>> m = a; }
                satisfy requirement : Loose; satisfy requirement : Special;
                satisfy requirement : Grandchild { attribute :>> m = a; }
                satisfy requirement : Total { attribute :>> m {
                    @SysmlStdBudgets::BudgetTotal { role = \"mass\"; } } } }
            verification def V { objective { verify requirement : used; } }
        } package Other { requirement def LOOSE; requirement def Tested2; }";
        let report = sysml_lift::lift_sysml_units(&[("m.sysml".into(), text.into())]);
        assert!(report.parse_errors.is_empty(), "{:?}", report.parse_errors);
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        let couplings = couplings(&report.model);
        let coupled = couplings.iter().filter(|(_, c)| c.is_coupled);
        let coupled: Vec<_> = coupled
            .map(|(name, _)| name.trim_start_matches("P::"))
            .collect();
        let expected = ["Bound", "Child", "Grandchild", "Refined", "Tested", "Total"];
        assert_eq!(coupled, expected);
        for (name, coupling) in couplings.iter().filter(|(name, _)| *name != "Other::LOOSE") {
            let report = compute_blast_radius("", &report.model, name);
            assert!(report.found, "{name}");
            assert_eq!(coupling.is_coupled, report.design_coupled, "{name}");
            let is_refined = !report.refined_by_downstream.is_empty();
            assert_eq!(coupling.is_refined, is_refined, "{name}");
        }
    }

    #[test]
    fn paper_satisfy_sets_design_coupled_false_with_note() {
        let pkg = Package {
            name: "PaperPkg".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("P-001".to_string()),
                    name: "PaperReq".to_string(),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Box".to_string(),
                    satisfies: vec![SatisfyStmt {
                        requirement: "PaperReq".to_string(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };
        let report = compute_blast_radius("paper", &Model::new(vec![pkg]), "PaperPkg::PaperReq");
        assert!(report.found);
        assert!(!report.design_coupled);
        assert_eq!(report.satisfied_by, vec!["Box"]);
        assert!(report.bound_attributes.is_empty());
        assert!(report.budget_bindings.is_empty());
        assert!(report.verified_by.is_empty());
        assert!(report.notes.iter().any(|n| n.contains("paper satisfy")));
    }

    #[test]
    fn unknown_requirement_returns_not_found() {
        let model = full_impact_model();
        let report = compute_blast_radius("brake_sys", &model, "DOES-NOT-EXIST");
        assert!(!report.found);
        assert!(!report.design_coupled);
        assert_eq!(report.total_impacted_elements, 0);
        assert_eq!(report.req_id, None);
        assert!(!report.notes.is_empty());
    }

    #[test]
    fn ambiguous_requirement_query_reports_all_candidates() {
        let pkg_a = Package {
            name: "PkgA".to_string(),
            members: vec![PackageMember::RequirementDef(RequirementDef {
                short_name: Some("REQ-A".to_string()),
                name: "PowerReq".to_string(),
                ..Default::default()
            })],
            ..Default::default()
        };
        let pkg_b = Package {
            name: "PkgB".to_string(),
            members: vec![PackageMember::RequirementDef(RequirementDef {
                short_name: Some("REQ-B".to_string()),
                name: "PowerReq".to_string(),
                ..Default::default()
            })],
            ..Default::default()
        };
        let model = Model::new(vec![pkg_a, pkg_b]);

        let amb = compute_blast_radius("amb_sys", &model, "PowerReq");
        assert!(!amb.found);
        assert_eq!(
            amb.ambiguous_matches,
            vec!["PkgA::PowerReq".to_string(), "PkgB::PowerReq".to_string()]
        );
        assert!(amb
            .notes
            .iter()
            .any(|n| n.contains("ambiguous requirement query `PowerReq`")));
        let md = render_blast_radius_markdown(&amb);
        assert!(md.contains("PkgA::PowerReq"));
        assert!(md.contains("PkgB::PowerReq"));

        let resolved = compute_blast_radius("amb_sys", &model, "PkgB::PowerReq");
        assert!(resolved.found);
        assert!(resolved.ambiguous_matches.is_empty());
        assert_eq!(resolved.package.as_deref(), Some("PkgB"));
        assert_eq!(resolved.req_id.as_deref(), Some("REQ-B"));
    }

    #[test]
    fn transitive_downstream_refinement_rolls_up_coupling_and_impacts() {
        let pkg = Package {
            name: "ChainPkg".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-TOP".to_string()),
                    name: "TopReq".to_string(),
                    // Cycle edge back from LeafReq -> TopReq in downstream traversal
                    refinements: vec![RefinementDependency {
                        client: "TopReq".to_string(),
                        supplier: "LeafReq".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-MID".to_string()),
                    name: "MidReq".to_string(),
                    refinements: vec![RefinementDependency {
                        client: "MidReq".to_string(),
                        supplier: "TopReq".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-LEAF".to_string()),
                    name: "LeafReq".to_string(),
                    refinements: vec![RefinementDependency {
                        client: "LeafReq".to_string(),
                        supplier: "MidReq".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Motor".to_string(),
                    satisfies: vec![SatisfyStmt {
                        asserted: true,
                        is_typed: true,
                        name: None,
                        requirement: "LeafReq".to_string(),
                        by: None,
                        bindings: vec![RequirementBinding {
                            attribute: "actual".to_string(),
                            value: Some("self.power".into()),
                            total: None,
                        }],
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };

        let report = compute_blast_radius("chain", &Model::new(vec![pkg]), "TopReq");
        assert!(report.found);
        assert!(report.design_coupled);
        assert_eq!(
            report.refined_by_downstream,
            vec!["LeafReq".to_string(), "MidReq".to_string()]
        );
        assert_eq!(report.satisfied_by, vec!["Motor".to_string()]);
        assert_eq!(
            report.bound_attributes,
            vec![BoundTarget {
                part: "Motor".to_string(),
                req_attr: "actual".to_string(),
                design_path: "self.power".to_string(),
            }]
        );
    }

    #[test]
    fn budget_binding_expands_contributing_subparts() {
        use sysml_ir::AttributeUsage;

        let pkg = Package {
            name: "BudgetPkg".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("MASS-1".to_string()),
                    name: "MassReq".to_string(),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Motor".to_string(),
                    attributes: vec![AttributeUsage {
                        name: Some("mass".to_string()),
                        value: Some("1.5".into()),
                        unit: Some("kg".to_string()),
                        budget_role: Some(BudgetRole::Mass),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Housing".to_string(),
                    attributes: vec![AttributeUsage {
                        name: Some("mass".to_string()),
                        value: Some("0.8".into()),
                        unit: Some("kg".to_string()),
                        budget_role: Some(BudgetRole::Mass),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Controller".to_string(),
                    attributes: vec![AttributeUsage {
                        name: Some("clockHz".to_string()),
                        value: Some("1000000".into()),
                        unit: Some("Hz".to_string()),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "TopAssembly".to_string(),
                    parts: vec![
                        PartUsage {
                            name: Some("motor".to_string()),
                            type_names: vec!["Motor".to_string()],
                            ..Default::default()
                        },
                        PartUsage {
                            name: Some("housing".to_string()),
                            type_names: vec!["Housing".to_string()],
                            ..Default::default()
                        },
                        PartUsage {
                            name: Some("ctrl".to_string()),
                            type_names: vec!["Controller".to_string()],
                            ..Default::default()
                        },
                    ],
                    satisfies: vec![SatisfyStmt {
                        asserted: true,
                        is_typed: true,
                        name: None,
                        requirement: "MassReq".to_string(),
                        by: None,
                        bindings: vec![RequirementBinding {
                            attribute: "total_mass".to_string(),
                            value: None,
                            total: Some(BudgetRole::Mass),
                        }],
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };

        let report = compute_blast_radius("budget_sys", &Model::new(vec![pkg]), "MassReq");
        assert!(report.found);
        assert!(report.design_coupled);
        assert_eq!(
            report.budget_contributors,
            vec![
                "Housing.mass [mass]".to_string(),
                "Motor.mass [mass]".to_string(),
            ]
        );
        assert!(!report
            .budget_contributors
            .iter()
            .any(|c| c.contains("Controller")));
        assert!(report.total_impacted_elements >= 4);

        let md = render_blast_radius_markdown(&report);
        assert!(md.contains("## Budget Contributors"));
        assert!(md.contains("Motor.mass [mass]"));
        assert!(md.contains("Housing.mass [mass]"));
    }

    #[test]
    fn require_logic_couples_requirements_sharing_predicates_or_terms() {
        let pkg = Package {
            name: "LogicCouplingPkg".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R1".to_string()),
                    name: "DogGetsIn".to_string(),
                    doc: Some("Logic: before(dog, window)".to_string()),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R2".to_string()),
                    name: "CatStaysIn".to_string(),
                    doc: Some("Logic: before(window, cat)".to_string()),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R3".to_string()),
                    name: "UnrelatedReq".to_string(),
                    doc: Some("Logic: optics(lens, opaque)".to_string()),
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };

        let report = compute_blast_radius("logic_sys", &Model::new(vec![pkg]), "R1");
        assert!(report.found);
        assert_eq!(
            report.logic_statements,
            vec!["before(dog, window)".to_string()]
        );
        assert_eq!(
            report.logically_coupled_requirements,
            vec!["R2 (CatStaysIn)".to_string()]
        );
        assert!(!report
            .logically_coupled_requirements
            .iter()
            .any(|r| r.contains("R3") || r.contains("UnrelatedReq")));
        assert_eq!(report.total_impacted_elements, 1);

        let md = render_blast_radius_markdown(&report);
        assert!(md.contains("## Logic Statements"));
        assert!(md.contains("before(dog, window)"));
        assert!(md.contains("## Logically Coupled Requirements"));
        assert!(md.contains("R2 (CatStaysIn)"));
    }
}
