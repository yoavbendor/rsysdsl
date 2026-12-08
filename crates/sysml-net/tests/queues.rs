//! Per-queue summary counters and the bridge egress settings (queue capacity, pcpToQueue).

use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::{simulate, RunSummary};

/// Elaborates the reference model with `--set` overrides, returns the elaboration warnings
/// and the run summary.
fn run_units(units: &[(String, String)], sets: &[&str]) -> (Vec<String>, RunSummary) {
    let opts = ElaborateOptions {
        root: None,
        overrides: sets
            .iter()
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    let spec = elaborate_units(units, &opts).unwrap();
    let warnings = spec.warnings.clone();
    let (s, _) = simulate(spec).unwrap();
    (warnings, s)
}

fn run(sets: &[&str]) -> RunSummary {
    run_units(&sysml_net::reference_units(), sets).1
}

#[test]
fn per_queue_frames_add_up_to_the_port_transmit_count() {
    let s = run(&["sim.duration=0.5", "sim.traceLevel=summary"]);
    assert!(!s.ports.is_empty());
    let mut any_queue_frames = false;
    for p in &s.ports {
        let sum: u64 = p.queues.iter().map(|q| q.frames).sum();
        assert_eq!(sum, p.tx_frames, "{}", p.path);
        any_queue_frames |= sum > 0;
    }
    assert!(any_queue_frames);
}
