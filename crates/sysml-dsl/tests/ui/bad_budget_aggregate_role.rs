use sysml_dsl::prelude::*;

// BUG: `budget_aggregate` without an additive budget role (it replaces the subtree's values
// of *that* role, so the role must be mass, power, waste_heat or cost).
#[sysml::part]
#[derive(Debug, Clone)]
pub struct Tool {
    #[sysml::attr(budget_aggregate, default = 1.9, unit = "kg")]
    pub mass: Quantity<f64>,
}

fn main() {}
