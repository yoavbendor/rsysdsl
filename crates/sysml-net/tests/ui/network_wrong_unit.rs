use sysml_net::net::{gbps, Bridge, Ecu, Sensor};

sysml_net::network! {
    pub fn model() -> Network = "zone";
    nodes {
        sw: Bridge [p1, p2] {}
        cam: Sensor [eth] {}
        ecu: Ecu [eth] {}
    }
    links {
        cam: cam.eth <-> sw.p1 { propagation_delay_s = gbps(1.0); }
        ecu: ecu.eth <-> sw.p2 { propagation_delay_s = 25e-9; }
    }
    streams {
        video: cam.eth -> ecu.eth {}
    }
}

fn main() {
    model();
}
