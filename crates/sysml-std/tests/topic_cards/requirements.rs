#[sysml::package(name = "DoorRequirements")]
#[sysml::import("SI::*")]
#[sysml::import("ModelingMetadata::*")]
#[sysml::logic_rule(id = "one_state", "door(P, A) && door(P, B) && A != B => false")]
pub mod door_requirements {
    use super::*;

    // A number: the limit has a value, the measured side is evidence and has none.
    #[sysml::requirement(id = "DOOR-001")]
    #[sysml::rationale("Source: Door spec › Closing (line 12): shall close within 4 s")]
    #[sysml::require_constraint(closing_time <= max_closing_time)]
    pub struct ClosesInTime {
        #[sysml::attr(default = 4.0, unit = "s")]
        pub max_closing_time: Quantity<f64>,
        #[sysml::attr(unit = "s", evidence)]
        pub closing_time: Quantity<f64>,
    }

    // A rule without a number.
    #[sysml::requirement(id = "DOOR-002")]
    #[sysml::rationale("Source: Door spec › Driving (line 15): shall be shut while driving")]
    #[sysml::require_logic("door(driving, shut)")]
    pub struct ShutWhileDriving {}

    // The part that meets the first one; `bind` says with which of its values.
    #[sysml::part]
    #[sysml::satisfy(req = ClosesInTime, id = "DOOR-001", bind(closing_time = self.stroke_time))]
    #[sysml::satisfy(req = ShutWhileDriving, id = "DOOR-002")]
    pub struct DoorDrive {
        /// Source: Drive sheet › Stroke (line 2): "one stroke takes 3.2 s"
        #[sysml::attr(default = 3.2, unit = "s")]
        pub stroke_time: Quantity<f64>,
    }

    // A rule without a number has no value to bind: a test case is its link.
    #[sysml::verification]
    #[sysml::verify(req = ShutWhileDriving, id = "DOOR-002")]
    pub struct TryToOpenWhileDriving {}
}
