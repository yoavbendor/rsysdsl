//! Run it: scenarios, requirements in simulation, and the search of all states.

use serde::Serialize;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use sysml_ir::Verdict;
use sysml_sim::bfs::{BfsConfig, BfsReport, RegisteredBfsCheck};

use crate::output::{exit, print_json, Outcome};
use crate::source::{lifted_model, read_units_with_std};
use crate::tool::{warn_unchecked, BuiltInModel, Tool};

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

#[derive(clap::Args)]
pub(crate) struct SimViewArgs {
    /// The built-in model to show. Required unless `--all`; an unknown name lists what there is.
    #[arg(long, required_unless_present = "all", conflicts_with = "all")]
    model: Option<String>,

    /// Render every built-in model with a simulation, and an `index.html` listing them.
    #[arg(long)]
    all: bool,

    /// Output directory (default: `target/sim-live`); each page is `<model>.html`.
    #[arg(long)]
    out: Option<PathBuf>,
}

pub(crate) fn cmd_sim_view(a: SimViewArgs, tool: &Tool) -> Outcome {
    let dir = (a.out).unwrap_or_else(|| PathBuf::from("target/sim-live"));
    let simulated = |m: &&BuiltInModel| !m.scenarios.is_empty();
    let shown = |m: &&BuiltInModel| simulated(m) && a.model.as_ref().is_none_or(|n| n == m.name);
    let selected: Vec<_> = tool.models.iter().filter(shown).collect();
    if selected.is_empty() {
        return Err(match (&a.model, tool.names(simulated)) {
            (Some(name), names) if !names.is_empty() => {
                format!("no simulation for model `{name}` (available: {names})")
            }
            _ => tool.nothing_built_in("simulations"),
        });
    }
    let mut output = Vec::new();
    let mut rows = Vec::new();
    for m in selected {
        let page =
            sysml_sim::live::write_page(m.name, m.title, m.scenarios.clone(), &(m.model)(), &dir)
                .map_err(|e| format!("sim-view: {}: {e}", m.name))?;
        let file = page.file_name().unwrap_or_default().to_string_lossy();
        rows.push((file.into_owned(), m.title.to_string()));
        output.push(page.display().to_string());
    }
    if a.all {
        let index = sysml_sim::live::write_index(&rows, &dir);
        let index = index.map_err(|e| format!("sim-view: index: {e}"))?;
        output.push(index.display().to_string());
    }
    print_json(
        &serde_json::json!({ "ok": true, "output": output }),
        tool.pretty,
    );
    Ok(ExitCode::SUCCESS)
}

/// One line per failed requirement: which, where and when; then the command that shows more.
fn explain_failures(
    tool: &Tool,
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
    let shows = |m: &&BuiltInModel| m.scenarios.iter().any(|s| s.name == name);
    let model = tool.models.iter().find(shows).map(|m| m.name);
    if let (false, Some(model)) = (outcome.report.all_passed, model) {
        let tool = tool.name;
        eprintln!(
            "more: {tool} verify --scenario {name} --trace run.json && \
             {tool} view --model {model} --trace run.json -o run.html"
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
        format!("unknown scenario '{name}' (available: all, {names}; see `verify --list`)")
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

#[derive(clap::Args)]
pub(crate) struct VerifyArgs {
    /// Scenario name or alias (see `--list`); defaults to `nominal` unless `--req` is given, and `all` runs every registered scenario.
    #[arg(long)]
    scenario: Option<String>,

    /// Filter and run registered verification scenarios covering the given requirement ID(s) or name(s); repeatable.
    #[arg(long = "req")]
    reqs: Vec<String>,

    /// List registered scenarios as JSON and exit.
    #[arg(long)]
    list: bool,

    /// Write the sysml-sim run (JSON time-series trace + per-requirement verdicts) here.
    #[arg(long)]
    trace: Option<PathBuf>,
}

pub(crate) fn cmd_verify(a: VerifyArgs, tool: &Tool) -> Outcome {
    let registry = tool.scenarios();
    if a.list {
        print_json(&registry.iter().collect::<Vec<_>>(), tool.pretty);
        return Ok(ExitCode::SUCCESS);
    }
    if tool.models.iter().all(|m| m.scenarios.is_empty()) {
        return Err(tool.nothing_built_in("simulations"));
    }
    let default = if a.reqs.is_empty() { "nominal" } else { "all" };
    let name = a.scenario.as_deref();
    let selected = select_scenarios(&registry, name.unwrap_or(default))?;
    let runs = |m: &BuiltInModel| {
        m.scenarios
            .iter()
            .any(|s| selected.iter().any(|r| r.name == s.name))
    };
    tool.warn_unchecked(runs);
    let passed = match a.reqs.is_empty() {
        true => verify_scenarios(tool, &selected, name == Some("all"), a.trace)?,
        false => verify_requirements(tool, &selected, &a.reqs, a.trace)?,
    };
    Ok(exit(passed))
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
    tool: &Tool,
    selected: &[&sysml_sim::RegisteredScenario],
    reqs: &[String],
    trace: Option<PathBuf>,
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
        explain_failures(tool, s, outcome);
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
    print_json(&out, tool.pretty);
    if !ok {
        eprintln!("error: requirement verification failed or missing requirement(s)");
    }
    Ok(ok)
}

/// `all`: whether every scenario ends as expected. One scenario: whether it passes.
fn verify_scenarios(
    tool: &Tool,
    selected: &[&sysml_sim::RegisteredScenario],
    all: bool,
    trace: Option<PathBuf>,
) -> Result<bool, String> {
    let outcomes: Vec<_> = selected.iter().map(|s| (s, (s.run)())).collect();
    for (scenario, outcome) in &outcomes {
        explain_failures(tool, scenario, outcome);
    }
    if let Some(path) = trace {
        let runs: Vec<_> = outcomes.iter().map(|(_, o)| &o.run).collect();
        write_trace(&path, &runs)?;
    }
    if all {
        let ok = outcomes.iter().all(|(s, o)| s.meets_expectation(o));
        let reports = outcomes.into_iter().map(|(s, o)| (s.key, o.report));
        let reports = reports.collect();
        print_json(&AllVerifyOutput { ok, reports }, tool.pretty);
        if !ok {
            eprintln!("error: verification suite expectation mismatch");
        }
        return Ok(ok);
    }
    let (entry, outcome) = &outcomes[0];
    let report = &outcome.report;
    print_json(report, tool.pretty);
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

#[derive(clap::Args)]
pub(crate) struct ModelCheckArgs {
    /// Registered discrete check name or alias (see `--list`); `all` runs every check.
    #[arg(long, default_value = "all")]
    check: String,

    /// List registered executable discrete checks as JSON and exit.
    #[arg(long)]
    list: bool,

    /// Optional `.sysml` files to run IR-level BFS state-machine reachability & deadlock checks on.
    #[arg(long, num_args = 1..)]
    files: Vec<PathBuf>,

    /// Continue exploring past the first violation (`warpspec --continue`) to catalog all violation classes.
    #[arg(long = "continue")]
    continue_past_violations: bool,

    /// Use bounded-depth iterative deepening (DFID) up to N transitions instead of BFS.
    #[arg(long)]
    dfid: Option<usize>,

    /// Worker threads for multi-core BFS (default: available CPU cores).
    #[arg(long)]
    threads: Option<usize>,

    /// Fingerprint table slots (rounded up to a power of two; default 65536).
    #[arg(long)]
    slots: Option<usize>,
}

pub(crate) fn cmd_model_check(a: ModelCheckArgs, tool: &Tool) -> Outcome {
    if !a.files.is_empty() {
        return check_state_machines(&a.files, tool.pretty);
    }
    let searches = tool.searches();
    if a.list {
        print_json(&searches, tool.pretty);
        return Ok(ExitCode::SUCCESS);
    }
    if tool.models.iter().all(|m| m.searches.is_empty()) {
        return Err(tool.nothing_built_in("state searches") + "; `--files` checks state machines");
    }
    let all = a.check == "all";
    let selected: Vec<_> = match all {
        true => searches,
        false => (searches.into_iter())
            .filter(|c| c.matches(&a.check))
            .collect(),
    };
    if selected.is_empty() {
        let names: Vec<_> = tool.searches().iter().map(|c| c.name).collect();
        let (name, names) = (&a.check, names.join(", "));
        return Err(format!(
            "unknown model-check '{name}' (available: all, {names}; see `model-check --list`)"
        ));
    }
    tool.warn_unchecked(|m| {
        m.searches
            .iter()
            .any(|s| selected.iter().any(|r| r.name == s.name))
    });
    let defaults = BfsConfig::default();
    let config = BfsConfig {
        continue_past_violations: a.continue_past_violations,
        slots: a.slots.unwrap_or(1 << 16),
        threads: a.threads.map_or(defaults.threads, |t| t.max(1)),
        ..defaults
    };
    let outcomes: Vec<_> = (selected.into_iter())
        .map(|c| (c, (c.run)(config.clone(), a.dfid)))
        .collect();
    match &outcomes[..] {
        [(check, report)] if !all => Ok(show_model_check(check, report, tool.pretty)),
        several => Ok(show_model_checks(several, tool.pretty)),
    }
}

/// `--files`: can every state of each state machine be reached?
fn check_state_machines(files: &[PathBuf], pretty: bool) -> Outcome {
    let model = lifted_model(&read_units_with_std(files)?)?;
    warn_unchecked("model-check", &model);
    let reports = sysml_sim::bfs::check_ir_state_machines(&model);
    let reached = |r: &sysml_sim::bfs::IrStateMachineReport| r.unreachable_states.is_empty();
    let status = Verdict::all(reports.iter().map(|r| Verdict::of(reached(r))));
    let out = serde_json::json!({
        "ok": status.is_pass(),
        "status": status,
        "mode": "ir_state_machines",
        "state_machines": reports,
    });
    print_json(&out, pretty);
    if status.is_problem() {
        eprintln!("error: one or more state machines have unreachable states");
    }
    Ok(exit(!status.is_problem()))
}

/// `all`: does each check end as expected? Some models have a fault on purpose.
fn show_model_checks(outcomes: &[(&RegisteredBfsCheck, BfsReport)], pretty: bool) -> ExitCode {
    let ok = outcomes.iter().all(|(c, r)| c.meets_expectation(r));
    let mut out = serde_json::json!({ "ok": ok });
    for (check, report) in outcomes {
        out[check.name] = serde_json::to_value(report).expect("reports serialize");
    }
    print_json(&out, pretty);
    if !ok {
        eprintln!("error: model-check suite expectation mismatch");
    }
    exit(ok)
}

fn show_model_check(check: &RegisteredBfsCheck, report: &BfsReport, pretty: bool) -> ExitCode {
    print_json(report, pretty);
    let (name, status, found) = (check.name, report.status, report.violations.len());
    match (status, check.expect_status) {
        (Verdict::Pass, _) => return ExitCode::SUCCESS,
        (Verdict::Fail, Verdict::Fail) => eprintln!(
            "info: fault-injection model-check found {found} expected violation class(es)"
        ),
        (Verdict::Unknown, _) => {
            eprintln!("error: model-check '{name}': unknown, not every state was seen");
        }
        _ => eprintln!("error: model-check '{name}': {}", status.as_str()),
    }
    exit(false)
}
