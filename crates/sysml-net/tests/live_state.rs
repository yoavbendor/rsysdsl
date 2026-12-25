//! The run writes its state into the model's instances (DESIGN 2026-12-18, §3.3): ports,
//! clocks and streams carry `live` values while the run goes, a part's law reads them, and the
//! requirements carry their verdict as `evidence` when the run ends.

use sysml_net::net::reference::{baseline8, SensorC32M30, Tsn8PortBridge};
use sysml_net::net::*;
use sysml_net::sim::LiveSim;
use sysml_net::spec::TraceLevel;

fn network(duration_s: f64) -> Network {
    let mut net = baseline8();
    net.sim.duration_s = Seconds(duration_s);
    net.sim.warmup_s = ms(500.0);
    net.sim.trace_level = TraceLevel::Summary;
    net
}

fn stream<'a>(net: &'a Network, name: &str) -> &'a Stream {
    net.streams.iter().find(|s| s.name == name).unwrap()
}

fn trunk_port(net: &Network) -> PortLive {
    let sw1 = net.part::<Tsn8PortBridge>("sw1").unwrap();
    *sw1.bridge
        .ports
        .iter()
        .find(|p| p.name == "p8")
        .unwrap()
        .live
}

#[test]
fn a_fresh_model_has_no_run_state() {
    let net = network(1.0);
    assert_eq!(stream(&net, "sc1").live, StreamLive::default());
    assert_eq!(trunk_port(&net), PortLive::default());
    assert!(net.requirements.iter().all(|r| r.evidence.is_none()));
}

#[test]
fn ports_clocks_and_streams_follow_the_run() {
    let mut live = LiveSim::new(network(3.0)).unwrap();
    live.run_until(1.0).unwrap();
    let early = stream(live.model(), "sc1").live;
    let early_trunk = trunk_port(live.model());
    assert!(early.delivered > 0 && early.lost == 0, "{early:?}");
    assert!(early_trunk.tx_frames > 0 && early_trunk.busy_s > 0.0);
    assert!(early_trunk.served_bps > 1e6, "{early_trunk:?}");

    live.run_until(2.5).unwrap();
    let later = stream(live.model(), "sc1").live;
    assert!(later.delivered > early.delivered);
    assert!(trunk_port(live.model()).tx_frames > early_trunk.tx_frames);

    // The grandmaster is the reference; a slave is locked to it within a microsecond.
    let gm = &live
        .model()
        .node("ecu1")
        .unwrap()
        .device()
        .station()
        .unwrap()
        .clock;
    assert_eq!(gm.live.true_offset_s, 0.0);
    let c1 = &live
        .model()
        .part::<SensorC32M30>("c1")
        .unwrap()
        .sensor
        .station
        .clock;
    assert_eq!(c1.live.servo_state, "locked", "{:?}", c1.live);
    assert!(c1.live.syncs > 10 && c1.live.true_offset_s.abs() < 1e-6);
    assert!(c1.live.freq_adj_ppm != 0.0);
}

#[test]
fn the_last_live_values_are_the_summary_and_the_evidence_is_the_verdict() {
    let mut live = LiveSim::new(network(2.5)).unwrap();
    let s = live.finish().unwrap();
    let m = live.model();
    for st in &s.streams {
        let l = stream(m, &st.name).live;
        assert_eq!(
            (l.released, l.delivered, l.lost),
            (st.frames_released, st.frames_delivered, st.frames_lost),
            "{}",
            st.name
        );
    }
    let p8 = s
        .ports
        .iter()
        .find(|p| p.path.ends_with("sw1.egress[p8]"))
        .unwrap();
    assert_eq!(trunk_port(m).tx_frames, p8.tx_frames);
    let c1 = &m.part::<SensorC32M30>("c1").unwrap().sensor.station.clock;
    let c1s = s.clocks.iter().find(|c| c.node == "c1").unwrap();
    assert_eq!(c1.live.syncs, c1s.syncs_received);
    assert_eq!(
        c1.live.max_abs_offset_after_settle_s,
        c1s.max_abs_offset_after_settle_s
    );
    assert!(!s.requirements.is_empty());
    for v in &s.requirements {
        let r = m.requirements.iter().find(|r| r.id == v.id).unwrap();
        let e = r.evidence.as_ref().unwrap();
        assert_eq!(
            (e.status.is_pass(), &e.measured, &e.limit),
            (v.status.is_pass(), &v.measured, &v.limit)
        );
    }
}

/// A camera that counts its own transmitted frames from its port's live state: a law reads
/// what the run wrote into the instance.
#[derive(Debug, Clone)]
struct CountingCamera {
    sensor: Sensor,
    seen_tx_frames: u64,
    seen_steps: u32,
}

impl Dynamics for CountingCamera {
    fn step(&mut self, _: &LawInputs) {
        self.seen_tx_frames = self.sensor.station.eth.live.tx_frames;
        self.seen_steps += 1;
    }
}
sysml_net::net_node!(CountingCamera, sensor: Sensor, dynamics);

#[test]
fn a_law_reads_its_own_live_state() {
    let mut net = network(1.5);
    let c1 = net.part::<SensorC32M30>("c1").unwrap().sensor.clone();
    net.nodes.iter_mut().find(|n| n.name == "c1").unwrap().part = Box::new(CountingCamera {
        sensor: c1,
        seen_tx_frames: 0,
        seen_steps: 0,
    });
    let mut live = LiveSim::new(net).unwrap();
    live.run_until(1.0).unwrap();
    let cam = live.model().part::<CountingCamera>("c1").unwrap();
    assert_eq!(cam.seen_steps, 100);
    assert!(cam.seen_tx_frames > 0);
    // The law saw the value at its own step (1.0 s), the same one published now.
    assert_eq!(cam.seen_tx_frames, cam.sensor.station.eth.live.tx_frames);
}

#[test]
fn live_state_never_changes_the_run() {
    let plain = sysml_net::sim::NetSim::new(network(2.0).to_spec().unwrap())
        .unwrap()
        .run();
    let mut live = LiveSim::new(network(2.0)).unwrap();
    for t in [0.3, 0.7, 1.1] {
        live.run_until(t).unwrap();
    }
    let s = live.finish().unwrap();
    assert_eq!(
        serde_json::to_string(&plain.streams).unwrap(),
        serde_json::to_string(&s.streams).unwrap()
    );
    assert_eq!(
        serde_json::to_string(&plain.requirements).unwrap(),
        serde_json::to_string(&s.requirements).unwrap()
    );
}
