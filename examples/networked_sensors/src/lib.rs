//! Networked sensors (gPTP and TSN on switched Ethernet) as a showcase model.
//!
//! - **Model:** `sysml-net`'s SysML text (`SysmlStdNet` and the Baseline8 configuration), lifted to IR.
//! - **Simulation:** the discrete-event engine in `sysml-net`. Its observer records every state
//!   by SysML path. This crate turns that record into a `sysml_sim` trace, so
//!   `rsysdsl sim-view --model networked-sensors` shows it like every other model.
//! - Trace signals are named `<instance>.<attribute>`, so the block diagram comes from the
//!   model's own connections.

use serde_json::json;
use sysml_ir::Model;
use sysml_lift::lift_sysml_units;
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::observe::Observer;
use sysml_net::sim::RunSummary;
use sysml_sim::{
    EventKind, RegisteredScenario, RequirementResult, RunResult, Sampling, ScenarioOutcome, Signal,
    Trace, TraceEvent,
};

pub const MODEL_NAME: &str = "NetworkedSensorsModel";
pub const BASELINE_SCENARIO: &str = "networked_sensors_baseline8";
/// Samples on the page per run (the browser does not need the simulator's full resolution).
const SAMPLES: usize = 10_000;

/// The model: `sysml-net`'s SysML text lifted to IR.
pub fn model() -> Model {
    lift_sysml_units(&sysml_net::reference_units()).model
}

sysml_emit::sysml_checks!(model);

/// Run Baseline8 and return it as a `sysml_sim` run.
pub fn run_baseline8() -> ScenarioOutcome {
    let spec = elaborate_units(
        &sysml_net::reference_units(),
        &ElaborateOptions {
            root: None,
            overrides: Vec::new(),
        },
    )
    .expect("Baseline8 elaborates");
    let (summary, obs) = sysml_net::sim::simulate(spec).expect("Baseline8 simulates");
    let run = to_run(&summary, &obs);
    ScenarioOutcome {
        report: run.to_report(MODEL_NAME),
        run,
    }
}

pub fn scenarios() -> Vec<RegisteredScenario> {
    vec![RegisteredScenario {
        name: BASELINE_SCENARIO,
        aliases: &["net-baseline8"],
        key: "networked_sensors_baseline8",
        model: MODEL_NAME,
        description: "Baseline8: 8 gPTP sensors, 2 time-aware bridges, 2 ECUs, 1 actuator; sync and control-stream requirements must pass",
        expect_pass: true,
        requirement_ids: &["SyncWithin1us", "ControlStreamsOnTime"],
        run: run_baseline8,
    }]
}

fn to_run(summary: &RunSummary, obs: &Observer) -> RunResult {
    let sys = summary.system.as_str();
    let duration = summary.duration_s;
    let dt = duration / SAMPLES as f64;
    let time_s: Vec<f64> = (0..=SAMPLES).map(|k| k as f64 * dt).collect();
    let at =
        |path: &str, t: f64| -> f64 { obs.at(path, (t * 1e9).round() as u64).unwrap_or(f64::NAN) };
    let mut signals: Vec<Signal> = Vec::new();
    let mut events: Vec<TraceEvent> = Vec::new();

    // Clocks: offset from the grandmaster in ns, and the servo state (as the model names it).
    for clock in &summary.clocks {
        let node = clock.node.as_str();
        let off = format!("{sys}.{node}.clock.trueOffsetFromGm");
        if obs.id(&off).is_some() {
            signals.push(Signal {
                name: format!("{node}.offset_from_gm_ns"),
                values: time_s.iter().map(|&t| at(&off, t) * 1e9).collect(),
            });
        }
        let servo = format!("{sys}.{node}.clock.servo.servoState");
        if let Some(id) = obs.id(&servo) {
            signals.push(Signal {
                name: format!("{node}.servo_locked"),
                values: time_s
                    .iter()
                    .map(|&t| if at(&servo, t) == 0.0 { 0.0 } else { 1.0 })
                    .collect(),
            });
            // A servo state change is an event on the timeline.
            let mut prev: Option<f64> = None;
            for &(t_ns, v) in obs.history(&servo).unwrap_or(&[]) {
                if prev.is_some_and(|p| p != v) {
                    events.push(TraceEvent {
                        t_s: t_ns as f64 * 1e-9,
                        kind: EventKind::Mode,
                        name: format!("{node} servo {}", obs.render(id, v)),
                    });
                }
                prev = Some(v);
            }
        }
    }

    // Switches and end stations: peak queue occupancy and transmitter busy, from the port states.
    let paths: Vec<String> = obs.paths().to_vec();
    let nodes: BTreeSetNodes = paths
        .iter()
        .filter_map(|p| p.strip_prefix(&format!("{sys}.")))
        .filter_map(|rest| rest.split('.').next())
        .map(str::to_string)
        .collect();
    for node in &nodes {
        let egress = format!("{sys}.{node}.egress[");
        let queues: Vec<&String> = paths
            .iter()
            .filter(|p| p.starts_with(&egress) && p.ends_with(".occupancy"))
            .collect();
        if !queues.is_empty() {
            signals.push(Signal {
                name: format!("{node}.peak_queue_bytes"),
                values: time_s
                    .iter()
                    .map(|&t| {
                        queues.iter().map(|p| at(p, t)).fold(0.0_f64, |m, v| {
                            if v.is_finite() {
                                m.max(v)
                            } else {
                                m
                            }
                        })
                    })
                    .collect(),
            });
        }
        let busy: Vec<&String> = paths
            .iter()
            .filter(|p| p.starts_with(&egress) && p.ends_with(".txBusy"))
            .collect();
        if !busy.is_empty() {
            signals.push(Signal {
                name: format!("{node}.tx_busy"),
                values: time_s
                    .iter()
                    .map(|&t| {
                        busy.iter().map(|p| at(p, t)).fold(0.0_f64, |m, v| {
                            if v.is_finite() {
                                m.max(v)
                            } else {
                                m
                            }
                        })
                    })
                    .collect(),
            });
        }
    }

    let verdicts: Vec<RequirementResult> = summary
        .requirements
        .iter()
        .map(|r| RequirementResult {
            scenario: BASELINE_SCENARIO.to_string(),
            requirement_id: r.id.clone(),
            requirement_name: r.id.clone(),
            status: r.status,
            sampling: Sampling::AtEnd,
            samples: 1,
            message: format!("measured {}; limit {}", r.measured, r.limit),
            evidence: json!({ "measured": r.measured, "limit": r.limit }),
            ..Default::default()
        })
        .collect();

    RunResult {
        scenario: BASELINE_SCENARIO.to_string(),
        requirement_ids: summary.requirements.iter().map(|r| r.id.clone()).collect(),
        dt_s: dt,
        steps: SAMPLES,
        end_time_s: duration,
        stopped_early: false,
        status: summary.status,
        verdicts,
        trace: Trace {
            time_s,
            signals,
            events,
        },
    }
}

type BTreeSetNodes = std::collections::BTreeSet<String>;
