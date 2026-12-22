//! The Rust network model (`sysml_net::net`) lowers to the same `NetSpec` the SysML elaborator
//! builds, with the same warnings, and the typed API changes what it should.

use std::fmt::Debug;

use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::reference::{baseline8, SensorD128M30};
use sysml_net::net::*;
use sysml_net::sim::NetSim;
use sysml_net::spec::{NetSpec, ShaperSpec, TraceLevel};

fn node<'a>(spec: &'a NetSpec, name: &str) -> &'a sysml_net::spec::NodeSpec {
    spec.nodes.iter().find(|n| n.name == name).unwrap()
}

/// Element by element, so a mismatch names the element.
fn same_elements<T: PartialEq + Debug>(what: &str, a: &[T], b: &[T]) {
    assert_eq!(a.len(), b.len(), "{what}: count");
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert_eq!(x, y, "{what}[{i}]");
    }
}

#[test]
fn baseline8_lowers_to_the_sysml_spec() {
    let mut sysml = elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default())
        .expect("elaborate the SysML reference");
    sysml.warnings.retain(|w| !w.starts_with("lift:"));
    let rust = baseline8().to_spec().expect("lower the Rust model");
    // The reference is not empty: 13 nodes, 12 cables, 9 streams, 2 requirements.
    assert_eq!(
        (
            rust.nodes.len(),
            rust.links.len(),
            rust.streams.len(),
            rust.requirements.len()
        ),
        (13, 12, 9, 2)
    );

    assert_eq!(sysml.system, rust.system, "system");
    same_elements("nodes", &sysml.nodes, &rust.nodes);
    same_elements("links", &sysml.links, &rust.links);
    same_elements("streams", &sysml.streams, &rust.streams);
    assert_eq!(sysml.gptp, rust.gptp, "gptp");
    assert_eq!(sysml.sim, rust.sim, "sim");
    assert_eq!(sysml.requirements, rust.requirements, "requirements");
    assert_eq!(sysml.warnings, rust.warnings, "warnings");
    assert_eq!(sysml.code_defaults, rust.code_defaults, "code_defaults");
    assert_eq!(sysml.findings, rust.findings, "findings");
    assert_eq!(sysml, rust);
}

#[test]
fn baseline8_rust_model_simulates_like_sysml() {
    let mut sysml = elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default())
        .expect("elaborate the SysML reference");
    sysml.warnings.retain(|w| !w.starts_with("lift:"));
    let mut rust = baseline8().to_spec().expect("lower the Rust model");
    for spec in [&mut sysml, &mut rust] {
        spec.sim.duration_s = 2.3;
        spec.sim.warmup_s = 2.0;
        spec.sim.trace_level = TraceLevel::Summary;
    }
    let a = NetSim::new(sysml).unwrap().run();
    let b = NetSim::new(rust).unwrap().run();
    assert!(!a.streams.is_empty());
    assert_eq!(
        serde_json::to_value(&a).unwrap(),
        serde_json::to_value(&b).unwrap(),
        "run summaries differ"
    );
}

#[test]
fn model_changes_flow_into_the_spec() {
    let mut net = baseline8();
    net.part_mut::<SensorD128M30>("d1")
        .unwrap()
        .sensor
        .station
        .nic
        .shaping_rate_bps = Some(200e6);
    net.links
        .iter_mut()
        .find(|l| l.name == "trunk")
        .unwrap()
        .propagation_delay_s = 7.5e-8;
    net.gptp.profile.log_sync_interval = -2;

    let spec = net.to_spec().unwrap();
    assert_eq!(
        node(&spec, "d1").egress_shaper,
        Some(ShaperSpec {
            rate_bps: 200e6,
            burst_b: 1542.0
        })
    );
    assert_eq!(node(&spec, "d2").egress_shaper, None);
    let trunk = spec.links.iter().find(|l| l.name == "trunk").unwrap();
    assert_eq!(trunk.propagation_delay_s, 7.5e-8);
    assert_eq!(spec.gptp.profile.log_sync_interval, -2);
}

#[test]
fn lowering_warns_like_elaborate() {
    let mut net = Network::new("lab");
    let cam = Sensor {
        frame_rate_hz: Some(10.0),
        avg_data_rate_bps: Some(8.0e6),
        station: EndStation {
            clock: PtpClock {
                timestamp_point: TimestampPoint::Software,
                ..PtpClock::default()
            },
            nic: Nic {
                shaping_rate_bps: Some(4.0e6),
                ..Nic::default()
            },
            ..EndStation::default()
        },
        ..Sensor::default()
    };
    net.add_node("cam", cam);
    let mut sw = Bridge::with_ports(2);
    sw.forwarding = ForwardingMode::CutThrough;
    sw.egress.preemption_enabled = true;
    net.add_node("sw", sw);
    net.connect("l1", ("cam", "eth"), ("sw", "p9"));
    net.connect("l2", ("cam", "eth"), ("ghost", "p1"));

    let spec = net.to_spec().unwrap();
    let expected = [
        "lab.cam.nic.shapingRate = 4000000 bit/s is below avgDataRate = 8000000 bit/s: the NIC queue grows without bound",
        "lab.cam.clock.timestampPoint = software: stack timestamping latency is not simulated yet; timestamps are taken at the MAC",
        "lab.sw.forwarding = cutThrough: simulated as storeAndForward for now",
        "lab.sw.egress.preemptionEnabled: 802.3br preemption is not simulated yet",
        "lab.l1: port `eth` or `p9` not found; link ignored",
        "lab.l2: end is not a network node; link ignored",
    ];
    for w in expected {
        assert!(
            spec.warnings.iter().any(|x| x == w),
            "missing warning {w:?} in {:#?}",
            spec.warnings
        );
    }
    // Plus one draft: no grandmaster is named and none is capable.
    let others: Vec<_> = spec
        .warnings
        .iter()
        .filter(|w| !w.starts_with("draft: "))
        .collect();
    assert_eq!(others.len(), expected.len(), "{:#?}", spec.warnings);
    assert_eq!(
        node(&spec, "sw").bridge.as_ref().unwrap().forwarding,
        ForwardingMode::CutThrough
    );
    assert!(spec.links.is_empty(), "both links are ignored");
}

/// A model's own part definition, with a field the vocabulary does not have.
#[derive(Debug, Clone)]
struct Camera {
    sensor: Sensor,
    price_usd: f64,
}
sysml_net::net_node!(Camera, sensor: Sensor);

#[test]
fn user_part_types_keep_their_own_fields() {
    let mut net = Network::new("rig");
    let mut cam = Camera {
        sensor: Sensor::default(),
        price_usd: 120.0,
    };
    cam.sensor.frame_rate_hz = Some(30.0);
    net.add_node("cam", cam);

    let back = net
        .part::<Camera>("cam")
        .expect("the Camera is still a Camera");
    assert_eq!(back.price_usd, 120.0);
    assert!(net.part::<Sensor>("cam").is_none());
    assert_eq!(net.node("cam").unwrap().type_name(), "Camera");

    let spec = net.to_spec().unwrap();
    assert_eq!(node(&spec, "cam").type_name, "Camera");
    assert_eq!(node(&spec, "cam").frame_rate_hz, Some(30.0));
}
