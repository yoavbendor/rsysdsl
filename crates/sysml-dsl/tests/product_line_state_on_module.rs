//! A state machine whose subject is a module only some products have: the slice of a product
//! without that module drops the machine with the module, and still audits on its own.

use sysml_dsl::prelude::*;

#[sysml::package(name = "RoverLine")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod rover_line {
    use super::*;

    /// A drill, fitted to some rovers.
    #[sysml::module]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Drill {
        #[sysml::attr(default = 2.0, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// The drill reached its depth.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct DepthReached {}

    /// What the drill does.
    #[sysml::state(subject = Drill)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum DrillMode {
        #[sysml::initial]
        #[sysml::transition(on = DepthReached, to = Stowed)]
        Drilling,
        Stowed,
    }

    /// What every rover has.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct RoverCore {}

    /// The drill option.
    #[sysml::feature(core = RoverCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct DrillKit {
        #[sysml::part]
        pub drill: Drill,
    }

    /// A rover without a drill.
    #[sysml::product(core = RoverCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct Scout {}

    /// A rover with the drill.
    #[sysml::product(core = RoverCore, features(DrillKit))]
    #[derive(Debug, Clone, Copy)]
    pub struct Prospector {}
}

#[test]
fn a_state_machine_goes_with_its_subject_in_a_product_slice() {
    let model = Model::new(vec![rover_line::sysml_package()]);
    let audit = sysml_emit::audit_model_with_stdlib("rover", &model, None, None, true);
    assert!(audit.ok && audit.validation_warnings == 0, "{audit:#?}");
    for (p, has) in [("Scout", false), ("Prospector", true)] {
        let slice = sysml_emit::product_line::product_slice(&model, p).unwrap();
        let text = sysml_emit::emit_model(&slice);
        assert_eq!(text.contains("state def DrillMode"), has, "{p}:\n{text}");
        let audit = sysml_emit::audit_model_with_stdlib(p, &slice, None, None, true);
        assert!(
            audit.ok && audit.validation_warnings == 0,
            "{p}: {audit:#?}\n{text}"
        );
    }
}
