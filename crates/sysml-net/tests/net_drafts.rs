//! Drafts: undecided values are used and reported as warnings, never errors
//! (DESIGN 2026-12-18, §6).

use sysml_net::net::reference::{baseline8, SensorA2M10};
use sysml_net::net::*;
use sysml_net::sim::NetSim;
use sysml_net::spec::TraceLevel;

fn drafts(spec: &sysml_net::spec::NetSpec) -> Vec<&String> {
    spec.warnings
        .iter()
        .filter(|w| w.starts_with("draft: "))
        .collect()
}

#[test]
fn baseline8_has_no_drafts() {
    let spec = baseline8().to_spec_denying_drafts().unwrap();
    assert!(drafts(&spec).is_empty());
}

#[test]
#[allow(deprecated)] // the compiler warning is the point of draft!; the test silences it
fn a_draft_value_is_used_and_reported() {
    let mut net = baseline8();
    let speed = sysml_net::draft!(net, "act1.eth.linkSpeed", 1.0e9, "no datasheet yet");
    let act = net.node_mut("act1").unwrap();
    if let DeviceMut::Actuator(a) = act.device_mut() {
        a.station.eth.link_speed_bps = BitsPerSecond(speed);
    }
    let spec = net.to_spec().unwrap();
    let act1 = spec.node_index("act1").unwrap();
    assert_eq!(spec.nodes[act1].ports[0].link_speed_bps, gbps(1.0));
    assert_eq!(
        drafts(&spec),
        vec!["draft: act1.eth.linkSpeed = 1000000000.0 assumed (no datasheet yet); fill in"]
    );
    let e = net.to_spec_denying_drafts().unwrap_err();
    assert!(e.starts_with("1 draft(s) left"), "{e}");
}

#[test]
fn a_missing_grandmaster_becomes_a_draft() {
    let mut net = baseline8();
    net.gptp.grandmaster = None;
    let spec = net.to_spec().unwrap();
    assert_eq!(spec.gptp.grandmaster, spec.node_index("ecu1"));
    assert_eq!(
        drafts(&spec),
        vec!["draft: baseline8.gptp.grandmaster = ecu1 assumed (the first grandmaster-capable node); fill in"]
    );
    // and nothing can be the grandmaster:
    if let DeviceMut::Ecu(e) = net.node_mut("ecu1").unwrap().device_mut() {
        e.station.grandmaster_capable = false;
    }
    let spec = net.to_spec().unwrap();
    assert_eq!(spec.gptp.grandmaster, None);
    assert!(
        drafts(&spec)[0].contains("grandmaster = none assumed"),
        "{:?}",
        drafts(&spec)
    );
}

#[test]
fn a_sensor_without_a_period_streams_at_its_frame_rate_as_a_draft() {
    let mut net = baseline8();
    net.part_mut::<SensorA2M10>("a1")
        .unwrap()
        .sensor
        .release
        .period_s = None;
    net.sim.duration_s = Seconds(2.3);
    net.sim.trace_level = TraceLevel::Summary;
    let spec = net.to_spec().unwrap();
    let sa1 = spec.streams.iter().find(|s| s.name == "sa1").unwrap();
    assert!((sa1.traffic.period_s - ms(100.0)).abs() < Seconds(1e-12));
    assert_eq!(
        drafts(&spec),
        vec!["draft: baseline8.sa1.release.period = 0.1 s assumed (one frame per period at the talker's frame rate); fill in"]
    );
    // The draft is simulated like any value.
    let s = NetSim::new(spec).unwrap().run();
    let st = s.streams.iter().find(|x| x.name == "sa1").unwrap();
    assert!(st.frames_delivered > 0);
}
