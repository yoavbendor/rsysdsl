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

/// One line per failed requirement: which, where and when; then the command that shows more.
fn explain_failures(
    scenario: &sysml_sim::RegisteredScenario,
    outcome: &sysml_sim::ScenarioOutcome,
) {
    let name = scenario.name;
    let failed = |v: &&sysml_ir::VerificationVerdict| v.status == sysml_ir::Verdict::Fail;
    for v in outcome.report.verdicts.iter().filter(failed) {
        let since = outcome.run.verdict(&v.req_id);
        let at = match since.and_then(|v| v.first_violation_s) {
            Some(t) => format!("at {t} s"),
            None => format!("at the end ({} s)", outcome.run.end_time_s),
        };
        let (id, what, part, message) = (&v.req_id, &v.req_name, &v.satisfied_by, &v.message);
        eprintln!("fail: {id} {what} in {name} {at}, {part}: {message}");
    }
    let shows = |m: &showcase::ShowcaseModel| (m.scenarios)().iter().any(|s| s.name == name);
    let model = showcase::models().into_iter().find(shows).map(|m| m.name);
    if let (false, Some(model)) = (outcome.report.all_passed, model) {
        eprintln!(
            "more: rsysdsl verify --scenario {name} --trace run.json && \
             rsysdsl view --model {model} --trace run.json -o run.html"
        );
    }
}

/// `--scenario`: one by name or alias, or `all`.
fn select_scenarios<'a>(
    registry: &'a sysml_sim::Registry,
    name: &str,
) -> Result<Vec<&'a sysml_sim::RegisteredScenario>, String> {
    if name == "all" {
        return Ok(registry.iter().collect());
    }
    registry.find(name).map(|s| vec![s]).ok_or_else(|| {
        let names: Vec<_> = registry.iter().map(|s| s.name).collect();
        let names = names.join(", ");
        format!("unknown scenario '{name}' (available: all, {names}; see `rsysdsl verify --list`)")
    })
}

/// One run as an object, several as a list.
fn write_trace(path: &std::path::Path, runs: &[&sysml_sim::RunResult]) -> Result<(), String> {
    let text = match runs {
        [run] => serde_json::to_string(run),
        runs => serde_json::to_string(runs),
    };
    fs::write(path, text.expect("run results serialize"))
        .map_err(|e| format!("cannot write trace to {}: {e}", path.display()))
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
    let default = if reqs.is_empty() { "nominal" } else { "all" };
    let done = select_scenarios(&registry, scenario.unwrap_or(default)).and_then(|selected| {
        if reqs.is_empty() {
            verify_scenarios(&selected, scenario == Some("all"), trace, pretty)
        } else {
            verify_requirements(&selected, reqs, trace, pretty)
        }
    });
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

#[derive(Serialize)]
struct ReqScenarioVerdict {
    scenario: &'static str,
    model: &'static str,
    expect_pass: bool,
    meets_expectation: bool,
    verdict: sysml_ir::VerificationVerdict,
}

#[derive(Serialize)]
struct ReqVerifyOutput {
    requested: Vec<String>,
    ok: bool,
    matched_scenarios: usize,
    missing_requirements: Vec<String>,
    verdicts: Vec<ReqScenarioVerdict>,
}

/// `--req`: the verdicts of these requirements, from every selected scenario that has one.
fn verify_requirements(
    selected: &[&sysml_sim::RegisteredScenario],
    reqs: &[String],
    trace: Option<PathBuf>,
    pretty: bool,
) -> Result<bool, String> {
    let is = |v: &sysml_ir::VerificationVerdict, q: &String| {
        v.req_id.eq_ignore_ascii_case(q) || v.req_name.eq_ignore_ascii_case(q)
    };
    let candidates = selected
        .iter()
        .filter(|s| reqs.iter().any(|q| s.may_cover_req(q)));
    let outcomes: Vec<_> = candidates.map(|s| (*s, (s.run)())).collect();
    let mut runs = Vec::new();
    let mut verdicts: Vec<ReqScenarioVerdict> = Vec::new();
    for (s, outcome) in &outcomes {
        let asked = |v: &&sysml_ir::VerificationVerdict| reqs.iter().any(|q| is(v, q));
        let found: Vec<_> = outcome.report.verdicts.iter().filter(asked).collect();
        if found.is_empty() {
            continue;
        }
        runs.push(&outcome.run);
        explain_failures(s, outcome);
        verdicts.extend(found.into_iter().map(|v| ReqScenarioVerdict {
            scenario: s.name,
            model: s.model,
            expect_pass: s.expect_pass,
            meets_expectation: match s.expect_pass {
                true => v.status == sysml_ir::Verdict::Pass,
                false => s.meets_expectation(outcome),
            },
            verdict: v.clone(),
        }));
    }
    if let Some(path) = trace {
        write_trace(&path, &runs)?;
    }
    let is_missing = |q: &&String| !verdicts.iter().any(|v| is(&v.verdict, q));
    let missing: Vec<String> = reqs.iter().filter(is_missing).cloned().collect();
    let ok = missing.is_empty() && verdicts.iter().all(|v| v.meets_expectation);
    let out = ReqVerifyOutput {
        requested: reqs.to_vec(),
        ok,
        matched_scenarios: runs.len(),
        missing_requirements: missing,
        verdicts,
    };
    print_json(&out, pretty);
    if !ok {
        eprintln!("error: requirement verification failed or missing requirement(s)");
    }
    Ok(ok)
}

/// `all`: whether every scenario ends as expected. One scenario: whether it passes.
fn verify_scenarios(
    selected: &[&sysml_sim::RegisteredScenario],
    all: bool,
    trace: Option<PathBuf>,
    pretty: bool,
) -> Result<bool, String> {
    let outcomes: Vec<_> = selected.iter().map(|s| (s, (s.run)())).collect();
    for (scenario, outcome) in &outcomes {
        explain_failures(scenario, outcome);
    }
    if let Some(path) = trace {
        let runs: Vec<_> = outcomes.iter().map(|(_, o)| &o.run).collect();
        write_trace(&path, &runs)?;
    }
    if all {
        let ok = outcomes.iter().all(|(s, o)| s.meets_expectation(o));
        let reports = outcomes.into_iter().map(|(s, o)| (s.key, o.report));
        let reports = reports.collect();
        print_json(&AllVerifyOutput { ok, reports }, pretty);
        if !ok {
            eprintln!("error: verification suite expectation mismatch");
        }
        return Ok(ok);
    }
    let (entry, outcome) = &outcomes[0];
    let report = &outcome.report;
    print_json(report, pretty);
    let failed = report.failed;
    match (report.all_passed, entry.expect_pass) {
        (true, _) => {}
        (false, true) => eprintln!("error: {failed} requirement(s) failed verification"),
        (false, false) => eprintln!(
            "info: fault-injection scenario triggered {failed} expected requirement failure(s)"
        ),
    }
    Ok(report.all_passed)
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

    let mut cfg = sysml_sim::bfs::BfsConfig {
        continue_past_violations,
        slots: slots.unwrap_or(1 << 16),
        ..Default::default()
    };
    if let Some(t) = threads {
        cfg.threads = t.max(1);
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
    if report.status == sysml_ir::Verdict::Pass {
        ExitCode::SUCCESS
    } else if entry.expect_status == sysml_ir::Verdict::Fail
        && report.status == sysml_ir::Verdict::Fail
    {
        eprintln!(
            "info: fault-injection model-check found {} expected violation class(es)",
            report.violations.len()
        );
        ExitCode::from(1)
    } else {
        eprintln!(
            "error: model-check '{}': {}{}",
            entry.name,
            report.status.as_str(),
            if report.exhaustive {
                ""
            } else {
                " (not every state was seen)"
            }
        );
        ExitCode::from(1)
    }
}
