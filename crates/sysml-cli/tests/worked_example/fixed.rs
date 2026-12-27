//! The network `parking`. After an edit: `rsysdsl net-watch --once`.

use sysml_net::net::{ms, us, Bytes, Hertz, Seconds};
use sysml_net::net::{Bridge, Ecu, Release, RequirementKind, Sensor, TxPattern};

/// 30 images a second, each sent as one burst, `phase` after the start of its period.
fn images(phase: Seconds) -> Option<Release> {
    Some(Release {
        period_s: Some(Hertz(30.0).period()),
        phase_s: phase,
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    })
}

sysml_net::network! {
    /// Two cameras, a switch and the ECU that uses the images.
    pub fn network() -> Network = "parking";
    nodes {
        front: Sensor [eth] {}
        rear: Sensor [eth] {}
        sw: Bridge [p1, p2, p3] { set { shared_buffer_b = Some(Bytes(64_000.0)); } }
        ecu: Ecu [eth] {}
    }
    links {
        front_cable: front.eth <-> sw.p1 {}
        ecu_cable: ecu.eth <-> sw.p2 {}
        rear_cable: rear.eth <-> sw.p3 {}
    }
    streams {
        front_video: front.eth -> ecu.eth pcp 4 {
            bytes_per_frame = Some(Bytes(100_000.0));
            release = images(ms(0.0));
            deadline_s = Some(ms(5.0));
        }
        rear_video: rear.eth -> ecu.eth pcp 4 {
            bytes_per_frame = Some(Bytes(100_000.0));
            release = images(ms(16.0)); // half a period after the front camera
            deadline_s = Some(ms(5.0));
        }
    }
    satisfy {
        // Every image arrives within `deadline_s`.
        front_on_time: front_video = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
        rear_on_time: rear_video = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
        clocks_agree: gptp = RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: ms(500.0),
        };
    }
    with |net| {
        net.gptp.grandmaster = Some("ecu".into());
        net.sim.duration_s = Seconds(1.0);
        net.sim.warmup_s = ms(200.0);
    }
}

// Checks this network in `cargo test` and lets `src/bin/emit.rs` write it. Every network needs it.
sysml_net::sysml_checks!(network);
