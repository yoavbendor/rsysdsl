//! Model as you simulate (DESIGN 2026-12-18, step 5): one report per save of a Rust model, and
//! what changed since the last one.
//!
//! A model crate gives `rsysdsl net-watch` a binary that builds its [`Network`] and calls
//! [`emit`]:
//!
//! ```no_run
//! // the binary's `fn main`:
//! sysml_net::watch::emit(&sysml_net::net::reference::baseline8());
//! ```
//!
//! [`report`] lowers the model, runs the configuration checks and burst bounds, and runs it
//! for a short time. [`diff`] compares two reports: the model values that changed, then the
//! warnings, drafts, findings, verdicts and stream figures that changed with them.

use crate::net::Network;
use crate::net::Seconds;
use crate::sim::{NetSim, RunSummary};
use crate::spec::TraceLevel;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysml_ir::Verdict;

/// The line [`emit`] starts its report with, so a binary may print other things too.
pub const REPORT_PREFIX: &str = "rsysdsl-net-watch-report: ";

/// Default length of the short run, in simulated seconds.
pub const DEFAULT_SHORT_S: f64 = 1.0;

/// Everything `net-watch` shows for one save of the model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WatchReport {
    pub system: String,
    /// The model did not lower: why. Nothing else is filled in.
    pub error: Option<String>,
    /// Warnings from lowering, drafts excepted.
    pub warnings: Vec<String>,
    /// `draft: <path> = <value> assumed (<note>); fill in`.
    pub drafts: Vec<String>,
    /// Configuration checks and burst bounds: `error|warning|info|allowed [check] message`.
    pub findings: Vec<String>,
    pub run: Option<RunDigest>,
    /// The lowered model, for the list of changed values.
    pub model: Value,
}

/// The short run, in the figures a modeller compares between saves.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunDigest {
    pub duration_s: f64,
    pub warmup_s: f64,
    pub status: Verdict,
    pub requirements: Vec<RequirementDigest>,
    pub streams: Vec<StreamFigures>,
    /// Worst |offset from the grandmaster| of any gPTP clock after the settle time; `None`
    /// when the run ends before the settle time (nothing was measured).
    pub worst_clock_offset_s: Option<f64>,
    /// The settle time of the model's sync requirements (0 without one).
    pub settle_s: f64,
    pub run_warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequirementDigest {
    pub id: String,
    pub status: Verdict,
    pub measured: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamFigures {
    pub name: String,
    pub released: u64,
    pub delivered: u64,
    pub lost: u64,
    pub max_latency_s: Option<f64>,
}

/// Lower `net`, check it, and run it for `short_s` simulated seconds (warmup at most half the run).
/// A run of up to [`DEFAULT_SHORT_S`] ends with the model's own duration; a longer one was asked for
/// and takes its full time. The full trace is off.
pub fn report(net: &Network, short_s: f64) -> WatchReport {
    let mut r = WatchReport {
        system: net.name.clone(),
        ..WatchReport::default()
    };
    let mut spec = match net.to_spec() {
        Ok(s) => s,
        Err(e) => {
            r.error = Some(e);
            return r;
        }
    };
    let (drafts, warnings): (Vec<String>, Vec<String>) = spec
        .warnings
        .iter()
        .cloned()
        .partition(|w| w.starts_with("draft: "));
    r.warnings = warnings;
    r.drafts = drafts;
    r.model = serde_json::to_value(&spec).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut r.model {
        // Reported on their own above.
        for k in ["warnings", "code_defaults", "findings"] {
            m.remove(k);
        }
        name_the_ends(m);
    }
    let (findings, _) = crate::check::check_all(&spec);
    r.findings = findings.iter().map(finding_line).collect();

    let asked = Seconds(short_s.max(1e-3));
    spec.sim.duration_s = match short_s > DEFAULT_SHORT_S {
        true => asked,
        false => spec.sim.duration_s.min(asked),
    };
    spec.sim.warmup_s = spec.sim.warmup_s.min(spec.sim.duration_s / 2.0);
    spec.sim.trace_level = TraceLevel::Summary;
    let settle = spec
        .requirements
        .iter()
        .filter_map(|q| match q {
            crate::spec::RequirementSpec::SyncAccuracy { settle_time_s, .. } => {
                Some(*settle_time_s)
            }
            _ => None,
        })
        .fold(Seconds(0.0), Seconds::max);
    match NetSim::new(spec) {
        Ok(mut sim) => r.run = Some(digest(&sim.run(), settle.0)),
        Err(e) => r.error = Some(format!("the short run did not start: {e}")),
    }
    r
}

/// The lowered model says which node by its number, and a new node shifts the numbers: names
/// instead, so that the list of changes shows only what changed.
fn name_the_ends(model: &mut serde_json::Map<String, Value>) {
    let nodes = model["nodes"].clone();
    let streams = model["streams"].clone();
    let name = |list: &Value, i: &Value| Some(list.get(i.as_u64()? as usize)?["name"].clone());
    let port = |end: &Value| {
        let node = nodes.get(end[0].as_u64()? as usize)?;
        let port = &node["ports"].get(end[1].as_u64()? as usize)?["name"];
        Some(format!("{}.{}", node["name"].as_str()?, port.as_str()?).into())
    };
    let mut rename = |list: &str, keys: &[&str], new: &dyn Fn(&Value) -> Option<Value>| {
        for element in model[list].as_array_mut().into_iter().flatten() {
            for key in keys {
                let value = element.get_mut(*key);
                if let Some((value, new)) = value.and_then(|v| new(v).map(|n| (v, n))) {
                    *value = new;
                }
            }
        }
    };
    rename("links", &["a", "b"], &port);
    rename("streams", &["talker", "listener"], &|i| name(&nodes, i));
    rename("requirements", &["streams"], &|all| {
        all.as_array()?.iter().map(|i| name(&streams, i)).collect()
    });
    if let Some(new) = name(&nodes, &model["gptp"]["grandmaster"]) {
        model["gptp"]["grandmaster"] = new;
    }
}

fn finding_line(f: &crate::check::Finding) -> String {
    let level = match f.severity {
        _ if f.allowed.is_some() => "allowed",
        _ => f.severity.as_str(),
    };
    format!("{level} [{}] {}", f.check, f.message)
}

fn digest(s: &RunSummary, settle_s: f64) -> RunDigest {
    RunDigest {
        duration_s: s.duration_s,
        warmup_s: s.warmup_s,
        status: s.status,
        requirements: s
            .requirements
            .iter()
            .map(|v| RequirementDigest {
                id: v.id.clone(),
                status: v.status,
                measured: v.measured.clone(),
            })
            .collect(),
        streams: s
            .streams
            .iter()
            .map(|st| StreamFigures {
                name: st.name.clone(),
                released: st.frames_released,
                delivered: st.frames_delivered,
                lost: st.frames_lost,
                max_latency_s: st.latency_max_s,
            })
            .collect(),
        worst_clock_offset_s: (s.duration_s > settle_s).then(|| {
            s.clocks
                .iter()
                .filter(|c| c.gptp_member && !c.is_grandmaster)
                .map(|c| c.max_abs_offset_after_settle_s)
                .fold(0.0, f64::max)
        }),
        settle_s,
        run_warnings: s.warnings.clone(),
    }
}

/// Print `report(net, short)` as one JSON line after [`REPORT_PREFIX`]. The short run's
/// length comes from `RSYSDSL_NET_WATCH_SHORT_S` (default [`DEFAULT_SHORT_S`]).
pub fn emit(net: &Network) {
    let short = std::env::var("RSYSDSL_NET_WATCH_SHORT_S")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_SHORT_S);
    let r = report(net, short);
    println!(
        "{REPORT_PREFIX}{}",
        serde_json::to_string(&r).expect("report serializes")
    );
}

/// The report in a program's output: the last line that starts with [`REPORT_PREFIX`].
pub fn parse_output(stdout: &str) -> Result<WatchReport, String> {
    let line = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix(REPORT_PREFIX))
        .ok_or_else(|| format!("no line starting with `{}`", REPORT_PREFIX.trim_end()))?;
    serde_json::from_str(line).map_err(|e| format!("bad report: {e}"))
}

/// How a report reads on its own: one line per kind, then each finding, draft and failed
/// verdict.
pub fn summary(r: &WatchReport) -> Vec<String> {
    if let Some(e) = &r.error {
        return vec![format!("error: {e}")];
    }
    let count = |level: &str| r.findings.iter().filter(|f| f.starts_with(level)).count();
    let mut out = vec![format!(
        "{}: {} error(s), {} warning(s), {} note(s), {} draft(s)",
        r.system,
        count("error"),
        count("warning")
            + r.warnings.len()
            + r.run.as_ref().map_or(0, |run| run.run_warnings.len()),
        count("info"),
        r.drafts.len(),
    )];
    if let Some(run) = &r.run {
        let failed: Vec<&str> = run
            .requirements
            .iter()
            .filter(|v| !v.status.is_pass())
            .map(|v| v.id.as_str())
            .collect();
        let clocks = match run.worst_clock_offset_s {
            Some(o) => format!("worst clock offset {}", secs(o)),
            None => format!(
                "clock offsets not measured (the run ends before the {} s settle time; \
                 give a longer one: net-watch --short SECONDS)",
                run.settle_s
            ),
        };
        out.push(format!(
            "run {} s: {}; {clocks}",
            run.duration_s,
            match run.status {
                Verdict::Pass => "all requirements pass".to_string(),
                Verdict::NotApplicable => "no requirements to check".to_string(),
                _ => format!("not passed: {}", failed.join(", ")),
            },
        ));
    }
    out.extend(
        r.findings
            .iter()
            .filter(|f| !f.starts_with("allowed"))
            .cloned(),
    );
    let run_warnings = r.run.iter().flat_map(|run| &run.run_warnings);
    let warnings = r.warnings.iter().chain(run_warnings);
    out.extend(warnings.map(|w| format!("warning: {w}")));
    out.extend(r.drafts.iter().cloned());
    out
}

/// What changed from `old` to `new`, one line each: model values first (`~ path: a -> b`),
/// then added (`+`) and removed (`-`) warnings, drafts and findings, then verdicts and stream
/// figures. Empty when nothing changed. At most `max_model_lines` model values are listed.
pub fn diff(old: &WatchReport, new: &WatchReport, max_model_lines: usize) -> Vec<String> {
    let mut out = Vec::new();
    if old.error != new.error {
        match &new.error {
            Some(e) => out.push(format!("+ error: {e}")),
            None => out.push("- error (the model lowers again)".into()),
        }
    }
    let mut values = Vec::new();
    value_diff("", &old.model, &new.model, &mut values);
    let n = values.len();
    out.extend(values.into_iter().take(max_model_lines));
    if n > max_model_lines {
        out.push(format!("~ ... {} more model value(s)", n - max_model_lines));
    }
    for (what, a, b) in [
        ("warning", &old.warnings, &new.warnings),
        ("draft", &old.drafts, &new.drafts),
        ("finding", &old.findings, &new.findings),
    ] {
        set_diff(what, a, b, &mut out);
    }
    match (&old.run, &new.run) {
        (Some(a), Some(b)) => run_diff(a, b, &mut out),
        (None, Some(_)) => out.push("+ short run".into()),
        (Some(_), None) => out.push("- short run".into()),
        (None, None) => {}
    }
    out
}

fn set_diff(what: &str, old: &[String], new: &[String], out: &mut Vec<String>) {
    for w in new.iter().filter(|w| !old.contains(w)) {
        out.push(format!("+ {what}: {w}"));
    }
    for w in old.iter().filter(|w| !new.contains(w)) {
        out.push(format!("- {what}: {w}"));
    }
}

fn run_diff(a: &RunDigest, b: &RunDigest, out: &mut Vec<String>) {
    if a.status != b.status {
        out.push(format!(
            "~ run: {} -> {}",
            a.status.as_str(),
            b.status.as_str()
        ));
    }
    requirements_diff(&a.requirements, &b.requirements, out);
    for s in &b.streams {
        let Some(o) = a.streams.iter().find(|x| x.name == s.name) else {
            out.push(format!("+ stream {}", s.name));
            continue;
        };
        if o.lost != s.lost || o.delivered != s.delivered {
            out.push(format!(
                "~ stream {}: delivered {} -> {}, lost {} -> {}",
                s.name, o.delivered, s.delivered, o.lost, s.lost
            ));
        }
        if changed(o.max_latency_s, s.max_latency_s) {
            out.push(format!(
                "~ stream {}: max latency {} -> {}",
                s.name,
                opt_secs(o.max_latency_s),
                opt_secs(s.max_latency_s)
            ));
        }
    }
    for o in &a.streams {
        if !b.streams.iter().any(|s| s.name == o.name) {
            out.push(format!("- stream {}", o.name));
        }
    }
    if changed(a.worst_clock_offset_s, b.worst_clock_offset_s) {
        out.push(format!(
            "~ worst clock offset: {} -> {}",
            opt_secs(a.worst_clock_offset_s),
            opt_secs(b.worst_clock_offset_s)
        ));
    }
    set_diff("run warning", &a.run_warnings, &b.run_warnings, out);
}

fn requirements_diff(
    before: &[RequirementDigest],
    after: &[RequirementDigest],
    out: &mut Vec<String>,
) {
    for v in after {
        match before.iter().find(|x| x.id == v.id) {
            Some(o) if o.status != v.status => out.push(format!(
                "~ requirement {}: {} -> {} ({})",
                v.id,
                o.status.as_str(),
                v.status.as_str(),
                v.measured
            )),
            Some(o) if o.measured != v.measured => out.push(format!(
                "~ requirement {}: {} -> {}",
                v.id, o.measured, v.measured
            )),
            Some(_) => {}
            None => out.push(format!(
                "+ requirement {}: {} ({})",
                v.id,
                v.status.as_str(),
                v.measured
            )),
        }
    }
    for o in before {
        if !after.iter().any(|v| v.id == o.id) {
            out.push(format!("- requirement {}", o.id));
        }
    }
}

/// Different by more than 1 % (or one is missing).
fn changed(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x - y).abs() > 0.01 * x.abs().max(y.abs()),
        (x, y) => x.is_some() != y.is_some(),
    }
}

fn secs(s: f64) -> String {
    let a = s.abs();
    if a == 0.0 {
        "0 s".into()
    } else if a < 1e-6 {
        format!("{:.1} ns", s * 1e9)
    } else if a < 1e-3 {
        format!("{:.2} us", s * 1e6)
    } else if a < 1.0 {
        format!("{:.3} ms", s * 1e3)
    } else {
        format!("{s:.3} s")
    }
}

fn opt_secs(s: Option<f64>) -> String {
    s.map_or("-".into(), secs)
}

/// The name of an element in a list: its `name`, or the `id` of a requirement.
fn key(v: &Value) -> Option<&str> {
    v.get("name").or_else(|| v.get("id"))?.as_str()
}

/// Changed leaves of two JSON values, as `~ path: old -> new`. Arrays of objects with a `name`
/// or `id` are matched by it, so adding a node does not shift every node after it.
fn value_diff(path: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, va) in x {
                let p = join(path, k);
                match y.get(k) {
                    Some(vb) => value_diff(&p, va, vb, out),
                    None => out.push(format!("- {p}")),
                }
            }
            for k in y.keys().filter(|k| !x.contains_key(*k)) {
                out.push(format!("+ {}: {}", join(path, k), short(&y[k])));
            }
        }
        (Value::Array(x), Value::Array(y)) if named(x) && named(y) => {
            for va in x {
                let p = format!("{path}[{}]", key(va).unwrap_or_default());
                match y.iter().find(|vb| key(vb) == key(va)) {
                    Some(vb) => value_diff(&p, va, vb, out),
                    None => out.push(format!("- {p}")),
                }
            }
            for vb in y {
                if !x.iter().any(|va| key(va) == key(vb)) {
                    out.push(format!("+ {path}[{}]", key(vb).unwrap_or_default()));
                }
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() && !x.is_empty() => {
            if x.iter().all(|v| !v.is_object() && !v.is_array()) {
                if x != y {
                    out.push(format!("~ {path}: {} -> {}", short(a), short(b)));
                }
            } else {
                for (i, (va, vb)) in x.iter().zip(y).enumerate() {
                    value_diff(&format!("{path}[{i}]"), va, vb, out);
                }
            }
        }
        _ if a != b => out.push(format!("~ {path}: {} -> {}", short(a), short(b))),
        _ => {}
    }
}

fn named(v: &[Value]) -> bool {
    !v.is_empty() && v.iter().all(|e| key(e).is_some())
}

fn join(path: &str, k: &str) -> String {
    if path.is_empty() {
        k.to_string()
    } else {
        format!("{path}.{k}")
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 80 {
        format!("{}...", s.chars().take(77).collect::<String>())
    } else {
        s
    }
}
