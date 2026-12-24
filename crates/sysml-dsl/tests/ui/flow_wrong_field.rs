#[sysml_dsl::sysml::package(name = "Camera")]
mod camera {
    use sysml_dsl::prelude::*;

    #[sysml::item]
    pub struct Image {
        #[sysml::attr(dimensionless)]
        pub width: f64,
    }

    #[sysml::item]
    pub struct Sound {
        #[sysml::attr(dimensionless)]
        pub level: f64,
    }

    #[sysml::flow_def]
    pub struct Stream {
        #[sysml::attr(unit = "s")]
        pub period: f64,
    }

    #[sysml::port]
    pub struct Video {
        #[sysml::out]
        pub image: Image,
    }

    #[sysml::part]
    pub struct Sensor {
        #[sysml::attr(unit = "V")]
        pub supply: Quantity<f64>,
        #[sysml::attr(default = false)]
        pub ready: bool,
        #[sysml::port]
        pub video: Video,
    }

    #[sysml::part]
    pub struct Screen {
        #[sysml::port]
        pub video: Conjugated<Video>,
    }

    #[sysml::part]
    #[sysml::flows(name = "f", flow = Stream, of = Image, from = camera.video.image, to = screen.video.image, set(rate = 0.04 [s]))]
    pub struct Rig {
        #[sysml::part]
        pub camera: Sensor,
        #[sysml::part]
        pub screen: Screen,
    }
}

fn main() {}
