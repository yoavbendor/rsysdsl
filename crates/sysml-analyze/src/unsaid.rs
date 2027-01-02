//! Choices of a variation that say nothing about what other choices of it have. It counts as 0, and
//! so the one that was forgotten looks best.

use serde::{Deserialize, Serialize};
use sysml_ir::BudgetRole;

use crate::budget::subtree_totals;
use crate::design_space::{reachable_types, DesignSpace};
use crate::roles::RoleIndex;

/// A choice without a mass, power or cost, where another one has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsaidAmount {
    pub variation: String,
    pub variant: String,
    /// `mass`, `power` or `cost`.
    pub role: String,
}

/// What is compared, with its place in the totals of a part.
const COMPARED: [(BudgetRole, usize, &str); 3] = [
    (BudgetRole::Mass, 0, "mass"),
    (BudgetRole::Power, 1, "power"),
    (BudgetRole::Cost, 3, "cost"),
];

pub(crate) fn unsaid_amounts(space: &DesignSpace<'_>) -> Vec<UnsaidAmount> {
    let idx = RoleIndex::new(space.model());
    let mut out = Vec::new();
    for axis in &space.variations {
        for (role, place, name) in COMPARED {
            let (says, silent): (Vec<_>, Vec<_>) = (axis.variants.iter())
                .partition(|(_, type_name)| says_amount(&idx, type_name, role, place));
            if says.is_empty() {
                continue;
            }
            out.extend(silent.into_iter().map(|(label, _)| UnsaidAmount {
                variation: axis.variation.clone(),
                variant: label.clone(),
                role: name.into(),
            }));
        }
    }
    out
}

/// Whether the part `name`, or one in it, says an amount, if only that it is open or 0.
fn says_amount(idx: &RoleIndex<'_>, name: &str, role: BudgetRole, place: usize) -> bool {
    let totals = subtree_totals(idx, name);
    if totals.totals[place] != 0.0 || !totals.open[place].is_empty() {
        return true;
    }
    let types = reachable_types(idx, vec![name.to_string()], false);
    let mut parts = types.iter().filter_map(|t| idx.get(t));
    parts.any(|def| {
        let mut attributes = idx.effective_attributes(def).into_iter();
        attributes.any(|a| a.role == Some(role))
    })
}
