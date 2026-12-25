//! Kestrel buoy (replay-test fixture, round 0): the first model of `Kestrel Buoy.md`.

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
    pub struct BatteryBank {}

    /// The moored weather buoy.
    /// Source: Kestrel Buoy.md (line 3): "The Kestrel buoy is a moored weather buoy for coastal sites."
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct KestrelBuoy {
        #[sysml::part]
        pub hull: Hull,
        #[sysml::part]
        pub battery: BatteryBank,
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
