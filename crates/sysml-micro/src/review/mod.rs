//! Reads a set of requirements before there is a design: what each is about, whether it can be
//! tested, and which of them contradict or repeat each other.
//!
//! An item that a requirement names and nothing models is added as an abstract part that is `TBD`,
//! so that the checks of a whole model can run on the requirements alone.

mod amounts;
mod applies;
mod compare;
mod complete;
mod levels;
mod limits;
mod names;
mod observe;
mod reqs;
mod tests_of;
mod words;

use serde::Serialize;

use crate::check_types::SymIndex;
use crate::diag::MicroDiagnostic;
use crate::net_block::split_net;
use crate::parser::parse_script;
use crate::session::MicroSession;
use crate::source_map::SourceMap;
pub(crate) use reqs::is_usage_of;
use reqs::Requirements;

/// What was found in a set of requirements.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RequirementReview {
    /// The text could be read. If not, `findings` says why and the rest is empty.
    pub is_read: bool,
    /// In the order of the lines.
    pub findings: Vec<Finding>,
    pub requirements: Vec<ReviewedRequirement>,
    pub items: Vec<ReviewedItem>,
    /// The requirements with the items that they name: a model that `rsysdsl check` reads.
    pub model: String,
    /// The same as SysML v2, if the model has no errors.
    pub sysml: Option<String>,
}

/// One thing to look at, and the other requirements that have to do with it.
#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    #[serde(flatten)]
    pub diagnostic: MicroDiagnostic,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<Place>,
}

/// A requirement by its ID, and its line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Place {
    pub label: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewedRequirement {
    pub label: String,
    pub name: String,
    pub line: usize,
    pub text: String,
    pub items: Vec<String>,
    /// The requirements that it refines.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comes_from: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stakeholders: Vec<String>,
    /// The names of its tests.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub verified_by: Vec<String>,
    /// It says something that is true or false of a design.
    pub is_testable: bool,
    /// Its limits were compared with those of the others.
    pub is_compared: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewedItem {
    pub name: String,
    /// `false`: only named by requirements, and `TBD` in the model.
    pub is_modelled: bool,
    pub line: usize,
    pub values: Vec<ReviewedValue>,
    pub requirements: Vec<Place>,
}

/// A value of an item, and what all requirements together leave of it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ReviewedValue {
    pub name: String,
    pub unit: String,
    pub low: Option<Limit>,
    pub high: Option<Limit>,
    /// No value is left.
    pub is_empty: bool,
    /// Whether it can be seen from outside, if something says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_seen: Option<bool>,
}

/// `at` in the unit of the value, and the requirement that says it.
#[derive(Debug, Clone, Serialize)]
pub struct Limit {
    pub at: f64,
    pub by: String,
}

/// Reviews the requirements in `source`, a text in `.msysml`. Its network is not looked at.
pub fn review_requirements(source: &str) -> RequirementReview {
    let (source, net) = split_net(source);
    let source = source.as_str();
    let script = match parse_script(source) {
        Ok(script) => script,
        Err(diagnostics) => return unread(diagnostics),
    };
    let reqs = Requirements::of(&script);
    let mut found = names::check(&reqs);
    found.extend(words::check(&reqs));
    found.extend(amounts::check(&reqs));
    found.extend(compare::check(&reqs));
    found.extend(levels::check(&reqs));
    found.extend(tests_of::check(&reqs));
    let complete = complete::complete(source, &script, &reqs);
    let mut session = MicroSession::new();
    let report = session.apply_patch(&complete.for_check, false);
    let model = session.model();
    let idx = SymIndex::build(&model);
    if report.ok {
        found.extend(observe::check(&reqs, &idx));
    }
    let known: Vec<_> = report.diagnostics.into_iter().collect();
    let known = known.into_iter().filter(|d| complete.is_of_the_source(d));
    let mut findings = located(found, &script.source);
    findings.extend(known.map(|d| Finding {
        diagnostic: complete.in_the_source(d),
        with: Vec::new(),
    }));
    findings.sort_by_key(|f| f.diagnostic.line.unwrap_or(usize::MAX));
    sysml_ir::codes::assert_registered(findings.iter().map(|f| f.diagnostic.code.as_str()));
    RequirementReview {
        is_read: true,
        findings,
        requirements: reqs.reviewed(),
        items: compare::items(&reqs, &idx),
        model: complete.model + &net.map_or(String::new(), |net| format!("\n{}\n", net.trim())),
        sysml: report.ok.then(|| session.emit_sysml()),
    }
}

fn unread(diagnostics: Vec<MicroDiagnostic>) -> RequirementReview {
    let findings = diagnostics.into_iter().map(|diagnostic| Finding {
        diagnostic,
        with: Vec::new(),
    });
    RequirementReview {
        findings: findings.collect(),
        ..Default::default()
    }
}

fn located(mut findings: Vec<Finding>, source: &SourceMap) -> Vec<Finding> {
    findings
        .iter_mut()
        .for_each(|f| source.locate(&mut f.diagnostic));
    findings
}

/// A warning about what is declared at `path`.
fn warning_on(path: &str, code: &str, problem: String, fix: &str) -> Finding {
    Finding {
        diagnostic: MicroDiagnostic::warning(code, path, problem, fix),
        with: Vec::new(),
    }
}

/// A warning about requirement `at` of `reqs`.
fn warning(reqs: &Requirements, at: usize, code: &str, problem: String, fix: &str) -> Finding {
    warning_on(&reqs.all[at].path, code, problem, fix)
}
