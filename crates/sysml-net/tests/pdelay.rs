//! 802.1AS Pdelay: every port of every gPTP node measures its link (MDPdelayReq), so each link
//! is measured from both ends, and the request interval timer runs on the port's LocalClock
//! (the free-running oscillator), not on the synchronized time.

use std::cell::RefCell;
use std::rc::Rc;
use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::{simulate, simulate_with_capture, CaptureRequest, RunSummary};
use sysml_net::spec::NetSpec;

fn spec(sets: &[&str]) -> NetSpec {
    let opts = ElaborateOptions {
        root: None,
        overrides: ["sim.traceLevel=summary"]
            .iter()
            .chain(sets)
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    elaborate_units(&sysml_net::reference_units(), &opts).unwrap()
}

fn port_path(s: &NetSpec, (node, port): (usize, usize)) -> String {
    let n = &s.nodes[node];
    format!(".{}.egress[{}]", n.name, n.ports[port].name)
}

fn pdelay_of<'a>(r: &'a RunSummary, suffix: &str) -> &'a sysml_net::sim::PortPdelaySummary {
    let p = r.ports.iter().find(|p| p.path.ends_with(suffix)).unwrap();
    p.pdelay
        .as_ref()
        .unwrap_or_else(|| panic!("{suffix}: no Pdelay"))
}

#[test]
fn every_gptp_link_is_measured_from_both_ends() {
    let s = spec(&["sim.duration=3.0", "sim.warmup=0.5"]);
    let links = s.links.clone();
    let (r, _) = simulate(s.clone()).unwrap();
    // Every link of the reference network joins two gPTP nodes (time-aware bridges).
    assert_eq!(
        r.ports.iter().filter(|p| p.pdelay.is_some()).count(),
        2 * links.len()
    );
    for l in &links {
        let (a, b) = (
            pdelay_of(&r, &port_path(&s, l.a)),
            pdelay_of(&r, &port_path(&s, l.b)),
        );
        for (end, pd) in [("a", a), ("b", b)] {
            assert!(pd.requests >= 3, "{} {end}: {pd:?}", l.name);
            assert_eq!(pd.lost, 0, "{} {end}", l.name);
            assert!(pd.as_capable);
            let err = (pd.mean_link_delay_s - l.propagation_delay_s.0).abs();
            assert!(
                err < 10e-9,
                "{} {end}: {pd:?} vs {}",
                l.name,
                l.propagation_delay_s
            );
            assert!(
                (pd.neighbor_rate_ratio - 1.0).abs() < 1e-3,
                "{} {end}: {pd:?}",
                l.name
            );
        }
        // Each end measures the other's rate: the two ratios are each other's inverse.
        let prod = a.neighbor_rate_ratio * b.neighbor_rate_ratio;
        assert!((prod - 1.0).abs() < 1e-7, "{}: {a:?} {b:?}", l.name);
    }
}

#[derive(Clone, Default)]
struct Collect(Rc<RefCell<Vec<CaptureRecord>>>);

impl CaptureSink for Collect {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.borrow_mut().push(r.clone());
        Ok(())
    }
}

/// Wire times (ns) of the Pdelay_Req frames a port sends.
fn pdelay_req_times(recs: &[CaptureRecord], port: &str) -> Vec<f64> {
    recs.iter()
        .filter(|r| r.port.ends_with(port) && r.direction == Direction::Egress)
        .filter(|r| {
            let b = r.packet.bytes();
            b.len() > 15 && b[12..14] == [0x88, 0xF7] && b[14] & 0x0f == 2
        })
        .map(|r| r.time.0 as f64)
        .collect()
}

#[test]
fn pdelay_timers_run_on_the_local_oscillator() {
    // Two sensors whose oscillators run 50 ppm fast and 50 ppm slow. Once synchronized, their
    // disciplined clocks agree with the grandmaster; their Pdelay intervals must not.
    let s = spec(&[
        "sim.duration=8.0",
        "sim.warmup=1.0",
        "c1.clock.driftPpm=50.0",
        "c2.clock.driftPpm=-50.0",
    ]);
    let sink = Collect::default();
    let req = CaptureRequest {
        ports: vec!["*.c1.*".into(), "*.c2.*".into()],
        sink: Box::new(sink.clone()),
    };
    let (r, _, _) = simulate_with_capture(s, None, Some(req)).unwrap();
    for c in ["c1", "c2"] {
        let k = r.clocks.iter().find(|k| k.node == c).unwrap();
        assert_eq!(k.servo_state, "locked", "{k:?}");
    }
    let recs = sink.0.borrow();
    let mean_interval = |port: &str| {
        let t = pdelay_req_times(&recs, port);
        assert!(t.len() >= 6, "{port}: {t:?}");
        (t[t.len() - 1] - t[0]) / (t.len() - 1) as f64
    };
    let (i1, i2) = (mean_interval(".c1.eth"), mean_interval(".c2.eth"));
    // 1 s on each oscillator. A queued Pdelay_Req can wait behind one data frame (12 us at
    // 1 Gbit/s), which the mean over 7 intervals cuts to under 2 us.
    let (e1, e2) = (1e9 / (1.0 + 50e-6), 1e9 / (1.0 - 50e-6));
    assert!((i1 - e1).abs() < 3_000.0, "c1: {i1} vs {e1}");
    assert!((i2 - e2).abs() < 3_000.0, "c2: {i2} vs {e2}");
    // On the synchronized clock both would be 1 s apart; here they drift 100 us per second.
    assert!(i2 - i1 > 90_000.0, "{i1} {i2}");
}

#[test]
fn every_port_has_its_own_as_capable() {
    // Dynamic asCapable with a threshold below every link's delay: no port, upstream or
    // downstream, becomes asCapable, so no Sync is sent at all.
    let s = spec(&[
        "sim.duration=3.0",
        "sim.warmup=0.5",
        "gptp.profile.asCapableStatic=false",
        "gptp.profile.neighborPropDelayThresh=1.0E-9 [s]",
    ]);
    let (r, _) = simulate(s).unwrap();
    let pds: Vec<_> = r.ports.iter().filter_map(|p| p.pdelay.as_ref()).collect();
    assert!(!pds.is_empty());
    assert!(pds.iter().all(|p| !p.as_capable && p.requests >= 3));
    assert!(
        r.clocks.iter().all(|c| c.syncs_received == 0),
        "{:?}",
        r.clocks
    );
    // With the profile's threshold every port is asCapable and every clock locks.
    let (r, _) = simulate(spec(&[
        "sim.duration=3.0",
        "sim.warmup=0.5",
        "gptp.profile.asCapableStatic=false",
    ]))
    .unwrap();
    assert!(r
        .ports
        .iter()
        .filter_map(|p| p.pdelay.as_ref())
        .all(|p| p.as_capable));
    assert!(r
        .clocks
        .iter()
        .filter(|c| !c.is_grandmaster && c.gptp_member)
        .all(|c| c.servo_state == "locked"));
}
