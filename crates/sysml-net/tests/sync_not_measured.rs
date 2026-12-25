//! A sync requirement passes only on offsets it measured: a run that ends before the settle
//! time has none, and the requirement is unknown: not a pass, and not a failure of the network.

use sysml_ir::Verdict;
use sysml_net::net::reference::baseline8;
use sysml_net::net::{ms, Seconds};
use sysml_net::sim::NetSim;
use sysml_net::spec::TraceLevel;

fn verdict(duration_s: f64) -> (Verdict, String) {
    let mut net = baseline8();
    net.sim.duration_s = Seconds(duration_s);
    net.sim.warmup_s = ms(500.0);
    net.sim.trace_level = TraceLevel::Summary;
    let s = NetSim::new(net.to_spec().unwrap()).unwrap().run();
    let v = s
        .requirements
        .iter()
        .find(|v| v.id == "SyncWithin1us")
        .unwrap();
    (v.status, v.measured.clone())
}

#[test]
fn a_run_shorter_than_the_settle_time_is_not_measured() {
    let (status, measured) = verdict(1.5);
    assert_eq!(status, Verdict::Unknown, "{measured}");
    assert!(measured.starts_with("not measured: "), "{measured}");
}

#[test]
fn a_run_past_the_settle_time_is_measured_and_passes() {
    let (status, measured) = verdict(3.0);
    assert_eq!(status, Verdict::Pass, "{measured}");
    assert!(measured.contains(" samples)"), "{measured}");
}

#[test]
fn a_run_without_requirements_is_no_pass() {
    let mut net = baseline8();
    net.sim.duration_s = ms(100.0);
    net.requirements.clear();
    let summary = NetSim::new(net.to_spec().unwrap()).unwrap().run();
    assert_eq!(summary.status, Verdict::NotApplicable);
}
