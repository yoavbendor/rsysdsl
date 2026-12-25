//! The shape of a model: copied parts, links without a type, flat lists, numbers without a unit.

use super::*;

fn warning(code: &str, package: &str, element: String, message: String) -> LintFinding {
    LintFinding {
        code: code.to_string(),
        severity: Severity::Warning,
        package: package.to_string(),
        element,
        message,
        suggestion: String::new(),
    }
}

/// `duplicate_part_shape`: two parts that share three features and no ancestor.
pub(super) fn same_parts(
    defs: &Definitions<'_>,
    parents: &BTreeMap<String, Vec<String>>,
) -> Vec<LintFinding> {
    let own = defs.own_parts();
    let own: Vec<_> = own
        .filter(|(_, p)| !p.is_abstract && !p.is_variation)
        .map(|(package, p)| (package, p, part_feature_signature(p)))
        .collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (i, (package, a, features)) in own.iter().enumerate() {
        for (_, b, others) in &own[i + 1..] {
            let shared: Vec<_> = features.intersection(others).cloned().collect();
            let pair = (a.name.as_str().min(&b.name), a.name.as_str().max(&b.name));
            if shared.len() < 3 || shares_ancestor(&a.name, &b.name, parents) || !seen.insert(pair)
            {
                continue;
            }
            let (a, b, list) = (&a.name, &b.name, shared.join(", "));
            let message = format!(
                "Concrete parts `{a}` and `{b}` share {} identical features ({list}) with no common ancestor.",
                shared.len()
            );
            out.push(LintFinding {
                suggestion: format!(
                    "Extract an `#[sysml::part(abstract)]` parent part holding ({list}) and annotate both with `#[sysml::specializes(...)]`."
                ),
                ..warning("duplicate_part_shape", package, format!("{a} & {b}"), message)
            });
        }
    }
    out
}

/// `unclassified_interfaces`: three or more without a common base.
pub(super) fn unclassified_interfaces(defs: &Definitions<'_>) -> Option<LintFinding> {
    let interfaces = defs.interfaces.iter();
    let list: Vec<_> = interfaces
        .filter(|(_, is_lib, i)| !is_lib && !i.is_abstract && i.specializes.is_empty())
        .collect();
    if list.len() < 3 {
        return None;
    }
    let names: Vec<&str> = list.iter().map(|(_, _, i)| i.name.as_str()).collect();
    let names = names.join(", ");
    let message = format!(
        "{} concrete interfaces ({names}) have no abstract parent channel.",
        list.len()
    );
    Some(LintFinding {
        suggestion: "Keep the interfaces and classify them: declare an end-less abstract base `#[sysml::interface(abstract)] pub struct EnergyChannel {}` (or reuse a sysml-std channel such as `InfoChannel` / `ThermalLink` / `ElectricalLink` when its port types match) and add `#[sysml::specializes(EnergyChannel)]` to each concrete interface. Do NOT remove interface types from `#[sysml::connect]` (that triggers `untyped_connections`).".to_string(),
        ..warning("unclassified_interfaces", &list[0].0, names, message)
    })
}

/// `untyped_connections`, in a model that has typed ones.
pub(super) fn untyped_connections(defs: &Definitions<'_>) -> Vec<LintFinding> {
    let mut interfaces = defs.interfaces.iter();
    let has_type = |p: &PartDef| p.connections.iter().any(|c| c.type_name.is_some());
    let uses_types = interfaces.any(|(_, is_lib, i)| !is_lib && !i.is_abstract)
        || defs.own_parts().any(|(_, p)| has_type(p));
    let mut out = Vec::new();
    for (package, p) in defs.own_parts().filter(|_| uses_types) {
        // TBD channels (`#[sysml::connect(tbd = ...)]`) are counted as TBDs instead.
        let is_open = |m: &sysml_ir::TbdMark| m.kind == sysml_ir::TbdKind::Channel;
        let connections = p.connections.iter();
        let untyped: Vec<String> = connections
            .filter(|c| c.type_name.is_none() && !c.tbd.iter().any(is_open))
            .map(|c| match (&c.name, &c.from, &c.to) {
                (Some(n), _, _) => n.clone(),
                (None, Some(f), Some(t)) => format!("{f} -> {t}"),
                _ => "<anonymous>".to_string(),
            })
            .collect();
        if untyped.is_empty() {
            continue;
        }
        let (name, count, list) = (&p.name, untyped.len(), untyped.join(", "));
        let message = format!(
            "Part `{name}` has {count} connection(s) with no interface type ({list}) while the model uses typed interfaces."
        );
        out.push(LintFinding {
            suggestion: "Type every arrow: add `interface = SomeLink` to each `#[sysml::connect(...)]` (declare `#[sysml::interface]` defs with two `#[sysml::end]` ports, classified under an abstract base).".to_string(),
            ..warning("untyped_connections", package, format!("{name} ({list})"), message)
        });
    }
    out
}

/// `flat_god_assembly`: more than ten parts, and none of them has parts.
pub(super) fn flat_assemblies(defs: &Definitions<'_>) -> Vec<LintFinding> {
    use sysml_ir::PlRole;
    let assemblies = defs.parts.iter().filter(|(_, _, p)| !p.parts.is_empty());
    let assemblies: BTreeSet<&str> = assemblies.map(|(_, _, p)| p.name.as_str()).collect();
    let has_parts = |part: &sysml_ir::PartUsage| {
        let mut types = part.type_names.iter();
        !part.nested_parts.is_empty() || types.any(|ty| assemblies.contains(last(ty)))
    };
    // A product core or feature lists its modules flat by design (R1: every part is a module),
    // so subsystems are not the fix; `wide_part` (info) still notes the long list.
    let is_list = |p: &PartDef| {
        let role = p.pl.as_ref().map(|m| &m.role);
        matches!(role, Some(PlRole::Core | PlRole::Feature))
    };
    let flat = defs
        .own_parts()
        .filter(|(_, p)| p.parts.len() > 10 && !is_list(p) && !p.parts.iter().any(has_parts));
    flat.map(|(package, p)| {
        let message = format!(
            "Part `{}` directly owns {} leaf parts with no intermediate subsystem layers.",
            p.name,
            p.parts.len()
        );
        LintFinding {
            suggestion: "Group cohesive components into domain subsystems (e.g. PowerSubsystem, ElectronicsSubsystem, MechanicalSubsystem, HmiSubsystem).".to_string(),
            ..warning("flat_god_assembly", package, p.name.clone(), message)
        }
    })
    .collect()
}

/// `missing_physical_unit`: a real number whose name does not say that it has none.
pub(super) fn missing_units(defs: &Definitions<'_>) -> Vec<LintFinding> {
    let mut out = Vec::new();
    for (package, p) in defs.own_parts() {
        for a in &p.attributes {
            let is_real = a.type_name.as_deref().is_some_and(|t| last(t) == "Real");
            let value = a.value.as_deref().unwrap_or_default();
            let name = a.name.as_deref().unwrap_or("attribute");
            if !is_real
                || !a.redefines.is_empty()
                || a.unit.is_some()
                || value.trim().parse::<f64>().is_err()
                || is_dimensionless_name(name)
            {
                continue;
            }
            let element = format!("{}.{name}", p.name);
            let message =
                format!("Numeric attribute `{element}` has value `{value}` without an SI unit.");
            out.push(LintFinding {
                severity: Severity::Info,
                suggestion: "Add `unit = \"...\"` (e.g. \"W\", \"V\", \"A\", \"kg\", \"m\", \"s\", \"K\", \"Pa\", \"N\", \"Hz\") or rename clearly if dimensionless.".to_string(),
                ..warning("missing_physical_unit", package, element, message)
            });
        }
    }
    out
}
