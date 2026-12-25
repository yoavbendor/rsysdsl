//! Traffic bursts and NIC egress shaping. Sensors that send a whole frame back to back, with
//! aligned phases, overflow the switch queues and lose frames; staggering the phases, or
//! shaping the talkers' NICs (`nic.shapingRate`), removes the drops. Shaping moves the wait
//! into the talker's own NIC queue, and gPTP frames are never held by the shaper.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::net::{mbps, Bytes};
use sysml_net::sim::{simulate, RunSummary, StreamSummary};
use sysml_net::spec::NetSpec;

/// The reference network, every sensor sending its frame as one burst (`singleBurst`) at the
/// default phase 0, so all bursts line up; 64 kB per switch queue.
fn spec(sets: &[&str]) -> NetSpec {
    let base = [
        "sim.duration=1.0",
        "sim.warmup=0.1",
        "sim.traceLevel=summary",
        "*.release.pattern=singleBurst",
        "sw*.egress.queues.capacity=64000 [B]",
    ];
    let opts = ElaborateOptions {
        root: None,
        overrides: base
            .iter()
            .filter(|b| {
                !sets
                    .iter()
                    .any(|s| s.split('=').next() == b.split('=').next())
            })
            .chain(sets)
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    elaborate_units(&sysml_net::reference_units(), &opts).unwrap()
}

fn run(sets: &[&str]) -> RunSummary {
    simulate(spec(sets)).unwrap().0
}

const D_SHAPED: [&str; 2] = [
    "d1.nic.shapingRate=300.0E6 [bit/s]",
    "d2.nic.shapingRate=300.0E6 [bit/s]",
];
const C_SHAPED: [&str; 2] = [
    "c1.nic.shapingRate=400.0E6 [bit/s]",
    "c2.nic.shapingRate=400.0E6 [bit/s]",
];

/// Queue drops at the switches, by queue path.
fn switch_drops(r: &RunSummary) -> Vec<(String, u64)> {
    r.ports
        .iter()
        .filter(|p| p.path.contains(".sw"))
        .flat_map(|p| &p.queues)
        .filter(|q| q.drops > 0)
        .map(|q| (q.path.clone(), q.drops))
        .collect()
}

fn stream<'a>(r: &'a RunSummary, name: &str) -> &'a StreamSummary {
    r.streams.iter().find(|s| s.name == name).unwrap()
}

fn nic_queue_peak(r: &RunSummary, node: &str) -> f64 {
    r.ports
        .iter()
        .filter(|p| {
            p.path.ends_with(&format!(".{node}.eth")) || p.path.contains(&format!(".{node}."))
        })
        .flat_map(|p| &p.queues)
        .map(|q| q.max_occupancy_b)
        .fold(0.0, f64::max)
}

#[test]
fn aligned_unshaped_bursts_overflow_the_switch_queues() {
    let r = run(&[]);
    let drops = switch_drops(&r);
    // d1 and d2 (1 Gbit/s each) burst into sw1's port to ecu1 together; c1 and c2 into sw2's
    // port to ecu2.
    assert!(
        drops.iter().any(|(q, _)| q.contains("sw1.egress[p5]")),
        "{drops:?}"
    );
    assert!(
        drops.iter().any(|(q, _)| q.contains("sw2.egress[p5]")),
        "{drops:?}"
    );
    for n in ["sd1", "sd2", "sc1", "sc2"] {
        assert!(stream(&r, n).frames_lost > 0, "{n}");
    }
}

#[test]
fn staggered_phases_remove_the_drops() {
    let r = run(&[
        "d2.release.phase=0.010 [s]",
        "c2.release.phase=0.015 [s]",
        "a1.release.phase=0.020 [s]",
        "a2.release.phase=0.020 [s]",
        "b1.release.phase=0.025 [s]",
        "b2.release.phase=0.025 [s]",
    ]);
    assert_eq!(switch_drops(&r), vec![]);
    assert!(r.streams.iter().all(|s| s.frames_lost == 0));
}

#[test]
fn shaped_talkers_cause_no_drops_and_hold_the_burst_themselves() {
    let sets: Vec<&str> = D_SHAPED.iter().chain(&C_SHAPED).copied().collect();
    let s = spec(&sets);
    assert!(s.code_defaults.is_empty(), "{:?}", s.code_defaults);
    let d1 = s.nodes.iter().find(|n| n.name == "d1").unwrap();
    let sh = d1.egress_shaper.unwrap();
    assert_eq!((sh.rate_bps, sh.burst_b), (mbps(300.0), Bytes(1542.0)));
    assert!(s
        .nodes
        .iter()
        .find(|n| n.name == "a1")
        .unwrap()
        .egress_shaper
        .is_none());

    let r = simulate(s).unwrap().0;
    assert_eq!(switch_drops(&r), vec![]);
    assert!(r.streams.iter().all(|s| s.frames_lost == 0));
    assert!(r.streams.iter().all(|s| s.deadline_misses == 0));
    // The frame now waits in d1's NIC and leaves at the shaped rate: the last datagram is
    // delivered about one frame-time-at-300-Mbit/s after the release.
    let held = nic_queue_peak(&r, "d1");
    assert!(held > 500_000.0, "{held}");
    let paced = held * 8.0 / 300e6;
    let lat = stream(&r, "sd1").latency_max_s.unwrap();
    assert!(lat > 0.95 * paced && lat < 1.1 * paced, "{lat} vs {paced}");
}

#[test]
fn shaping_only_some_talkers_leaves_the_others_bursts() {
    let r = run(&D_SHAPED);
    let drops = switch_drops(&r);
    assert!(!drops.is_empty());
    assert!(
        drops.iter().all(|(q, _)| q.contains("sw2.egress[p5]")),
        "{drops:?}"
    );
    assert_eq!(stream(&r, "sd1").frames_lost, 0);
    assert_eq!(stream(&r, "sd2").frames_lost, 0);
    assert!(stream(&r, "sc1").frames_lost > 0);
}

#[test]
fn gptp_frames_pass_a_saturated_shaper() {
    // c1's NIC is shaped far below its data rate (100 bit/s: a Pdelay_Req waiting for tokens
    // would wait 9 s). Its data queue only grows, yet its gPTP frames leave on time and its
    // clock locks.
    // Long enough for several Pdelay exchanges (one per second) after the bucket runs dry.
    let s = spec(&["c1.nic.shapingRate=100.0 [bit/s]", "sim.duration=3.0"]);
    assert!(
        s.warnings
            .iter()
            .any(|w| w.contains("c1.nic.shapingRate") && w.contains("grows without bound")),
        "{:?}",
        s.warnings
    );
    let r = simulate(s).unwrap().0;
    assert!(stream(&r, "sc1").deadline_misses > 0);
    let c1 = r.clocks.iter().find(|c| c.node == "c1").unwrap();
    assert_eq!(c1.servo_state, "locked");
    assert_eq!(c1.pdelay_lost, 0);
    assert!(c1.syncs_received > 16, "{c1:?}");
    assert!(c1.mean_link_delay_s.is_some());
}
