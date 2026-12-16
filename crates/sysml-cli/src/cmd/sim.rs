use serde::Serialize;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use sysml_lift::lift_sysml_units;

use crate::{print_json, read_units_with_std};

/// Every scenario `rsysdsl verify` can run: the showcase registry.
fn verify_registry() -> sysml_sim::Registry {
    showcase::registry()
}

/// `--scenario all` output: `{"ok": .., "<key>": report, ...}` in registration order.
struct AllVerifyOutput {
    ok: bool,
    reports: Vec<(&'static str, sysml_ir::VerificationReport)>,
}

impl Serialize for AllVerifyOutput {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.reports.len() + 1))?;
        map.serialize_entry("ok", &self.ok)?;
        for (key, report) in &self.reports {
            map.serialize_entry(key, report)?;
        }
        map.end()
    }
}

pub(crate) fn cmd_sim_view(
    model: Option<&str>,
    all: bool,
    out: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let dir = out.unwrap_or_else(|| PathBuf::from("target/sim-live"));
    let showcase = showcase::models();
    let selected: Vec<&showcase::ShowcaseModel> = if all {
        showcase.iter().collect()
    } else {
        let name = model.unwrap_or_default();
        match showcase.iter().find(|m| m.name == name) {
            Some(m) => vec![m],
            None => {
                let names: Vec<_> = showcase.iter().map(|m| m.name).collect();
                eprintln!(
                    "no showcase simulation for model `{name}` (available: {})",
                    names.join(", ")
                );
                return ExitCode::from(2);
            }
        }
    };
    let mut pages = Vec::new();
    for m in selected {
        let ir = (m.ir)();
        let scenarios: Vec<_> = (m.scenarios)();
        match sysml_sim::live::write_page(m.name, m.title, scenarios, &ir, &dir) {
            Ok(path) => pages.push((path, m.title)),
            Err(e) => {
                eprintln!("sim-view: {}: {e}", m.name);
                return ExitCode::from(2);
            }
        }
    }
    let index = if all {
        let rows: Vec<(String, String)> = pages
            .iter()
            .map(|(p, t)| {
                (
                    p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    t.to_string(),
                )
            })
            .collect();
        match sysml_sim::live::write_index(&rows, &dir) {
            Ok(path) => Some(path),
            Err(e) => {
                eprintln!("sim-view: index: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };
    let outputs: Vec<String> = pages
        .iter()
        .map(|(p, _)| p.display().to_string())
        .chain(index.map(|p| p.display().to_string()))
        .collect();
    print_json(
        &serde_json::json!({ "ok": true, "output": outputs }),
        pretty,
    );
    ExitCode::SUCCESS
}

pub(crate) fn cmd_verify(
    scenario: Option<&str>,
    reqs: &[String],
    list: bool,
    trace: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let registry = verify_registry();
    if list {
        print_json(&registry.iter().collect::<Vec<_>>(), pretty);
        return ExitCode::SUCCESS;
    }

    if !reqs.is_empty() {
        #[derive(serde::Serialize)]
        struct ReqScenarioVerdict {
            scenario: &'static str,
            model: &'static str,
            expect_pass: bool,
            meets_expectation: bool,
            verdict: sysml_ir::VerificationVerdict,
        }

        #[derive(serde::Serialize)]
        struct ReqVerifyOutput {
            requested: Vec<String>,
            ok: bool,
            matched_scenarios: usize,
            missing_requirements: Vec<String>,
            verdicts: Vec<ReqScenarioVerdict>,
        }

        let candidates: Vec<&sysml_sim::RegisteredScenario> = match scenario {
            None | Some("all") => registry.iter().collect(),
            Some(name) => match registry.find(name) {
                Some(s) => vec![s],
                None => {
                    let names: Vec<_> = registry.iter().map(|s| s.name).collect();
                    eprintln!(
                        "error: unknown scenario '{name}' (available: all, {}; see `rsysdsl verify --list`)",
                        names.join(", ")
                    );
                    return ExitCode::from(2);
                }
            },
        };

        let candidates: Vec<&sysml_sim::RegisteredScenario> = candidates
            .into_iter()
            .filter(|s| reqs.iter().any(|q| s.may_cover_req(q)))
            .collect();

        let outcomes: Vec<_> = candidates.iter().map(|s| (*s, (s.run)())).collect();
        let mut matched_flags = vec![false; reqs.len()];
        let mut matched_runs: Vec<&sysml_sim::RunResult> = Vec::new();
        let mut verdicts: Vec<ReqScenarioVerdict> = Vec::new();

        for (s, outcome) in &outcomes {
            let mut scenario_matched = false;
            for v in &outcome.report.verdicts {
                let mut hit = false;
                for (i, q) in reqs.iter().enumerate() {
                    if v.req_id.eq_ignore_ascii_case(q) || v.req_name.eq_ignore_ascii_case(q) {
                        matched_flags[i] = true;
                        hit = true;
                    }
                }
                if hit {
                    scenario_matched = true;
                    let meets_expectation = if s.expect_pass {
                        v.status == sysml_ir::VerificationStatus::Pass
                    } else {
                        s.meets_expectation(outcome)
                    };
                    verdicts.push(ReqScenarioVerdict {
                        scenario: s.name,
                        model: s.model,
                        expect_pass: s.expect_pass,
                        meets_expectation,
                        verdict: v.clone(),
                    });
                }
            }
            if scenario_matched {
                matched_runs.push(&outcome.run);
            }
        }

        if let Some(path) = trace {
            let text = if matched_runs.len() == 1 {
                serde_json::to_string(matched_runs[0])
            } else {
                serde_json::to_string(&matched_runs)
            }
            .expect("run results serialize");
            if let Err(e) = fs::write(&path, text) {
                eprintln!("error: cannot write trace to {}: {e}", path.display());
                return ExitCode::from(2);
            }
        }

        let missing_requirements: Vec<String> = reqs
            .iter()
            .zip(matched_flags.iter())
            .filter_map(|(q, &matched)| if !matched { Some(q.clone()) } else { None })
            .collect();
        let ok = missing_requirements.is_empty()
            && !verdicts.is_empty()
            && verdicts.iter().all(|v| v.meets_expectation);
        let out = ReqVerifyOutput {
            requested: reqs.to_vec(),
            ok,
            matched_scenarios: matched_runs.len(),
            missing_requirements,
            verdicts,
        };
        print_json(&out, pretty);
        return if ok {
            ExitCode::SUCCESS
        } else {
            eprintln!("error: requirement verification failed or missing requirement(s)");
            ExitCode::from(1)
        };
    }

    let scenario = scenario.unwrap_or("nominal");
    let selected: Vec<&sysml_sim::RegisteredScenario> = if scenario == "all" {
        registry.iter().collect()
    } else {
        match registry.find(scenario) {
            Some(s) => vec![s],
            None => {
                let names: Vec<_> = registry.iter().map(|s| s.name).collect();
                eprintln!(
                    "error: unknown scenario '{scenario}' (available: all, {}; see `rsysdsl verify --list`)",
                    names.join(", ")
                );
                return ExitCode::from(2);
            }
        }
    };

    let outcomes: Vec<_> = selected.iter().map(|s| (s, (s.run)())).collect();

    if let Some(path) = trace {
        let runs: Vec<&sysml_sim::RunResult> = outcomes.iter().map(|(_, o)| &o.run).collect();
        let text = if runs.len() == 1 {
            serde_json::to_string(runs[0])
        } else {
            serde_json::to_string(&runs)
        }
        .expect("run results serialize");
        if let Err(e) = fs::write(&path, text) {
            eprintln!("error: cannot write trace to {}: {e}", path.display());
            return ExitCode::from(2);
        }
    }

    if scenario == "all" {
        let ok = outcomes.iter().all(|(s, o)| s.meets_expectation(o));
        let reports = outcomes
            .into_iter()
            .map(|(s, o)| (s.key, o.report))
            .collect();
        print_json(&AllVerifyOutput { ok, reports }, pretty);
        return if ok {
            ExitCode::SUCCESS
        } else {
            eprintln!("error: verification suite expectation mismatch");
            ExitCode::from(1)
        };
    }

    let (entry, outcome) = &outcomes[0];
    let report = &outcome.report;
    print_json(report, pretty);
    if report.all_passed {
        ExitCode::SUCCESS
    } else if !entry.expect_pass {
        eprintln!(
            "info: fault-injection scenario triggered {} expected requirement failure(s)",
            report.failed
        );
        ExitCode::from(1)
    } else {
        eprintln!(
            "error: {} requirement(s) failed verification",
            report.failed
        );
        ExitCode::from(1)
    }
}

/// Every discrete BFS/DFID check `rsysdsl model-check` can run. Runner crates register here.
fn bfs_registry() -> sysml_sim::bfs::BfsRegistry {
    let mut reg = sysml_sim::bfs::BfsRegistry::new();
    reg.extend(microwave_sim::bfs_checks());
    reg.extend(ptp_switch_sim::bfs_checks());
    reg
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cmd_model_check(
    check_name: &str,
    list: bool,
    files: &[PathBuf],
    continue_past_violations: bool,
    dfid: Option<usize>,
    threads: Option<usize>,
    slots: Option<usize>,
    pretty: bool,
) -> ExitCode {
    if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        let reports = sysml_sim::bfs::check_ir_state_machines(&lifted.model);
        let ok = reports.iter().all(|r| r.unreachable_states.is_empty());
        let out = serde_json::json!({
            "ok": ok,
            "mode": "ir_state_machines",
            "state_machines": reports,
        });
        print_json(&out, pretty);
        return if ok {
            ExitCode::SUCCESS
        } else {
            eprintln!("error: one or more state machines have unreachable states");
            ExitCode::from(1)
        };
    }

    let registry = bfs_registry();
    if list {
        print_json(&registry.iter().collect::<Vec<_>>(), pretty);
        return ExitCode::SUCCESS;
    }

    let mut cfg = sysml_sim::bfs::BfsConfig::default();
    cfg.continue_past_violations = continue_past_violations;
    if let Some(t) = threads {
        cfg.threads = t.max(1);
    }
    if let Some(s) = slots {
        cfg.slots = s;
    } else {
        cfg.slots = 1 << 16;
    }

    let selected: Vec<&sysml_sim::bfs::RegisteredBfsCheck> = if check_name == "all" {
        registry.iter().collect()
    } else {
        match registry.find(check_name) {
            Some(c) => vec![c],
            None => {
                let names: Vec<_> = registry.iter().map(|c| c.name).collect();
                eprintln!(
                    "error: unknown model-check '{check_name}' (available: all, {}; see `rsysdsl model-check --list`)",
                    names.join(", ")
                );
                return ExitCode::from(2);
            }
        }
    };

    let outcomes: Vec<_> = selected
        .iter()
        .map(|c| (c, (c.run)(cfg.clone(), dfid)))
        .collect();

    if check_name == "all" {
        let ok = outcomes.iter().all(|(c, r)| c.meets_expectation(r));
        let mut map = serde_json::Map::new();
        map.insert("ok".into(), serde_json::json!(ok));
        for (c, r) in outcomes {
            map.insert(
                c.name.into(),
                serde_json::to_value(r).expect("BfsReport serializes"),
            );
        }
        print_json(&serde_json::Value::Object(map), pretty);
        return if ok {
            ExitCode::SUCCESS
        } else {
            eprintln!("error: model-check suite expectation mismatch");
            ExitCode::from(1)
        };
    }

    let (entry, report) = &outcomes[0];
    print_json(report, pretty);
    if report.status == sysml_sim::bfs::BfsStatus::Ok {
        ExitCode::SUCCESS
    } else if entry.expect_status == sysml_sim::bfs::BfsStatus::Violations
        && report.status == sysml_sim::bfs::BfsStatus::Violations
    {
        eprintln!(
            "info: fault-injection model-check found {} expected violation class(es)",
            report.violations.len()
        );
        ExitCode::from(1)
    } else {
        eprintln!(
            "error: model-check '{}' finished with status {:?}",
            entry.name, report.status
        );
        ExitCode::from(1)
    }
}
