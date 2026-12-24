use sysml_dsl::prelude::*;

// BUG: 500 g would count as more than 1 kg, also twice of it.
#[sysml::requirement(id = "REQ-1")]
#[sysml::require_constraint(2.0 * load <= limit)]
#[derive(Debug, Clone, Copy)]
pub struct MassReq {
    #[sysml::attr(unit = "g")]
    pub load: Quantity<f64>,
    #[sysml::attr(unit = "kg")]
    pub limit: Quantity<f64>,
}

fn main() {}
