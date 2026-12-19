//! A sync requirement passes only on offsets it measured: a run that ends before the settle
//! time, or a network with no slave clock, has none, and the requirement fails as not measured.

use sysml_net::net::reference::baseline8;
use sysml_net::sim::NetSim;
use sysml_net::spec::TraceLevel;

fn verdict(duration_s: f64) -> (bool, String) {
    let mut net = baseline8();
    net.sim.duration_s = duration_s;
    net.sim.warmup_s = 0.5;
    net.sim.trace_level = TraceLevel::Summary;
    let s = NetSim::new(net.to_spec().unwrap()).unwrap().run();
    let v = s
        .requirements
        .iter()
        .find(|v| v.id == "SyncWithin1us")
        .unwrap();
    (v.pass, v.measured.clone())
}

#[test]
fn a_run_shorter_than_the_settle_time_fails_as_not_measured() {
    let (pass, measured) = verdict(1.5);
    assert!(!pass, "{measured}");
    assert!(measured.starts_with("not measured: "), "{measured}");
}

#[test]
fn a_run_past_the_settle_time_is_measured_and_passes() {
    let (pass, measured) = verdict(3.0);
    assert!(pass, "{measured}");
    assert!(measured.contains(" samples)"), "{measured}");
}
