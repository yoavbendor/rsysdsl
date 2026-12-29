//! ISO 26262 metadata as the models that Rust builds have it. `.msysml` names a safety goal by its name,
//! the two sides of a decomposition as parts of the design, and an ASIL as `AsilD` or `"ASIL D"`; there
//! it is the ID of the goal, the types of the parts, and `ASIL_D`.

use std::collections::BTreeMap;

use sysml_ir::names::last;
use sysml_ir::{Model, Package, PackageMember, PartDef};

use crate::check_pl_safety::asil_rank;

pub(crate) fn rename(model: &mut Model) {
    let mut goals = BTreeMap::new();
    for package in &model.packages {
        goals_of(package, &mut goals);
    }
    for package in &mut model.packages {
        rename_in(package, &goals);
    }
}

fn goals_of(package: &Package, out: &mut BTreeMap<String, String>) {
    for member in &package.members {
        match member {
            PackageMember::Package(inner) => goals_of(inner, out),
            PackageMember::RequirementDef(r) if r.safety_goal.is_some() => {
                out.extend(r.short_name.clone().map(|id| (r.name.clone(), id)));
            }
            _ => {}
        }
    }
}

fn rename_in(package: &mut Package, goals: &BTreeMap<String, String>) {
    for member in &mut package.members {
        match member {
            PackageMember::Package(inner) => rename_in(inner, goals),
            PackageMember::RequirementDef(r) => {
                if let Some(goal) = &mut r.safety_goal {
                    label(&mut goal.asil);
                }
            }
            PackageMember::PartDef(part) => part_metadata(part, goals),
            _ => {}
        }
    }
}

fn part_metadata(part: &mut PartDef, goals: &BTreeMap<String, String>) {
    for entry in &mut part.fmea {
        if let Some(asil) = &mut entry.asil {
            label(asil);
        }
    }
    let uses = &part.parts;
    let type_of = |name: &str| {
        let it = uses.iter().find(|u| u.name.as_deref() == Some(name))?;
        it.type_names.first().cloned()
    };
    for d in &mut part.asil_decompositions {
        for (side, asil) in [
            (&mut d.left_part, &mut d.left_asil),
            (&mut d.right_part, &mut d.right_asil),
        ] {
            *side = type_of(side).unwrap_or_else(|| side.clone());
            label(asil);
        }
        if let Some(id) = goals.get(last(&d.goal)) {
            d.goal.clone_from(id);
        }
    }
}

fn label(asil: &mut String) {
    let labels = ["QM", "ASIL_A", "ASIL_B", "ASIL_C", "ASIL_D"];
    if let Some(rank) = asil_rank(asil) {
        *asil = labels[usize::from(rank)].to_string();
    }
}
