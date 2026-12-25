use sysml_net::net::{Bridge, Ecu, RequirementKind, Seconds, Sensor};

sysml_net::network! {
    pub fn model() -> Network = "zone";
    nodes {
        sw: Bridge [p1, p2, p3] {
            set { clock.drift_pm = Some(1.0); }
            port p1 vlans [10, 20];
            rule closed on [p2] { offset = 12; }
            event close enables [closed] disables [] { at_s = Seconds(2.0); }
        }
        cam: Sensor [eth] {}
        ecu: Ecu [eth] {}
    }
    links {
        cam: cam.eth <-> sw.p1 {}
        ecu: ecu.eth <-> sw.p2 {}
    }
    streams {
        video: cam.eth -> ecu.eth vlan 10 pcp 5 {}
    }
    satisfy {
        arrives: video = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
    }
}

fn main() {
    model();
}
