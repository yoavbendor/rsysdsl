//! `LiveSim::edit`: a model change that applies at once or not at all, and the changes a
//! run's own laws make.

use std::any::Any;

use sysml_net::net::reference::{baseline8, Tsn8PortBridge};
use sysml_net::net::*;
use sysml_net::sim::{LiveSim, RunSummary};
use sysml_net::spec::TraceLevel;

fn network() -> Network {
    let mut net = baseline8();
    net.sim.duration_s = Seconds(1.5);
    net.sim.warmup_s = ms(500.0);
    net.sim.trace_level = TraceLevel::Summary;
    net
}

fn json(s: &RunSummary) -> String {
    serde_json::to_string(s).unwrap()
}

fn shape_and_noise(net: &mut Network) -> Result<(), String> {
    net.link_mut("trunk")?.bit_error_rate = 1e-6;
    let part = net.node_mut("d1").ok_or("no d1")?;
    let DeviceMut::Sensor(s) = part.device_mut() else {
        return Err("d1 is not a sensor".into());
    };
    s.station.nic.shaping_rate_bps = Some(mbps(150.0));
    Ok(())
}

#[test]
fn an_edit_takes_effect_at_once() {
    let mut live = LiveSim::new(network()).unwrap();
    live.run_until(0.8).unwrap();
    let changed = live.edit(shape_and_noise).unwrap();
    assert_eq!(changed.len(), 2, "{changed:?}");
    // Before any further run.
    let logged: Vec<_> = live.changes.iter().map(|(_, c)| c.clone()).collect();
    assert_eq!(logged, changed);
    assert!(live.changes.iter().all(|(t, _)| *t == 0.8));
    let trunk = |l: &LiveSim| {
        let links = &l.sim().spec.links;
        links
            .iter()
            .find(|x| x.name == "trunk")
            .unwrap()
            .bit_error_rate
    };
    assert_eq!(trunk(&live), 1e-6);
    let edited = live.finish().unwrap();

    let plain = LiveSim::new(network()).unwrap().finish().unwrap();
    assert_ne!(json(&edited), json(&plain));
}

#[test]
fn an_edit_republishes_replaced_parts_and_finds_moved_ones() {
    let mut live = LiveSim::new(network()).unwrap();
    live.run_until(0.8).unwrap();
    let trunk_tx = |l: &LiveSim| {
        let sw1 = l.model().part::<Tsn8PortBridge>("sw1").unwrap();
        let port = sw1.bridge.ports.iter().find(|p| p.name == "p8").unwrap();
        port.live.tx_frames
    };
    let before = trunk_tx(&live);
    assert!(before > 0);
    live.edit(|net| {
        let sw1 = net.nodes.iter_mut().find(|n| n.name == "sw1").unwrap();
        sw1.part = Box::new(Tsn8PortBridge::default());
        net.nodes.reverse();
        Ok(())
    })
    .unwrap();
    assert_eq!(trunk_tx(&live), before);
    let summary = live.finish().unwrap();
    let p8 = summary
        .ports
        .iter()
        .find(|p| p.path.ends_with("sw1.egress[p8]"))
        .unwrap();
    assert_eq!(trunk_tx(&live), p8.tx_frames);
    for st in &summary.streams {
        let model = live.model().streams.iter().find(|s| s.name == st.name);
        assert_eq!(model.unwrap().live.delivered, st.frames_delivered);
    }
}

#[test]
fn a_refused_or_failed_edit_changes_nothing() {
    let plain = LiveSim::new(network()).unwrap().finish().unwrap();
    let mut live = LiveSim::new(network()).unwrap();
    live.run_until(0.8).unwrap();
    let spec = live.model().to_spec().unwrap();

    let e = live
        .edit(|net| {
            net.link_mut("trunk")?.bit_error_rate = 1e-3;
            net.stream_mut("sd1")?.bytes_per_frame = Some(Bytes(100.0));
            Ok(())
        })
        .unwrap_err();
    assert!(e.contains("stream `sd1`"), "{e}");
    assert_eq!(live.model().to_spec().unwrap(), spec);

    let e = live
        .edit(|net| {
            net.clock_mut("c1")?.servo.kp = 0.9;
            Ok(())
        })
        .unwrap_err();
    assert!(e.contains("node `c1`"), "{e}");
    assert_eq!(live.model().to_spec().unwrap(), spec);

    let e = live
        .edit(|net| {
            net.link_mut("trunk")?.bit_error_rate = 1e-3;
            Err("changed my mind".into())
        })
        .unwrap_err();
    assert_eq!(e, "changed my mind");
    assert_eq!(live.model().to_spec().unwrap(), spec);

    // A model that does not lower.
    let e = live
        .edit(|net| {
            net.add_node("c1", EndStation::default());
            Ok(())
        })
        .unwrap_err();
    assert!(e.contains("defined twice"), "{e}");
    assert_eq!(live.model().to_spec().unwrap(), spec);

    assert!(live.changes.is_empty());
    assert_eq!(json(&live.finish().unwrap()), json(&plain));
}

/// The same values are refused as at the start: the run would not get past them.
#[test]
fn an_edit_cannot_stop_the_time() {
    let mut live = LiveSim::new(network()).unwrap();
    live.run_until(0.1).unwrap();
    let mut refused = |f: fn(&mut Network) -> Result<(), String>| live.edit(f).unwrap_err();
    let e = refused(|n| {
        n.link_mut("trunk")?.propagation_delay_s = Seconds(1e300);
        Ok(())
    });
    assert!(e.contains("trunk: propagationDelay is beyond"), "{e}");
    let e = refused(|n| {
        n.clock_mut("d1")?.drift_ppm = Some(-1e6);
        Ok(())
    });
    assert!(
        e.contains("d1.clock: with this driftPpm it stands still"),
        "{e}"
    );
    live.run_until(0.2).unwrap();
}

#[test]
fn lookups_name_what_is_missing() {
    let mut net = baseline8();
    assert!(net.link_mut("trunk").is_ok() && net.stream_mut("sd1").is_ok());
    assert!(net.port_mut("sw1", "p8").is_ok() && net.clock_mut("sw1").is_ok());
    assert_eq!(net.link_mut("cable9").unwrap_err(), "no link `cable9`");
    assert_eq!(net.stream_mut("s9").unwrap_err(), "no stream `s9`");
    assert_eq!(net.port_mut("sw9", "p1").unwrap_err(), "no node `sw9`");
    assert_eq!(
        net.port_mut("sw1", "p99").unwrap_err(),
        "node `sw1` has no port `p99`"
    );
    assert_eq!(net.clock_mut("zz").unwrap_err(), "no node `zz`");
}

/// What [`Tuned`]'s law does at each step.
#[derive(Debug, Clone, Copy)]
enum Law {
    /// A drift that follows time.
    Drift,
    /// This drift at every step.
    Fixed(f64),
    /// Drift, and at 0.6 s a queue capacity and a NIC shaper.
    Queues,
    /// At 0.6 s a servo gain, which a run cannot change.
    Servo,
}

#[derive(Debug, Clone)]
struct Tuned {
    sensor: Sensor,
    law: Law,
}

fn drift_at(t_s: f64) -> f64 {
    5.0 + (t_s * 10.0).floor()
}

impl Dynamics for Tuned {
    fn step(&mut self, i: &LawInputs) {
        let st = &mut self.sensor.station;
        match self.law {
            Law::Drift => st.clock.drift_ppm = Some(drift_at(i.t_s)),
            Law::Fixed(drift) => st.clock.drift_ppm = Some(drift),
            Law::Queues => {
                st.clock.drift_ppm = Some(drift_at(i.t_s));
                if i.t_s > 0.595 {
                    st.egress.queue_capacity_b = Some(Bytes(3000.0));
                    st.nic.shaping_rate_bps = Some(mbps(150.0));
                }
            }
            Law::Servo => {
                if i.t_s > 0.595 {
                    st.clock.servo.kp = 0.9;
                }
            }
        }
    }
}
sysml_net::net_node!(Tuned, sensor: Sensor, dynamics);

fn sensor_of(net: &Network, name: &str) -> Sensor {
    let DeviceRef::Sensor(s) = net.node(name).unwrap().device() else {
        panic!("{name} is not a sensor");
    };
    s.clone()
}

fn tuned(net: &mut Network, name: &str, law: Law) {
    let sensor = sensor_of(net, name);
    let entry = net.nodes.iter_mut().find(|n| n.name == name).unwrap();
    entry.part = Box::new(Tuned { sensor, law });
}

#[test]
fn a_law_that_changes_drift_equals_editing_the_drift() {
    let mut net = network();
    tuned(&mut net, "d1", Law::Drift);
    let mut by_law = LiveSim::new(net).unwrap();
    let a = by_law.finish().unwrap();

    let mut by_edit = LiveSim::new(network()).unwrap();
    for k in 1..=150 {
        let t = k as f64 * 0.01;
        by_edit.run_until(t).unwrap();
        by_edit
            .edit(|net| {
                // The law's own time, not the rounded `t`.
                let t_law = (k * 10_000_000) as f64 * 1e-9;
                net.clock_mut("d1")?.drift_ppm = Some(drift_at(t_law));
                Ok(())
            })
            .unwrap();
    }
    let b = by_edit.finish().unwrap();
    assert!(by_law.changes.len() > 10);
    assert_eq!(by_law.changes, by_edit.changes);
    assert_eq!(json(&a), json(&b));
}

#[test]
fn a_law_cannot_stop_a_clock() {
    for drift in [f64::NAN, -2e6] {
        let mut net = network();
        tuned(&mut net, "d1", Law::Fixed(drift));
        let e = LiveSim::new(net).unwrap().run_until(0.3).unwrap_err();
        assert!(e.contains("d1.clock") && e.contains("driftPpm"), "{e}");
    }
}

#[test]
fn a_law_that_changes_queues_reaches_the_run() {
    let mut net = network();
    tuned(&mut net, "d1", Law::Queues);
    let mut live = LiveSim::new(net).unwrap();
    live.finish().unwrap();
    let spec = &live.sim().spec;
    let d1 = &spec.nodes[spec.node_index("d1").unwrap()];
    assert_eq!(d1.ports[0].queue_capacity_b[0], Some(Bytes(3000.0)));
    assert_eq!(d1.egress_shaper.unwrap().rate_bps, mbps(150.0));
    assert_eq!(d1.clock.drift_ppm, Some(drift_at(1.5)));
    let logged = |what: &str| live.changes.iter().any(|(_, c)| c.contains(what));
    assert!(logged("d1.eth.queues.capacity") && logged("d1.nic shaper"));
}

#[test]
fn a_law_that_makes_a_forbidden_change_is_an_error_every_time() {
    let mut net = network();
    tuned(&mut net, "d1", Law::Servo);
    let mut live = LiveSim::new(net).unwrap();
    for _ in 0..2 {
        let e = live.run_until(1.0).unwrap_err();
        assert!(
            e.contains("node `d1`") && e.contains("cannot change"),
            "{e}"
        );
    }
    assert!((live.now_s() - 0.6).abs() < 1e-9);
}

#[test]
fn laws_report_changes_in_node_name_order() {
    let mut net = network();
    tuned(&mut net, "d2", Law::Drift);
    tuned(&mut net, "c1", Law::Drift);
    net.nodes.reverse();
    let mut live = LiveSim::new(net).unwrap();
    live.run_until(0.015).unwrap();
    let logged: Vec<&str> = live.changes.iter().map(|(_, c)| c.as_str()).collect();
    assert_eq!(
        logged,
        [
            "baseline8.c1.clock.driftPpm = 5",
            "baseline8.d2.clock.driftPpm = 5"
        ]
    );
}

/// A node written by hand: it overrides `step_laws` and says nothing about `has_laws`.
#[derive(Debug, Clone)]
struct ByHand {
    sensor: Sensor,
    steps: u32,
}

impl NetNode for ByHand {
    fn type_name(&self) -> &str {
        "ByHand"
    }
    fn device(&self) -> DeviceRef<'_> {
        DeviceRef::Sensor(&self.sensor)
    }
    fn device_mut(&mut self) -> DeviceMut<'_> {
        DeviceMut::Sensor(&mut self.sensor)
    }
    fn clone_node(&self) -> Box<dyn NetNode> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn step_laws(&mut self, _: &LawInputs) {
        self.steps += 1;
    }
}

#[test]
fn a_hand_written_law_runs_without_saying_it_has_one() {
    let mut net = network();
    let sensor = sensor_of(&net, "c1");
    let entry = net.nodes.iter_mut().find(|n| n.name == "c1").unwrap();
    entry.part = Box::new(ByHand { sensor, steps: 0 });
    let mut live = LiveSim::new(net).unwrap();
    live.run_until(0.5).unwrap();
    assert_eq!(live.model().part::<ByHand>("c1").unwrap().steps, 50);
}

#[test]
fn only_parts_without_laws_say_so() {
    let net = baseline8();
    assert!(net.nodes.iter().all(|n| !n.part.has_laws()));
    assert!(!EndStation::default().has_laws());
    let spec = net.to_spec().unwrap();
    let imported = Network::from_spec(&spec).unwrap();
    assert!(imported.nodes.iter().all(|n| !n.part.has_laws()));
    let law = Law::Drift;
    assert!(Tuned {
        sensor: Sensor::default(),
        law
    }
    .has_laws());
}
