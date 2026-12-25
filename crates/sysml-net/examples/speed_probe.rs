//! Baseline8 for a profiler: `cargo run --release -p sysml-net --example speed_probe -- 2.0`.
use sysml_net::net::Seconds;
fn main() {
    let secs: f64 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(2.0);
    let mut spec =
        sysml_net::elaborate::elaborate_units(&sysml_net::reference_units(), &Default::default())
            .unwrap();
    spec.sim.trace_level = sysml_net::spec::TraceLevel::Summary;
    spec.sim.duration_s = Seconds(secs);
    let s = sysml_net::sim::NetSim::new(spec).unwrap().run();
    println!("{} events", s.events);
}
