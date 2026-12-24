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

/// Warnings about the egress settings (the baseline's open control loops are not about them).
fn egress_warnings(w: &[String]) -> Vec<&String> {
    w.iter()
        .filter(|x| x.contains("egress") || x.contains("pcpToQueue"))
        .collect()
}

/// The coherent single burst of `coherent_single_burst_reproduces_the_critical_instant`.
const BURST: &str = "*.release.pattern=singleBurst";

fn spec_of(sets: &[&str]) -> sysml_net::spec::NetSpec {
    let opts = ElaborateOptions {
        root: None,
        overrides: sets
            .iter()
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    elaborate_units(&sysml_net::reference_units(), &opts).unwrap()
}

#[test]
fn reference_model_has_no_queue_capacity_and_identity_pcp_map() {
    let spec = spec_of(&[]);
    for n in spec.nodes.iter().filter(|n| n.bridge.is_some()) {
        for p in &n.ports {
            assert_eq!(p.queue_capacity_b, [None; 8], "{}.{}", n.name, p.name);
            assert_eq!(p.queue_map(), [0, 1, 2, 3, 4, 5, 6, 7]);
        }
    }
    assert!(
        egress_warnings(&spec.warnings).is_empty(),
        "{:?}",
        spec.warnings
    );
}

#[test]
fn rust_queue_policy_matches_elaborated_queue_capacity_behavior() {
    use sysml_net::model::{ByteCapacity, EgressQueuePolicy};
    // Synthetic experiment value shared with the SysML regression below.
    const CAP: ByteCapacity = match ByteCapacity::new(3000) {
        Ok(cap) => cap,
        Err(e) => panic!("{}", e),
    };
    const POLICY: EgressQueuePolicy =
        match EgressQueuePolicy::new([0, 1, 2, 3, 4, 5, 6, 7], [Some(CAP); 8]) {
            Ok(policy) => policy,
            Err(e) => panic!("{}", e),
        };
    let settings = ["sim.duration=2.3", "sim.traceLevel=summary", BURST];
    let mut rust_spec = spec_of(&settings);
    let mut constrained_ports = Vec::new();
    for node in rust_spec.nodes.iter_mut().filter(|n| n.bridge.is_some()) {
        for port in &mut node.ports {
            constrained_ports.push(format!(
                "{}.{}.egress[{}]",
                rust_spec.system, node.name, port.name
            ));
            port.apply_queue_policy(&POLICY);
        }
    }
    let sysml_spec = spec_of(&[
        settings[0],
        settings[1],
        BURST,
        "sw*.egress.queues.capacity=3000 [B]",
    ]);
    assert_eq!(rust_spec, sysml_spec);
    let (summary, _) = sysml_net::sim::simulate(rust_spec).unwrap();
    assert_eq!(
        summary
            .ports
            .iter()
            .filter(|p| constrained_ports.contains(&p.path))
            .count(),
        constrained_ports.len()
    );
    assert!(summary
        .ports
        .iter()
        .flat_map(|p| &p.queues)
        .any(|q| q.drops > 0));
    assert!(summary
        .ports
        .iter()
        .filter(|p| constrained_ports.contains(&p.path))
        .flat_map(|p| &p.queues)
        .all(|q| q.max_occupancy_b <= 3000.0));
}

#[test]
fn rust_queue_contract_rejects_invalid_mapping_and_inexact_capacity() {
    use sysml_net::model::{ByteCapacity, EgressQueuePolicy};
    assert!(EgressQueuePolicy::new([0, 1, 2, 3, 4, 5, 6, 8], [None; 8]).is_err());
    assert!(ByteCapacity::new((1_u64 << 53) + 1).is_err());
    assert_eq!(ByteCapacity::new(0).unwrap().bytes(), 0);
}

#[test]
fn queue_capacity_from_egress_drops_frames_when_full() {
    // Without a capacity the burst backs up in the queue and nothing is dropped.
    let (_, free) = run_units(
        &sysml_net::reference_units(),
        &["sim.duration=2.3", "sim.traceLevel=summary", BURST],
    );
    assert!(free
        .ports
        .iter()
        .all(|p| p.queues.iter().all(|q| q.drops == 0)));
    assert!(free.streams.iter().all(|s| s.frames_lost == 0));

    // 3000 B per queue on both switches: two frames fit, the rest of the burst is tail-dropped.
    let (warnings, s) = run_units(
        &sysml_net::reference_units(),
        &[
            "sim.duration=2.3",
            "sim.traceLevel=summary",
            BURST,
            "sw*.egress.queues.capacity=3000 [B]",
        ],
    );
    assert!(egress_warnings(&warnings).is_empty(), "{warnings:?}");
    let drops: u64 = s
        .ports
        .iter()
        .flat_map(|p| &p.queues)
        .map(|q| q.drops)
        .sum();
    assert!(drops > 0, "no queue dropped a frame");
    for q in s
        .ports
        .iter()
        .flat_map(|p| &p.queues)
        .filter(|q| q.drops > 0)
    {
        assert!(q.max_occupancy_b <= 3000.0, "{q:?}");
    }
    assert!(
        s.streams.iter().any(|st| st.frames_lost > 0),
        "no stream lost a frame"
    );
}

#[test]
fn pcp_to_queue_from_egress_is_applied() {
    let (warnings, s) = run_units(
        &sysml_net::reference_units(),
        &[
            "sim.duration=0.5",
            "sim.traceLevel=summary",
            "sw*.egress.pcpToQueue=(0,0,0,0,0,0,0,0)",
        ],
    );
    assert!(egress_warnings(&warnings).is_empty(), "{warnings:?}");
    let switch_ports: Vec<_> = s.ports.iter().filter(|p| p.path.contains(".sw")).collect();
    assert!(switch_ports.iter().any(|p| p.tx_frames > 0));
    for p in switch_ports {
        for q in &p.queues {
            if q.path.ends_with("queues[0]") {
                assert_eq!(q.frames, p.tx_frames, "{}", p.path);
            } else {
                assert_eq!(q.frames, 0, "{q:?}");
            }
        }
    }
}

#[test]
fn malformed_egress_pcp_to_queue_is_reported_by_name() {
    let (warnings, _) = run_units(
        &sysml_net::reference_units(),
        &["sim.duration=0.1", "sw*.egress.pcpToQueue=(0,0,0,0,0,0,0)"],
    );
    assert!(
        warnings.iter().any(|w| w.contains("egress.pcpToQueue")),
        "{warnings:?}"
    );
}

#[test]
fn a_set_path_that_no_part_declares_is_an_error() {
    let opts = |set: &str| ElaborateOptions {
        root: None,
        overrides: vec![set.parse::<Override>().unwrap()],
    };
    let units = sysml_net::reference_units();
    // Declared without a value: settable.
    assert!(elaborate_units(&units, &opts("sw*.egress.queues.capacity=3000 [B]")).is_ok());
    // A typo in the attribute or in the path below the first segment.
    for bad in [
        "sw*.egress.queues.capacty=3000 [B]",
        "sw*.egres.pcpToQueue=(0,0,0,0,0,0,0,0)",
    ] {
        let err = elaborate_units(&units, &opts(bad)).unwrap_err();
        assert!(err.contains("no feature or link matches"), "{bad}: {err}");
    }
}

#[test]
fn a_priority_mapped_to_a_queue_that_does_not_exist_is_refused() {
    let good = spec_of(&["sim.duration=0.1", "sim.traceLevel=summary"]);
    let mut bad = good.clone();
    let port = &mut bad
        .nodes
        .iter_mut()
        .find(|n| n.bridge.is_some())
        .unwrap()
        .ports[0];
    port.port.pcp_to_queue = Some([0, 1, 2, 3, 4, 5, 6, 8]);
    let said = sysml_net::sim::simulate(bad.clone())
        .err()
        .expect("refused");
    assert!(said.contains("queue 8"), "{said}");
    // Nor can a running simulation be changed to it.
    let mut running = sysml_net::sim::NetSim::new(good).unwrap();
    assert!(running.apply_spec(&bad).unwrap_err().contains("queue 8"));
}
