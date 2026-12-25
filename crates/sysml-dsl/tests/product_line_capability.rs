//! Products with the same hardware told apart by their own attributes (PL008 stays quiet), and a
//! capability feature that brings no module of its own but `requires` the one that does (PL002
//! stays quiet). Found by the Apollo eval: mission types D, F, G and H fly the same hardware.

use sysml_dsl::prelude::*;

#[sysml::package(name = "MissionModules", layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod mission_modules {
    use super::*;

    /// Where a mission goes.
    #[sysml::enum_def]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub enum Destination {
        #[default]
        EarthOrbit,
        LunarOrbit,
        LunarSurface,
        /// A one-letter variant is a variant, not a constant.
        L,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Capsule {
        #[sysml::attr(budget = "mass", default = 5560.0, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Lander {
        #[sysml::attr(budget = "mass", default = 15100.0, unit = "kg")]
        pub mass: Quantity<f64>,
    }
}

#[sysml::package(name = "MissionCore", layer = "core")]
#[sysml::import("MissionModules::*")]
pub mod mission_core {
    use super::mission_modules::*;
    use super::*;

    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct Spacecraft {
        #[sysml::part]
        pub capsule: Capsule,
    }
}

#[sysml::package(name = "MissionFeatures", layer = "features")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("MissionModules::*")]
#[sysml::import("MissionCore::*")]
pub mod mission_features {
    use super::mission_core::*;
    use super::mission_modules::*;
    use super::*;

    #[sysml::feature(core = Spacecraft)]
    #[derive(Debug, Clone, Copy)]
    pub struct LanderFeature {
        #[sysml::part]
        pub lander: Lander,
    }

    /// Capability: landing on the Moon. No module of its own: it needs the lander.
    #[sysml::feature(core = Spacecraft, requires(LanderFeature))]
    #[derive(Debug, Clone, Copy)]
    pub struct LunarLanding {
        #[sysml::attr(default = 259200.0, unit = "s")]
        pub surface_stay: Quantity<f64>,
    }
}

#[sysml::package(name = "MissionProducts", layer = "products")]
#[sysml::import("MissionModules::*")]
#[sysml::import("MissionCore::*")]
#[sysml::import("MissionFeatures::*")]
pub mod mission_products {
    use super::mission_core::*;
    use super::mission_features::*;
    use super::mission_modules::*;
    use super::*;

    /// Lander tested in Earth orbit.
    #[sysml::product(core = Spacecraft, features(LanderFeature))]
    #[derive(Debug, Clone, Copy)]
    pub struct MissionD {
        #[sysml::attr(default = Destination::EarthOrbit)]
        pub destination: Destination,
    }

    /// Landing dress rehearsal: same hardware, other destination.
    #[sysml::product(core = Spacecraft, features(LanderFeature))]
    #[derive(Debug, Clone, Copy)]
    pub struct MissionF {
        #[sysml::attr(default = Destination::LunarOrbit)]
        pub destination: Destination,
    }

    #[sysml::product(core = Spacecraft, features(LanderFeature, LunarLanding))]
    #[derive(Debug, Clone, Copy)]
    pub struct MissionG {
        #[sysml::attr(default = Destination::LunarSurface)]
        pub destination: Destination,
    }

    /// Same hardware as MissionD, told apart by a one-letter enum value.
    #[sysml::product(core = Spacecraft, features(LanderFeature))]
    #[derive(Debug, Clone, Copy)]
    pub struct MissionL {
        #[sysml::attr(default = Destination::L)]
        pub destination: Destination,
    }
}

fn model() -> Model {
    Model::new(vec![
        mission_modules::sysml_package(),
        mission_core::sysml_package(),
        mission_features::sysml_package(),
        mission_products::sysml_package(),
    ])
}

#[test]
fn same_hardware_products_differ_by_attributes_and_capability_features_need_no_module() {
    let model = model();
    let report = sysml_analyze::lint_model("missions", &model);
    let pl: Vec<(&str, &str)> = report
        .findings
        .iter()
        .filter(|f| f.code.starts_with("PL"))
        .map(|f| (f.code.as_str(), f.element.as_str()))
        .collect();
    assert!(
        pl.is_empty() && report.summary.warning_count == 0,
        "{:#?}",
        report.findings
    );
    // The enum default reaches SysML as a literal.
    let sysml = sysml_emit::emit_model(&model);
    assert!(sysml.contains("Destination::lunarorbit"), "{sysml}");
    assert!(sysml.contains("default Destination::l;"), "{sysml}");
    let audit = sysml_analyze::audit_model_with_stdlib("missions", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{}",
        sysml_emit::emit_model(&model)
    );
}

#[test]
fn identical_products_still_fire_pl008_and_an_empty_feature_pl002() {
    let mut model = model();
    // Without their destinations MissionD and MissionF are the same product; without its
    // attribute LunarLanding is a feature that says nothing.
    for pkg in &mut model.packages {
        for m in &mut pkg.members {
            if let sysml_ir::PackageMember::PartDef(p) = m {
                if p.name == "MissionD" || p.name == "MissionF" {
                    p.attributes.clear();
                }
                if p.name == "LunarLanding" {
                    p.attributes.clear();
                }
            }
        }
    }
    let report = sysml_analyze::lint_model("missions", &model);
    let has = |c: &str, e: &str| {
        report
            .findings
            .iter()
            .any(|f| f.code == c && f.element == e)
    };
    assert!(has("PL008", "MissionF"), "{:#?}", report.findings);
    assert!(has("PL002", "LunarLanding"), "{:#?}", report.findings);
}
