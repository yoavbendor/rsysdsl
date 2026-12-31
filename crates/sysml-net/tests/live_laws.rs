//! Dynamic values and laws in a live run (DESIGN 2026-12-18, step 3): a camera whose NIC heats
//! with the bandwidth it serves, and whose crystal drifts with that temperature.
// The expected numbers come from other functions than the ones under test.
#![allow(clippy::disallowed_methods)]

use sysml_net::net::dynamics::{Tempco, ThermalMass};
use sysml_net::net::reference::{baseline8, SensorD128M30};
use sysml_net::net::*;
use sysml_net::sim::LiveSim;
use sysml_net::spec::TraceLevel;

#[derive(Debug, Clone)]
struct ThermalCamera {
    sensor: Sensor,
    price_usd: f64,
    nic_thermal: ThermalMass,
    crystal: Tempco,
}

impl Dynamics for ThermalCamera {
    fn step(&mut self, i: &LawInputs) {
        self.nic_thermal.step(i.served_bps(), i.ambient_c, i.dt_s);
        let d = self.crystal.drift_ppm(self.nic_thermal.temperature_c);
        self.sensor.station.clock.drift_ppm = Some(d);
    }
    fn dynamic_values(&self) -> Vec<DynamicValue> {
        vec![
            DynamicValue {
                name: "nic.temperature",
                value: self.nic_thermal.temperature_c,
                unit: "°C",
            },
            DynamicValue {
                name: "clock.drift",
                value: self.sensor.station.clock.drift_ppm.unwrap_or(0.0),
                unit: "ppm",
            },
        ]
    }
}
sysml_net::net_node!(ThermalCamera, sensor: Sensor, dynamics);

/// R C = 0.5 s; 0.5 W idle + 10 W per Gbit/s (exaggerated so the effect is large).
fn thermal() -> ThermalMass {
    ThermalMass {
        thermal_resistance_k_per_w: 10.0,
        heat_capacity_j_per_k: 0.05,
        idle_power_w: 0.5,
        power_w_per_gbps: 10.0,
        temperature_c: 25.0,
    }
}

/// Baseline8 with d1 replaced by a thermal camera carrying d1's own network values.
fn network(duration_s: f64) -> Network {
    let mut net = baseline8();
    let d1 = net.part::<SensorD128M30>("d1").unwrap().sensor.clone();
    let entry = net.nodes.iter_mut().find(|n| n.name == "d1").unwrap();
    let mut sensor = d1;
    sensor.station.clock.drift_ppm = Some(5.0);
    entry.part = Box::new(ThermalCamera {
        sensor,
        price_usd: 180.0,
        nic_thermal: thermal(),
        crystal: Tempco {
            base_drift_ppm: 5.0,
            reference_c: 25.0,
            linear_ppm_per_k: 0.0,
            quadratic_ppm_per_k2: -0.034,
        },
    });
    net.sim.duration_s = Seconds(duration_s);
    net.sim.warmup_s = ms(500.0);
    net.sim.trace_level = TraceLevel::Summary;
    net
}

fn camera(live: &LiveSim) -> &ThermalCamera {
    live.model().part::<ThermalCamera>("d1").unwrap()
}

#[test]
fn the_nic_heats_towards_its_steady_temperature() {
    let mut live = LiveSim::new(network(3.0)).unwrap();
    let s = live.finish().unwrap();
    let cam = camera(&live);
    assert_eq!(cam.price_usd, 180.0); // static values stay as modelled
                                      // Served bandwidth from the run itself: d1's port sends at its utilization of 1 Gbit/s.
    let port = s.ports.iter().find(|p| p.path.contains(".d1.")).unwrap();
    let served = port.utilization * port.speed_bps;
    let steady = thermal().steady_c(served, 25.0);
    let expect = steady + (25.0 - steady) * (-3.0 / thermal().tau_s()).exp();
    let t = cam.nic_thermal.temperature_c;
    assert!(steady > 26.0, "steady {steady}");
    assert!(
        (t - expect).abs() < 0.03 * (steady - 25.0),
        "{t} vs {expect} (steady {steady})"
    );
    // The observer holds the dynamic value under the node's path.
    let id = live.sim().obs.id("baseline8.d1.nic.temperature").unwrap();
    assert_eq!(live.sim().obs.get(id), t);
}

#[test]
fn the_crystal_drift_follows_the_temperature_into_the_run() {
    let mut live = LiveSim::new(network(2.0)).unwrap();
    let s = live.finish().unwrap();
    let cam = camera(&live);
    let d = cam.crystal.drift_ppm(cam.nic_thermal.temperature_c);
    assert!(d < 5.0 - 0.01, "the hot crystal drifts less: {d}");
    let clock = s.clocks.iter().find(|c| c.node == "d1").unwrap();
    assert!(
        (clock.drift_ppm - d).abs() < 1e-9,
        "{} vs {d}",
        clock.drift_ppm
    );
    assert!(live
        .changes
        .iter()
        .any(|(_, c)| c.contains("d1.clock.driftPpm")));
    // gPTP keeps the drifting camera locked.
    assert_eq!(clock.servo_state, "locked");
}

#[test]
fn a_warmer_ambient_mid_run_raises_the_temperature() {
    let mut plain = LiveSim::new(network(2.0)).unwrap();
    plain.finish().unwrap();
    let mut live = LiveSim::new(network(2.0)).unwrap();
    live.run_until(1.0).unwrap();
    live.edit(|net| {
        net.environment.ambient_c = 45.0;
        Ok(())
    })
    .unwrap();
    live.finish().unwrap();
    let rise = camera(&live).nic_thermal.temperature_c - camera(&plain).nic_thermal.temperature_c;
    // One second at tau = 0.5 s: 20 K * (1 - e^-2).
    let expect = 20.0 * (1.0 - (-2.0f64).exp());
    assert!((rise - expect).abs() < 0.3, "{rise} vs {expect}");
}

#[test]
fn the_law_step_hardly_matters_for_an_exact_law() {
    let mut fine = LiveSim::new(network(1.5)).unwrap().with_law_step(0.002);
    fine.finish().unwrap();
    let mut coarse = LiveSim::new(network(1.5)).unwrap().with_law_step(0.05);
    coarse.finish().unwrap();
    let (a, b) = (
        camera(&fine).nic_thermal.temperature_c,
        camera(&coarse).nic_thermal.temperature_c,
    );
    assert!((a - b).abs() < 0.02 * (a - 25.0), "{a} vs {b}");
}

#[test]
fn a_model_without_laws_runs_as_before() {
    let mut net = baseline8();
    net.sim.duration_s = Seconds(2.3);
    net.sim.trace_level = TraceLevel::Summary;
    let mut live = LiveSim::new(net.clone()).unwrap();
    let a = live.finish().unwrap();
    let b = sysml_net::sim::NetSim::new(net.to_spec().unwrap())
        .unwrap()
        .run();
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&b).unwrap()
    );
    assert!(live.changes.is_empty());
}
