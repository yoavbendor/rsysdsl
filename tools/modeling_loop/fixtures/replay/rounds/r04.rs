//! Kestrel buoy (replay-test fixture, round 4): the battery voltage disputed in round 1 (upheld by the reviewer) restated.

use sysml_dsl::prelude::*;

/// The buoy and its parts.
#[sysml::package(name = "KestrelBuoy")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod buoy {
    use super::*;

    /// The foam-filled hull.
    /// Source: Kestrel Buoy.md (line 7): "The hull is a foam-filled disc with a mass of 120 kg."
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Hull {
        /// Source: Kestrel Buoy.md (line 7): "a mass of 120 kg"
        #[sysml::attr(default = 120.0, unit = "kg")]
        pub mass: Quantity<f64>,
        /// Source: Kestrel Buoy.md (line 8): "Its diameter is 1.8 m."
        #[sysml::attr(default = 1.8, unit = "m")]
        pub diameter: Quantity<f64>,
    }

    /// The battery bank.
    /// Source: Kestrel Buoy.md (line 12): "The battery bank runs at 12 V."
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryBank {
        /// The bank's voltage, as the Power section states it.
        /// Source: Kestrel Buoy.md (line 12): "The battery bank runs at 12 V."
        #[sysml::attr(default = 12.0, unit = "V")]
        pub voltage: Quantity<f64>,
    }

    /// A solar panel that charges the battery bank.
    /// Source: Kestrel Buoy.md (line 13): "Each solar panel gives 50 W in full sun."
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarPanel {
        /// Source: Kestrel Buoy.md (line 13): "gives 50 W in full sun"
        #[sysml::attr(default = 50.0, unit = "W")]
        pub full_sun_power: Quantity<f64>,
    }

    /// The anemometer.
    /// Source: Kestrel Buoy.md (line 17): "The anemometer samples the wind every 10 s."
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Anemometer {
        /// Source: Kestrel Buoy.md (line 17): "samples the wind every 10 s"
        #[sysml::attr(default = 10.0, unit = "s")]
        pub sample_period: Quantity<f64>,
    }

    /// The moored weather buoy.
    /// Source: Kestrel Buoy.md (line 3): "The Kestrel buoy is a moored weather buoy for coastal sites."
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct KestrelBuoy {
        #[sysml::part]
        pub hull: Hull,
        #[sysml::part]
        pub battery: BatteryBank,
        #[sysml::part]
        pub panel: SolarPanel,
        #[sysml::part]
        pub anemometer: Anemometer,
    }
}

pub fn build_model() -> Model {
    Model::new(vec![buoy::sysml_package()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_analyze::{audit_model_with_stdlib, lint_model};

    #[test]
    fn model_audits_and_lints_clean() {
        let model = build_model();
        let audit = audit_model_with_stdlib("kestrel_buoy", &model, None, None, true);
        assert!(audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0, "{audit:#?}");
        assert!(lint_model("kestrel_buoy", &model).clean);
    }
}
