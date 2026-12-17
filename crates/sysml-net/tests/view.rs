//! `net-view` extraction: the bundle's buckets must agree with the run read state by state.

use std::path::{Path, PathBuf};

use sysml_net::columnar::{query_run_dir, RunFormat};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::simulate_to;
use sysml_net::view::extract;

struct TmpDir(PathBuf);

impl TmpDir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("rsysdsl_view_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        TmpDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A run directory of the reference model, with the spec in its header as `net-sim` writes it.
fn run(dir: &Path, fmt: RunFormat, sets: &[&str]) {
    let opts = ElaborateOptions {
        root: None,
        overrides: sets
            .iter()
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    let spec = elaborate_units(&sysml_net::reference_units(), &opts).unwrap();
    let header = serde_json::json!({ "spec": serde_json::to_value(&spec).unwrap() });
    let (s, mut obs) = simulate_to(spec, Some((dir, fmt))).unwrap();
    obs.finish_run(&header, &serde_json::to_value(&s).unwrap())
        .unwrap();
}

fn value_at(dir: &Path, path: &str, t_ns: u64) -> f64 {
    let a = query_run_dir(dir, path, t_ns).unwrap();
    assert_eq!(a.len(), 1, "{path}");
    a[0].value
}

#[test]
fn in_memory_view_matches_the_saved_run() {
    let dir = TmpDir::new("in_memory");
    let sets = ["sim.duration=0.2", "sim.traceLevel=events"];
    let opts = ElaborateOptions {
        root: None,
        overrides: sets.iter().map(|set| set.parse().unwrap()).collect(),
    };
    let spec = elaborate_units(&sysml_net::reference_units(), &opts).unwrap();
    let (summary, observer) = sysml_net::sim::simulate(spec.clone()).unwrap();
    let memory = sysml_net::view::from_run(&spec, &summary, &observer, 20).unwrap();
    run(dir.path(), RunFormat::Arrows, &sets);
    let saved = extract(dir.path(), 20).unwrap();
    assert_eq!(
        serde_json::to_value(memory).unwrap(),
        serde_json::to_value(saved).unwrap()
    );
}

#[test]
fn buckets_agree_with_the_run_at_their_edges() {
    let dir = TmpDir::new("edges");
    run(
        dir.path(),
        RunFormat::Arrows,
        &["sim.duration=0.4", "sim.traceLevel=events"],
    );
    let n = 40;
    let b = extract(dir.path(), n).unwrap();
    assert_eq!(b.buckets, n);
    assert_eq!(b.nodes.len(), 13);
    assert!(!b.links.is_empty() && !b.ports.is_empty());
    assert!(
        b.servo_states.iter().any(|s| s == "locked"),
        "{:?}",
        b.servo_states
    );
    let dt = (b.dt_s * 1e9).round() as u64;
    let end = (b.duration_s * 1e9).round() as u64;
    let edge = |i: usize| ((i as u64 + 1) * dt).min(end) - 1;

    for c in &b.clocks {
        let node = &b.nodes[c.node].name;
        let base = format!("{}.{node}.clock", b.system);
        for i in [0, 1, n / 2, n - 1] {
            // The servo state at the end of the bucket.
            let s = value_at(dir.path(), &format!("{base}.servo.servoState"), edge(i));
            assert_eq!(c.servo[i] as f64, s, "{node} servo, bucket {i}");
            // The offset at the end of the bucket lies within the bucket's extremes.
            let o = value_at(dir.path(), &format!("{base}.trueOffsetFromGm"), edge(i)) as f32;
            assert!(
                c.offset_min_s[i] <= o && o <= c.offset_max_s[i],
                "{node} offset {o} outside [{}, {}], bucket {i}",
                c.offset_min_s[i],
                c.offset_max_s[i]
            );
        }
    }
    // Some clock locks during the run, and the grandmaster's offset is zero.
    let locked = b.servo_states.iter().position(|s| s == "locked").unwrap() as u8;
    assert!(b.clocks.iter().any(|c| c.servo[n - 1] == locked));
    let gm = b.nodes.iter().position(|n| n.grandmaster).unwrap();
    let gmc = b.clocks.iter().find(|c| c.node == gm).unwrap();
    assert!(gmc.offset_max_s.iter().all(|&o| o == 0.0));

    for p in &b.ports {
        assert!(
            p.util.iter().all(|&u| (0.0..=1.0 + 1e-6).contains(&u)),
            "{}",
            p.path
        );
        // Drops are cumulative.
        assert!(p.drops.windows(2).all(|w| w[0] <= w[1]), "{}", p.path);
    }
    // Traffic flows: some port is busy in the second half of the run.
    assert!(b
        .ports
        .iter()
        .any(|p| p.util[n / 2..].iter().any(|&u| u > 0.0)));
}

#[test]
fn a_run_without_the_spec_is_refused() {
    let dir = TmpDir::new("nospec");
    let spec = elaborate_units(
        &sysml_net::reference_units(),
        &ElaborateOptions {
            root: None,
            overrides: vec!["sim.duration=0.1".parse().unwrap()],
        },
    )
    .unwrap();
    let (s, mut obs) = simulate_to(spec, Some((dir.path(), RunFormat::Arrows))).unwrap();
    obs.finish_run(&serde_json::json!({}), &serde_json::to_value(&s).unwrap())
        .unwrap();
    let e = extract(dir.path(), 10).unwrap_err();
    assert!(e.to_string().contains("no network spec"), "{e}");
}

#[cfg(feature = "parquet")]
#[test]
fn a_parquet_run_extracts_like_the_arrows_run() {
    let sets = ["sim.duration=0.3", "sim.traceLevel=events"];
    let (a, p) = (TmpDir::new("x_arrows"), TmpDir::new("x_parquet"));
    run(a.path(), RunFormat::Arrows, &sets);
    run(p.path(), RunFormat::Parquet, &sets);
    let (ba, bp) = (
        extract(a.path(), 50).unwrap(),
        extract(p.path(), 50).unwrap(),
    );
    assert_eq!(
        serde_json::to_string(&ba).unwrap(),
        serde_json::to_string(&bp).unwrap()
    );
}
