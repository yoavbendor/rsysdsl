#[sysml::package(name = "HeaterSafety")]
#[sysml::import("SI::*")]
#[sysml::import("ISO26262Metadata::*")]
pub mod heater_safety {
    use super::*;

    #[sysml::requirement(id = "SG-001")]
    #[sysml::safety_goal(asil = AsilB, safe_state = "HeaterOff", ftti_ms = 500)]
    #[sysml::require_constraint(cutoff_time <= max_cutoff_time)]
    pub struct NoOverheating {
        #[sysml::attr(default = 0.5, unit = "s")]
        pub max_cutoff_time: Quantity<f64>,
        #[sysml::attr(unit = "s", evidence)]
        pub cutoff_time: Quantity<f64>,
    }

    #[sysml::item]
    pub struct TooHot {}

    #[sysml::part]
    #[sysml::satisfy(req = NoOverheating, id = "SG-001", bind(cutoff_time = self.cutoff_time))]
    #[sysml::fmea(
        failure_mode = "RelayStuckClosed",
        effect = "Overheating",
        severity = 9,
        occurrence = 2,
        detection = 3,
        asil = AsilB
    )]
    #[sysml::exhibit(name = "mode", state = HeaterMode)]
    pub struct HeaterCutoff {
        #[sysml::attr(default = 0.1, unit = "s")]
        pub cutoff_time: Quantity<f64>,
    }

    #[sysml::state(subject = HeaterCutoff)]
    pub enum HeaterMode {
        #[sysml::initial]
        #[sysml::transition(on = TooHot, to = HeaterOff)]
        Heating,
        HeaterOff,
    }
}
