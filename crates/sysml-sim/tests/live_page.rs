//! Coverage tests for `sysml-sim/src/live.rs` (`collect`, `write_page`, `write_index`).

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use sysml_ir::{
    ConnectionUsage, Model, Package, PackageMember, PartDef, PartUsage, Verdict,
    VerificationReport, VerificationVerdict,
};
use sysml_sim::{
    live, EventKind, RegisteredScenario, RequirementResult, RunResult, ScenarioOutcome, Signal,
    Trace, TraceEvent,
};

fn demo_model() -> Model {
    Model {
        packages: vec![Package {
            name: "SimDemo".into(),
            members: vec![PackageMember::PartDef(PartDef {
                name: "System".into(),
                parts: vec![
                    PartUsage {
                        name: Some("src".into()),
                        ..PartUsage::default()
                    },
                    PartUsage {
                        name: Some("dst".into()),
                        ..PartUsage::default()
                    },
                ],
                connections: vec![ConnectionUsage {
                    name: Some("flow".into()),
                    type_name: Some("ThermalLink".into()),
                    from: Some("src.out".into()),
                    to: Some("dst.in".into()),
                    ..ConnectionUsage::default()
                }],
                ..PartDef::default()
            })],
            ..Package::default()
        }],
        ..Model::default()
    }
}

fn outcome(name: &str, expect_pass: bool, samples: usize) -> ScenarioOutcome {
    let status = if expect_pass {
        Verdict::Pass
    } else {
        Verdict::Fail
    };
    let time_s: Vec<f64> = (0..samples).map(|i| i as f64 * 0.01).collect();
    let src_vals: Vec<f64> = (0..samples).map(|i| 300.0 + i as f64 * 0.001).collect();
    let dst_vals: Vec<f64> = (0..samples).map(|i| 290.0 + i as f64 * 0.0005).collect();
    let report = VerificationReport::from_verdicts(
        name,
        vec![VerificationVerdict {
            req_id: "R-1".into(),
            req_name: "TempLimit".into(),
            status,
            scenario: name.into(),
            satisfied_by: "dst".into(),
            evidence: serde_json::json!({"measured": 310.0, "limit": 350.0}),
            message: "checked".into(),
        }],
    );
    ScenarioOutcome {
        report,
        run: RunResult {
            scenario: name.into(),
            requirement_ids: vec!["R-1".into()],
            dt_s: 0.01,
            steps: samples,
            end_time_s: samples as f64 * 0.01,
            stopped_early: false,
            status,
            verdicts: vec![RequirementResult {
                scenario: name.into(),
                requirement_id: "R-1".into(),
                requirement_name: "TempLimit".into(),
                satisfied_by: "dst".into(),
                status,
                samples,
                message: "limit check".into(),
                evidence: serde_json::json!({"measured": 310.0, "limit": 350.0}),
                ..RequirementResult::default()
            }],
            trace: Trace {
                time_s,
                signals: vec![
                    Signal {
                        name: "src.temp".into(),
                        values: src_vals,
                    },
                    Signal {
                        name: "dst.temp".into(),
                        values: dst_vals,
                    },
                ],
                events: vec![TraceEvent {
                    t_s: 0.05,
                    kind: if expect_pass {
                        EventKind::Mode
                    } else {
                        EventKind::Fault
                    },
                    name: "transition".into(),
                }],
            },
        },
    }
}

fn nominal_run() -> ScenarioOutcome {
    outcome("nominal", true, 50)
}

fn long_fault_run() -> ScenarioOutcome {
    // Exceeds MAX_SAMPLES (20_000) to exercise trace decimation.
    outcome("fault_long", false, 20_050)
}

#[test]
fn collect_write_page_and_write_index_generate_valid_html() {
    let model = demo_model();
    let scenarios = vec![
        RegisteredScenario {
            name: "nominal",
            aliases: &["nom"],
            key: "nominal",
            model: "demo",
            description: "Nominal thermal ramp",
            expect_pass: true,
            requirement_ids: &["R-1"],
            run: nominal_run,
        },
        RegisteredScenario {
            name: "fault_long",
            aliases: &[],
            key: "fault_long",
            model: "demo",
            description: "Long run with </script> safety",
            expect_pass: false,
            requirement_ids: &["R-1"],
            run: long_fault_run,
        },
    ];

    let collected = live::collect(scenarios.clone(), &model);
    assert_eq!(collected.len(), 2);
    // What flows starts on the left; the arrow carries the first value of the block it starts at.
    let diagram = serde_json::to_value(&collected[0].diagram).unwrap();
    let block = |name: &str, x: f64| {
        let signals = [format!("{name}.temp")];
        serde_json::json!({ "id": name, "label": name, "x": x, "y": 70.0, "signals": signals })
    };
    let expected = serde_json::json!({
        "width": 370.0,
        "height": 260.0,
        "blocks": [block("dst", 280.0), block("src", 90.0)],
        "flows": [{ "from": "src", "to": "dst", "signal": "src.temp", "label": "thermal" }],
    });
    assert_eq!(diagram, expected);

    // A short run is whole. Of a long one every second sample is left, and the last, for each signal.
    assert_eq!(collected[0].run.trace.time_s.len(), 50);
    let (long, whole) = (&collected[1].run.trace, long_fault_run().run.trace);
    let kept: Vec<usize> = (0..20_050).step_by(2).chain([20_049]).collect();
    let of = |all: &[f64]| kept.iter().map(|&i| all[i]).collect::<Vec<_>>();
    assert_eq!(long.time_s, of(&whole.time_s));
    for (signal, all) in long.signals.iter().zip(&whole.signals) {
        assert_eq!(signal.values, of(&all.values), "{}", signal.name);
    }
    assert_eq!(long.events.len(), 1);

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let out_dir = std::env::temp_dir().join(format!("rsysdsl-sim-live-{stamp}"));
    let page = live::write_page("demo_sim", "Demo <Sim>", scenarios, &model, &out_dir)
        .expect("write_page");
    let html = fs::read_to_string(&page).unwrap();
    assert!(html.contains("Demo &lt;Sim&gt;"));
    assert!(html.contains("nominal"));
    assert!(html.contains("fault_long"));
    assert!(html.contains("R-1"));
    assert!(
        html.contains("<\\/script>"),
        "script closing tag must be escaped"
    );

    let index = live::write_index(&[("demo_sim.html".into(), "Demo <Sim>".into())], &out_dir)
        .expect("write_index");
    let index_html = fs::read_to_string(&index).unwrap();
    assert!(index_html.contains("demo_sim.html"));
    assert!(index_html.contains("Demo &lt;Sim&gt;"));

    let _ = fs::remove_dir_all(&out_dir);
}
