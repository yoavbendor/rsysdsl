//! Architecture & Hierarchy Linter ("Clippy for Systems" — `rsysdsl lint`).
//!
//! Analyzes a `sysml_ir::Model` for modeling smells that degrade system reuse,
//! hierarchy clarity, and physical rigor:
//! - `duplicate_part_shape`: 2+ concrete `PartDef`s without a shared ancestor sharing
//!   >= 3 identical port/attribute names -> extract an `abstract` base part.
//! - `unclassified_interfaces`: 3+ concrete `InterfaceDef`s with no `specializes`
//!   parent -> specialize a shared channel base (e.g. `InfoChannel` / `EnergyChannel`).
//! - `untyped_connections`: `connect` usages with no interface/connection type in a model that
//!   otherwise declares or uses typed interfaces (deleting the interface is never the fix for
//!   `unclassified_interfaces`; classify it under an abstract base instead). TBD channels
//!   (`#[sysml::connect(tbd = "reason", ...)]`) are excluded: they are counted as TBDs.
//! - `flat_god_assembly`: a `PartDef` owning > 10 direct child parts with zero
//!   intermediate subsystem decomposition.
//! - `missing_physical_unit`: numeric `Real` attribute carrying a literal value without
//!   an SI unit (excluding dimensionless counts/ratios/efficiencies/factors).
//! - `inherited_std_default` (info): a model definition specializing a `sysml-std` element
//!   inherits numeric library defaults (e.g. mains `frequency = 50 Hz`) without redefining
//!   them. Library defaults are generic placeholders, not source-document values. A
//!   redefinition with `tbd_value = "reason"` (no value, counted TBD) counts as handled.
//! - `unreachable_state` (warning): a sub-state of a `state def` that no chain of transitions
//!   reaches from the initial state (`entry; then <initial>;`). Skipped when the initial state
//!   is unknown (state defs emitted before S6b carry no `entry; then`).
//! - `dead_end_state` (info): a sub-state with no transition to another state. Legitimate for
//!   latched faults / final states, so it never fails `--strict`.
//! - `overlapping_guards` (info): 2+ transitions leave the same state on the same trigger and
//!   at least one is guarded (disjointness cannot be proven) or more than one is unguarded.
//! - `count_attribute_instead_of_multiplicity` (warning): an attribute counting parts
//!   (`impellerCount`, `numberOfValves`) beside a single-valued part usage of that part; the
//!   count belongs on the usage as `mult = "<n>"`.
//! - `renamed_inherited_attribute` (warning): a part declares a new attribute whose name is an
//!   inherited (model, non-library) attribute's name plus words from the part's own or its
//!   ancestors' names, with the same unit (`housingLength` beside inherited `length` on
//!   `HousingP7`) -> the part now carries two values for one property; redefine the inherited one.
//! - `repeated_sibling_attribute` (warning): the same new attribute (name + unit) is declared in 2+
//!   specialization branches of a common model ancestor that does not declare it (`UnitA` and `UnitB`
//!   each declaring `dryMass`) -> declare it once on that ancestor (value or
//!   `tbd_value`) and `redefines` it per branch.
//! - `repeated_sibling_part` (warning / info): a part usage of the same type is declared in every
//!   specialization branch of a common model ancestor that has no usage of that type (`VariantA` and
//!   `VariantB` each owning `controller: Controller`) -> declare the usage once on that ancestor
//!   (redefine its multiplicity or type per branch where they differ). Warning when every branch
//!   (2+) declares it, info when 2+ branches but not all do (it may be variant-specific, or it may
//!   belong on an intermediate base).
//! - `wide_part` (info): a model definition owning more than 9 part usages directly (and not
//!   already a `flat_god_assembly`) -> group them into subsystems a reader can take in at a glance.
//! - `missing_doc` (info): model part definitions without a doc comment (one finding listing them).
//! - `unused_abstract_base`: an `abstract` part/interface/port with zero specializing
//!   subtypes in the model (useful during refactoring; skipped for library packages).
//! - `E003` / `E004` (error) and `W001` (warning): SW/HW execution rules on parts specializing
//!   `SysmlStdSoftware` (task timing and compute-node utilization, AI/QM data into an
//!   unprotected ASIL C/D partition, unallocated safety-relevant partition); see
//!   [`crate::sw_rules`]. Errors make the report unclean and fail `rsysdsl lint` even without
//!   `--strict`.
//! - `paper_satisfy` (info): a constrained requirement has a `satisfy` link with zero
//!   `bind(...)` design bindings and zero `verify` links (design/test blast radius = 0).
//! - `tautological_requirement` (info): a constrained requirement's attributes are all static
//!   defaults with zero `evidence` attributes and zero `bind(...)` design bindings.
//! - `missing_safe_state` (info): a `@SafetyGoal` requirement declares `safe_state` when the
//!   model defines at least one `state def`, but no modeled `state def` contains a matching state.
//! - `unperformed_action` (info): a concrete `action def` is never referenced by any `perform`
//!   statement or state-machine entry/do/exit/effect action.
//! - `unused_calc` (info): a `calc def` is never called by any constraint, guard, attribute
//!   expression, or other calculation.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_ir::names::last;
use sysml_ir::{
    ActionDef, ActionUsage, AttributeUsage, CalcDef, InterfaceDef, Model, Package, PackageMember,
    PartDef, PartUsage, PortDef, PortionUsage, RequirementDef, RequirementUsage, SatisfyStmt,
    StateDef, StateUsage, TbdKind, VerifyStmt,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LintSeverity {
    /// A rule violation (SW/HW rules `E003` / `E004`).
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintFinding {
    pub code: String,
    pub severity: LintSeverity,
    pub package: String,
    pub element: String,
    pub message: String,
    pub suggestion: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LintSummary {
    pub total_packages: usize,
    pub total_parts: usize,
    pub abstract_bases: usize,
    pub specializations: usize,
    pub redefinitions: usize,
    pub variations: usize,
    pub allocations: usize,
    pub total_interfaces: usize,
    pub classified_interfaces: usize,
    pub reuse_ratio_pct: f64,
    /// Rule violations (`E003` / `E004`); any error makes the report unclean.
    #[serde(default)]
    pub error_count: usize,
    pub warning_count: usize,
    /// Info-level smells (excludes `inherited_std_default`, counted separately below).
    pub info_count: usize,
    /// Model definitions that inherit unredefined numeric sysml-std library defaults
    /// (`inherited_std_default` findings; informational, never fails `--strict`).
    #[serde(default)]
    pub inherited_std_default_count: usize,
    /// State-machine review items (`dead_end_state`, `overlapping_guards`): informational,
    /// counted apart from `info_count` because they are often intended (latched faults,
    /// prioritized guards) and never fail `--strict`.
    #[serde(default)]
    pub state_review_count: usize,
    /// Model-coherence advisories (`paper_satisfy`, `tautological_requirement`,
    /// `missing_safe_state`, `unperformed_action`, `unused_calc`): informational, counted apart
    /// from `info_count` so legacy models remain `--strict`-clean while surfacing coherence gaps.
    #[serde(default)]
    pub coherence_count: usize,
    /// TBD markers (escape hatches) in the model: informational, never a warning; the
    /// maturity gate is `rsysdsl audit --maturity`, the ratchet `rsysdsl tbd --check`.
    #[serde(default)]
    pub tbd_count: usize,
    /// How easy the model is to read (model definitions only, library packages excluded).
    #[serde(default)]
    pub readability: ReadabilityMetrics,
}

/// Readability of the part hierarchy (model, non-library part definitions). Reported by
/// `rsysdsl lint` and used by eval scorers to track "human-readable structure" across runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadabilityMetrics {
    /// Model part definitions.
    pub part_defs: usize,
    /// Share of model part definitions with a doc comment.
    pub doc_coverage_pct: f64,
    /// Longest chain of part usages from a top-level part down to a leaf (1 = flat).
    pub max_composition_depth: usize,
    /// Most part usages owned directly by one definition, and that definition.
    pub max_fanout: usize,
    pub max_fanout_part: String,
    /// Share of part usages declared on abstract definitions (shared structure, inherited by
    /// every specialization) rather than on concrete ones.
    pub shared_usage_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LintReport {
    pub model: String,
    pub clean: bool,
    pub summary: LintSummary,
    pub findings: Vec<LintFinding>,
}

/// Lint a `sysml_ir::Model` for hierarchy, reuse, and physical-modeling smells.
pub fn lint_model(model_name: impl Into<String>, model: &Model) -> LintReport {
    let ambiguous = sysml_ir::scope::unique_names(model).ambiguous;
    let mut report = sysml_ir::scope::analyze(model, |model| lint(model_name, model));
    report.summary.error_count += ambiguous.len();
    report.clean &= ambiguous.is_empty();
    report
        .findings
        .extend(ambiguous.into_iter().map(ambiguous_name));
    report
}

fn ambiguous_name(message: String) -> LintFinding {
    LintFinding {
        code: "ambiguous_name".into(),
        severity: LintSeverity::Error,
        package: String::new(),
        element: message.split('`').nth(1).unwrap_or_default().into(),
        message,
        suggestion: "write the full name; in Rust: `#[sysml::part(ty = \"Pkg::Name\")]`".into(),
    }
}

fn lint(model_name: impl Into<String>, model: &Model) -> LintReport {
    let mut parts: Vec<(String, bool, &PartDef)> = Vec::new();
    let mut interfaces: Vec<(String, bool, &InterfaceDef)> = Vec::new();
    let mut ports: Vec<(String, bool, &PortDef)> = Vec::new();
    let mut total_packages = 0usize;

    for pkg in &model.packages {
        collect_pkg(
            pkg,
            &mut total_packages,
            &mut parts,
            &mut interfaces,
            &mut ports,
        );
    }

    let mut summary = LintSummary {
        total_packages,
        total_parts: parts.len(),
        total_interfaces: interfaces.len(),
        ..Default::default()
    };

    let mut part_parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut specialized_targets: BTreeSet<String> = BTreeSet::new();
    let mut part_has_children: BTreeSet<String> = BTreeSet::new();

    for (_, _, p) in &parts {
        if p.is_abstract {
            summary.abstract_bases += 1;
        }
        if p.is_variation {
            summary.variations += 1;
        }
        summary.allocations += p.allocations.len();
        if !p.parts.is_empty() {
            part_has_children.insert(p.name.clone());
        }
        for sup in &p.specializes {
            let simple = last(sup).to_string();
            specialized_targets.insert(simple.clone());
            part_parents.entry(p.name.clone()).or_default().push(simple);
            summary.specializations += 1;
        }
        for a in &p.attributes {
            summary.redefinitions += a.redefines.len();
        }
        for sub in &p.parts {
            summary.redefinitions += sub.redefines.len();
        }
    }

    for (_, _, iface) in &interfaces {
        if iface.is_abstract {
            summary.abstract_bases += 1;
        }
        if !iface.specializes.is_empty() {
            summary.classified_interfaces += 1;
        }
        for sup in &iface.specializes {
            specialized_targets.insert(last(sup).to_string());
            summary.specializations += 1;
        }
        for a in &iface.attributes {
            summary.redefinitions += a.redefines.len();
        }
    }

    for (_, _, port) in &ports {
        if port.is_abstract {
            summary.abstract_bases += 1;
        }
        for sup in &port.specializes {
            specialized_targets.insert(last(sup).to_string());
            summary.specializations += 1;
        }
    }

    let concrete_parts_count = parts.iter().filter(|(_, _, p)| !p.is_abstract).count();
    let specialized_concrete_parts = parts
        .iter()
        .filter(|(_, _, p)| !p.is_abstract && !p.specializes.is_empty())
        .count();
    summary.reuse_ratio_pct = if concrete_parts_count == 0 {
        100.0
    } else {
        (specialized_concrete_parts as f64 / concrete_parts_count as f64) * 100.0
    };

    let mut findings = Vec::new();

    // 1. Duplicate part shape detection (copy-paste smell among concrete non-library parts)
    let concrete_nonlib: Vec<&(String, bool, &PartDef)> = parts
        .iter()
        .filter(|(_, is_lib, p)| !*is_lib && !p.is_abstract && !p.is_variation)
        .collect();
    let mut reported_dup_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for i in 0..concrete_nonlib.len() {
        for j in (i + 1)..concrete_nonlib.len() {
            let (pkg_a, _, pa) = concrete_nonlib[i];
            let (_, _, pb) = concrete_nonlib[j];
            if shares_ancestor(&pa.name, &pb.name, &part_parents) {
                continue;
            }
            let sig_a = part_feature_signature(pa);
            let sig_b = part_feature_signature(pb);
            let shared: Vec<String> = sig_a.intersection(&sig_b).cloned().collect();
            if shared.len() >= 3 {
                let pair = if pa.name <= pb.name {
                    (pa.name.clone(), pb.name.clone())
                } else {
                    (pb.name.clone(), pa.name.clone())
                };
                if reported_dup_pairs.insert(pair) {
                    findings.push(LintFinding {
                        code: "duplicate_part_shape".to_string(),
                        severity: LintSeverity::Warning,
                        package: pkg_a.clone(),
                        element: format!("{} & {}", pa.name, pb.name),
                        message: format!(
                            "Concrete parts `{}` and `{}` share {} identical features ({}) with no common ancestor.",
                            pa.name,
                            pb.name,
                            shared.len(),
                            shared.join(", ")
                        ),
                        suggestion: format!(
                            "Extract an `#[sysml::part(abstract)]` parent part holding ({}) and annotate both with `#[sysml::specializes(...)]`.",
                            shared.join(", ")
                        ),
                    });
                }
            }
        }
    }

    // 2. Unclassified interfaces (3+ concrete interfaces in non-library packages with no parent)
    let unclassified_ifaces: Vec<&(String, bool, &InterfaceDef)> = interfaces
        .iter()
        .filter(|(_, is_lib, i)| !*is_lib && !i.is_abstract && i.specializes.is_empty())
        .collect();
    if unclassified_ifaces.len() >= 3 {
        let names: Vec<&str> = unclassified_ifaces
            .iter()
            .map(|(_, _, i)| i.name.as_str())
            .collect();
        findings.push(LintFinding {
            code: "unclassified_interfaces".to_string(),
            severity: LintSeverity::Warning,
            package: unclassified_ifaces[0].0.clone(),
            element: names.join(", "),
            message: format!(
                "{} concrete interfaces ({}) have no abstract parent channel.",
                names.len(),
                names.join(", ")
            ),
            suggestion: "Keep the interfaces and classify them: declare an end-less abstract base `#[sysml::interface(abstract)] pub struct EnergyChannel {}` (or reuse a sysml-std channel such as `InfoChannel` / `ThermalLink` / `ElectricalLink` when its port types match) and add `#[sysml::specializes(EnergyChannel)]` to each concrete interface. Do NOT remove interface types from `#[sysml::connect]` (that triggers `untyped_connections`).".to_string(),
        });
    }

    // 2b. Untyped connections in a model that otherwise uses typed interfaces.
    let model_uses_typed_ifaces = interfaces
        .iter()
        .any(|(_, is_lib, i)| !*is_lib && !i.is_abstract)
        || parts
            .iter()
            .any(|(_, is_lib, p)| !*is_lib && p.connections.iter().any(|c| c.type_name.is_some()));
    if model_uses_typed_ifaces {
        for (pkg_name, is_lib, p) in &parts {
            if *is_lib {
                continue;
            }
            let untyped: Vec<String> = p
                .connections
                .iter()
                .filter(|c| {
                    // TBD channels (`#[sysml::connect(tbd = ...)]`) are counted as TBDs instead.
                    c.type_name.is_none()
                        && !c.tbd.iter().any(|m| m.kind == sysml_ir::TbdKind::Channel)
                })
                .map(|c| match (&c.name, &c.from, &c.to) {
                    (Some(n), _, _) => n.clone(),
                    (None, Some(f), Some(t)) => format!("{f} -> {t}"),
                    _ => "<anonymous>".to_string(),
                })
                .collect();
            if untyped.is_empty() {
                continue;
            }
            findings.push(LintFinding {
                code: "untyped_connections".to_string(),
                severity: LintSeverity::Warning,
                package: pkg_name.clone(),
                element: format!("{} ({})", p.name, untyped.join(", ")),
                message: format!(
                    "Part `{}` has {} connection(s) with no interface type ({}) while the model uses typed interfaces.",
                    p.name,
                    untyped.len(),
                    untyped.join(", ")
                ),
                suggestion: "Type every arrow: add `interface = SomeLink` to each `#[sysml::connect(...)]` (declare `#[sysml::interface]` defs with two `#[sysml::end]` ports, classified under an abstract base).".to_string(),
            });
        }
    }

    // 3. Flat God-assembly (> 10 direct child parts where none are composite subsystems)
    for (pkg_name, is_lib, p) in &parts {
        if *is_lib || p.parts.len() <= 10 {
            continue;
        }
        // a product core or feature lists its modules flat by design (R1: every part is a module), so
        // grouping them into subsystems is not the fix; `wide_part` (info) still notes the long list
        if p.pl
            .as_ref()
            .is_some_and(|m| matches!(m.role, sysml_ir::PlRole::Core | sysml_ir::PlRole::Feature))
        {
            continue;
        }
        let has_nested_subsystems = p.parts.iter().any(|sub| {
            !sub.nested_parts.is_empty()
                || sub
                    .type_names
                    .iter()
                    .any(|ty| part_has_children.contains(last(ty)))
        });
        if !has_nested_subsystems {
            findings.push(LintFinding {
                code: "flat_god_assembly".to_string(),
                severity: LintSeverity::Warning,
                package: pkg_name.clone(),
                element: p.name.clone(),
                message: format!(
                    "Part `{}` directly owns {} leaf parts with no intermediate subsystem layers.",
                    p.name,
                    p.parts.len()
                ),
                suggestion: "Group cohesive components into domain subsystems (e.g. PowerSubsystem, ElectronicsSubsystem, MechanicalSubsystem, HmiSubsystem).".to_string(),
            });
        }
    }

    // 4. Missing physical SI unit on numeric Real attributes (excluding dimensionless quantities)
    for (pkg_name, is_lib, p) in &parts {
        if *is_lib {
            continue;
        }
        for attr in &p.attributes {
            if !attr.redefines.is_empty() || attr.unit.is_some() {
                continue;
            }
            let is_real = attr
                .type_name
                .as_deref()
                .map(|t| last(t) == "Real")
                .unwrap_or(false);
            let has_numeric_val = attr
                .value
                .as_deref()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .is_some();
            if is_real && has_numeric_val {
                let aname = attr.name.as_deref().unwrap_or("attribute");
                if !is_dimensionless_name(aname) {
                    findings.push(LintFinding {
                        code: "missing_physical_unit".to_string(),
                        severity: LintSeverity::Info,
                        package: pkg_name.clone(),
                        element: format!("{}.{}", p.name, aname),
                        message: format!(
                            "Numeric attribute `{}.{}` has value `{}` without an SI unit.",
                            p.name,
                            aname,
                            attr.value.as_deref().unwrap_or("")
                        ),
                        suggestion: "Add `unit = \"...\"` (e.g. \"W\", \"V\", \"A\", \"kg\", \"m\", \"s\", \"K\", \"Pa\", \"N\", \"Hz\") or rename clearly if dimensionless.".to_string(),
                    });
                }
            }
        }
    }

    // 3b. Readability: wide definitions, undocumented definitions, and the summary metrics.
    let (readability, readability_findings) = readability_findings(&parts, &findings);
    summary.readability = readability;
    findings.extend(readability_findings);

    // 4b. Attribute/part reuse smells, orphan defs, and unconnected ports (model parts only).
    findings.extend(attribute_reuse_findings(&parts, &part_parents));
    findings.extend(part_reuse_findings(&parts, &part_parents));
    findings.extend(count_attribute_findings(&parts));
    findings.extend(orphan_part_findings(&parts, &part_parents, model));
    findings.extend(unconnected_port_findings(&parts, model));

    // 5. Numeric sysml-std defaults inherited without a redefinition.
    findings.extend(inherited_std_defaults(model));

    // 6. State machine smells (unreachable / dead-end states, overlapping guards).
    let mut state_defs: Vec<(String, &StateDef)> = Vec::new();
    for pkg in &model.packages {
        collect_state_defs(pkg, &mut state_defs);
    }
    for (pkg_name, sd) in &state_defs {
        findings.extend(state_machine_findings(pkg_name, sd));
    }

    // 7. SW/HW execution rules (E003 / E004 / W001) on SysmlStdSoftware specializations.
    for (package, d) in crate::sw_rules::check_software_rules_by_package(model) {
        findings.push(LintFinding {
            code: d.code,
            severity: match d.severity {
                crate::ir_validate::IrSeverity::Error => LintSeverity::Error,
                crate::ir_validate::IrSeverity::Warning => LintSeverity::Warning,
            },
            package,
            element: d.element,
            message: format!("{} ({})", d.message, d.source_hint),
            suggestion: d.suggested_fix,
        });
    }

    // 8. Product-line layering (PL001-PL008).
    findings.extend(crate::product_line::pl_lint_findings(model));

    // 9. Model-coherence checks (paper_satisfy, tautological_requirement, missing_safe_state,
    //    unperformed_action, unused_calc).
    findings.extend(requirement_coherence_findings(model));
    findings.extend(missing_safe_state_findings(model, &state_defs));
    findings.extend(unperformed_action_findings(model));
    findings.extend(unused_calc_findings(model));

    for f in &findings {
        match f.severity {
            LintSeverity::Error => summary.error_count += 1,
            LintSeverity::Warning => summary.warning_count += 1,
            LintSeverity::Info if f.code == "inherited_std_default" => {
                summary.inherited_std_default_count += 1
            }
            LintSeverity::Info
                if matches!(f.code.as_str(), "dead_end_state" | "overlapping_guards") =>
            {
                summary.state_review_count += 1
            }
            LintSeverity::Info
                if matches!(
                    f.code.as_str(),
                    "paper_satisfy"
                        | "tautological_requirement"
                        | "missing_safe_state"
                        | "unperformed_action"
                        | "unused_calc"
                ) =>
            {
                summary.coherence_count += 1
            }
            LintSeverity::Info => summary.info_count += 1,
        }
    }

    summary.tbd_count = crate::tbd::collect_tbd_ledger(model).len();

    LintReport {
        model: model_name.into(),
        clean: summary.warning_count == 0 && summary.error_count == 0,
        summary,
        findings,
    }
}

/// Render a human-readable Markdown report for `rsysdsl lint --format markdown`.
pub fn render_lint_markdown(report: &LintReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Architecture Lint Report — `{}`\n", report.model);
    let _ = writeln!(
        out,
        "- **Status:** {}",
        if report.clean {
            "CLEAN (0 warnings)"
        } else if report.summary.error_count > 0 {
            "RULE VIOLATIONS"
        } else {
            "SMELLS DETECTED"
        }
    );
    let _ = writeln!(
        out,
        "- **Hierarchy Metrics:** {} parts ({} abstract bases, {} specializations, {} redefinitions, {} variations, {} allocations), reuse ratio {:.1}%",
        report.summary.total_parts,
        report.summary.abstract_bases,
        report.summary.specializations,
        report.summary.redefinitions,
        report.summary.variations,
        report.summary.allocations,
        report.summary.reuse_ratio_pct
    );
    let r = &report.summary.readability;
    if r.part_defs > 0 {
        let _ = writeln!(
            out,
            "- **Readability:** {} model part defs, {:.0}% documented, composition depth {}, widest `{}` ({} usages), {:.0}% of part usages on abstract bases",
            r.part_defs, r.doc_coverage_pct, r.max_composition_depth, r.max_fanout_part, r.max_fanout, r.shared_usage_pct
        );
    }
    let _ = writeln!(
        out,
        "- **Findings:** {} error(s), {} warning(s), {} info(s), {} definition(s) inheriting sysml-std library defaults, {} state-machine review item(s), {} coherence advisory(s)\n",
        report.summary.error_count,
        report.summary.warning_count,
        report.summary.info_count,
        report.summary.inherited_std_default_count,
        report.summary.state_review_count,
        report.summary.coherence_count
    );
    if report.summary.tbd_count > 0 {
        let _ = writeln!(
            out,
            "- **TBDs (info):** {} open escape hatch(es); list them with `rsysdsl tbd`, gate them with `rsysdsl audit --maturity <phase>`\n",
            report.summary.tbd_count
        );
    }

    if report.findings.is_empty() {
        let _ = writeln!(out, "No architectural smells detected.");
    } else {
        let _ = writeln!(
            out,
            "| Severity | Code | Package | Element | Finding | Suggestion |"
        );
        let _ = writeln!(out, "| --- | --- | --- | --- | --- | --- |");
        for f in &report.findings {
            let sev = match f.severity {
                LintSeverity::Error => "error",
                LintSeverity::Warning => "warning",
                LintSeverity::Info => "info",
            };
            let _ = writeln!(
                out,
                "| {sev} | `{}` | `{}` | `{}` | {} | {} |",
                f.code,
                f.package,
                f.element,
                f.message.replace('|', "\\|"),
                f.suggestion.replace('|', "\\|")
            );
        }
    }
    out
}

fn is_library_pkg(pkg: &Package) -> bool {
    pkg.is_library
        || pkg.name.starts_with("SysmlStd")
        || pkg.name == "ISO26262Metadata"
        || pkg.name == sysml_ir::TBD_METADATA_PACKAGE
        || pkg.name == sysml_ir::CUSTOM_UNIT_METADATA_PACKAGE
}

fn collect_pkg<'a>(
    pkg: &'a Package,
    total_packages: &mut usize,
    parts: &mut Vec<(String, bool, &'a PartDef)>,
    interfaces: &mut Vec<(String, bool, &'a InterfaceDef)>,
    ports: &mut Vec<(String, bool, &'a PortDef)>,
) {
    *total_packages += 1;
    let is_lib = is_library_pkg(pkg);
    for m in &pkg.members {
        match m {
            PackageMember::Package(sub) => {
                collect_pkg(sub, total_packages, parts, interfaces, ports)
            }
            PackageMember::PartDef(p) => parts.push((pkg.name.clone(), is_lib, p)),
            PackageMember::InterfaceDef(i) => interfaces.push((pkg.name.clone(), is_lib, i)),
            PackageMember::PortDef(p) => ports.push((pkg.name.clone(), is_lib, p)),
            _ => {}
        }
    }
}

fn collect_state_defs<'a>(pkg: &'a Package, out: &mut Vec<(String, &'a StateDef)>) {
    if is_library_pkg(pkg) {
        return;
    }
    for m in &pkg.members {
        match m {
            PackageMember::Package(sub) => collect_state_defs(sub, out),
            PackageMember::StateDef(sd) => out.push((pkg.name.clone(), sd)),
            _ => {}
        }
    }
}

/// `unreachable_state`, `dead_end_state` and `overlapping_guards` for one `state def`.
fn state_machine_findings(pkg_name: &str, sd: &StateDef) -> Vec<LintFinding> {
    let mut out = Vec::new();
    if sd.states.is_empty() {
        return out;
    }
    let element = |state: &str| format!("{}.{}", sd.name, state);

    // Reachability from the initial state (only when it is known).
    if let Some(initial) = sd
        .initial_state
        .as_deref()
        .filter(|i| sd.states.iter().any(|s| s.name == *i))
    {
        let mut reached: BTreeSet<&str> = BTreeSet::from([initial]);
        let mut frontier = vec![initial];
        while let Some(cur) = frontier.pop() {
            for t in sd.transitions.iter().filter(|t| t.source == cur) {
                if reached.insert(t.target.as_str()) {
                    frontier.push(t.target.as_str());
                }
            }
        }
        for st in sd
            .states
            .iter()
            .filter(|s| !reached.contains(s.name.as_str()))
        {
            out.push(LintFinding {
                code: "unreachable_state".to_string(),
                severity: LintSeverity::Warning,
                package: pkg_name.to_string(),
                element: element(&st.name),
                message: format!(
                    "State `{}` of `{}` is not reachable from the initial state `{initial}` by any transition.",
                    st.name, sd.name
                ),
                suggestion: "Add the transition your source document describes into this state (`#[sysml::transition(on = Evt, to = ThisState)]` on a source variant), or delete the state if the source has no such mode. Do not invent a trigger to silence this.".to_string(),
            });
        }
    }

    for st in &sd.states {
        let leaves = sd
            .transitions
            .iter()
            .any(|t| t.source == st.name && t.target != st.name);
        if !leaves {
            out.push(LintFinding {
                code: "dead_end_state".to_string(),
                severity: LintSeverity::Info,
                package: pkg_name.to_string(),
                element: element(&st.name),
                message: format!(
                    "State `{}` of `{}` has no transition to another state (once entered, the machine stays there).",
                    st.name, sd.name
                ),
                suggestion: "Fine for a latched fault or final state (say so in its `///` doc). Otherwise add the exit transition from your source document (e.g. a reset or recovery event).".to_string(),
            });
        }
    }

    // Transitions sharing source state and trigger: the first matching one wins.
    let mut groups: BTreeMap<(&str, String), Vec<&sysml_ir::Transition>> = BTreeMap::new();
    for t in &sd.transitions {
        let trig = t.trigger_text().unwrap_or_else(|| "<completion>".into());
        groups.entry((t.source.as_str(), trig)).or_default().push(t);
    }
    for ((source, trig), ts) in groups {
        if ts.len() < 2 {
            continue;
        }
        let guarded = ts.iter().filter(|t| t.guard.is_some()).count();
        let unguarded = ts.len() - guarded;
        if guarded == 0 && unguarded < 2 {
            continue;
        }
        let guards: Vec<String> = ts
            .iter()
            .map(|t| match &t.guard {
                Some(g) => format!("`{g}` -> {}", t.target),
                None => format!("(no guard) -> {}", t.target),
            })
            .collect();
        out.push(LintFinding {
            code: "overlapping_guards".to_string(),
            severity: LintSeverity::Info,
            package: pkg_name.to_string(),
            element: element(source),
            message: format!(
                "{} transitions leave `{}` on `{trig}` and may be enabled together: {}.",
                ts.len(),
                source,
                guards.join("; ")
            ),
            suggestion: "Check the guards are mutually exclusive (e.g. `x > limit` vs `x <= limit`); the first transition declared wins when several are enabled. An unguarded transition shadows every later one on the same trigger.".to_string(),
        });
    }
    out
}

struct DefInfo<'a> {
    package: String,
    is_std: bool,
    is_abstract: bool,
    specializes: Vec<String>,
    attributes: &'a [sysml_ir::AttributeUsage],
}

fn collect_defs<'a>(pkg: &'a Package, out: &mut BTreeMap<String, DefInfo<'a>>) {
    let is_std = pkg.name.starts_with("SysmlStd");
    for m in &pkg.members {
        let (name, is_abstract, specializes, attributes) = match m {
            PackageMember::Package(sub) => {
                collect_defs(sub, out);
                continue;
            }
            PackageMember::PartDef(p) => (&p.name, p.is_abstract, &p.specializes, &p.attributes),
            PackageMember::ItemDef(i) => (&i.name, i.is_abstract, &i.specializes, &i.attributes),
            PackageMember::PortDef(p) => (&p.name, p.is_abstract, &p.specializes, &p.attributes),
            PackageMember::InterfaceDef(i) => {
                (&i.name, i.is_abstract, &i.specializes, &i.attributes)
            }
            _ => continue,
        };
        out.entry(name.clone()).or_insert(DefInfo {
            package: pkg.name.clone(),
            is_std,
            is_abstract,
            specializes: specializes.iter().map(|s| last(s).to_string()).collect(),
            attributes: attributes.as_slice(),
        });
    }
}

/// `inherited_std_default`: for every concrete model definition that specializes a sysml-std
/// element, list the numeric std attribute defaults it inherits without redefining them.
fn inherited_std_defaults(model: &Model) -> Vec<LintFinding> {
    let mut defs: BTreeMap<String, DefInfo> = BTreeMap::new();
    for pkg in &model.packages {
        collect_defs(pkg, &mut defs);
    }
    let mut findings = Vec::new();
    for (name, d) in &defs {
        if d.is_std || d.is_abstract {
            continue;
        }
        // Names already given a value by a closer (model-side or more specific std) definition.
        let mut resolved: BTreeSet<String> = BTreeSet::new();
        let mut inherited: Vec<String> = Vec::new();
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut queue: std::collections::VecDeque<String> = [name.clone()].into();
        while let Some(cur) = queue.pop_front() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            let Some(info) = defs.get(&cur) else { continue };
            for a in info.attributes {
                let mut names: Vec<String> = a.name.iter().cloned().collect();
                names.extend(a.redefines.iter().map(|r| last(r).to_string()));
                let Some(primary) = names.first().cloned() else {
                    continue;
                };
                if info.is_std && !resolved.contains(&primary) {
                    if let Some(v) = a.value.as_deref().map(str::trim) {
                        if v.parse::<f64>().is_ok() {
                            let unit = a
                                .unit
                                .as_deref()
                                .map(|u| format!(" [{u}]"))
                                .unwrap_or_default();
                            inherited.push(format!("{primary} = {v}{unit} (from {cur})"));
                        }
                    }
                }
                resolved.extend(names);
            }
            queue.extend(info.specializes.iter().cloned());
        }
        if inherited.is_empty() {
            continue;
        }
        findings.push(LintFinding {
            code: "inherited_std_default".to_string(),
            severity: LintSeverity::Info,
            package: d.package.clone(),
            element: name.clone(),
            message: format!(
                "`{name}` inherits {} numeric sysml-std library default(s) it does not redefine: {}.",
                inherited.len(),
                inherited.join("; ")
            ),
            suggestion: "Library defaults are generic placeholders, not values from your source. Redefine each one your source document specifies (`#[sysml::attr(redefines = \"mainsFrequency\", default = ..., unit = \"Hz\")]`); blank each one your source leaves open with `#[sysml::attr(redefines = \"...\", tbd_value = \"reason\", unit = \"...\")]` (a counted TBD); leave the rest only if the value is genuinely irrelevant to the model.".to_string(),
        });
    }
    findings
}

/// New (non-redefining) named attributes of a part: name -> unit.
fn new_attributes(p: &PartDef) -> BTreeMap<String, Option<String>> {
    p.attributes
        .iter()
        .filter(|a| a.redefines.is_empty())
        .filter_map(|a| a.name.clone().map(|n| (n, a.unit.clone())))
        .collect()
}

/// Lower-case camelCase / snake_case word tokens (`flowRateP7` -> `flow`, `rate`, `p7`).
fn name_tokens(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in name.chars() {
        if ch == '_' || ch == '-' || ch == ' ' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        cur.push(ch.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `count_attribute_instead_of_multiplicity` (see module docs): an attribute such as
/// `impellerCount` / `numberOfImpellers` next to a single-valued part usage `impeller: Impeller`.
fn count_attribute_findings(parts: &[(String, bool, &PartDef)]) -> Vec<LintFinding> {
    const COUNT_WORDS: [&str; 4] = ["count", "number", "num", "qty"];
    let singular = |t: &str| -> String {
        t.strip_suffix("es")
            .filter(|b| {
                b.ends_with('s') || b.ends_with('x') || b.ends_with("ch") || b.ends_with("sh")
            })
            .or_else(|| t.strip_suffix('s').filter(|b| !b.ends_with('s')))
            .unwrap_or(t)
            .to_string()
    };
    let mut findings = Vec::new();
    for (pkg, is_lib, p) in parts {
        if *is_lib {
            continue;
        }
        for a in &p.attributes {
            let Some(aname) = &a.name else { continue };
            let toks = name_tokens(aname);
            if !toks.iter().any(|t| COUNT_WORDS.contains(&t.as_str())) {
                continue;
            }
            let subject: Vec<String> = toks
                .iter()
                .filter(|t| {
                    !COUNT_WORDS.contains(&t.as_str()) && !matches!(t.as_str(), "of" | "per")
                })
                .map(|t| singular(t))
                .collect();
            if subject.is_empty() {
                continue;
            }
            let usage = p.parts.iter().find(|u| {
                u.multiplicity.is_none()
                    && std::iter::once(u.name.clone().unwrap_or_default())
                        .chain(u.type_names.iter().map(|t| last(t).to_string()))
                        .any(|n| {
                            let ut: Vec<String> =
                                name_tokens(&n).iter().map(|t| singular(t)).collect();
                            !ut.is_empty() && ut == subject
                        })
            });
            let Some(u) = usage else { continue };
            let uname = u.name.clone().unwrap_or_default();
            findings.push(LintFinding {
                code: "count_attribute_instead_of_multiplicity".to_string(),
                severity: LintSeverity::Warning,
                package: pkg.clone(),
                element: format!("{}.{}", p.name, aname),
                message: format!(
                    "`{}` stores `{aname}` as a number beside the single part usage `{uname}`: the model shows one `{}` where the system has several.",
                    p.name,
                    u.type_names.first().map(|t| last(t)).unwrap_or("part")
                ),
                suggestion: format!(
                    "Put the count on the usage as a multiplicity and drop the attribute: `#[sysml::part] pub {}: [{}; <n>]` (array length sets `[<n>]` automatically; add `mult = \"<min>..<max>\"` only for a range), with the `/// Source:` line of the count above it.",
                    to_snake(&uname),
                    u.type_names.first().map(|t| last(t)).unwrap_or("Part")
                ),
            });
        }
    }
    findings
}

/// An attribute, as (name, unit).
type NameAndUnit = (String, Option<String>);
/// Who declares it: (child of the base, the part itself).
type ChildAndPart = (String, String);

/// `renamed_inherited_attribute` and `repeated_sibling_attribute` (see module docs).
fn attribute_reuse_findings(
    parts: &[(String, bool, &PartDef)],
    part_parents: &BTreeMap<String, Vec<String>>,
) -> Vec<LintFinding> {
    let mut findings = Vec::new();
    let by_name: BTreeMap<&str, (&str, bool, &PartDef)> = parts
        .iter()
        .map(|(pkg, is_lib, p)| (p.name.as_str(), (pkg.as_str(), *is_lib, *p)))
        .collect();
    let is_model = |n: &str| by_name.get(n).is_some_and(|(_, lib, _)| !*lib);

    // Every attribute name a part sees from its ancestors (owned or redefined there).
    let inherited_names = |name: &str| -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for anc in ancestors(name, part_parents) {
            if let Some((_, _, p)) = by_name.get(anc.as_str()) {
                for a in &p.attributes {
                    if let Some(n) = &a.name {
                        names.insert(n.clone());
                    }
                    names.extend(a.redefines.iter().map(|r| last(r).to_string()));
                }
            }
        }
        names
    };

    // renamed_inherited_attribute
    for (pkg, is_lib, p) in parts {
        if *is_lib || p.specializes.is_empty() {
            continue;
        }
        let anc: BTreeSet<String> = ancestors(&p.name, part_parents);
        let mut context_tokens: BTreeSet<String> = name_tokens(&p.name).into_iter().collect();
        for a in &anc {
            context_tokens.extend(name_tokens(a));
        }
        let redefined_here: BTreeSet<String> = p
            .attributes
            .iter()
            .flat_map(|a| a.redefines.iter().map(|r| last(r).to_string()))
            .collect();
        let mut inherited: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
        for a in anc.iter().filter(|a| is_model(a)) {
            if let Some((_, _, ap)) = by_name.get(a.as_str()) {
                for (n, u) in new_attributes(ap) {
                    inherited.entry(n).or_insert((a.clone(), u));
                }
            }
        }
        for (new_name, unit) in new_attributes(p) {
            let toks = name_tokens(&new_name);
            for (inh_name, (owner, inh_unit)) in &inherited {
                if *inh_name == new_name || redefined_here.contains(inh_name) || *inh_unit != unit {
                    continue;
                }
                let itoks = name_tokens(inh_name);
                if itoks.is_empty() || itoks.len() >= toks.len() {
                    continue;
                }
                let hit =
                    (0..=toks.len() - itoks.len()).find(|&i| toks[i..i + itoks.len()] == itoks[..]);
                let Some(i) = hit else { continue };
                let extra: Vec<&String> = toks[..i]
                    .iter()
                    .chain(toks[i + itoks.len()..].iter())
                    .collect();
                if extra.iter().all(|t| context_tokens.contains(*t)) {
                    findings.push(LintFinding {
                        code: "renamed_inherited_attribute".to_string(),
                        severity: LintSeverity::Warning,
                        package: pkg.clone(),
                        element: format!("{}.{}", p.name, new_name),
                        message: format!(
                            "`{}` declares `{new_name}` beside the inherited `{owner}::{inh_name}` (same unit{}): the part now carries two values for one property.",
                            p.name,
                            unit.as_deref().map(|u| format!(" [{u}]")).unwrap_or_default()
                        ),
                        suggestion: format!(
                            "Redefine the inherited attribute instead of adding a renamed copy: `#[sysml::attr(redefines = \"{inh_name}\", default = ..., unit = \"{}\")] pub {}: ...` (or `tbd_value = \"reason\"` when the source gives no value for `{}`).",
                            unit.as_deref().unwrap_or("..."),
                            to_snake(&new_name),
                            p.name
                        ),
                    });
                    break;
                }
            }
        }
    }

    // repeated_sibling_attribute
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (child, ps) in part_parents {
        if !is_model(child) {
            continue;
        }
        for par in ps {
            children.entry(par.clone()).or_default().push(child.clone());
        }
    }
    let subtree = |root: &str| -> Vec<String> {
        let mut out = vec![root.to_string()];
        let mut i = 0;
        while i < out.len() {
            if let Some(cs) = children.get(&out[i]) {
                for c in cs {
                    if !out.contains(c) {
                        out.push(c.clone());
                    }
                }
            }
            i += 1;
        }
        out
    };
    for (anc_name, kids) in &children {
        if !is_model(anc_name) || kids.len() < 2 {
            continue;
        }
        let Some((pkg, _, anc_def)) = by_name.get(anc_name.as_str()) else {
            continue;
        };
        // Products of a product line state their own values (a destination) on purpose.
        if anc_def.pl.is_some() {
            continue;
        }
        let mut seen_on_anc = inherited_names(anc_name);
        seen_on_anc.extend(anc_def.attributes.iter().filter_map(|a| a.name.clone()));
        // Who declares the attribute: the branch child, and the part itself.
        let mut decl: BTreeMap<NameAndUnit, Vec<ChildAndPart>> = BTreeMap::new();
        for kid in kids {
            for member in subtree(kid) {
                if let Some((_, false, mp)) = by_name.get(member.as_str()) {
                    for (n, u) in new_attributes(mp) {
                        decl.entry((n, u))
                            .or_default()
                            .push((kid.clone(), member.clone()));
                    }
                }
            }
        }
        let mut repeated: Vec<String> = Vec::new();
        let mut where_: BTreeSet<String> = BTreeSet::new();
        for ((n, _), sites) in &decl {
            let branches: BTreeSet<&String> = sites.iter().map(|(b, _)| b).collect();
            if branches.len() >= 2 && !seen_on_anc.contains(n) {
                repeated.push(n.clone());
                where_.extend(sites.iter().map(|(_, m)| m.clone()));
            }
        }
        if repeated.is_empty() {
            continue;
        }
        let shown: Vec<&String> = repeated.iter().take(8).collect();
        let more = if repeated.len() > 8 {
            format!(" (+{} more)", repeated.len() - 8)
        } else {
            String::new()
        };
        findings.push(LintFinding {
            code: "repeated_sibling_attribute".to_string(),
            severity: LintSeverity::Warning,
            package: pkg.to_string(),
            element: anc_name.clone(),
            message: format!(
                "{} attribute(s) are declared separately in {} specializations of `{anc_name}` but not on `{anc_name}`: {}{more}.",
                repeated.len(),
                where_.iter().cloned().collect::<Vec<_>>().join(", "),
                shown.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ")
            ),
            suggestion: format!(
                "Declare each once on `{anc_name}` (`#[sysml::attr(default = ..., unit = \"...\")]`, or `tbd_value = \"varies by variant\"`) and give each specialization `#[sysml::attr(redefines = \"{}\", default = ..., unit = \"...\")]` with its own value.",
                repeated[0]
            ),
        });
    }
    findings
}

/// `repeated_sibling_part` (see module docs): shared components that belong on the common base.
fn part_reuse_findings(
    parts: &[(String, bool, &PartDef)],
    part_parents: &BTreeMap<String, Vec<String>>,
) -> Vec<LintFinding> {
    let mut findings = Vec::new();
    let by_name: BTreeMap<&str, (&str, bool, &PartDef)> = parts
        .iter()
        .map(|(pkg, is_lib, p)| (p.name.as_str(), (pkg.as_str(), *is_lib, *p)))
        .collect();
    let is_model = |n: &str| by_name.get(n).is_some_and(|(_, lib, _)| !*lib);
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (child, ps) in part_parents {
        if !is_model(child) {
            continue;
        }
        for par in ps {
            children.entry(par.clone()).or_default().push(child.clone());
        }
    }
    let subtree = |root: &str| -> Vec<String> {
        let mut out = vec![root.to_string()];
        let mut i = 0;
        while i < out.len() {
            if let Some(cs) = children.get(&out[i]) {
                for c in cs {
                    if !out.contains(c) {
                        out.push(c.clone());
                    }
                }
            }
            i += 1;
        }
        out
    };
    // Simple type names of the part usages a definition owns (new usages only: redefinitions and
    // subsettings refine an inherited usage and are not repeats).
    let own_usage_types = |p: &PartDef| -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for u in &p.parts {
            if !u.redefines.is_empty() || !u.subsets.is_empty() {
                continue;
            }
            for t in &u.type_names {
                out.entry(last(t).to_string())
                    .or_insert_with(|| u.name.clone().unwrap_or_else(|| to_snake(last(t))));
            }
        }
        out
    };
    for (anc_name, kids) in &children {
        if !is_model(anc_name) || kids.len() < 2 {
            continue;
        }
        let Some((pkg, _, anc_def)) = by_name.get(anc_name.as_str()) else {
            continue;
        };
        // In a product line, features and products differ from the core on purpose: the
        // product-line rules (PL003/PL004/PL008) judge what they add.
        if anc_def.pl.is_some() {
            continue;
        }
        // Types the ancestor (or its own ancestors) already owns a usage of.
        let mut on_anc: BTreeSet<String> = own_usage_types(anc_def).into_keys().collect();
        // A usage typed by the base itself, one of its ancestors or one of its own specializations is
        // composition along the hierarchy (a tool holding its base unit), not a shared component.
        on_anc.insert(anc_name.clone());
        on_anc.extend(ancestors(anc_name, part_parents));
        on_anc.extend(subtree(anc_name));
        for a in ancestors(anc_name, part_parents) {
            if let Some((_, _, ap)) = by_name.get(a.as_str()) {
                on_anc.extend(own_usage_types(ap).into_keys());
            }
        }
        // type -> (branches declaring it, declaring parts, a usage name)
        let mut decl: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>, String)> =
            BTreeMap::new();
        for kid in kids {
            for member in subtree(kid) {
                if let Some((_, false, mp)) = by_name.get(member.as_str()) {
                    for (ty, uname) in own_usage_types(mp) {
                        let e = decl
                            .entry(ty)
                            .or_insert_with(|| (BTreeSet::new(), BTreeSet::new(), uname));
                        e.0.insert(kid.clone());
                        e.1.insert(member.clone());
                    }
                }
            }
        }
        let mut in_all: Vec<(String, String, BTreeSet<String>)> = Vec::new();
        let mut in_some: Vec<(String, String, BTreeSet<String>)> = Vec::new();
        for (ty, (branches, members, uname)) in decl {
            if branches.len() < 2 || on_anc.contains(&ty) {
                continue;
            }
            if branches.len() == kids.len() {
                in_all.push((ty, uname, members));
            } else {
                in_some.push((ty, uname, members));
            }
        }
        for (list, severity, scope) in [
            (&in_all, LintSeverity::Warning, "every specialization"),
            (&in_some, LintSeverity::Info, "several specializations"),
        ] {
            if list.is_empty() {
                continue;
            }
            let shown: Vec<String> = list
                .iter()
                .take(8)
                .map(|(t, u, _)| format!("`{u}: {t}`"))
                .collect();
            let more = if list.len() > 8 {
                format!(" (+{} more)", list.len() - 8)
            } else {
                String::new()
            };
            let where_: BTreeSet<String> = list
                .iter()
                .flat_map(|(_, _, m)| m.iter().cloned())
                .collect();
            let (t0, u0, _) = &list[0];
            let suggestion = if severity == LintSeverity::Warning {
                format!(
                    "Every variant has these parts, so they are common: declare each once on `{anc_name}` (`#[sysml::part] pub {}: {t0}`, or `#[sysml::part(mult = \"<n>\")] pub {}: [{t0}; <n>]` when the source gives a count) and delete the copies; a variant whose count differs redefines the inherited usage (`#[sysml::part(redefines = \"{u0}\", mult = \"<n>\")]`) and the base states the range of counts (`mult = \"<min>..<max>\"`), since a redefinition may only narrow it.",
                    to_snake(u0),
                    to_snake(u0)
                )
            } else {
                format!(
                    "Check the source: if the variants without it really lack it, keep it variant-specific; if the sources just do not repeat it per variant, declare it once on `{anc_name}` (or on an intermediate base shared by the variants that have it)."
                )
            };
            findings.push(LintFinding {
                code: "repeated_sibling_part".to_string(),
                severity,
                package: pkg.to_string(),
                element: anc_name.clone(),
                message: format!(
                    "{} part usage(s) are declared separately in {scope} of `{anc_name}` ({}) but not on `{anc_name}`: {}{more}.",
                    list.len(),
                    where_.into_iter().collect::<Vec<_>>().join(", "),
                    shown.join(", ")
                ),
                suggestion,
            });
        }
    }
    findings
}

/// `wide_part` / `missing_doc` findings and the [`ReadabilityMetrics`] summary.
fn readability_findings(
    parts: &[(String, bool, &PartDef)],
    so_far: &[LintFinding],
) -> (ReadabilityMetrics, Vec<LintFinding>) {
    let model: Vec<&(String, bool, &PartDef)> = parts.iter().filter(|(_, lib, _)| !*lib).collect();
    let mut m = ReadabilityMetrics {
        part_defs: model.len(),
        ..Default::default()
    };
    let mut findings = Vec::new();
    if model.is_empty() {
        return (m, findings);
    }
    let by_name: BTreeMap<&str, &PartDef> = model
        .iter()
        .map(|(_, _, p)| (p.name.as_str(), *p))
        .collect();
    let documented = model
        .iter()
        .filter(|(_, _, p)| p.doc.as_deref().is_some_and(|d| !d.trim().is_empty()))
        .count();
    m.doc_coverage_pct = documented as f64 * 100.0 / model.len() as f64;
    // Shared definitions: abstract bases plus any reusable concrete component referenced by them.
    let mut shared_defs: BTreeSet<&str> = model
        .iter()
        .filter(|(_, _, p)| p.is_abstract)
        .map(|(_, _, p)| p.name.as_str())
        .collect();
    let mut work: Vec<&str> = shared_defs.iter().copied().collect();
    while let Some(cur) = work.pop() {
        if let Some(p) = by_name.get(cur) {
            for u in &p.parts {
                for t in &u.type_names {
                    let s = last(t);
                    if by_name.contains_key(s) && shared_defs.insert(s) {
                        work.push(s);
                    }
                }
            }
        }
    }
    let (mut shared, mut total) = (0usize, 0usize);
    for (_, _, p) in &model {
        total += p.parts.len();
        if shared_defs.contains(p.name.as_str()) {
            shared += p.parts.len();
        }
        if p.parts.len() > m.max_fanout {
            m.max_fanout = p.parts.len();
            m.max_fanout_part = p.name.clone();
        }
    }
    m.shared_usage_pct = if total == 0 {
        0.0
    } else {
        shared as f64 * 100.0 / total as f64
    };
    fn depth<'a>(
        name: &str,
        by_name: &BTreeMap<&'a str, &'a PartDef>,
        stack: &mut Vec<String>,
    ) -> usize {
        let Some(p) = by_name.get(name) else { return 0 };
        if stack.iter().any(|s| s == name) {
            return 0; // recursive composition: do not loop
        }
        stack.push(name.to_string());
        let d = 1 + p
            .parts
            .iter()
            .flat_map(|u| u.type_names.iter())
            .map(|t| depth(last(t), by_name, stack))
            .max()
            .unwrap_or(0);
        stack.pop();
        d
    }
    m.max_composition_depth = model
        .iter()
        .map(|(_, _, p)| depth(&p.name, &by_name, &mut Vec::new()))
        .max()
        .unwrap_or(0);
    let flat: BTreeSet<&str> = so_far
        .iter()
        .filter(|f| f.code == "flat_god_assembly")
        .map(|f| f.element.as_str())
        .collect();
    for (pkg, _, p) in &model {
        if p.parts.len() > 9 && !flat.contains(p.name.as_str()) {
            findings.push(LintFinding {
                code: "wide_part".to_string(),
                severity: LintSeverity::Info,
                package: pkg.clone(),
                element: p.name.clone(),
                message: format!("`{}` owns {} part usages directly; a reader sees one long list.", p.name, p.parts.len()),
                suggestion: "Group related usages into subsystem parts (by function or by interface) so each level shows a handful of boxes.".to_string(),
            });
        }
    }
    let mut undocumented_by_pkg: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (pkg, _, p) in &model {
        if p.doc.as_deref().is_none_or(|d| d.trim().is_empty()) {
            undocumented_by_pkg
                .entry(pkg.as_str())
                .or_default()
                .push(p.name.as_str());
        }
    }
    for (pkg, undocumented) in undocumented_by_pkg {
        let shown: Vec<&str> = undocumented.iter().take(10).copied().collect();
        let more = if undocumented.len() > 10 {
            format!(" (+{} more)", undocumented.len() - 10)
        } else {
            String::new()
        };
        findings.push(LintFinding {
            code: "missing_doc".to_string(),
            severity: LintSeverity::Info,
            package: pkg.to_string(),
            element: shown.join(", "),
            message: format!("{} part definition(s) have no doc comment: {}{more}.", undocumented.len(), shown.join(", ")),
            suggestion: "Add a one-line `///` comment above each saying what the part is (it becomes the SysML `doc`).".to_string(),
        });
    }
    (m, findings)
}

/// `orphan_part_def`: concrete non-library part definitions that are neither composed as a part
/// usage nor specialized by another part (more than one top-level context root).
fn orphan_part_findings(
    parts: &[(String, bool, &PartDef)],
    part_parents: &BTreeMap<String, Vec<String>>,
    model: &Model,
) -> Vec<LintFinding> {
    let mut used: BTreeSet<String> = BTreeSet::new();
    fn collect_usage_types(u: &sysml_ir::PartUsage, used: &mut BTreeSet<String>) {
        for t in &u.type_names {
            used.insert(last(t).to_string());
        }
        for sub in &u.nested_parts {
            collect_usage_types(sub, used);
        }
        for por in &u.portions {
            for sub in &por.parts {
                collect_usage_types(sub, used);
            }
        }
    }
    fn walk_pkg(pkg: &Package, used: &mut BTreeSet<String>) {
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk_pkg(sub, used),
                PackageMember::PartDef(p) => {
                    for u in &p.parts {
                        collect_usage_types(u, used);
                    }
                    for v in &p.variants {
                        used.insert(last(&v.type_name).to_string());
                    }
                }
                PackageMember::PartUsage(u) => collect_usage_types(u, used),
                _ => {}
            }
        }
    }
    for pkg in &model.packages {
        if !pkg.is_library {
            walk_pkg(pkg, &mut used);
        }
    }
    for parents in part_parents.values() {
        for p in parents {
            used.insert(last(p).to_string());
        }
    }
    let orphans: Vec<(&str, &str)> = parts
        .iter()
        .filter(|(_, is_lib, p)| {
            !*is_lib
                && !p.is_abstract
                && !p.is_variation
                && !used.contains(&p.name)
                // Products are the roots of a product line, one per product.
                && !p.pl.as_ref().is_some_and(|m| m.role == sysml_ir::PlRole::Product)
        })
        .map(|(pkg, _, p)| (pkg.as_str(), p.name.as_str()))
        .collect();
    if orphans.len() <= 1 {
        return Vec::new();
    }
    let names: Vec<&str> = orphans.iter().map(|(_, n)| *n).collect();
    vec![LintFinding {
        code: "orphan_part_def".to_string(),
        severity: LintSeverity::Info,
        package: orphans[0].0.to_string(),
        element: names.join(", "),
        message: format!(
            "{} concrete part definitions are neither composed as a part usage nor specialized (only one top-level context root is expected): {}.",
            names.len(),
            names.join(", ")
        ),
        suggestion: "Compose these parts inside the single top-level context assembly, or specialize them from a shared base.".to_string(),
    }]
}

/// `unconnected_port`: model parts declare ports and compose assemblies, yet have zero connections.
fn unconnected_port_findings(
    parts: &[(String, bool, &PartDef)],
    model: &Model,
) -> Vec<LintFinding> {
    let model_parts: Vec<&(String, bool, &PartDef)> =
        parts.iter().filter(|(_, lib, _)| !*lib).collect();
    let port_parts: Vec<&str> = model_parts
        .iter()
        .filter(|(_, _, p)| !p.ports.is_empty())
        .map(|(_, _, p)| p.name.as_str())
        .collect();
    if port_parts.is_empty() {
        return Vec::new();
    }
    let has_assembly = model_parts.iter().any(|(_, _, p)| !p.parts.is_empty());
    if !has_assembly {
        return Vec::new();
    }
    fn pkg_has_connection(pkg: &Package) -> bool {
        if pkg.is_library {
            return false;
        }
        pkg.members.iter().any(|m| match m {
            PackageMember::Package(sub) => pkg_has_connection(sub),
            PackageMember::PartDef(p) => !p.connections.is_empty() || !p.flows.is_empty(),
            PackageMember::PartUsage(u) => !u.connections.is_empty() || !u.flows.is_empty(),
            _ => false,
        })
    }
    if model.packages.iter().any(pkg_has_connection) {
        return Vec::new();
    }
    let shown: Vec<&str> = port_parts.iter().take(6).copied().collect();
    vec![LintFinding {
        code: "unconnected_port".to_string(),
        severity: LintSeverity::Info,
        package: model_parts[0].0.clone(),
        element: shown.join(", "),
        message: format!(
            "{} part(s) declare ports ({}) but the model has 0 connections; diagrams will show disconnected boxes.",
            port_parts.len(),
            shown.join(", ")
        ),
        suggestion: "Wire key flows in the owning assembly with `#[sysml::connect(interface = ..., name = \"...\", from = a.port, to = b.port)]`.".to_string(),
    }]
}

fn to_snake(name: &str) -> String {
    name_tokens(name).join("_")
}

fn part_feature_signature(p: &PartDef) -> BTreeSet<String> {
    let mut sig = BTreeSet::new();
    for a in &p.attributes {
        if let Some(name) = &a.name {
            sig.insert(format!("attr:{name}"));
        }
    }
    for port in &p.ports {
        sig.insert(format!("port:{}", port.name));
    }
    sig
}

fn ancestors(name: &str, parents: &BTreeMap<String, Vec<String>>) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let mut stack = vec![name.to_string()];
    while let Some(cur) = stack.pop() {
        if let Some(ps) = parents.get(&cur) {
            for p in ps {
                if visited.insert(p.clone()) {
                    stack.push(p.clone());
                }
            }
        }
    }
    visited
}

fn shares_ancestor(a: &str, b: &str, parents: &BTreeMap<String, Vec<String>>) -> bool {
    let anc_a = ancestors(a, parents);
    let anc_b = ancestors(b, parents);
    anc_a.contains(b) || anc_b.contains(a) || !anc_a.is_disjoint(&anc_b)
}

fn is_dimensionless_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "ratio",
        "efficiency",
        "factor",
        "coeff",
        "albedo",
        "emissivity",
        "index",
        "count",
        "num",
        "fraction",
        "percent",
        "pct",
        "gain",
        "duty",
        "teeth",
        "gears",
        "stages",
        "channels",
        "eccentricity",
        "db",
        "decibel",
        "noise",
        "sound",
        "ph",
        "cop",
        "margin",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn normalize_req_ref(raw: &str) -> String {
    raw.trim()
        .split("::")
        .map(|s| s.trim().trim_matches('\''))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("::")
}

fn collect_nonlib_reqs<'a>(
    pkg: &'a Package,
    req_defs: &mut Vec<(String, &'a RequirementDef)>,
    req_usages: &mut Vec<(String, &'a RequirementUsage)>,
    satisfies: &mut Vec<(String, &'a SatisfyStmt)>,
    verifies: &mut Vec<(String, &'a VerifyStmt)>,
) {
    if is_library_pkg(pkg) {
        return;
    }
    let pkg_name = pkg.name.clone();
    fn walk_req_usage<'a>(
        pkg_name: &str,
        ru: &'a RequirementUsage,
        req_usages: &mut Vec<(String, &'a RequirementUsage)>,
        satisfies: &mut Vec<(String, &'a SatisfyStmt)>,
        verifies: &mut Vec<(String, &'a VerifyStmt)>,
    ) {
        req_usages.push((pkg_name.to_string(), ru));
        for s in &ru.satisfies {
            satisfies.push((pkg_name.to_string(), s));
        }
        for v in &ru.verifies {
            verifies.push((pkg_name.to_string(), v));
        }
        for nested in &ru.nested_requirements {
            walk_req_usage(pkg_name, nested, req_usages, satisfies, verifies);
        }
    }
    fn walk_portion<'a>(
        pkg_name: &str,
        po: &'a PortionUsage,
        req_usages: &mut Vec<(String, &'a RequirementUsage)>,
        satisfies: &mut Vec<(String, &'a SatisfyStmt)>,
        verifies: &mut Vec<(String, &'a VerifyStmt)>,
    ) {
        for sub in &po.parts {
            walk_part_usage(pkg_name, sub, req_usages, satisfies, verifies);
        }
        for child in &po.portions {
            walk_portion(pkg_name, child, req_usages, satisfies, verifies);
        }
    }
    fn walk_part_usage<'a>(
        pkg_name: &str,
        u: &'a PartUsage,
        req_usages: &mut Vec<(String, &'a RequirementUsage)>,
        satisfies: &mut Vec<(String, &'a SatisfyStmt)>,
        verifies: &mut Vec<(String, &'a VerifyStmt)>,
    ) {
        for s in &u.satisfies {
            satisfies.push((pkg_name.to_string(), s));
        }
        for ru in &u.requirements {
            walk_req_usage(pkg_name, ru, req_usages, satisfies, verifies);
        }
        for sub in &u.nested_parts {
            walk_part_usage(pkg_name, sub, req_usages, satisfies, verifies);
        }
        for po in &u.portions {
            walk_portion(pkg_name, po, req_usages, satisfies, verifies);
        }
    }
    for m in &pkg.members {
        match m {
            PackageMember::Package(sub) => {
                collect_nonlib_reqs(sub, req_defs, req_usages, satisfies, verifies);
            }
            PackageMember::RequirementDef(r) => {
                req_defs.push((pkg_name.clone(), r));
                for ru in &r.nested_requirements {
                    walk_req_usage(&pkg_name, ru, req_usages, satisfies, verifies);
                }
            }
            PackageMember::RequirementUsage(ru) => {
                walk_req_usage(&pkg_name, ru, req_usages, satisfies, verifies);
            }
            PackageMember::PartDef(p) => {
                for s in &p.satisfies {
                    satisfies.push((pkg_name.clone(), s));
                }
                for v in &p.verifies {
                    verifies.push((pkg_name.clone(), v));
                }
                for ru in &p.requirements {
                    walk_req_usage(&pkg_name, ru, req_usages, satisfies, verifies);
                }
                for u in &p.parts {
                    walk_part_usage(&pkg_name, u, req_usages, satisfies, verifies);
                }
            }
            PackageMember::PartUsage(u) => {
                walk_part_usage(&pkg_name, u, req_usages, satisfies, verifies);
            }
            PackageMember::VerificationDef(v) => {
                for vr in &v.verifies {
                    verifies.push((pkg_name.clone(), vr));
                }
            }
            PackageMember::Satisfy(s) => {
                satisfies.push((pkg_name.clone(), s));
            }
            _ => {}
        }
    }
}

fn req_matches(
    qualified: &BTreeSet<String>,
    unqualified: &BTreeSet<String>,
    pkg_name: &str,
    rdef: &RequirementDef,
) -> bool {
    qualified.contains(&format!("{pkg_name}::{}", rdef.name))
        || unqualified.contains(&rdef.name)
        || rdef
            .short_name
            .as_deref()
            .map(last)
            .is_some_and(|s| !s.is_empty() && unqualified.contains(s))
}

/// `paper_satisfy` and `tautological_requirement` checks across non-library requirements.
fn requirement_coherence_findings(model: &Model) -> Vec<LintFinding> {
    let mut req_defs = Vec::new();
    let mut req_usages = Vec::new();
    let mut satisfies = Vec::new();
    let mut verifies = Vec::new();
    for pkg in &model.packages {
        collect_nonlib_reqs(
            pkg,
            &mut req_defs,
            &mut req_usages,
            &mut satisfies,
            &mut verifies,
        );
    }

    let def_qnames: BTreeSet<String> = req_defs
        .iter()
        .map(|(pkg, r)| format!("{pkg}::{}", r.name))
        .collect();
    let mut usage_to_def_qualified: BTreeMap<String, String> = BTreeMap::new();
    let mut usage_to_def_by_simple: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (pkg, ru) in &req_usages {
        let Some(ty) = &ru.type_name else { continue };
        let norm_ty = normalize_req_ref(ty);
        if norm_ty.is_empty() {
            continue;
        }
        let resolved_ty = if norm_ty.contains("::") {
            norm_ty
        } else {
            let candidate = format!("{pkg}::{norm_ty}");
            if def_qnames.contains(&candidate) {
                candidate
            } else {
                norm_ty
            }
        };
        usage_to_def_qualified.insert(format!("{pkg}::{}", ru.name), resolved_ty.clone());
        usage_to_def_by_simple
            .entry(ru.name.clone())
            .or_default()
            .push(resolved_ty);
    }

    let record_target = |stmt_pkg: &str,
                         raw: &str,
                         qualified: &mut BTreeSet<String>,
                         unqualified: &mut BTreeSet<String>| {
        let norm = normalize_req_ref(raw);
        if norm.is_empty() {
            return;
        }
        let insert_key = |key: &str, q: &mut BTreeSet<String>, u: &mut BTreeSet<String>| {
            if key.contains("::") {
                q.insert(key.to_string());
            } else {
                u.insert(last(key).to_string());
            }
        };
        insert_key(&norm, qualified, unqualified);
        if norm.contains("::") {
            if let Some(def_target) = usage_to_def_qualified.get(&norm) {
                insert_key(def_target, qualified, unqualified);
            }
        } else if let Some(def_target) = usage_to_def_qualified.get(&format!("{stmt_pkg}::{norm}"))
        {
            insert_key(def_target, qualified, unqualified);
        } else if let Some(targets) = usage_to_def_by_simple.get(&norm) {
            if targets.len() == 1 {
                insert_key(&targets[0], qualified, unqualified);
            }
        }
    };

    let mut satisfied_qualified = BTreeSet::new();
    let mut satisfied_unqualified = BTreeSet::new();
    let mut bound_qualified = BTreeSet::new();
    let mut bound_unqualified = BTreeSet::new();
    for (stmt_pkg, s) in satisfies {
        record_target(
            &stmt_pkg,
            &s.requirement,
            &mut satisfied_qualified,
            &mut satisfied_unqualified,
        );
        if !s.bindings.is_empty() {
            record_target(
                &stmt_pkg,
                &s.requirement,
                &mut bound_qualified,
                &mut bound_unqualified,
            );
        }
    }

    let mut verified_qualified = BTreeSet::new();
    let mut verified_unqualified = BTreeSet::new();
    for (stmt_pkg, v) in verifies {
        record_target(
            &stmt_pkg,
            &v.requirement,
            &mut verified_qualified,
            &mut verified_unqualified,
        );
    }

    let mut findings = Vec::new();
    for (pkg_name, rdef) in req_defs {
        if rdef.is_abstract || rdef.require_constraints.is_empty() {
            continue;
        }
        let has_binding = req_matches(&bound_qualified, &bound_unqualified, &pkg_name, rdef);
        let is_satisfied = req_matches(
            &satisfied_qualified,
            &satisfied_unqualified,
            &pkg_name,
            rdef,
        );
        let is_verified = req_matches(&verified_qualified, &verified_unqualified, &pkg_name, rdef);

        if is_satisfied && !has_binding && !is_verified {
            findings.push(LintFinding {
                code: "paper_satisfy".to_string(),
                severity: LintSeverity::Info,
                package: pkg_name.clone(),
                element: rdef.name.clone(),
                message: format!(
                    "Constrained requirement `{}` has a `satisfy` link with 0 `bind(...)` design bindings and 0 `verify` links (design/test blast radius = 0), so changing design parameters cannot affect its verdict.",
                    rdef.name
                ),
                suggestion: "Add `bind(req_attr = self.path)` / `bind(req_attr = budget(role))` on `#[sysml::satisfy]` or link a `#[sysml::verification]` case with `#[sysml::verify]`.".to_string(),
            });
        }

        let ev = crate::evidence::analyze_requirement(rdef);
        let has_tbd_or_unvalued = rdef.attributes.iter().any(|a| {
            a.tbd.iter().any(|t| matches!(t.kind, TbdKind::Value))
                || a.value.as_deref().is_none_or(|v| v.trim().is_empty())
        });
        let has_literal_default = rdef
            .attributes
            .iter()
            .any(|a| a.value.as_deref().is_some_and(|v| !v.trim().is_empty()));
        if ev.evidence_attributes.is_empty()
            && !has_tbd_or_unvalued
            && !has_binding
            && has_literal_default
        {
            findings.push(LintFinding {
                code: "tautological_requirement".to_string(),
                severity: LintSeverity::Info,
                package: pkg_name,
                element: rdef.name.clone(),
                message: format!(
                    "Every attribute on `{}` is a static default with no `evidence` attribute and no `bind(...)` to design parameters, so its constraint verdict can never change when the design changes.",
                    rdef.name
                ),
                suggestion: "Mark measured attributes `#[sysml::attr(..., evidence)]` (without a default) or bind them to design values via `#[sysml::satisfy(..., bind(...))]`.".to_string(),
            });
        }
    }
    findings
}

fn normalize_state_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| *c != '_' && !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// `missing_safe_state`: when the model defines at least one non-library `StateDef`, check
/// that each `@SafetyGoal`'s non-empty `safe_state` matches a modeled sub-state on the
/// satisfying part(s), their owning assemblies, or specializing parts (falling back to the
/// global state set when no state machine is linked to those parts).
fn missing_safe_state_findings(
    model: &Model,
    state_defs: &[(String, &StateDef)],
) -> Vec<LintFinding> {
    if state_defs.is_empty() {
        return Vec::new();
    }
    fn collect_states(states: &[StateUsage], out: &mut BTreeSet<String>) {
        for st in states {
            out.insert(normalize_state_name(&st.name));
            collect_states(&st.states, out);
        }
    }
    let mut defined_states = BTreeSet::new();
    let mut state_defs_by_name: BTreeMap<String, Vec<&StateDef>> = BTreeMap::new();
    for (_, sd) in state_defs {
        collect_states(&sd.states, &mut defined_states);
        state_defs_by_name
            .entry(last(&sd.name).to_string())
            .or_default()
            .push(*sd);
    }

    // Collect non-library PartDefs, composition owners, specialization subtypes, usage types,
    // RequirementDefs, RequirementUsages, and all SatisfyStmts.
    let mut part_def_names: BTreeSet<String> = BTreeSet::new();
    let mut part_defs: Vec<(String, &PartDef)> = Vec::new();
    let mut owners_of: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut subtypes_of: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut usage_types_by_name: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut req_defs: Vec<(String, &RequirementDef)> = Vec::new();
    let mut req_usages: Vec<(String, &RequirementUsage)> = Vec::new();

    struct SatisfySite<'a> {
        stmt_pkg: String,
        stmt: &'a SatisfyStmt,
        part_def: Option<String>,
        usage_types: Vec<String>,
    }
    let mut satisfy_sites: Vec<SatisfySite<'_>> = Vec::new();

    fn walk_portion_meta<'a>(
        pkg_name: &str,
        owner_part: Option<&str>,
        po: &'a PortionUsage,
        owners_of: &mut BTreeMap<String, BTreeSet<String>>,
        usage_types_by_name: &mut BTreeMap<String, BTreeSet<String>>,
        req_usages: &mut Vec<(String, &'a RequirementUsage)>,
        satisfy_sites: &mut Vec<SatisfySite<'a>>,
    ) {
        for sub in &po.parts {
            walk_part_usage_meta(
                pkg_name,
                owner_part,
                sub,
                owners_of,
                usage_types_by_name,
                req_usages,
                satisfy_sites,
            );
        }
        for child in &po.portions {
            walk_portion_meta(
                pkg_name,
                owner_part,
                child,
                owners_of,
                usage_types_by_name,
                req_usages,
                satisfy_sites,
            );
        }
    }

    fn walk_part_usage_meta<'a>(
        pkg_name: &str,
        owner_part: Option<&str>,
        u: &'a PartUsage,
        owners_of: &mut BTreeMap<String, BTreeSet<String>>,
        usage_types_by_name: &mut BTreeMap<String, BTreeSet<String>>,
        req_usages: &mut Vec<(String, &'a RequirementUsage)>,
        satisfy_sites: &mut Vec<SatisfySite<'a>>,
    ) {
        let mut tys = Vec::new();
        for ty in &u.type_names {
            let s = last(ty).to_string();
            if !s.is_empty() {
                if let Some(owner) = owner_part {
                    owners_of
                        .entry(s.clone())
                        .or_default()
                        .insert(owner.to_string());
                }
                if let Some(uname) = &u.name {
                    usage_types_by_name
                        .entry(uname.clone())
                        .or_default()
                        .insert(s.clone());
                }
                tys.push(s);
            }
        }
        for s in &u.satisfies {
            satisfy_sites.push(SatisfySite {
                stmt_pkg: pkg_name.to_string(),
                stmt: s,
                part_def: owner_part.map(str::to_string),
                usage_types: tys.clone(),
            });
        }
        for ru in &u.requirements {
            walk_req_usage_meta(pkg_name, ru, req_usages, satisfy_sites);
        }
        for sub in &u.nested_parts {
            walk_part_usage_meta(
                pkg_name,
                owner_part,
                sub,
                owners_of,
                usage_types_by_name,
                req_usages,
                satisfy_sites,
            );
        }
        for po in &u.portions {
            walk_portion_meta(
                pkg_name,
                owner_part,
                po,
                owners_of,
                usage_types_by_name,
                req_usages,
                satisfy_sites,
            );
        }
    }

    fn walk_req_usage_meta<'a>(
        pkg_name: &str,
        ru: &'a RequirementUsage,
        req_usages: &mut Vec<(String, &'a RequirementUsage)>,
        satisfy_sites: &mut Vec<SatisfySite<'a>>,
    ) {
        req_usages.push((pkg_name.to_string(), ru));
        for s in &ru.satisfies {
            satisfy_sites.push(SatisfySite {
                stmt_pkg: pkg_name.to_string(),
                stmt: s,
                part_def: None,
                usage_types: Vec::new(),
            });
        }
        for nested in &ru.nested_requirements {
            walk_req_usage_meta(pkg_name, nested, req_usages, satisfy_sites);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_pkg_meta<'a>(
        pkg: &'a Package,
        part_def_names: &mut BTreeSet<String>,
        part_defs: &mut Vec<(String, &'a PartDef)>,
        owners_of: &mut BTreeMap<String, BTreeSet<String>>,
        subtypes_of: &mut BTreeMap<String, BTreeSet<String>>,
        usage_types_by_name: &mut BTreeMap<String, BTreeSet<String>>,
        req_defs: &mut Vec<(String, &'a RequirementDef)>,
        req_usages: &mut Vec<(String, &'a RequirementUsage)>,
        satisfy_sites: &mut Vec<SatisfySite<'a>>,
    ) {
        if is_library_pkg(pkg) {
            return;
        }
        let pkg_name = &pkg.name;
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk_pkg_meta(
                    sub,
                    part_def_names,
                    part_defs,
                    owners_of,
                    subtypes_of,
                    usage_types_by_name,
                    req_defs,
                    req_usages,
                    satisfy_sites,
                ),
                PackageMember::PartDef(p) => {
                    part_def_names.insert(p.name.clone());
                    part_defs.push((pkg_name.clone(), p));
                    for sup in &p.specializes {
                        subtypes_of
                            .entry(last(sup).to_string())
                            .or_default()
                            .insert(p.name.clone());
                    }
                    for s in &p.satisfies {
                        satisfy_sites.push(SatisfySite {
                            stmt_pkg: pkg_name.clone(),
                            stmt: s,
                            part_def: Some(p.name.clone()),
                            usage_types: Vec::new(),
                        });
                    }
                    for ru in &p.requirements {
                        walk_req_usage_meta(pkg_name, ru, req_usages, satisfy_sites);
                    }
                    for u in &p.parts {
                        walk_part_usage_meta(
                            pkg_name,
                            Some(&p.name),
                            u,
                            owners_of,
                            usage_types_by_name,
                            req_usages,
                            satisfy_sites,
                        );
                    }
                }
                PackageMember::PartUsage(u) => walk_part_usage_meta(
                    pkg_name,
                    None,
                    u,
                    owners_of,
                    usage_types_by_name,
                    req_usages,
                    satisfy_sites,
                ),
                PackageMember::RequirementDef(r) => {
                    req_defs.push((pkg_name.clone(), r));
                    for ru in &r.nested_requirements {
                        walk_req_usage_meta(pkg_name, ru, req_usages, satisfy_sites);
                    }
                }
                PackageMember::RequirementUsage(ru) => {
                    walk_req_usage_meta(pkg_name, ru, req_usages, satisfy_sites);
                }
                PackageMember::Satisfy(s) => {
                    satisfy_sites.push(SatisfySite {
                        stmt_pkg: pkg_name.clone(),
                        stmt: s,
                        part_def: None,
                        usage_types: Vec::new(),
                    });
                }
                _ => {}
            }
        }
    }

    for pkg in &model.packages {
        walk_pkg_meta(
            pkg,
            &mut part_def_names,
            &mut part_defs,
            &mut owners_of,
            &mut subtypes_of,
            &mut usage_types_by_name,
            &mut req_defs,
            &mut req_usages,
            &mut satisfy_sites,
        );
    }

    // Build PartDef -> normalized state names from StateDef::subject_type and PartDef::exhibit_states.
    let mut part_to_states: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (_, sd) in state_defs {
        if let Some(subj) = &sd.subject_type {
            let pname = last(subj).to_string();
            if !pname.is_empty() {
                collect_states(&sd.states, part_to_states.entry(pname).or_default());
            }
        }
    }
    for (_, p) in &part_defs {
        for ex in &p.exhibit_states {
            let entry = part_to_states.entry(p.name.clone()).or_default();
            collect_states(&ex.states, entry);
            if let Some(ty) = &ex.type_name {
                if let Some(sds) = state_defs_by_name.get(last(ty)) {
                    for sd in sds {
                        collect_states(&sd.states, entry);
                    }
                }
            } else if ex.states.is_empty() {
                if let Some(sds) = state_defs_by_name.get(last(&ex.name)) {
                    for sd in sds {
                        collect_states(&sd.states, entry);
                    }
                }
            }
        }
    }

    // Resolve RequirementUsage -> RequirementDef if satisfy targets a usage.
    let def_qnames: BTreeSet<String> = req_defs
        .iter()
        .map(|(pkg, r)| format!("{pkg}::{}", r.name))
        .collect();
    let mut usage_to_def_qualified: BTreeMap<String, String> = BTreeMap::new();
    let mut usage_to_def_by_simple: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (pkg, ru) in &req_usages {
        let Some(ty) = &ru.type_name else { continue };
        let norm_ty = normalize_req_ref(ty);
        if norm_ty.is_empty() {
            continue;
        }
        let resolved_ty = if norm_ty.contains("::") {
            norm_ty
        } else {
            let candidate = format!("{pkg}::{norm_ty}");
            if def_qnames.contains(&candidate) {
                candidate
            } else {
                norm_ty
            }
        };
        usage_to_def_qualified.insert(format!("{pkg}::{}", ru.name), resolved_ty.clone());
        usage_to_def_by_simple
            .entry(ru.name.clone())
            .or_default()
            .push(resolved_ty);
    }

    // Map requirement (qualified and unqualified) -> direct satisfying PartDefs.
    let mut req_parts_qualified: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut req_parts_unqualified: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for site in satisfy_sites {
        let mut parts = BTreeSet::new();
        if let Some(pd) = site.part_def {
            parts.insert(pd);
        }
        parts.extend(site.usage_types);
        if let Some(by_ref) = &site.stmt.by {
            let by_simple = last(by_ref);
            if part_def_names.contains(by_simple) {
                parts.insert(by_simple.to_string());
            }
            let seg = by_ref.rsplit('.').next().unwrap_or(by_ref).trim();
            let seg_simple = last(seg);
            if part_def_names.contains(seg_simple) {
                parts.insert(seg_simple.to_string());
            }
            if let Some(tys) = usage_types_by_name.get(seg) {
                parts.extend(tys.iter().cloned());
            }
        }
        if parts.is_empty() {
            continue;
        }
        let norm = normalize_req_ref(&site.stmt.requirement);
        if norm.is_empty() {
            continue;
        }
        let mut record_key = |key: &str| {
            if key.contains("::") {
                req_parts_qualified
                    .entry(key.to_string())
                    .or_default()
                    .extend(parts.iter().cloned());
            } else {
                req_parts_unqualified
                    .entry(last(key).to_string())
                    .or_default()
                    .extend(parts.iter().cloned());
            }
        };
        record_key(&norm);
        if norm.contains("::") {
            if let Some(def_target) = usage_to_def_qualified.get(&norm) {
                record_key(def_target);
            }
        } else if let Some(def_target) =
            usage_to_def_qualified.get(&format!("{}::{norm}", site.stmt_pkg))
        {
            record_key(def_target);
        } else if let Some(targets) = usage_to_def_by_simple.get(&norm) {
            if targets.len() == 1 {
                record_key(&targets[0]);
            }
        }
    }

    let mut findings = Vec::new();
    for (pkg_name, rdef) in req_defs {
        let Some(sg) = &rdef.safety_goal else {
            continue;
        };
        let raw = sg.safe_state.trim();
        if raw.is_empty() {
            continue;
        }

        let mut expanded: BTreeSet<String> = BTreeSet::new();
        if let Some(ps) = req_parts_qualified.get(&format!("{pkg_name}::{}", rdef.name)) {
            expanded.extend(ps.iter().cloned());
        }
        if let Some(ps) = req_parts_unqualified.get(&rdef.name) {
            expanded.extend(ps.iter().cloned());
        }
        if let Some(short) = rdef
            .short_name
            .as_deref()
            .map(last)
            .filter(|s| !s.is_empty())
        {
            if let Some(ps) = req_parts_unqualified.get(short) {
                expanded.extend(ps.iter().cloned());
            }
            if let Some(ps) = req_parts_qualified.get(&format!("{pkg_name}::{short}")) {
                expanded.extend(ps.iter().cloned());
            }
        }

        let mut worklist: Vec<String> = expanded.iter().cloned().collect();
        while let Some(cur) = worklist.pop() {
            if let Some(owners) = owners_of.get(&cur) {
                for owner in owners {
                    if expanded.insert(owner.clone()) {
                        worklist.push(owner.clone());
                    }
                }
            }
            if let Some(subs) = subtypes_of.get(&cur) {
                for sub in subs {
                    if expanded.insert(sub.clone()) {
                        worklist.push(sub.clone());
                    }
                }
            }
        }

        let mut scoped_states = BTreeSet::new();
        for part in &expanded {
            if let Some(states) = part_to_states.get(part) {
                scoped_states.extend(states.iter().cloned());
            }
        }

        let states_to_check = if scoped_states.is_empty() {
            &defined_states
        } else {
            &scoped_states
        };
        if !states_to_check.contains(&normalize_state_name(raw)) {
            findings.push(LintFinding {
                code: "missing_safe_state".to_string(),
                severity: LintSeverity::Info,
                package: pkg_name,
                element: rdef.name.clone(),
                message: format!(
                    "SafetyGoal on `{}` declares `safe_state = \"{raw}\"`, but no modeled `state def` defines a matching state.",
                    rdef.name
                ),
                suggestion: "Add a matching state variant to the relevant `#[sysml::state]` enum or align `safe_state = \"...\"` with the modeled safe state name.".to_string(),
            });
        }
    }
    findings
}

fn push_ident_tokens(text: &str, out: &mut BTreeSet<String>) {
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            start.get_or_insert(idx);
        } else if let Some(s) = start.take() {
            out.insert(text[s..idx].to_string());
        }
    }
    if let Some(s) = start {
        out.insert(text[s..].to_string());
    }
}

/// `unperformed_action`: concrete non-library `ActionDef`s never referenced by a `PerformStmt`
/// or by a state machine's entry/do/exit/effect action.
fn unperformed_action_findings(model: &Model) -> Vec<LintFinding> {
    fn record_action_usage(au: &ActionUsage, performed: &mut BTreeSet<String>) {
        if let Some(ty) = &au.type_name {
            performed.insert(last(ty).to_string());
        } else if !au.name.is_empty() {
            performed.insert(last(&au.name).to_string());
        }
        for st in &au.steps {
            if let Some(ty) = &st.type_name {
                performed.insert(last(ty).to_string());
            }
        }
        if let Some(r) = &au.references {
            performed.insert(last(r).to_string());
        }
        for ty in sysml_ir::performed_types(&au.body) {
            performed.insert(last(ty).to_string());
        }
    }
    fn record_perform(pf: &sysml_ir::PerformAction, performed: &mut BTreeSet<String>) {
        if let Some(ty) = &pf.action_type {
            performed.insert(last(ty).to_string());
        }
        if let Some(r) = &pf.references {
            performed.insert(last(r).to_string());
        }
        if let Some(n) = &pf.name {
            performed.insert(last(n).to_string());
        }
    }
    fn walk_state_usage(su: &StateUsage, performed: &mut BTreeSet<String>) {
        for a in [&su.entry_action, &su.do_action, &su.exit_action]
            .into_iter()
            .flatten()
        {
            record_action_usage(a, performed);
        }
        for tr in &su.transitions {
            if let Some(eff) = &tr.effect {
                performed.insert(last(eff).to_string());
                push_ident_tokens(eff, performed);
            }
            if let Some(eff) = &tr.effect_action {
                record_action_usage(eff, performed);
            }
        }
        for child in &su.states {
            walk_state_usage(child, performed);
        }
    }
    fn walk_portion(po: &PortionUsage, performed: &mut BTreeSet<String>) {
        for pf in &po.performs {
            record_perform(pf, performed);
        }
        for sub in &po.parts {
            walk_part_usage(sub, performed);
        }
        for child in &po.portions {
            walk_portion(child, performed);
        }
    }
    fn walk_part_usage(u: &PartUsage, performed: &mut BTreeSet<String>) {
        for pf in &u.performs {
            record_perform(pf, performed);
        }
        for sub in &u.nested_parts {
            walk_part_usage(sub, performed);
        }
        for po in &u.portions {
            walk_portion(po, performed);
        }
    }
    fn walk_pkg<'a>(
        pkg: &'a Package,
        action_defs: &mut Vec<(String, &'a ActionDef)>,
        performed: &mut BTreeSet<String>,
    ) {
        if is_library_pkg(pkg) {
            return;
        }
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk_pkg(sub, action_defs, performed),
                PackageMember::ActionDef(a) => {
                    action_defs.push((pkg.name.clone(), a));
                    for s in &a.specializes {
                        performed.insert(last(s).to_string());
                    }
                    for sub in &a.subactions {
                        record_action_usage(sub, performed);
                    }
                    for ty in sysml_ir::performed_types(&a.body) {
                        performed.insert(last(ty).to_string());
                    }
                    for st in &a.steps {
                        if let Some(ty) = &st.type_name {
                            performed.insert(last(ty).to_string());
                        }
                    }
                }
                PackageMember::PartDef(p) => {
                    for pf in &p.performs {
                        record_perform(pf, performed);
                    }
                    for st in &p.exhibit_states {
                        walk_state_usage(st, performed);
                    }
                    for u in &p.parts {
                        walk_part_usage(u, performed);
                    }
                }
                PackageMember::PartUsage(u) => walk_part_usage(u, performed),
                PackageMember::StateDef(sd) => {
                    for a in [&sd.entry_action, &sd.do_action, &sd.exit_action]
                        .into_iter()
                        .flatten()
                    {
                        record_action_usage(a, performed);
                    }
                    for tr in &sd.transitions {
                        if let Some(eff) = &tr.effect {
                            performed.insert(last(eff).to_string());
                            push_ident_tokens(eff, performed);
                        }
                        if let Some(eff) = &tr.effect_action {
                            record_action_usage(eff, performed);
                        }
                    }
                    for child in &sd.states {
                        walk_state_usage(child, performed);
                    }
                }
                _ => {}
            }
        }
    }

    let mut action_defs = Vec::new();
    let mut performed = BTreeSet::new();
    for pkg in &model.packages {
        walk_pkg(pkg, &mut action_defs, &mut performed);
    }

    action_defs
        .into_iter()
        .filter(|(_, a)| !a.is_abstract && !performed.contains(&a.name))
        .map(|(pkg_name, a)| LintFinding {
            code: "unperformed_action".to_string(),
            severity: LintSeverity::Info,
            package: pkg_name,
            element: a.name.clone(),
            message: format!(
                "`action def {}` is never performed by any part or state machine.",
                a.name
            ),
            suggestion:
                "Allocate it to a part with `#[sysml::perform(...)]` or remove the unused action definition."
                    .to_string(),
        })
        .collect()
}

fn expr_calls_calc(expr: &str, ident: &str) -> bool {
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if &expr[start..i] == ident {
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if bytes.get(j) == Some(&b'(') {
                    return true;
                }
            }
            continue;
        }
        i += 1;
    }
    false
}

/// `unused_calc`: non-library `CalcDef`s never called (`ident(...)`) by any
/// constraint, transition guard, attribute value expression, or another `CalcDef`.
fn unused_calc_findings(model: &Model) -> Vec<LintFinding> {
    fn push_attrs<'a>(attrs: &'a [AttributeUsage], out: &mut Vec<&'a str>) {
        for a in attrs {
            if let Some(v) = a.value.as_deref().filter(|s| !s.trim().is_empty()) {
                out.push(v);
            }
            push_attrs(&a.nested_attributes, out);
        }
    }
    fn walk_req_usage<'a>(ru: &'a RequirementUsage, out: &mut Vec<&'a str>) {
        push_attrs(&ru.attributes, out);
        for nested in &ru.nested_requirements {
            walk_req_usage(nested, out);
        }
    }
    fn walk_state_usage<'a>(su: &'a StateUsage, out: &mut Vec<&'a str>) {
        for tr in &su.transitions {
            if let Some(g) = tr.guard.as_deref() {
                out.push(g);
            }
        }
        for child in &su.states {
            walk_state_usage(child, out);
        }
    }
    fn walk_portion<'a>(po: &'a PortionUsage, out: &mut Vec<&'a str>) {
        for c in &po.assert_constraints {
            out.push(c);
        }
        push_attrs(&po.attributes, out);
        for sub in &po.parts {
            walk_part_usage(sub, out);
        }
        for child in &po.portions {
            walk_portion(child, out);
        }
    }
    fn walk_part_usage<'a>(u: &'a PartUsage, out: &mut Vec<&'a str>) {
        push_attrs(&u.attributes, out);
        for pt in &u.ports {
            push_attrs(&pt.attributes, out);
        }
        for c in &u.connections {
            push_attrs(&c.attributes, out);
        }
        for fl in &u.flows {
            push_attrs(&fl.attributes, out);
        }
        for ru in &u.requirements {
            walk_req_usage(ru, out);
        }
        for sub in &u.nested_parts {
            walk_part_usage(sub, out);
        }
        for po in &u.portions {
            walk_portion(po, out);
        }
    }
    fn walk_pkg<'a>(
        pkg: &'a Package,
        calcs: &mut Vec<(String, &'a CalcDef)>,
        non_calc_exprs: &mut Vec<&'a str>,
        calc_exprs: &mut Vec<(Option<usize>, &'a str)>,
    ) {
        if is_library_pkg(pkg) {
            return;
        }
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => {
                    walk_pkg(sub, calcs, non_calc_exprs, calc_exprs);
                }
                PackageMember::CalcDef(c) => {
                    let idx = calcs.len();
                    calcs.push((pkg.name.clone(), c));
                    for loc in &c.locals {
                        calc_exprs.push((Some(idx), loc.expr.as_str()));
                    }
                    if !c.result_expr.trim().is_empty() {
                        calc_exprs.push((Some(idx), c.result_expr.as_str()));
                    }
                }
                PackageMember::CalcUsage(c) => {
                    for loc in &c.locals {
                        calc_exprs.push((None, loc.expr.as_str()));
                    }
                    if !c.result_expr.trim().is_empty() {
                        calc_exprs.push((None, c.result_expr.as_str()));
                    }
                }
                PackageMember::RequirementDef(r) => {
                    for c in &r.require_constraints {
                        non_calc_exprs.push(c);
                    }
                    for c in &r.assume_constraints {
                        non_calc_exprs.push(c);
                    }
                    push_attrs(&r.attributes, non_calc_exprs);
                    for ru in &r.nested_requirements {
                        walk_req_usage(ru, non_calc_exprs);
                    }
                }
                PackageMember::RequirementUsage(ru) => walk_req_usage(ru, non_calc_exprs),
                PackageMember::StateDef(sd) => {
                    for tr in &sd.transitions {
                        if let Some(g) = tr.guard.as_deref() {
                            non_calc_exprs.push(g);
                        }
                    }
                    for child in &sd.states {
                        walk_state_usage(child, non_calc_exprs);
                    }
                }
                PackageMember::PartDef(p) => {
                    push_attrs(&p.attributes, non_calc_exprs);
                    for ad in &p.attribute_defs {
                        push_attrs(&ad.attributes, non_calc_exprs);
                    }
                    for pt in &p.ports {
                        push_attrs(&pt.attributes, non_calc_exprs);
                    }
                    for c in &p.connections {
                        push_attrs(&c.attributes, non_calc_exprs);
                    }
                    for fl in &p.flows {
                        push_attrs(&fl.attributes, non_calc_exprs);
                    }
                    for ru in &p.requirements {
                        walk_req_usage(ru, non_calc_exprs);
                    }
                    for st in &p.exhibit_states {
                        walk_state_usage(st, non_calc_exprs);
                    }
                    for u in &p.parts {
                        walk_part_usage(u, non_calc_exprs);
                    }
                }
                PackageMember::PartUsage(u) => walk_part_usage(u, non_calc_exprs),
                PackageMember::PortDef(p) => push_attrs(&p.attributes, non_calc_exprs),
                PackageMember::ItemDef(i) => push_attrs(&i.attributes, non_calc_exprs),
                PackageMember::InterfaceDef(i) => push_attrs(&i.attributes, non_calc_exprs),
                PackageMember::AttributeDef(a) => push_attrs(&a.attributes, non_calc_exprs),
                PackageMember::AttributeUsage(a) => {
                    push_attrs(std::slice::from_ref(a), non_calc_exprs);
                }
                PackageMember::FlowDef(f) => push_attrs(&f.attributes, non_calc_exprs),
                PackageMember::FlowUsage(f) => push_attrs(&f.attributes, non_calc_exprs),
                PackageMember::MetadataDef(md) => push_attrs(&md.attributes, non_calc_exprs),
                PackageMember::AnalysisDef(a) => {
                    for c in &a.assert_constraints {
                        non_calc_exprs.push(c);
                    }
                    for p in &a.params {
                        if let Some(v) = p.value.as_deref() {
                            non_calc_exprs.push(v);
                        }
                    }
                }
                PackageMember::AnalysisUsage(a) => {
                    for c in &a.assert_constraints {
                        non_calc_exprs.push(c);
                    }
                    for p in &a.params {
                        if let Some(v) = p.value.as_deref() {
                            non_calc_exprs.push(v);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let mut calcs = Vec::new();
    let mut non_calc_exprs = Vec::new();
    let mut calc_exprs = Vec::new();
    for pkg in &model.packages {
        walk_pkg(pkg, &mut calcs, &mut non_calc_exprs, &mut calc_exprs);
    }

    let mut findings = Vec::new();
    for (idx, (pkg_name, c)) in calcs.into_iter().enumerate() {
        let used = non_calc_exprs.iter().any(|e| expr_calls_calc(e, &c.name))
            || calc_exprs
                .iter()
                .any(|(owner, e)| *owner != Some(idx) && expr_calls_calc(e, &c.name));
        if !used {
            findings.push(LintFinding {
                code: "unused_calc".to_string(),
                severity: LintSeverity::Info,
                package: pkg_name,
                element: c.name.clone(),
                message: format!(
                    "`calc def {}` is never called by any constraint, guard, attribute expression, or other calculation.",
                    c.name
                ),
                suggestion:
                    "Call it from a `#[sysml::require_constraint]`, `#[sysml::transition(guard = ...)]`, or remove the unused calculation."
                        .to_string(),
            });
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lint_flags_state_machine_smells() {
        use sysml_ir::{StateUsage, Transition};
        let st = |n: &str| StateUsage {
            name: n.into(),
            ..Default::default()
        };
        let tr = |s: &str, trig: &str, guard: Option<&str>, t: &str| Transition {
            source: s.into(),
            trigger: Some(trig.into()),
            guard: guard.map(Into::into),
            target: t.into(),
            ..Default::default()
        };
        let model = |sd: StateDef| {
            Model::new(vec![Package {
                name: "M".into(),
                members: vec![PackageMember::StateDef(sd)],
                ..Default::default()
            }])
        };
        let sd = StateDef {
            name: "Mode".into(),
            initial_state: Some("idle".into()),
            states: vec![st("idle"), st("running"), st("fault"), st("orphan")],
            transitions: vec![
                tr("idle", "Go", Some("e.x > 1"), "running"),
                tr("idle", "Go", Some("e.x > 2"), "fault"),
                tr("running", "Stop", None, "idle"),
                tr("orphan", "Go", None, "idle"),
            ],
            ..Default::default()
        };
        let rep = lint_model("m", &model(sd.clone()));
        let codes = |code: &str| -> Vec<String> {
            rep.findings
                .iter()
                .filter(|f| f.code == code)
                .map(|f| f.element.clone())
                .collect()
        };
        assert_eq!(codes("unreachable_state"), vec!["Mode.orphan"]);
        assert_eq!(codes("dead_end_state"), vec!["Mode.fault"]);
        assert_eq!(codes("overlapping_guards"), vec!["Mode.idle"]);
        assert!(!rep.clean, "unreachable_state is a warning");
        assert_eq!(rep.summary.state_review_count, 2);
        assert_eq!(
            rep.summary.info_count, 0,
            "state review items are counted apart"
        );

        // Unknown initial state: no reachability verdict; info findings never fail --strict.
        let rep = lint_model(
            "m",
            &model(StateDef {
                initial_state: None,
                ..sd.clone()
            }),
        );
        assert!(rep.findings.iter().all(|f| f.code != "unreachable_state"));
        assert!(rep.clean);

        // One guarded + one unguarded transition on the same trigger also overlaps; a single
        // transition per trigger does not.
        let rep = lint_model(
            "m",
            &model(StateDef {
                transitions: vec![
                    tr("idle", "Go", None, "running"),
                    tr("idle", "Go", Some("e.x > 2"), "fault"),
                    tr("running", "Stop", None, "idle"),
                ],
                ..sd
            }),
        );
        assert_eq!(
            rep.findings
                .iter()
                .filter(|f| f.code == "overlapping_guards")
                .count(),
            1
        );
    }
    use sysml_ir::{AttributeUsage, Model, Package, PackageMember, PartDef, PartUsage, PortUsage};

    #[test]
    fn lint_flags_untyped_connections_when_model_uses_interfaces() {
        use sysml_ir::{ConnectionUsage, InterfaceDef};
        let conn = |name: &str, ty: Option<&str>| ConnectionUsage {
            name: Some(name.into()),
            type_name: ty.map(Into::into),
            from: Some("a.p".into()),
            to: Some("b.p".into()),
            ..Default::default()
        };
        let model = |conns: Vec<ConnectionUsage>, with_iface: bool| {
            let mut members = vec![PackageMember::PartDef(PartDef {
                name: "Ctx".into(),
                connections: conns,
                ..Default::default()
            })];
            if with_iface {
                members.push(PackageMember::InterfaceDef(InterfaceDef {
                    name: "Link".into(),
                    ..Default::default()
                }));
            }
            Model::new(vec![Package {
                name: "M".into(),
                members,
                ..Default::default()
            }])
        };
        // Mixed typed + untyped -> warning.
        let rep = lint_model(
            "m",
            &model(vec![conn("a", Some("Link")), conn("b", None)], true),
        );
        assert!(rep.findings.iter().any(|f| f.code == "untyped_connections"));
        assert!(!rep.clean);
        // Interface defs left behind but stripped from the connects -> still a warning.
        let rep = lint_model("m", &model(vec![conn("b", None)], true));
        assert!(rep.findings.iter().any(|f| f.code == "untyped_connections"));
        // Fully typed -> clean.
        let rep = lint_model("m", &model(vec![conn("a", Some("Link"))], true));
        assert!(rep.clean);
        // No interfaces at all (early skeleton) -> no finding.
        let rep = lint_model("m", &model(vec![conn("b", None)], false));
        assert!(rep.clean);
    }

    #[test]
    fn lint_lists_inherited_std_defaults_until_redefined() {
        let attr = |name: Option<&str>, redef: Option<&str>, v: &str, u: &str| AttributeUsage {
            name: name.map(Into::into),
            redefines: redef.map(|r| vec![r.to_string()]).unwrap_or_default(),
            type_name: Some("Real".into()),
            value: Some(v.into()),
            unit: Some(u.into()),
            ..Default::default()
        };
        let std_pkg = Package {
            name: "SysmlStdPower".into(),
            is_library: true,
            members: vec![PackageMember::PartDef(PartDef {
                name: "AcMainsSupply".into(),
                is_abstract: true,
                attributes: vec![
                    attr(Some("frequency"), None, "50.0", "Hz"),
                    attr(Some("voltage"), None, "230.0", "V"),
                ],
                ..Default::default()
            })],
            ..Default::default()
        };
        let model = |redefine_freq: bool| {
            let attrs = if redefine_freq {
                vec![attr(None, Some("frequency"), "60.0", "Hz")]
            } else {
                vec![]
            };
            Model::new(vec![
                std_pkg.clone(),
                Package {
                    name: "M".into(),
                    members: vec![PackageMember::PartDef(PartDef {
                        name: "Mains".into(),
                        specializes: vec!["AcMainsSupply".into()],
                        attributes: attrs,
                        ..Default::default()
                    })],
                    ..Default::default()
                },
            ])
        };
        let rep = lint_model("m", &model(false));
        let f = rep
            .findings
            .iter()
            .find(|f| f.code == "inherited_std_default")
            .expect("finding");
        assert!(f.message.contains("frequency = 50.0 [Hz]"), "{}", f.message);
        assert!(f.message.contains("voltage = 230.0 [V]"));
        assert!(rep.clean, "info only");
        let rep = lint_model("m", &model(true));
        let f = rep
            .findings
            .iter()
            .find(|f| f.code == "inherited_std_default")
            .expect("finding");
        assert!(!f.message.contains("frequency"), "{}", f.message);
    }

    #[test]
    fn lint_flags_count_attribute_until_multiplicity() {
        let model = |fixed: bool| {
            let engine = sysml_ir::PartUsage {
                name: Some("impeller".into()),
                type_names: vec!["Impeller".into()],
                multiplicity: fixed.then(|| sysml_ir::Multiplicity::new(None::<String>, "5")),
                ..Default::default()
            };
            let attrs = if fixed {
                vec![]
            } else {
                vec![AttributeUsage {
                    name: Some("impellerCount".into()),
                    type_name: Some("Integer".into()),
                    value: Some("5".into()),
                    ..Default::default()
                }]
            };
            Model::new(vec![Package {
                name: "M".into(),
                members: vec![
                    PackageMember::PartDef(PartDef {
                        name: "Impeller".into(),
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "PumpHead".into(),
                        attributes: attrs,
                        parts: vec![engine],
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            }])
        };
        let rep = lint_model("m", &model(false));
        let f = rep
            .findings
            .iter()
            .find(|f| f.code == "count_attribute_instead_of_multiplicity")
            .expect("finding");
        assert_eq!(f.element, "PumpHead.impellerCount");
        assert!(f.suggestion.contains("[Impeller; <n>]"), "{}", f.suggestion);
        let rep = lint_model("m", &model(true));
        assert!(!rep
            .findings
            .iter()
            .any(|f| f.code == "count_attribute_instead_of_multiplicity"));
    }

    #[test]
    fn lint_flags_renamed_and_repeated_attributes_until_redefined() {
        let attr = |name: Option<&str>, redef: Option<&str>, v: &str, u: &str| AttributeUsage {
            name: name.map(Into::into),
            redefines: redef.map(|r| vec![r.to_string()]).unwrap_or_default(),
            type_name: Some("Real".into()),
            value: Some(v.into()),
            unit: Some(u.into()),
            ..Default::default()
        };
        let part =
            |name: &str, parent: Option<&str>, attrs: Vec<AttributeUsage>, is_abstract: bool| {
                PackageMember::PartDef(PartDef {
                    name: name.into(),
                    is_abstract,
                    specializes: parent.map(|p| vec![p.into()]).unwrap_or_default(),
                    attributes: attrs,
                    ..Default::default()
                })
            };
        let model = |fixed: bool| {
            let (p7, unit_a, unit_b, base) = if fixed {
                (
                    vec![attr(None, Some("length"), "7.163", "m")],
                    vec![attr(None, Some("beam"), "6.2", "m")],
                    vec![attr(None, Some("beam"), "6.2", "m")],
                    vec![attr(Some("beam"), None, "6.2", "m")],
                )
            } else {
                (
                    vec![attr(Some("housingLength"), None, "7.163", "m")],
                    vec![attr(Some("beam"), None, "6.2", "m")],
                    vec![attr(Some("beam"), None, "6.2", "m")],
                    vec![],
                )
            };
            Model::new(vec![Package {
                name: "M".into(),
                members: vec![
                    part(
                        "HousingBase",
                        None,
                        vec![attr(Some("length"), None, "7.2", "m")],
                        true,
                    ),
                    part("HousingP7", Some("HousingBase"), p7, false),
                    part("PumpPlatform", None, base, true),
                    part("PumpSmall", Some("PumpPlatform"), vec![], true),
                    part("PumpLarge", Some("PumpPlatform"), vec![], true),
                    part("UnitA", Some("PumpSmall"), unit_a, false),
                    part("UnitB", Some("PumpLarge"), unit_b, false),
                    // a differently-named attribute with extra words NOT from the part names is fine
                    part(
                        "Frame",
                        None,
                        vec![attr(Some("mass"), None, "1.0", "kg")],
                        true,
                    ),
                    part(
                        "FrameA",
                        Some("Frame"),
                        vec![attr(Some("dryMass"), None, "2.0", "kg")],
                        false,
                    ),
                ],
                ..Default::default()
            }])
        };
        let rep = lint_model("m", &model(false));
        let renamed: Vec<_> = rep
            .findings
            .iter()
            .filter(|f| f.code == "renamed_inherited_attribute")
            .collect();
        assert_eq!(renamed.len(), 1, "{:#?}", rep.findings);
        assert!(
            renamed[0].element == "HousingP7.housingLength",
            "{}",
            renamed[0].element
        );
        assert!(renamed[0].suggestion.contains("redefines = \"length\""));
        let repeated: Vec<_> = rep
            .findings
            .iter()
            .filter(|f| f.code == "repeated_sibling_attribute")
            .collect();
        assert_eq!(repeated.len(), 1, "{:#?}", rep.findings);
        assert_eq!(repeated[0].element, "PumpPlatform");
        assert!(repeated[0].message.contains("`beam`") && repeated[0].message.contains("UnitA"));
        assert!(!rep.clean);
        let rep = lint_model("m", &model(true));
        assert!(
            !rep.findings.iter().any(|f| matches!(
                f.code.as_str(),
                "renamed_inherited_attribute" | "repeated_sibling_attribute"
            )),
            "{:#?}",
            rep.findings
        );
    }

    #[test]
    fn lint_flags_parts_repeated_in_every_variant_until_on_base() {
        let usage = |name: &str, ty: &str, redef: bool| PartUsage {
            name: Some(name.into()),
            type_names: vec![ty.into()],
            redefines: if redef { vec![name.into()] } else { vec![] },
            ..Default::default()
        };
        let part = |name: &str, parent: Option<&str>, parts: Vec<PartUsage>, is_abstract: bool| {
            PackageMember::PartDef(PartDef {
                name: name.into(),
                is_abstract,
                specializes: parent.map(|p| vec![p.into()]).unwrap_or_default(),
                parts,
                ..Default::default()
            })
        };
        let model = |fixed: bool| {
            let base = if fixed {
                vec![usage("controller", "Controller", false)]
            } else {
                vec![]
            };
            let own = |extra: Vec<PartUsage>| {
                let mut v = if fixed {
                    vec![]
                } else {
                    vec![usage("controller", "Controller", false)]
                };
                v.extend(extra);
                v
            };
            Model::new(vec![Package {
                name: "M".into(),
                members: vec![
                    part("Controller", None, vec![], false),
                    part("Impeller", None, vec![], false),
                    part("Heater", None, vec![], false),
                    part("PumpPlatform", None, base, true),
                    part(
                        "P20",
                        Some("PumpPlatform"),
                        own(vec![usage("impeller", "Impeller", false)]),
                        false,
                    ),
                    part(
                        "P40",
                        Some("PumpPlatform"),
                        own(vec![usage("impeller", "Impeller", false)]),
                        false,
                    ),
                    part(
                        "P60",
                        Some("PumpPlatform"),
                        own(vec![usage("heater", "Heater", false)]),
                        false,
                    ),
                ],
                ..Default::default()
            }])
        };
        let rep = lint_model("m", &model(false));
        let found: Vec<_> = rep
            .findings
            .iter()
            .filter(|f| f.code == "repeated_sibling_part")
            .collect();
        assert_eq!(found.len(), 2, "{:#?}", rep.findings);
        let warn = found
            .iter()
            .find(|f| f.severity == LintSeverity::Warning)
            .expect("warning");
        assert_eq!(warn.element, "PumpPlatform");
        assert!(
            warn.message.contains("`controller: Controller`"),
            "{}",
            warn.message
        );
        assert!(!warn.message.contains("Impeller"), "{}", warn.message);
        let info = found
            .iter()
            .find(|f| f.severity == LintSeverity::Info)
            .expect("info");
        assert!(
            info.message.contains("`impeller: Impeller`"),
            "{}",
            info.message
        );
        assert!(!rep.clean);
        let rep = lint_model("m", &model(true));
        assert!(
            !rep.findings
                .iter()
                .any(|f| f.code == "repeated_sibling_part" && f.severity == LintSeverity::Warning),
            "{:#?}",
            rep.findings
        );
        assert!(rep.clean, "{:#?}", rep.findings);
    }

    #[test]
    fn lint_reports_readability_metrics_and_wide_parts() {
        let usage = |name: String, ty: &str| PartUsage {
            name: Some(name),
            type_names: vec![ty.into()],
            ..Default::default()
        };
        let leaf = PackageMember::PartDef(PartDef {
            name: "Leaf".into(),
            doc: Some("A leaf.".into()),
            ..Default::default()
        });
        let mid = PackageMember::PartDef(PartDef {
            name: "Mid".into(),
            parts: vec![usage("leaf".into(), "Leaf")],
            ..Default::default()
        });
        let top = PackageMember::PartDef(PartDef {
            name: "Top".into(),
            doc: Some("The system.".into()),
            parts: (0..10).map(|i| usage(format!("m{i}"), "Mid")).collect(),
            ..Default::default()
        });
        let rep = lint_model(
            "m",
            &Model::new(vec![Package {
                name: "M".into(),
                members: vec![leaf, mid, top],
                ..Default::default()
            }]),
        );
        let r = &rep.summary.readability;
        assert_eq!(r.part_defs, 3);
        assert_eq!(r.max_composition_depth, 3);
        assert_eq!((r.max_fanout, r.max_fanout_part.as_str()), (10, "Top"));
        assert!(
            (r.doc_coverage_pct - 66.666).abs() < 0.1,
            "{}",
            r.doc_coverage_pct
        );
        assert!(
            rep.findings
                .iter()
                .any(|f| f.code == "wide_part" && f.element == "Top"),
            "{:#?}",
            rep.findings
        );
        let doc = rep
            .findings
            .iter()
            .find(|f| f.code == "missing_doc")
            .expect("missing_doc");
        assert_eq!(doc.element, "Mid");
        assert!(rep.clean, "readability findings are info only");
        assert!(render_lint_markdown(&rep).contains("composition depth 3"));
    }

    #[test]
    fn name_tokens_split_camel_and_snake() {
        assert_eq!(name_tokens("flowRateP7"), vec!["flow", "rate", "p7"]);
        assert_eq!(name_tokens("housing_length"), vec!["housing", "length"]);
        assert_eq!(name_tokens("P40Pump"), vec!["p40", "pump"]);
    }

    #[test]
    fn lint_flags_duplicate_part_shape_and_passes_after_extracting_base() {
        let make_sensor = |name: &str, parent: Option<&str>| PartDef {
            name: name.into(),
            specializes: parent.map(|p| vec![p.into()]).unwrap_or_default(),
            attributes: vec![
                AttributeUsage {
                    name: Some("sampleRate".into()),
                    type_name: Some("Real".into()),
                    value: Some("100.0".into()),
                    unit: Some("Hz".into()),
                    ..Default::default()
                },
                AttributeUsage {
                    name: Some("mass".into()),
                    type_name: Some("Real".into()),
                    value: Some("0.05".into()),
                    unit: Some("kg".into()),
                    ..Default::default()
                },
            ],
            ports: vec![PortUsage {
                name: "powerIn".into(),
                type_name: "PowerPort".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let flat = Model::new(vec![Package {
            name: "Flat".into(),
            members: vec![
                PackageMember::PartDef(make_sensor("TempSensor", None)),
                PackageMember::PartDef(make_sensor("PressSensor", None)),
            ],
            ..Default::default()
        }]);
        let flat_rep = lint_model("flat", &flat);
        assert!(!flat_rep.clean);
        assert!(flat_rep
            .findings
            .iter()
            .any(|f| f.code == "duplicate_part_shape"));

        let refactored = Model::new(vec![Package {
            name: "Refactored".into(),
            members: vec![
                // The shared attributes move to the base (left on both sensors they would be a
                // `repeated_sibling_attribute`); the sensors keep their ports.
                PackageMember::PartDef(PartDef {
                    name: "SensorBase".into(),
                    is_abstract: true,
                    attributes: make_sensor("SensorBase", None).attributes,
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    attributes: vec![],
                    ..make_sensor("TempSensor", Some("SensorBase"))
                }),
                PackageMember::PartDef(PartDef {
                    attributes: vec![],
                    ..make_sensor("PressSensor", Some("SensorBase"))
                }),
            ],
            ..Default::default()
        }]);
        let ref_rep = lint_model("refactored", &refactored);
        assert!(ref_rep.clean);
        assert_eq!(ref_rep.summary.abstract_bases, 1);
        assert_eq!(ref_rep.summary.specializations, 2);
    }

    #[test]
    fn lint_flags_orphan_parts_unconnected_ports_and_per_package_missing_doc() {
        let model = Model::new(vec![
            Package {
                name: "Subsystems".into(),
                members: vec![
                    PackageMember::PartDef(PartDef {
                        name: "LeafCard".into(),
                        doc: Some("Leaf".into()),
                        ports: vec![PortUsage {
                            name: "pwr".into(),
                            type_name: "PowerPort".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "SubAsm".into(),
                        // intentionally undocumented in Subsystems
                        parts: vec![PartUsage {
                            name: Some("leaf".into()),
                            type_names: vec!["LeafCard".into()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "BaseUnit".into(),
                        is_abstract: true,
                        doc: Some("Base".into()),
                        parts: vec![PartUsage {
                            name: Some("sub".into()),
                            type_names: vec!["SubAsm".into()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "VariantA".into(),
                        doc: Some("A".into()),
                        specializes: vec!["BaseUnit".into()],
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "FloatingOrphan".into(),
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            },
            Package {
                name: "Context".into(),
                members: vec![PackageMember::PartDef(PartDef {
                    name: "TopContext".into(),
                    // intentionally undocumented in Context
                    parts: vec![PartUsage {
                        name: Some("a".into()),
                        type_names: vec!["VariantA".into()],
                        ..Default::default()
                    }],
                    ..Default::default()
                })],
                ..Default::default()
            },
        ]);
        let rep = lint_model("m", &model);
        // Orphan finding flags TopContext + FloatingOrphan (>1 concrete unused root)
        assert!(
            rep.findings
                .iter()
                .any(|f| f.code == "orphan_part_def" && f.element.contains("FloatingOrphan")),
            "{:#?}",
            rep.findings
        );
        // Unconnected port finding fires because LeafCard has a port and model has 0 connections
        assert!(
            rep.findings.iter().any(|f| f.code == "unconnected_port"),
            "{:#?}",
            rep.findings
        );
        // Missing doc reports accurate package per finding (both Subsystems and Context)
        let doc_pkgs: BTreeSet<&str> = rep
            .findings
            .iter()
            .filter(|f| f.code == "missing_doc")
            .map(|f| f.package.as_str())
            .collect();
        assert_eq!(doc_pkgs, BTreeSet::from(["Subsystems", "Context"]));
        // shared_usage_pct counts BaseUnit's usage AND SubAsm's usage (referenced by BaseUnit): 2/3
        assert!(
            rep.summary.readability.shared_usage_pct > 60.0,
            "expected SubAsm usages under BaseUnit to count as shared, got {}",
            rep.summary.readability.shared_usage_pct
        );
    }

    #[test]
    fn lint_flags_paper_satisfy_unless_bound_verified_or_orphan() {
        use sysml_ir::{
            RequirementBinding, RequirementDef, SatisfyStmt, VerificationDef, VerifyStmt,
        };
        let req = |name: &str, short: Option<&str>, is_abstract: bool| RequirementDef {
            name: name.into(),
            short_name: short.map(Into::into),
            is_abstract,
            require_constraints: vec!["x <= 10".into()],
            ..Default::default()
        };
        let model = Model::new(vec![
            Package {
                name: "StdLib".into(),
                is_library: true,
                members: vec![
                    PackageMember::RequirementDef(req("LibReq", None, false)),
                    PackageMember::PartDef(PartDef {
                        name: "LibPart".into(),
                        satisfies: vec![SatisfyStmt {
                            requirement: "LibReq".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            },
            Package {
                name: "Reqs".into(),
                members: vec![
                    PackageMember::RequirementDef(req("PaperReq", Some("REQ-1"), false)),
                    PackageMember::RequirementDef(req("BoundReq", Some("REQ-2"), false)),
                    PackageMember::RequirementDef(req("VerifiedReq", Some("REQ-3"), false)),
                    PackageMember::RequirementDef(req("OrphanReq", Some("REQ-4"), false)),
                    PackageMember::RequirementDef(req("AbstractReq", None, true)),
                    PackageMember::VerificationDef(VerificationDef {
                        name: "VerifySuite".into(),
                        verifies: vec![VerifyStmt {
                            requirement: "REQ-3".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            },
            Package {
                name: "Arch".into(),
                members: vec![PackageMember::PartDef(PartDef {
                    name: "System".into(),
                    satisfies: vec![
                        SatisfyStmt {
                            requirement: "Reqs::PaperReq".into(),
                            ..Default::default()
                        },
                        SatisfyStmt {
                            requirement: "REQ-2".into(),
                            bindings: vec![RequirementBinding {
                                attribute: "x".into(),
                                value: Some("self.x".into()),
                                total: None,
                            }],
                            ..Default::default()
                        },
                        SatisfyStmt {
                            requirement: "VerifiedReq".into(),
                            ..Default::default()
                        },
                        SatisfyStmt {
                            requirement: "AbstractReq".into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                })],
                ..Default::default()
            },
        ]);

        let rep = lint_model("paper", &model);
        let flagged: Vec<&str> = rep
            .findings
            .iter()
            .filter(|f| f.code == "paper_satisfy")
            .map(|f| f.element.as_str())
            .collect();
        assert_eq!(flagged, vec!["PaperReq"], "{:#?}", rep.findings);
    }

    #[test]
    fn lint_flags_tautological_requirement_unless_evidence_bound_or_unvalued() {
        use sysml_ir::{RequirementBinding, RequirementDef, SatisfyStmt, TbdMark};
        let attr = |name: &str, val: Option<&str>, evidence: bool, tbd_val: bool| AttributeUsage {
            name: Some(name.into()),
            value: val.map(Into::into),
            is_evidence: evidence,
            tbd: if tbd_val {
                vec![TbdMark::new(TbdKind::Value, "open")]
            } else {
                vec![]
            },
            ..Default::default()
        };
        let req = |name: &str, attrs: Vec<AttributeUsage>| RequirementDef {
            name: name.into(),
            require_constraints: vec!["actual <= limit".into()],
            attributes: attrs,
            ..Default::default()
        };
        let model = Model::new(vec![Package {
            name: "Reqs".into(),
            members: vec![
                PackageMember::RequirementDef(req(
                    "TautologicalReq",
                    vec![
                        attr("limit", Some("100.0"), false, false),
                        attr("actual", Some("80.0"), false, false),
                    ],
                )),
                PackageMember::RequirementDef(req(
                    "EvidenceReq",
                    vec![
                        attr("limit", Some("100.0"), false, false),
                        attr("actual", None, true, false),
                    ],
                )),
                PackageMember::RequirementDef(req(
                    "BoundReq",
                    vec![
                        attr("limit", Some("100.0"), false, false),
                        attr("actual", Some("80.0"), false, false),
                    ],
                )),
                PackageMember::RequirementDef(req(
                    "UnvaluedReq",
                    vec![
                        attr("limit", Some("100.0"), false, false),
                        attr("actual", None, false, false),
                    ],
                )),
                PackageMember::RequirementDef(req(
                    "TbdValReq",
                    vec![
                        attr("limit", Some("100.0"), false, false),
                        attr("actual", Some("80.0"), false, true),
                    ],
                )),
                PackageMember::PartDef(PartDef {
                    name: "Unit".into(),
                    satisfies: vec![SatisfyStmt {
                        requirement: "BoundReq".into(),
                        bindings: vec![RequirementBinding {
                            attribute: "actual".into(),
                            value: Some("self.measured".into()),
                            total: None,
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);

        let rep = lint_model("taut", &model);
        let flagged: Vec<&str> = rep
            .findings
            .iter()
            .filter(|f| f.code == "tautological_requirement")
            .map(|f| f.element.as_str())
            .collect();
        assert_eq!(flagged, vec!["TautologicalReq"], "{:#?}", rep.findings);
    }

    #[test]
    fn lint_flags_missing_safe_state_when_states_exist() {
        use sysml_ir::{RequirementDef, SafetyGoalMeta, StateUsage};
        let sg_req = |name: &str, safe_state: &str| {
            PackageMember::RequirementDef(RequirementDef {
                name: name.into(),
                safety_goal: Some(SafetyGoalMeta {
                    asil: "ASIL_D".into(),
                    safe_state: safe_state.into(),
                    ftti_ms: Some(20),
                }),
                ..Default::default()
            })
        };

        // 1. Model with NO StateDefs at all -> does NOT fire.
        let no_states = Model::new(vec![Package {
            name: "Safety".into(),
            members: vec![sg_req("GoalA", "SafeStop")],
            ..Default::default()
        }]);
        let rep0 = lint_model("no_states", &no_states);
        assert!(
            !rep0.findings.iter().any(|f| f.code == "missing_safe_state"),
            "{:#?}",
            rep0.findings
        );

        // 2. Model with StateDef: camelCase/snake_case/PascalCase match passes, unmatched fires.
        let with_states = Model::new(vec![Package {
            name: "Safety".into(),
            members: vec![
                sg_req("MatchedCamel", "doorOpenCutoff"),
                sg_req("MatchedSnake", "door_open_cutoff"),
                sg_req("UnmatchedGoal", "CutOffValvesClosed"),
                PackageMember::StateDef(StateDef {
                    name: "Mode".into(),
                    states: vec![
                        StateUsage {
                            name: "Nominal".into(),
                            ..Default::default()
                        },
                        StateUsage {
                            name: "DoorOpenCutoff".into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);
        let rep1 = lint_model("with_states", &with_states);
        let flagged: Vec<&str> = rep1
            .findings
            .iter()
            .filter(|f| f.code == "missing_safe_state")
            .map(|f| f.element.as_str())
            .collect();
        assert_eq!(flagged, vec!["UnmatchedGoal"], "{:#?}", rep1.findings);
    }

    #[test]
    fn lint_flags_unperformed_action_until_allocated_or_triggered() {
        use sysml_ir::{ActionUsage, PerformAction, StateUsage, Transition};
        let act = |name: &str, is_abstract: bool| {
            PackageMember::ActionDef(ActionDef {
                name: name.into(),
                is_abstract,
                ..Default::default()
            })
        };
        let model = Model::new(vec![Package {
            name: "Behavior".into(),
            members: vec![
                act("PerformedByPart", false),
                act("PerformedByUsage", false),
                act("EntryAction", false),
                act("TransitionEffect", false),
                act("UnusedAction", false),
                act("AbstractAction", true),
                PackageMember::PartDef(PartDef {
                    name: "Controller".into(),
                    performs: vec![PerformAction {
                        name: Some("do_work".into()),
                        action_type: Some("Behavior::PerformedByPart".into()),
                        ..Default::default()
                    }],
                    parts: vec![PartUsage {
                        name: Some("sub".into()),
                        performs: vec![PerformAction {
                            name: Some("sub_work".into()),
                            action_type: Some("PerformedByUsage".into()),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::StateDef(StateDef {
                    name: "Fsm".into(),
                    states: vec![StateUsage {
                        name: "Idle".into(),
                        entry_action: Some(ActionUsage {
                            name: "on_enter".into(),
                            type_name: Some("EntryAction".into()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }],
                    transitions: vec![Transition {
                        source: "Idle".into(),
                        target: "Idle".into(),
                        effect: Some("TransitionEffect".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);

        let rep = lint_model("actions", &model);
        let flagged: Vec<&str> = rep
            .findings
            .iter()
            .filter(|f| f.code == "unperformed_action")
            .map(|f| f.element.as_str())
            .collect();
        assert_eq!(flagged, vec!["UnusedAction"], "{:#?}", rep.findings);
    }

    #[test]
    fn lint_flags_unused_calc_with_word_matching() {
        use sysml_ir::{CalcDef, CalcLocal, RequirementDef, Transition};
        let calc = |name: &str, expr: &str| {
            PackageMember::CalcDef(CalcDef {
                name: name.into(),
                result_expr: expr.into(),
                ..Default::default()
            })
        };
        let model = Model::new(vec![Package {
            name: "Calcs".into(),
            members: vec![
                calc("used_in_req", "1.0"),
                calc("used_in_guard", "2.0"),
                calc("used_in_calc", "3.0"),
                calc("used_in_attr", "4.0"),
                // Substring-only occurrence (`unused_cal` inside `unused_calc_long`) must still flag `unused_cal`!
                calc("unused_cal", "unused_cal(1.0)"),
                calc("unused_calc_long", "5.0"),
                PackageMember::CalcDef(CalcDef {
                    name: "caller_calc".into(),
                    locals: vec![CalcLocal {
                        name: "v".into(),
                        expr: "used_in_calc(1.0)".into(),
                    }],
                    result_expr: "v".into(),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    name: "Req".into(),
                    require_constraints: vec!["used_in_req(x) <= 10".into()],
                    assume_constraints: vec!["caller_calc() > 0".into()],
                    ..Default::default()
                }),
                PackageMember::StateDef(StateDef {
                    name: "Fsm".into(),
                    transitions: vec![Transition {
                        source: "A".into(),
                        target: "B".into(),
                        guard: Some("used_in_guard(x) > 0".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "P".into(),
                    attributes: vec![AttributeUsage {
                        name: Some("computed".into()),
                        value: Some("used_in_attr(2.0)".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);

        let rep = lint_model("calcs", &model);
        let flagged: Vec<&str> = rep
            .findings
            .iter()
            .filter(|f| f.code == "unused_calc")
            .map(|f| f.element.as_str())
            .collect();
        assert_eq!(
            flagged,
            vec!["unused_cal", "unused_calc_long"],
            "{:#?}",
            rep.findings
        );
    }

    #[test]
    fn lint_scopes_missing_safe_state_to_satisfying_part_states() {
        use sysml_ir::{RequirementDef, SafetyGoalMeta, SatisfyStmt, StateUsage};
        let state = |name: &str| StateUsage {
            name: name.into(),
            ..Default::default()
        };
        let make_model = |part_a_has_safe_stop: bool| {
            let mut a_states = vec![state("Active"), state("Fault")];
            if part_a_has_safe_stop {
                a_states.push(state("SafeStop"));
            }
            Model::new(vec![Package {
                name: "Safety".into(),
                members: vec![
                    PackageMember::RequirementDef(RequirementDef {
                        name: "SafetyReq".into(),
                        safety_goal: Some(SafetyGoalMeta {
                            asil: "ASIL_D".into(),
                            safe_state: "SafeStop".into(),
                            ftti_ms: Some(20),
                        }),
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "PartA".into(),
                        satisfies: vec![SatisfyStmt {
                            requirement: "SafetyReq".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "PartB".into(),
                        ..Default::default()
                    }),
                    PackageMember::StateDef(StateDef {
                        name: "StateDefA".into(),
                        subject_type: Some("PartA".into()),
                        states: a_states,
                        ..Default::default()
                    }),
                    PackageMember::StateDef(StateDef {
                        name: "StateDefB".into(),
                        subject_type: Some("PartB".into()),
                        states: vec![state("SafeStop")],
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            }])
        };

        // Unrelated PartB having SafeStop must NOT mask missing SafeStop on PartA.
        let rep_missing = lint_model("scoped_missing", &make_model(false));
        let flagged: Vec<&str> = rep_missing
            .findings
            .iter()
            .filter(|f| f.code == "missing_safe_state")
            .map(|f| f.element.as_str())
            .collect();
        assert_eq!(flagged, vec!["SafetyReq"], "{:#?}", rep_missing.findings);

        // Once PartA's own StateDefA has SafeStop, missing_safe_state stops firing.
        let rep_ok = lint_model("scoped_ok", &make_model(true));
        assert!(
            !rep_ok
                .findings
                .iter()
                .any(|f| f.code == "missing_safe_state"),
            "{:#?}",
            rep_ok.findings
        );
    }

    #[test]
    fn lint_paper_satisfy_respects_qualified_package_names() {
        use sysml_ir::{RequirementBinding, RequirementDef, SatisfyStmt};
        let req = |short: &str| {
            PackageMember::RequirementDef(RequirementDef {
                name: "PowerReq".into(),
                short_name: Some(short.into()),
                require_constraints: vec!["x <= 10".into()],
                ..Default::default()
            })
        };
        let model = Model::new(vec![
            Package {
                name: "PkgA".into(),
                members: vec![req("A-001")],
                ..Default::default()
            },
            Package {
                name: "PkgB".into(),
                members: vec![req("B-001")],
                ..Default::default()
            },
            Package {
                name: "Arch".into(),
                members: vec![
                    PackageMember::PartDef(PartDef {
                        name: "PartA".into(),
                        satisfies: vec![SatisfyStmt {
                            requirement: "PkgA::PowerReq".into(),
                            bindings: vec![RequirementBinding {
                                attribute: "x".into(),
                                value: Some("self.x".into()),
                                total: None,
                            }],
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "PartB".into(),
                        satisfies: vec![SatisfyStmt {
                            requirement: "PkgB::PowerReq".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            },
        ]);

        let rep = lint_model("qual_paper", &model);
        let flagged: Vec<(&str, &str)> = rep
            .findings
            .iter()
            .filter(|f| f.code == "paper_satisfy")
            .map(|f| (f.package.as_str(), f.element.as_str()))
            .collect();
        assert_eq!(
            flagged,
            vec![("PkgB", "PkgB::PowerReq")],
            "{:#?}",
            rep.findings
        );
    }

    #[test]
    fn lint_unused_calc_requires_call_parens_not_attribute_reference() {
        use sysml_ir::{CalcDef, RequirementDef};
        let make_model = |constraint: &str| {
            Model::new(vec![Package {
                name: "M".into(),
                members: vec![
                    PackageMember::CalcDef(CalcDef {
                        name: "foo".into(),
                        result_expr: "1.0".into(),
                        ..Default::default()
                    }),
                    PackageMember::RequirementDef(RequirementDef {
                        name: "Req".into(),
                        attributes: vec![AttributeUsage {
                            name: Some("foo".into()),
                            value: Some("5.0".into()),
                            ..Default::default()
                        }],
                        require_constraints: vec![constraint.into()],
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            }])
        };

        // Plain identifier `foo` in constraint does NOT count as calling `calc def foo`.
        let rep_unused = lint_model("calc_attr", &make_model("foo <= 10.0"));
        let flagged: Vec<&str> = rep_unused
            .findings
            .iter()
            .filter(|f| f.code == "unused_calc")
            .map(|f| f.element.as_str())
            .collect();
        assert_eq!(flagged, vec!["foo"], "{:#?}", rep_unused.findings);

        // Calling `foo(x)` marks `foo` as used.
        let rep_used = lint_model("calc_called", &make_model("foo(x) <= 10.0"));
        assert!(
            !rep_used.findings.iter().any(|f| f.code == "unused_calc"),
            "{:#?}",
            rep_used.findings
        );
    }
}
