//! A run in pieces, and model changes during a run (DESIGN 2026-12-18, step 2).

use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::{gbps, mbps, ms, Bytes, Seconds};
use sysml_net::sim::{NetSim, RunSummary};
use sysml_net::spec::{NetSpec, ShaperSpec, TraceLevel};

fn spec(duration: f64) -> NetSpec {
    let mut s =
        elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default()).unwrap();
    s.sim.duration_s = Seconds(duration);
    s.sim.trace_level = TraceLevel::Summary;
    s
}

fn json(s: &RunSummary) -> String {
    serde_json::to_string(s).unwrap()
}

fn stream<'a>(s: &'a RunSummary, name: &str) -> &'a sysml_net::sim::StreamSummary {
    s.streams.iter().find(|x| x.name == name).unwrap()
}

#[test]
fn a_run_in_pieces_is_the_same_run() {
    let whole = NetSim::new(spec(2.4)).unwrap().run();
    let mut sim = NetSim::new(spec(2.4)).unwrap();
    for t in [0.0, 1e-9, 0.3, 0.3, 1.0, 2.0, 2.2999999] {
        sim.advance_to((t * 1e9) as u64);
        assert!((sim.now_s() - t).abs() < 1e-9);
    }
    let pieces = sim.finish();
    assert_eq!(json(&whole), json(&pieces));
}

#[test]
fn a_change_before_the_start_equals_the_model_with_the_change() {
    let mut changed = spec(2.3);
    let d1 = changed.node_index("d1").unwrap();
    changed.nodes[d1].egress_shaper = Some(ShaperSpec {
        rate_bps: mbps(200.0),
        burst_b: Bytes(9000.0),
    });
    let t = changed
        .links
        .iter()
        .position(|l| l.name == "trunk")
        .unwrap();
    changed.links[t].bit_error_rate = 1e-6;
    let from_start = NetSim::new(changed.clone()).unwrap().run();

    let mut sim = NetSim::new(spec(2.3)).unwrap();
    let applied = sim.apply_spec(&changed).unwrap();
    assert_eq!(applied.len(), 2, "{applied:?}");
    let live = sim.finish();
    assert_eq!(json(&from_start), json(&live));
    // and the change mattered
    let plain = NetSim::new(spec(2.3)).unwrap().run();
    assert_ne!(json(&plain), json(&live));
}

#[test]
fn a_noisy_trunk_from_mid_run_loses_frames_only_on_trunk_streams() {
    let mut sim = NetSim::new(spec(2.6)).unwrap();
    sim.advance_to(2_300_000_000);
    let mut noisy = sim.spec.clone();
    let t = noisy.links.iter().position(|l| l.name == "trunk").unwrap();
    noisy.links[t].bit_error_rate = 1e-5;
    sim.apply_spec(&noisy).unwrap();
    let s = sim.finish();
    // sa2 and sc1 cross the trunk; sa1 and sc2 do not.
    assert!(
        stream(&s, "sa2").frames_lost + stream(&s, "sc1").frames_lost > 0,
        "{s:#?}"
    );
    assert_eq!(stream(&s, "sa1").frames_lost, 0);
    assert_eq!(stream(&s, "sc2").frames_lost, 0);
    // A trunk noisy from the start loses more (its errors also hit the first 0.3 s after warmup).
    let mut from_start = spec(2.6);
    from_start.links[t].bit_error_rate = 1e-5;
    let f = NetSim::new(from_start).unwrap().run();
    let lost = |s: &RunSummary| s.streams.iter().map(|x| x.frames_lost).sum::<u64>();
    assert!(lost(&f) > lost(&s), "{} vs {}", lost(&f), lost(&s));
}

#[test]
fn a_new_shaper_mid_run_takes_effect_at_once() {
    let mut sim = NetSim::new(spec(2.6)).unwrap();
    sim.advance_to(2_200_000_000);
    let mut shaped = sim.spec.clone();
    let d1 = shaped.node_index("d1").unwrap();
    // Below d1's average rate: its NIC queue grows and frames arrive later and later.
    shaped.nodes[d1].egress_shaper = Some(ShaperSpec {
        rate_bps: mbps(100.0),
        burst_b: Bytes(1542.0),
    });
    sim.apply_spec(&shaped).unwrap();
    let s = sim.finish();
    let plain = NetSim::new(spec(2.6)).unwrap().run();
    let worst = |s: &RunSummary| stream(s, "sd1").latency_max_s.unwrap();
    assert!(
        worst(&s) > 2.0 * worst(&plain),
        "{} vs {}",
        worst(&s),
        worst(&plain)
    );
    // sc2 (c2 -> sw2 -> ecu2) shares no port with d1's traffic and does not change.
    assert_eq!(
        stream(&s, "sc2").latency_max_s,
        stream(&plain, "sc2").latency_max_s
    );
}

#[test]
fn structural_changes_are_refused() {
    let mut sim = NetSim::new(spec(2.3)).unwrap();
    sim.advance_to(100_000_000);
    let mut s = sim.spec.clone();
    s.streams[0].traffic.period_s *= 2.0;
    let e = sim.apply_spec(&s).unwrap_err();
    assert!(
        e.contains("stream `sa1`") && e.contains("cannot change"),
        "{e}"
    );
    let mut s = sim.spec.clone();
    s.gptp.profile.log_sync_interval = -2;
    assert!(sim.apply_spec(&s).unwrap_err().contains("gPTP"));
    let mut s = sim.spec.clone();
    s.sim.duration_s = ms(50.0);
    assert!(sim.apply_spec(&s).unwrap_err().contains("before the time"));
}

#[test]
fn a_faster_shaper_sends_waiting_frames_at_once() {
    let mut slow = spec(2.6);
    let d1 = slow.node_index("d1").unwrap();
    // Far below d1's 128 Mbit/s: frames pile up in its NIC queue.
    slow.nodes[d1].egress_shaper = Some(ShaperSpec {
        rate_bps: mbps(20.0),
        burst_b: Bytes(1542.0),
    });
    let mut sim = NetSim::new(slow.clone()).unwrap();
    let busy = sim.obs.id("baseline8.d1.egress[eth].txBusy").unwrap();
    let mut t = 2_200_000_000u64;
    sim.advance_to(t);
    while sim.obs.get(busy) != 0.0 {
        t += 1_000;
        sim.advance_to(t);
    }
    let mut fast = slow;
    fast.nodes[d1].egress_shaper = Some(ShaperSpec {
        rate_bps: gbps(1.0),
        burst_b: Bytes(1e6),
    });
    sim.apply_spec(&fast).unwrap();
    // The bucket keeps its (empty) tokens, so the first frame waits for one frame's worth at
    // the new rate (~12 us), then goes; at the old rate it would wait up to ~600 us.
    sim.advance_to(t + 20_000);
    assert_eq!(
        sim.obs.get(busy),
        1.0,
        "waiting frames did not leave when the shaper opened"
    );
}
