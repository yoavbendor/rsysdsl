//! What only some products have, outside the product line's own packages: a requirement satisfied only by a
//! module some products lack, and a mission context built on one product (with an external ground station). The
//! slice of a product without them drops them, and still audits on its own; the full model keeps them.

use sysml_dsl::prelude::*;

#[sysml::package(name = "RoverLine")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("RoverRequirements::*")]
pub mod rover_line {
    use super::requirements::*;
    use super::*;

    /// A radio packet.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Packet {}

    /// Carries packets.
    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PacketPort {
        #[sysml::out_item]
        pub packet: Packet,
    }

    /// A drill, fitted to some rovers.
    #[sysml::module]
    #[sysml::satisfy(req = DrillDepth, id = "ROV-2")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Drill {
        #[sysml::attr(default = 2.0, unit = "m")]
        pub depth: Quantity<f64>,
    }

    /// The radio every rover has.
    #[sysml::module]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Radio {
        #[sysml::port]
        pub link: PacketPort,
    }

    /// What every rover has.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct RoverCore {
        #[sysml::part]
        pub radio: Radio,
    }

    /// The drill option.
    #[sysml::feature(core = RoverCore)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct DrillKit {
        #[sysml::part]
        pub drill: Drill,
    }

    /// A rover without a drill.
    #[sysml::product(core = RoverCore)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Scout {}

    /// A rover with the drill.
    #[sysml::product(core = RoverCore, features(DrillKit))]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Prospector {}
}

#[sysml::package(name = "RoverRequirements")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod requirements {
    use super::*;

    /// The drill reaches 2 m.
    #[sysml::requirement(id = "ROV-2")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct DrillDepth {}
}

#[sysml::package(name = "RoverMission")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("RoverLine::*")]
pub mod mission {
    use super::rover_line::*;
    use super::*;

    /// The ground station: outside every rover.
    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct GroundStation {
        #[sysml::port]
        pub link: Conjugated<PacketPort>,
    }

    /// The prospecting mission: the drilling rover and its ground station.
    #[sysml::part]
    #[sysml::connect(from = rover.core.radio.link, to = ground.link)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ProspectingMission {
        #[sysml::part]
        pub rover: Prospector,
        #[sysml::part]
        pub ground: GroundStation,
    }
}

fn model() -> Model {
    Model::new(vec![
        rover_line::sysml_package(),
        requirements::sysml_package(),
        mission::sysml_package(),
    ])
}

#[test]
fn the_full_model_keeps_what_only_one_product_has() {
    let audit = sysml_analyze::audit_model_with_stdlib("rover", &model(), None, None, true);
    assert!(audit.ok && audit.validation_warnings == 0, "{audit:#?}");
}

#[test]
fn a_slice_drops_requirements_and_contexts_of_parts_the_product_lacks() {
    let model = model();
    for (p, has) in [("Scout", false), ("Prospector", true)] {
        let slice = sysml_ir::products::product_slice(&model, p).unwrap();
        let text = sysml_emit::emit_model(&slice);
        assert_eq!(
            text.contains("requirement def <'ROV-2'> DrillDepth"),
            has,
            "{p}:\n{text}"
        );
        assert_eq!(
            text.contains("part def ProspectingMission"),
            has,
            "{p}:\n{text}"
        );
        assert!(
            text.contains("part def GroundStation"),
            "{p}: the station itself is no product's part\n{text}"
        );
        let audit = sysml_analyze::audit_model_with_stdlib(p, &slice, None, None, true);
        assert!(
            audit.ok && audit.validation_warnings == 0,
            "{p}: {audit:#?}\n{text}"
        );
    }
}
