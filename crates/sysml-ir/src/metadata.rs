//! The library packages that define the metadata rsysdsl writes, and which model needs them.

use crate::*;

/// `library package SysmlStdUnits` defining the `Unit` metadata that carries the unit of an
/// attribute with no value. `emit_model` appends it whenever the emitted text uses it.
pub fn units_metadata_package() -> Package {
    Package {
        name: crate::UNITS_METADATA_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "The unit of an attribute that has no value yet: a value is written `= 2.0 [kg]`, an attribute still to be designed carries `@SysmlStdUnits::Unit { symbol = \"kg\"; }`."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![PackageMember::MetadataDef(MetadataDef {
            name: crate::UNIT_DEF.to_string(),
            is_abstract: false,
            doc: Some("symbol: the unit as rsysdsl writes it in a `[unit]` suffix (kg, m/s, J/(kg*K)).".to_string()),
            attributes: vec![AttributeUsage {
                name: Some("symbol".to_string()),
                type_name: Some("String".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        })],
        ..Package::default()
    }
}

/// `true` if any part definition of the model carries a product-line role.
pub fn model_has_pl_roles(model: &Model) -> bool {
    fn pkg(p: &Package) -> bool {
        p.members.iter().any(|m| match m {
            PackageMember::Package(sub) => pkg(sub),
            PackageMember::PartDef(d) => d.pl.is_some(),
            _ => false,
        })
    }
    model.packages.iter().any(pkg)
}

/// `library package TbdMetadata` defining the `TBD` metadata used by every escape hatch
/// (`tbd_unit`, `tbd_value`, `custom_unit`, `#[sysml::tbd]`, `#[sysml::connect(tbd = ...)]`).
/// `emit_model` appends it automatically whenever a model carries a TBD marker.
pub fn tbd_metadata_package() -> Package {
    let attr = |name: &str| AttributeUsage {
        name: Some(name.to_string()),
        type_name: Some("String".to_string()),
        ..Default::default()
    };
    Package {
        name: TBD_METADATA_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "To-be-determined markers: every rsysdsl escape hatch carries a reason, an optional owner and the design phase (concept, preliminary, detailed, release) by which it must be resolved."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![PackageMember::MetadataDef(MetadataDef {
            name: TBD_METADATA_DEF.to_string(),
            is_abstract: false,
            doc: Some(
                "category: unit | value | element | channel | custom_unit; resolveBy: concept | preliminary | detailed | release."
                    .to_string(),
            ),
            attributes: vec![attr("category"), attr("reason"), attr("owner"), attr("resolveBy")], ..Default::default()
        })],
        ..Package::default()
    }
}

/// `true` if any attribute of the model (at any depth) carries a budget role.
pub fn model_has_budget_roles(model: &Model) -> bool {
    fn attrs(list: &[AttributeUsage]) -> bool {
        list.iter()
            .any(|a| a.budget_role.is_some() || attrs(&a.nested_attributes))
    }
    fn pkg(p: &Package) -> bool {
        p.members.iter().any(|m| match m {
            PackageMember::Package(sub) => pkg(sub),
            PackageMember::PartDef(d) => {
                attrs(&d.attributes)
                    || d.satisfies
                        .iter()
                        .any(|s| s.bindings.iter().any(|b| b.total.is_some()))
            }
            PackageMember::ItemDef(d) => attrs(&d.attributes),
            PackageMember::ActionDef(d) => attrs(&d.params),
            PackageMember::PortDef(d) => attrs(&d.attributes),
            PackageMember::RequirementDef(d) => attrs(&d.attributes),
            PackageMember::AttributeUsage(a) => attrs(std::slice::from_ref(a)),
            _ => false,
        })
    }
    model.packages.iter().any(pkg)
}

/// `library package SysmlStdBudget` defining the `BudgetRole` metadata that
/// `#[sysml::attr(budget = "...")]` and the sysml-std role attributes carry.
/// `emit_model` includes it automatically whenever a model uses a budget role; it is part of
/// `sysml_std`'s package set, so `emit --omit-std` leaves it out of the model file.
pub fn budget_metadata_package() -> Package {
    Package {
        name: BUDGET_METADATA_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "Budget roles read by rsysdsl budget, trade-study and refute: an attribute contributes to a budget only through its role (mass, power, waste_heat, cost, latency, efficiency) or opts out with none, never by its name."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![PackageMember::MetadataDef(MetadataDef {
            name: BUDGET_ROLE_DEF.to_string(),
            is_abstract: false,
            doc: Some(
                "role: mass | power | waste_heat | cost | latency | efficiency | none. aggregate = true: the value is the total of the owning part including its subtree and replaces the subtree's contributions of that role.".to_string(),
            ),
            attributes: vec![
                AttributeUsage {
                    name: Some("role".to_string()),
                    type_name: Some("String".to_string()),
                    ..Default::default()
                },
                AttributeUsage {
                    name: Some("aggregate".to_string()),
                    type_name: Some("Boolean".to_string()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }), PackageMember::MetadataDef(MetadataDef {
            name: crate::BUDGET_TOTAL_DEF.to_string(),
            is_abstract: false,
            doc: Some(
                "On a requirement attribute redefined in a satisfy usage: the attribute is the budget rollup total (role: mass | power | waste_heat | cost) of the satisfying part's subtree.".to_string(),
            ),
            attributes: vec![AttributeUsage {
                name: Some("role".to_string()),
                type_name: Some("String".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        })],
        ..Package::default()
    }
}

/// `library package CustomUnitMetadata` declaring non-SI custom unit symbols referenced via
/// `#[sysml::attr(unit = "...", custom_unit = "reason")]` as `MeasurementReferences::MeasurementUnit`
/// attributes so strict OMG stdlib validation resolves them with 0 errors and 0 warnings.
pub fn custom_unit_metadata_package(units: &std::collections::BTreeSet<String>) -> Package {
    let members = units
        .iter()
        .map(|u| {
            PackageMember::AttributeUsage(AttributeUsage {
                name: Some(u.clone()),
                type_name: Some("MeasurementUnit".to_string()),
                ..Default::default()
            })
        })
        .collect();
    Package {
        name: CUSTOM_UNIT_METADATA_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "Auto-generated declarations for custom units referenced by `custom_unit` TBDs so models pass strict OMG stdlib validation while tracking each non-SI unit in the TBD ledger."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("MeasurementReferences")],
        members,
        ..Package::default()
    }
}
