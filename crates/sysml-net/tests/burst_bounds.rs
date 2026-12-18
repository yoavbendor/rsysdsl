//! P2 burst-alignment bounds (`sim::burst_bounds`): the golden numbers of PLAN §1, the
//! simulator as oracle (no queue ever holds more than its bound), and the findings that
//! `net-check` reports.

use sysml_net::check::Severity;
use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::{burst_bounds, simulate, BurstReport, QueueBound, RunSummary};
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

fn queue<'a>(r: &'a BurstReport, port: &str, q: u8) -> &'a QueueBound {
    r.queues
        .iter()
        .find(|x| x.port == port && x.queue == q)
        .unwrap_or_else(|| panic!("no bound for {port} queue {q}"))
}

const STAGGERED: [&str; 6] = [
    "d2.release.phase=0.010 [s]",
    "c2.release.phase=0.015 [s]",
    "a1.release.phase=0.020 [s]",
    "a2.release.phase=0.020 [s]",
    "b1.release.phase=0.025 [s]",
    "b2.release.phase=0.025 [s]",
];

/// Run the simulator and check every queue against its bound; returns the run.
fn oracle(sets: &[&str]) -> (BurstReport, RunSummary) {
    let mut all = vec!["sim.duration=2.3", "sim.traceLevel=summary"];
    all.extend_from_slice(sets);
    check_against_sim(spec(&all), sets)
}

fn check_against_sim(sp: NetSpec, sets: &[&str]) -> (BurstReport, RunSummary) {
    let r = burst_bounds(&sp).unwrap();
    let (s, _) = simulate(sp).unwrap();
    let mut checked = 0;
    for q in s.ports.iter().flat_map(|p| &p.queues) {
        if q.max_occupancy_b == 0.0 || q.path.ends_with("queues[7]") {
            continue; // idle, or gPTP's own queue
        }
        let b = r
            .queues
            .iter()
            .find(|b| b.queue_path == q.path)
            .unwrap_or_else(|| panic!("{sets:?}: {} holds data but has no bound", q.path));
        // The modelled-phase bound holds from the start here: the bursts are 5 ms or more
        // apart, beyond the clocks' initial offsets, so start-up does not line them up.
        assert!(
            q.max_occupancy_b <= b.backlog_b && b.backlog_b <= b.worst_backlog_b + 1.0,
            "{sets:?}: {} reached {} B, bound {} B (worst alignment {} B)",
            q.path,
            q.max_occupancy_b,
            b.backlog_b,
            b.worst_backlog_b
        );
        checked += 1;
    }
    assert!(checked > 5, "{sets:?}: only {checked} queues carried data");
    (r, s)
}

/// PLAN §1: coherent singleBurst at sw1 -> ecu1 builds a ~608 kB backlog. The bound is exact
/// on the release pattern, so it lands just above what the simulator reaches (627 kB).
#[test]
fn coherent_single_burst_golden_backlog() {
    let (r, s) = oracle(&["*.release.pattern=singleBurst"]);
    let q = queue(&r, "baseline8.sw1.p5", 4);
    assert!(
        (q.backlog_b - 608_000.0).abs() / 608_000.0 < 0.05,
        "bound {} B vs golden 608 kB +-5 %",
        q.backlog_b
    );
    let simq = s
        .ports
        .iter()
        .flat_map(|p| &p.queues)
        .find(|x| x.path == q.queue_path)
        .unwrap();
    assert!(
        q.backlog_b - simq.max_occupancy_b < 0.01 * q.backlog_b,
        "bound {} B should be within 1 % of the simulated peak {} B",
        q.backlog_b,
        simq.max_occupancy_b
    );
    // §1: ~9.7 ms last-byte delay end to end for sd1 = d1's NIC queue plus sw1's.
    let d1 = queue(&r, "baseline8.d1.eth", 4);
    let total = d1.delay_s + q.delay_s;
    assert!(
        (total - 9.7e-3).abs() / 9.7e-3 < 0.10,
        "sd1 delay bound {total}"
    );
    assert_eq!(q.streams, ["sa1", "sa2", "sb1", "sb2", "sd1", "sd2"]);
    assert_eq!(q.inputs, 4);
    // The six sensing streams: 276 Mbit/s of data on average (§1), 4-7 % more on the wire.
    let overhead = q.avg_bps / 276e6;
    assert!((1.03..1.07).contains(&overhead), "{}", q.avg_bps);
}

/// §1: perLineBurst spreads each frame over its lines, so the backlog falls from ~600 kB to a
/// few kB; paced, near zero.
#[test]
fn line_bursts_and_pacing_shrink_the_backlog() {
    for (pat, max_kb) in [("perLineBurst", 12.0), ("paced", 100.0)] {
        let set = format!("*.release.pattern={pat}");
        let (r, _) = oracle(&[set.as_str()]);
        let q = queue(&r, "baseline8.sw1.p5", 4);
        assert!(q.backlog_b < max_kb * 1e3, "{pat}: {} B", q.backlog_b);
    }
}

#[test]
fn bounds_hold_in_the_simulator() {
    let mut stag = vec!["*.release.pattern=singleBurst"];
    stag.extend_from_slice(&STAGGERED);
    oracle(&stag);
    oracle(&[
        "*.release.pattern=singleBurst",
        "d1.nic.shapingRate=300.0E6 [bit/s]",
        "d2.nic.shapingRate=300.0E6 [bit/s]",
        "c1.nic.shapingRate=400.0E6 [bit/s]",
    ]);
    oracle(&["*.release.pattern=paced", "sw*.kind=transparent"]);
}

/// Aligned bursts overflow a 100 kB queue: an error. Staggered phases fit in the steady state,
/// but a talker that loses sync can line its burst up again: a warning.
#[test]
fn queue_capacity_findings_follow_the_phases() {
    let cap = "sw*.egress.queues.capacity=100000 [B]";
    let r = burst_bounds(&spec(&["*.release.pattern=singleBurst", cap])).unwrap();
    let f = r
        .findings
        .iter()
        .find(|f| f.check == "buffer_overflow_risk" && f.elements[0] == "baseline8.sw1.p5")
        .expect("overflow at sw1 -> ecu1");
    assert_eq!(f.severity, Severity::Error, "{f:?}");
    assert!(f.is_error());

    let mut sets = vec!["*.release.pattern=singleBurst", cap];
    sets.extend_from_slice(&STAGGERED);
    let r = burst_bounds(&spec(&sets)).unwrap();
    let q = queue(&r, "baseline8.sw1.p5", 4);
    assert!(q.backlog_b < 100_000.0, "staggered bound {}", q.backlog_b);
    assert!(q.worst_backlog_b > 100_000.0, "worst {}", q.worst_backlog_b);
    let errs: Vec<_> = r.findings.iter().filter(|f| f.is_error()).collect();
    assert!(errs.is_empty(), "{errs:#?}");
    assert!(r.findings.iter().any(|f| f.check == "buffer_overflow_risk"
        && f.severity == Severity::Warning
        && f.elements[0] == "baseline8.sw1.p5"));
}

#[test]
fn overload_and_allows() {
    // A 100 Mbit/s link to ecu1 cannot carry 276 Mbit/s.
    let r = burst_bounds(&spec(&["ecu1.eth.linkSpeed=100.0E6 [bit/s]"])).unwrap();
    let f: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.check == "link_overload")
        .collect();
    assert!(
        f.iter()
            .any(|f| f.is_error() && f.elements.iter().any(|e| e == "baseline8.sw1.p5")),
        "{f:#?}"
    );
}

/// The reference network plus two more streams from c1 (to ecu1 and act1), all three in one
/// multicast group, or the act1 one broadcast.
fn with_c1_streams(body: &str, extra: &str, sets: &[&str]) -> NetSpec {
    let text = sysml_net::NET_SENSORS_REF_SYSML
        .replace(
            "#stream flow sc1 of UdpDatagram from c1.eth to ecu2.eth { :>> criticality = Criticality::control;",
            &format!("#stream flow sc1 of UdpDatagram from c1.eth to ecu2.eth {{{body} :>> criticality = Criticality::control;"),
        )
        .replace(
            "        // stream -> path allocation",
            &format!(
                "        #stream flow sc1b of UdpDatagram from c1.eth to ecu1.eth {{{body} :>> criticality = Criticality::control; }}\n\
                 \x20       #stream flow sc1c of UdpDatagram from c1.eth to act1.eth {{{body}{extra} :>> criticality = Criticality::control; }}\n\
                 \x20       // stream -> path allocation"
            ),
        );
    let units = vec![
        (
            "SysmlStdNet.sysml".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ),
        ("NetSensorsRef.sysml".to_string(), text),
    ];
    let opts = ElaborateOptions {
        root: None,
        overrides: ["sim.duration=2.3", "sim.traceLevel=summary"]
            .iter()
            .chain(sets)
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    let sp = elaborate_units(&units, &opts).unwrap();
    assert_eq!(
        sp.streams
            .iter()
            .filter(|s| s.name.starts_with("sc1"))
            .count(),
        3
    );
    sp
}

#[test]
fn bounds_hold_for_multicast_and_broadcast() {
    let burst = ["*.release.pattern=singleBurst"];
    let grouped = with_c1_streams(r#" :>> group = "c1video";"#, "", &burst);
    let (r, _) = check_against_sim(grouped, &burst);
    // The group is released once: one flow with all three names, on every branch.
    let q = queue(&r, "baseline8.c1.eth", 5);
    assert_eq!(q.streams, ["sc1", "sc1b", "sc1c"]);
    let bcast = with_c1_streams("", " :>> broadcast = true;", &burst);
    let (r, _) = check_against_sim(bcast, &burst);
    // Flooded: the broadcast reaches ecu2's port as well as its listener's.
    assert!(r
        .queues
        .iter()
        .any(|q| q.port == "baseline8.sw2.p5" && q.streams.iter().any(|s| s == "sc1c")));
}

#[test]
fn bounds_hold_across_seeds() {
    for seed in ["sim.seed=7", "sim.seed=12345"] {
        let mut sets = vec!["*.release.pattern=perLineBurst", seed];
        sets.extend_from_slice(&STAGGERED[..3]);
        oracle(&sets);
    }
}

/// A model that studies drops on purpose says so: the overflow stays in the report, allowed.
#[test]
fn an_allow_keeps_the_overflow_as_allowed() {
    let r = burst_bounds(&spec(&[
        "*.release.pattern=singleBurst",
        "sw*.egress.queues.capacity=100000 [B]",
        r#"sw1.p5.allow=("buffer_overflow_risk: drop study at ecu1")"#,
    ]))
    .unwrap();
    let f = r
        .findings
        .iter()
        .find(|f| f.check == "buffer_overflow_risk" && f.elements[0] == "baseline8.sw1.p5")
        .unwrap();
    assert_eq!(f.allowed.as_deref(), Some("drop study at ecu1"));
    assert!(!f.is_error());
    // sw2's port to ecu2 is not allowed and still fails.
    assert!(r
        .findings
        .iter()
        .any(|f| f.is_error() && f.elements[0] == "baseline8.sw2.p5"));
}
