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
        ":>> period = 0.04 [s];",
        ":>> critical = true;",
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

/// What stands in the `{ .. }` of a usage, metadata, views, and steps written where an action is
/// performed.
#[sysml::package(name = "Rover")]
#[allow(dead_code)]
mod rover {
    use sysml_dsl::prelude::*;

    /// How bad it would be.
    #[sysml::metadata_def]
    pub struct Risk {
        #[sysml::attr(dimensionless)]
        pub level: f64,
    }

    #[sysml::port]
    pub struct Socket {
        #[sysml::attr(unit = "V")]
        pub voltage: f64,
    }

    #[sysml::connection]
    pub struct Axle {
        #[sysml::end]
        pub one: Wheel,
        #[sysml::end]
        pub other: Wheel,
    }

    #[sysml::part]
    #[sysml::metadata(Risk, set(level = 2.0))]
    #[sysml::metadata("ModelingMetadata::Rationale", set(text = "\"It turns.\""))]
    pub struct Wheel {
        #[sysml::port(set(voltage = 24.0 [V]), attrs(peak(ty = "Real", unit = "A", value = "3.0")))]
        pub supply: Socket,
    }

    #[sysml::action]
    pub struct Turn {
        #[sysml::in_param]
        pub speed: f64,
    }

    /// Shows that it is on.
    #[sysml::action(inline)]
    #[sysml::step(on: Turn)]
    #[sysml::step(rest, unordered)]
    pub struct Blink;

    #[sysml::action(inline)]
    pub fn count_down() {
        let mut n = 3.0;
        while n > 0.0 {
            n -= 1.0;
        }
    }

    #[sysml::part]
    #[sysml::perform(turn: Turn, mult = "2", with(speed = 1.5))]
    #[sysml::perform(blink, steps = Blink)]
    #[sysml::perform(start, steps = count_down)]
    #[sysml::connect(name = "axle", connection = Axle, from = left, to = right, doc = "Stiff.")]
    #[sysml::connect(connection = Axle, from = left, to = right, end(third = spare), from_end = "one", to_end = "other")]
    #[sysml::connect(name = "belts", connection = Axle, abstract, no_ends, mult = "[0..*]")]
    pub struct Chassis {
        #[sysml::part]
        pub left: Wheel,
        #[sysml::part]
        pub right: Wheel,
        #[sysml::part]
        pub spare: Wheel,
        #[sysml::item(direction = "out", mult = "2")]
        pub dust: Vec<Dust>,
    }

    #[sysml::item]
    pub struct Dust {
        #[sysml::attr(direction = "in", ordered, mult = "3", unit = "m")]
        pub size: f64,
    }

    #[sysml::view(def)]
    pub struct Table;

    #[sysml::view(name = "wheels", ty = Table)]
    pub struct Wheels;
}

#[test]
fn details_of_usages_are_written_as_sysml() {
    let model = Model {
        packages: vec![rover::sysml_package()],
    };
    let text = emit_model(&model);
    for lines in [
        "metadata def Risk {",
        "@Risk { level = 2.0; }",
        "@ModelingMetadata::Rationale { text = \"It turns.\"; }",
        "port supply : Socket { :>> voltage = 24.0 [V]; attribute peak : Real = 3.0 [A]; }",
        "perform action turn[2] : Turn { in speed = 1.5; }",
        "perform action blink { doc /* Shows that it is on. */ first start; then action on : Turn; action rest; then done; }",
        "then while n > 0.0 { assign n := n - 1.0; }",
        "connection axle : Axle connect left to right { doc /* Stiff. */ }",
        "abstract connection belts[0..*] : Axle;",
        "connection : Axle connect (one ::> left, other ::> right, third ::> spare);",
        "out item dust[2] : Dust;",
        "in attribute size : Real[3] ordered {",
        "view def Table;",
        "view wheels : Table;",
    ] {
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains(lines), "missing `{lines}` in\n{text}");
    }
    // The steps stand where they are performed, and nowhere else.
    assert_eq!(text.matches("action def").count(), 1);
    rover::count_down();
}
