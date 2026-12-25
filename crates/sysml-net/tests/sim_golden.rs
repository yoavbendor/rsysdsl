//! P3 acceptance on Baseline8 (PLAN §1 golden numbers) and P5 observability properties.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::observe::query_jsonl;
use sysml_net::sim::{simulate, RunSummary};
use sysml_net::spec::TraceLevel;

fn run(sets: &[&str]) -> (RunSummary, sysml_net::observe::Observer) {
    let opts = ElaborateOptions {
        root: None,
        overrides: sets
            .iter()
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    let spec = elaborate_units(&sysml_net::reference_units(), &opts).unwrap();
    simulate(spec).unwrap()
}

fn verdict<'a>(s: &'a RunSummary, id: &str) -> &'a sysml_net::sim::RequirementVerdict {
    s.requirements.iter().find(|r| r.id == id).unwrap()
}

#[test]
fn baseline8_time_aware_bridges_sync_within_100ns_and_meet_control_deadlines() {
    let (s, _) = run(&["sim.duration=2.5", "sim.traceLevel=summary"]);
    assert!(s.status.is_pass(), "{:#?}", s.requirements);
    for c in s.clocks.iter().filter(|c| !c.is_grandmaster) {
        assert_eq!(c.servo_state, "locked", "{c:?}");
        assert!(c.max_abs_offset_after_settle_s < 100e-9, "{c:?}");
        // Pdelay measures the cable (25 ns or 50 ns) to within the timestamp resolution.
        let mld = c.mean_link_delay_s.unwrap();
        assert!(mld > 0.0 && mld < 70e-9, "{c:?}");
    }
    for st in &s.streams {
        assert_eq!(st.frames_lost, 0, "{st:?}");
        assert_eq!(st.deadline_misses, 0, "{st:?}");
        assert!(st.frames_delivered > 0, "{st:?}");
    }
    assert!(s
        .ports
        .iter()
        .all(|p| p.queues.iter().all(|q| q.drops == 0)));
}

/// PLAN §1: coherent singleBurst at sw1 -> ecu1 builds a ~608 kB backlog and ~9.7 ms
/// last-byte delay at the 100 ms critical instant.
#[test]
fn coherent_single_burst_reproduces_the_critical_instant() {
    let (s, _) = run(&[
        "sim.duration=2.3",
        "sim.traceLevel=summary",
        "*.release.pattern=singleBurst",
    ]);
    let q = s
        .ports
        .iter()
        .flat_map(|p| &p.queues)
        .find(|q| q.path == "baseline8.sw1.egress[p5].queues[4]")
        .unwrap();
    let golden = 608_000.0;
    assert!(
        (q.max_occupancy_b - golden).abs() / golden < 0.05,
        "backlog {} B vs golden {golden} B +-5 %",
        q.max_occupancy_b
    );
    let sd1 = s.streams.iter().find(|x| x.name == "sd1").unwrap();
    let lat = sd1.latency_max_s.unwrap();
    assert!(
        (lat - 9.7e-3).abs() / 9.7e-3 < 0.10,
        "sd1 last-byte delay {lat}"
    );
}

/// PLAN §1: with transparent switches queueing becomes time error (µs, requirement fails);
/// time-aware bridges remove it.
#[test]
fn transparent_bridges_break_the_1us_sync_requirement() {
    let (s, _) = run(&[
        "sim.duration=4",
        "sim.traceLevel=summary",
        "sw*.kind=transparent",
    ]);
    let v = verdict(&s, "SyncWithin1us");
    assert!(!v.status.is_pass(), "{v:?}");
    let worst = s
        .clocks
        .iter()
        .filter(|c| c.gptp_member && !c.is_grandmaster)
        .map(|c| c.max_abs_offset_after_settle_s)
        .fold(0.0, f64::max);
    assert!(worst > 1e-6, "worst {worst}");
    // Transparent bridges are not gPTP members and are not judged.
    assert!(s.clocks.iter().any(|c| c.node == "sw1" && !c.gptp_member));
}

#[test]
fn every_internal_state_is_registered_and_readable_at_any_time() {
    let (s, obs) = run(&["sim.duration=1.2", "sim.traceLevel=events"]);
    assert_eq!(s.trace_level, TraceLevel::Events);
    for node in ["a1", "c2", "sw1", "sw2", "ecu2", "act1"] {
        for st in [
            "clock.servo.servoState",
            "clock.trueOffsetFromGm",
            "clock.measuredOffset",
            "clock.rateRatio",
            "clock.freqAdjPpm",
        ] {
            let p = format!("baseline8.{node}.{st}");
            assert!(obs.id(&p).is_some(), "missing {p}");
        }
    }
    for q in 0..8 {
        assert!(obs
            .id(&format!("baseline8.sw1.egress[p5].queues[{q}].occupancy"))
            .is_some());
    }
    assert!(obs.id("baseline8.sw2.sharedBufferUsed").is_some());
    assert!(obs.id("baseline8.c1.eth.meanLinkDelay").is_some());
    assert!(obs.id("baseline8.sw2.p8.neighborRateRatio").is_some());
    assert!(obs.id("baseline8.ecu1.stack.reassemblyBytes").is_some());
    assert!(obs.id("baseline8.sc1.deadlineMisses").is_some());
    // The servo state machine is visible: unlocked at 0, locked by 1 s.
    assert_eq!(obs.at("baseline8.c1.clock.servo.servoState", 0), Some(0.0));
    assert_eq!(
        obs.at("baseline8.c1.clock.servo.servoState", 1_000_000_000),
        Some(2.0)
    );
    // A queue's change log reproduces its maximum.
    let h = obs
        .history("baseline8.sw1.egress[p5].queues[4].occupancy")
        .unwrap();
    assert!(h.len() > 100);
    let id = obs
        .id("baseline8.sw1.egress[p5].queues[4].occupancy")
        .unwrap();
    let max_log = h
        .iter()
        .filter(|(t, _)| *t >= obs.stats_from_ns)
        .map(|(_, v)| *v)
        .fold(0.0, f64::max);
    if let Some((_, max)) = obs.extremes(id) {
        assert_eq!(max, max_log);
    }
}

#[test]
fn run_file_answers_queries_and_runs_are_deterministic() {
    let write = || {
        let (s, obs) = run(&["sim.duration=0.6", "sim.traceLevel=full", "sim.warmup=0.1"]);
        let mut buf = Vec::new();
        obs.write_jsonl(
            &mut buf,
            &serde_json::json!({"t": "test"}),
            &serde_json::to_value(&s).unwrap(),
        )
        .unwrap();
        (buf, obs)
    };
    let (a, obs) = write();
    let (b, _) = write();
    assert!(a == b, "same seed must give byte-identical runs");
    // full level: gPTP messages with hardware timestamps, frame operations.
    assert!(obs.events.iter().any(|e| e.what == "Sync" && e.ts != 0.0));
    assert!(obs.events.iter().any(|e| e.what == "Pdelay_Resp"));
    assert!(obs.events.iter().any(|e| e.what == "sd1" && e.frag > 0));
    // Query the file like `rsysdsl net-query`.
    let t = 500_000_000;
    let ans = query_jsonl(&a[..], "baseline8.*.clock.servo.servoState", t).unwrap();
    assert_eq!(ans.len(), 13);
    for x in &ans {
        assert_eq!(Some(x.value), obs.at(&x.path, t), "{}", x.path);
    }
    // A different seed gives a different run.
    let spec = elaborate_units(
        &sysml_net::reference_units(),
        &ElaborateOptions {
            root: None,
            overrides: ["sim.duration=0.6", "sim.traceLevel=full", "sim.seed=2"]
                .iter()
                .map(|s| s.parse().unwrap())
                .collect(),
        },
    )
    .unwrap();
    let (_, obs2) = simulate(spec).unwrap();
    assert_ne!(
        obs2.at("baseline8.c1.clock.trueOffsetFromGm", 0),
        obs.at("baseline8.c1.clock.trueOffsetFromGm", 0)
    );
}

#[test]
fn unknown_override_paths_are_errors_not_silent() {
    let opts = ElaborateOptions {
        root: None,
        overrides: vec!["nosuchnode.kind=transparent".parse().unwrap()],
    };
    assert!(elaborate_units(&sysml_net::reference_units(), &opts).is_err());
}
