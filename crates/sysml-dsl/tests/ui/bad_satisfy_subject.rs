use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Default)]
pub struct BrakeAssembly;

#[sysml::part]
#[derive(Default)]
pub struct WiperAssembly;

#[sysml::requirement(id = "BRK-001")]
#[sysml::subject(ty = BrakeAssembly)]
#[derive(Default)]
pub struct BrakingDistanceReq;

// BUG: WiperAssembly neither is BrakeAssembly nor specializes BrakeAssembly!
#[sysml::part]
#[sysml::satisfy(req = BrakingDistanceReq, id = "BRK-001")]
#[derive(Default)]
pub struct BadSatisfier {
    #[sysml::part]
    pub wiper: WiperAssembly,
}

fn main() {}
