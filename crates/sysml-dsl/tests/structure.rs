//! Flows with contents, bindings, nested definitions, part usages and constants in Rust.

use sysml_dsl::ir::Model;
use sysml_dsl::prelude::*;
use sysml_emit::emit_model;

#[sysml::package(name = "Camera")]
#[sysml::flows(
    name = "spare",
    of = "Image",
    from = "rig.camera.video.image",
    to = "rig.screen.video.image"
)]
#[sysml::allocate(from = "rig.camera", to = "rig.screen")]
#[allow(dead_code)]
mod camera {
    use sysml_dsl::prelude::*;

    /// Longest exposure.
    #[sysml::attr(unit = "s", ty = "ISQ::DurationValue")]
    pub const MAX_EXPOSURE: f64 = 0.5;

    #[sysml::item]
    pub struct Image {
        #[sysml::attr(dimensionless)]
        pub width: f64,
    }

    /// Images that repeat.
    #[sysml::flow_def]
    pub struct Stream {
        #[sysml::attr(unit = "s", ty = "ISQ::DurationValue")]
        pub period: f64,
        #[sysml::attr(default = false)]
        pub critical: bool,
    }

    #[sysml::port]
    pub struct Video {
        #[sysml::out]
        pub image: Image,
    }

    #[sysml::enum_def(inline)]
    pub enum Mode {
        Day,
        Night,
    }

    #[sysml::attribute_def(inline)]
    pub struct Lens {
        #[sysml::attr(unit = "mm")]
        pub focal_length: f64,
    }

    #[sysml::part]
    #[sysml::nested(Mode, Lens)]
    pub struct Sensor {
        #[sysml::attr(unit = "V")]
        pub supply: Quantity<f64>,
        #[sysml::port]
        pub video: Video,
    }

    #[sysml::part]
    pub struct Screen {
        #[sysml::attr(unit = "V")]
        pub supply: Quantity<f64>,
        #[sysml::port]
        pub video: Conjugated<Video>,
    }

    #[sysml::part]
    #[sysml::flows(name = "frames", flow = Stream, of = Image, from = camera.video.image,
        to = screen.video.image, set(period = 0.04 [s], critical = true))]
    #[sysml::bind(camera.supply = screen.supply)]
    pub struct Rig {
        #[sysml::part]
        pub camera: Sensor,
        #[sysml::part]
        pub screen: Screen,
    }

    #[sysml::part(inline)]
    #[sysml::specializes(Sensor)]
    pub struct FrontCamera {
        #[sysml::attr(redefines, default = 5.0, unit = "V")]
        pub supply: Quantity<f64>,
    }

    #[sysml::part(usage)]
    #[sysml::name = "rig"]
    #[sysml::specializes(Rig)]
    pub struct TestRig {
        #[sysml::part(redefines, body)]
        pub camera: FrontCamera,
    }
}

#[test]
fn structure_is_written_as_sysml() {
    let model = Model {
        packages: vec![camera::sysml_package()],
    };
    let text = emit_model(&model);
    if let Ok(path) = std::env::var("STRUCTURE_OUT") {
        std::fs::write(path, &text).unwrap();
    }
    for line in [
        "attribute maxExposure : ISQ::DurationValue = 0.5 [s]",
        "flow def Stream {",
        "enum def Mode {",
        "attribute def Lens {",
        "flow frames : Stream of Image from camera.video.image to screen.video.image {",
        "attribute :>> period = 0.04 [s];",
        "attribute :>> critical = true;",
        "bind camera.supply = screen.supply;",
        "part rig : Rig {",
        "part camera : Sensor :>> camera {",
        "flow spare of Image from rig.camera.video.image to rig.screen.video.image;",
        "allocate rig.camera to rig.screen;",
    ] {
        assert!(text.contains(line), "missing `{line}` in\n{text}");
    }
    assert_eq!(text.matches("enum def Mode").count(), 1, "only in the part");
    assert_eq!(camera::MAX_EXPOSURE, 0.5);
}
