//! In Rust: who wants a requirement, what does not satisfy it, what it is derived from, and when a
//! test passes.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Levels")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("RequirementDerivation::*")]
#[sysml::derivation(original = "Whole", derived = "Share")]
#[sysml::not_satisfy(requirement = "Share", by = "Heavy")]
pub mod levels {
    use super::*;

    #[sysml::part]
    #[derive(Debug, Clone, Default)]
    pub struct Pilot;

    #[sysml::part]
    #[sysml::satisfy(req = Whole)]
    #[sysml::not_satisfy(req = Share)]
    #[derive(Debug, Clone, Default)]
    pub struct Drone {
        #[sysml::attr(default = 4.0, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// Nobody gets hurt.
    #[sysml::requirement(concern)]
    #[sysml::stakeholder(name = "pilot", ty = Pilot)]
    #[derive(Debug, Clone, Default)]
    pub struct Safety;

    #[sysml::requirement(id = "R-1")]
    #[sysml::subject(name = "d", ty = Drone)]
    #[sysml::stakeholder(name = "pilot", ty = Pilot)]
    #[sysml::actor(name = "wind", ty = "Pilot")]
    #[sysml::concern(ty = Safety)]
    #[sysml::require_constraint("d.mass <= 5.0 [kg]")]
    #[derive(Debug, Clone, Default)]
    pub struct Whole;

    #[sysml::requirement(id = "R-2")]
    #[derive(Debug, Clone, Default)]
    pub struct Share;

    #[sysml::verification]
    #[sysml::subject(name = "d", ty = Drone)]
    #[sysml::verify(req = Whole)]
    #[sysml::pass_if("d.mass <= 5.0 [kg]")]
    #[derive(Debug, Clone, Default)]
    pub struct Weigh;
}

#[test]
fn all_of_it_is_in_the_sysml() {
    let model = sysml_dsl::ir::Model::new(vec![levels::sysml_package()]);
    let text = sysml_emit::emit_model(&model);
    for line in [
        "concern def Safety {",
        "stakeholder pilot : Pilot;",
        "actor wind : Pilot;",
        "frame concern : Safety;",
        "not satisfy requirement : Share;",
        "not satisfy Share by Heavy;",
        "end #original ::> Whole;",
        "end #derive ::> Share;",
        "PassIf(d.mass <= 5.0 [kg])",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}
