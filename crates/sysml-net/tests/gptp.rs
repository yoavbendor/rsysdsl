//! gPTP servo timing: syncReceiptTimeout drives holdover, and a slave that never receives a
//! Sync fails the sync-accuracy requirement.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::simulate;
use sysml_net::spec::NetSpec;

fn spec(sets: &[&str]) -> NetSpec {
    let opts = ElaborateOptions {
        root: None,
        overrides: sets
            .iter()
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    elaborate_units(&sysml_net::reference_units(), &opts).unwrap()
}

fn node(s: &NetSpec, name: &str) -> usize {
    s.nodes.iter().position(|n| n.name == name).unwrap()
}

/// Bit error rate on every link of `name`.
fn lossy(s: &mut NetSpec, name: &str, ber: f64) {
    let n = node(s, name);
    let mut hit = 0;
    for l in &mut s.links {
        if l.a.0 == n || l.b.0 == n {
            l.bit_error_rate = ber;
            hit += 1;
        }
    }
    assert!(hit > 0, "{name} has no link");
}

/// Times the servo of `clock` entered holdover (state 3), from its change log.
fn holdover_entries(s: NetSpec, clock: &str) -> usize {
    let (_, obs) = simulate(s).unwrap();
    let path = format!("baseline8.{clock}.clock.servo.servoState");
    obs.history(&path)
        .unwrap()
        .iter()
        .filter(|(_, v)| *v == 3.0)
        .count()
}

#[test]
fn sync_receipt_timeout_sets_when_a_slave_enters_holdover() {
    // A lossy link between d1 and its switch loses Syncs now and then. With a short receipt
    // timeout the servo falls into holdover more often than with a long one.
    let run = |timeout: &str| {
        let mut s = spec(&[
            "sim.duration=3",
            "sim.traceLevel=events",
            &format!("gptp.profile.syncReceiptTimeout={timeout}"),
        ]);
        assert_eq!(s.gptp.sync_receipt_timeout.to_string(), timeout);
        lossy(&mut s, "d1", 2.0e-4);
        holdover_entries(s, "d1")
    };
    let (short, long) = (run("1"), run("8"));
    assert!(short > 0, "no holdover with a 1-interval timeout");
    assert!(
        short > long,
        "timeout 1: {short} holdovers, timeout 8: {long}"
    );
}

#[test]
fn a_slave_that_never_synchronizes_fails_sync_accuracy() {
    let mut s = spec(&["sim.duration=2", "sim.traceLevel=summary"]);
    lossy(&mut s, "d1", 1.0); // every frame to and from d1 is lost
    let (sum, _) = simulate(s).unwrap();
    let d1 = sum.clocks.iter().find(|c| c.node == "d1").unwrap();
    assert_eq!(d1.syncs_received, 0);
    assert_eq!(d1.last_sync_s, None);
    assert_eq!(d1.servo_state, "unlocked");
    let others_synced = sum
        .clocks
        .iter()
        .filter(|c| c.node != "d1" && !c.is_grandmaster && c.gptp_member)
        .all(|c| c.last_sync_s.is_some());
    assert!(others_synced, "{:#?}", sum.clocks);
    let v = sum
        .requirements
        .iter()
        .find(|r| r.measured.contains("offset from GM"))
        .unwrap();
    assert!(!v.pass, "{v:?}");
    assert!(
        v.measured.contains("never synchronized: d1"),
        "{}",
        v.measured
    );
}
