#[sysml::package(name = "DemoTypes")] // 1. What flows, and through which ports
#[sysml::import("SI::*")]
pub mod types {
    use super::*;

    #[sysml::item]
    pub struct Water {}

    #[sysml::port]
    pub struct WaterPort {
        #[sysml::out_item]
        pub water: Water,
    }

    #[sysml::interface]
    pub struct Pipe {
        #[sysml::end]
        pub from: WaterPort,
        #[sysml::end]
        pub to: Conjugated<WaterPort>, // the receiving side
    }
}

#[sysml::package(name = "DemoRequirements")] // 2. What it must do
#[sysml::import("SI::*")]
#[sysml::import("ModelingMetadata::*")]
pub mod requirements {
    use super::*;

    #[sysml::requirement(id = "REQ-001")]
    #[sysml::rationale("Source: Spec › Flow (line 4): shall deliver at least 2 kg/s")]
    #[sysml::require_constraint(flow >= min_flow)]
    pub struct EnoughWater {
        #[sysml::attr(default = 2.0, unit = "kg/s")]
        pub min_flow: Quantity<f64>,
        #[sysml::attr(unit = "kg/s", evidence)] // the measured side: no value
        pub flow: Quantity<f64>,
    }
}

#[sysml::package(name = "DemoSubsystems")] // 3. The parts
#[sysml::import("SI::*")]
#[sysml::import("DemoTypes::*")]
pub mod subsystems {
    use super::requirements::*;
    use super::types::*;
    use super::*;

    #[sysml::part]
    #[sysml::satisfy(req = EnoughWater, id = "REQ-001", bind(flow = self.rated_flow))]
    pub struct Pump {
        /// Source: Pump sheet › Data (line 2): "rated flow 2.5 kg/s"
        #[sysml::attr(default = 2.5, unit = "kg/s")]
        pub rated_flow: Quantity<f64>,
        #[sysml::port]
        pub outlet: WaterPort,
    }

    #[sysml::part]
    pub struct Tank {
        #[sysml::port]
        pub inlet: Conjugated<WaterPort>,
    }
}

#[sysml::package(name = "DemoContext")] // 4. One part that holds and wires all others
#[sysml::import("DemoTypes::*")]
#[sysml::import("DemoSubsystems::*")]
pub mod context {
    use super::subsystems::*;
    use super::types::*;
    use super::*;

    #[sysml::part]
    #[sysml::connect(interface = Pipe, name = "feed", from = pump.outlet, to = tank.inlet)]
    pub struct DemoSystem {
        #[sysml::part]
        pub pump: Pump,
        #[sysml::part]
        pub tank: Tank,
    }
}
