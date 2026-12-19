//! The speed guard (DESIGN 2026-12-18 §8): events per second of Baseline8, 10 s simulated, in
//! release. Run with `cargo test --release -p sysml-net --test sim_speed -- --ignored --nocapture`.
//! It prints the rate; the README records the numbers before and after a change.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::sim::NetSim;
use sysml_net::spec::TraceLevel;

#[test]
#[ignore]
fn baseline8_events_per_second() {
    let mut spec =
        elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default()).unwrap();
    spec.sim.trace_level = TraceLevel::Summary;
    spec.sim.duration_s = 10.0;
    let mut best = f64::MAX;
    let mut events = 0;
    for _ in 0..3 {
        let mut sim = NetSim::new(spec.clone()).unwrap();
        let t = std::time::Instant::now();
        let s = sim.run();
        best = best.min(t.elapsed().as_secs_f64());
        events = s.events;
    }
    println!(
        "baseline8 10 s: {events} events in {best:.3} s (best of 3) = {:.2} M events/s",
        events as f64 / best / 1e6
    );
}
