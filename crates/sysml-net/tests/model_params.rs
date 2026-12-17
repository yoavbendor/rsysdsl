//! The simulator runs on model values only: the elaborator reports every value it had to supply
//! itself, and each timing parameter of the model changes the run the way it says.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::{simulate, ClockSummary, RunSummary, StreamSummary};
use sysml_net::spec::NetSpec;

fn spec(sets: &[&str]) -> NetSpec {
    let opts = ElaborateOptions {
        root: None,
        overrides: ["sim.duration=4", "sim.warmup=2"]
            .iter()
            .chain(sets)
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    elaborate_units(&sysml_net::reference_units(), &opts).unwrap()
}

fn run(sets: &[&str]) -> RunSummary {
    simulate(spec(sets)).unwrap().0
}

fn clock<'a>(r: &'a RunSummary, node: &str) -> &'a ClockSummary {
    r.clocks.iter().find(|c| c.node == node).unwrap()
}

fn stream<'a>(r: &'a RunSummary, name: &str) -> &'a StreamSummary {
    r.streams.iter().find(|s| s.name == name).unwrap()
}

#[test]
fn the_reference_model_needs_no_value_from_code() {
    assert_eq!(spec(&[]).code_defaults, Vec::<String>::new());
}

#[test]
fn a_value_missing_from_model_and_library_is_reported() {
    // A library without the clock's drift bound: the elaborator must say it supplied one.
    let lib = sysml_net::STD_NET_SYSML.replace(
        "attribute nominalDriftPpm : Real default 25.0;",
        "attribute nominalDriftPpm : Real;",
    );
    assert_ne!(
        lib,
        sysml_net::STD_NET_SYSML,
        "library text changed: update this test"
    );
    let units = vec![
        ("SysmlStdNet.sysml".to_string(), lib),
        (
            "NetSensorsRef.sysml".to_string(),
            sysml_net::NET_SENSORS_REF_SYSML.to_string(),
        ),
    ];
    let s = elaborate_units(&units, &ElaborateOptions::default()).unwrap();
    assert!(
        s.code_defaults
            .iter()
            .any(|d| d.ends_with(".clock.nominalDriftPpm = 25")),
        "{:?}",
        s.code_defaults
    );
}

#[test]
fn phy_latency_is_compensated_only_when_timestamps_are_taken_at_the_phy() {
    let base = run(&[]);
    let at_phy = run(&["c1.eth.phyTxLatency=0.0000003"]);
    let at_mac = run(&[
        "c1.eth.phyTxLatency=0.0000003",
        "c1.clock.timestampPoint=TimestampPoint::mac",
    ]);
    let mld = |r: &RunSummary| clock(r, "c1").mean_link_delay_s.unwrap() * 1e9;
    let off = |r: &RunSummary| clock(r, "c1").max_abs_offset_after_settle_s * 1e9;
    // At the PHY the 300 ns are outside the measured path; at the MAC half of them land in the
    // link delay and, being one-way, in the clock offset.
    assert!(
        (mld(&at_phy) - mld(&base)).abs() < 1.0,
        "{} {}",
        mld(&at_phy),
        mld(&base)
    );
    assert!(
        (mld(&at_mac) - mld(&base) - 150.0).abs() < 10.0,
        "{}",
        mld(&at_mac)
    );
    assert!(off(&at_phy) < 50.0, "{}", off(&at_phy));
    assert!(off(&at_mac) > 120.0, "{}", off(&at_mac));
}

#[test]
fn the_listeners_receive_path_counts_in_latency() {
    let base = stream(&run(&[]), "sc1").latency_max_s.unwrap();
    let slow = stream(&run(&["ecu2.stack.rxProcessing.mean=0.0001"]), "sc1")
        .latency_max_s
        .unwrap();
    assert!(
        ((slow - base) * 1e6 - 100.0).abs() < 0.5,
        "{base} -> {slow}"
    );
}

#[test]
fn dynamic_as_capable_follows_the_pdelay_threshold() {
    let ok = run(&["gptp.profile.asCapableStatic=false"]);
    assert_eq!(clock(&ok, "c1").servo_state, "locked");
    // A threshold below the link delay: the port never becomes asCapable, so no Sync is used.
    let short = run(&[
        "gptp.profile.asCapableStatic=false",
        "gptp.profile.neighborPropDelayThresh=0.000000001",
    ]);
    let c1 = clock(&short, "c1");
    assert_eq!(
        (c1.servo_state.as_str(), c1.syncs_received),
        ("unlocked", 0)
    );
}
