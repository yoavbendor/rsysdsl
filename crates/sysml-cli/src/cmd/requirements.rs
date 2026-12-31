//! `review --requirements`: requirements before there is a design, as the page
//! `examples/requirements_desk` shows them.

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sysml_ir::Severity;
use sysml_micro::{review_requirements, Limit, RequirementReview, ReviewedItem, ReviewedValue};

use crate::output::{exit, show, Format, Outcome};
use crate::source::is_msysml;

#[derive(Serialize)]
struct Report {
    ok: bool,
    file: String,
    #[serde(flatten)]
    review: RequirementReview,
}

pub(super) struct Options<'a> {
    /// A warning makes the review fail, not only an error. A question does not.
    pub is_strict: bool,
    pub ignored: &'a [String],
    pub format: Format,
    pub output: Option<&'a Path>,
    pub pretty: bool,
}

pub(super) fn review(files: &[PathBuf], options: &Options) -> Outcome {
    let [file] = files else {
        return Err("`review --requirements` reads one `.msysml` file".into());
    };
    if !is_msysml(file) {
        let name = file.display();
        return Err(format!("`{name}`: `review --requirements` reads `.msysml`"));
    }
    let name = file.display().to_string();
    let text = fs::read_to_string(file).map_err(|e| format!("failed to read `{name}`: {e}"))?;
    let mut review = review_requirements(&text);
    // An error stays, as in the review of a whole model.
    review.findings.retain(|f| {
        f.diagnostic.severity == Severity::Error || !options.ignored.contains(&f.diagnostic.code)
    });
    let fails = |s: Severity| match s {
        Severity::Error => true,
        Severity::Warning => options.is_strict,
        Severity::Info => false,
    };
    let ok = !review.findings.iter().any(|f| fails(f.diagnostic.severity));
    let report = Report {
        ok,
        file: name,
        review,
    };
    let (format, output) = (options.format, options.output);
    show(&report, format, markdown, output, options.pretty)?;
    Ok(exit(ok))
}

fn markdown(report: &Report) -> String {
    let review = &report.review;
    let mut out = format!("# Requirements of `{}`\n\n", report.file);
    if !review.is_read {
        out.push_str("The text cannot be read.\n\n");
    }
    let open = review.items.iter().filter(|i| !i.is_modelled).count();
    let (reqs, found) = (review.requirements.len(), review.findings.len());
    let _ = writeln!(
        out,
        "{reqs} requirement(s), {open} item(s) still to be designed, {found} finding(s)."
    );
    if found > 0 {
        out.push_str("\n## Findings\n\n");
    }
    for d in review.findings.iter().map(|f| &f.diagnostic) {
        let line = d.line.map(|n| format!("line {n}: ")).unwrap_or_default();
        let _ = writeln!(out, "- {line}[{}] {}\n  fix: {}", d.code, d.problem, d.fix);
    }
    if !review.items.is_empty() {
        out.push_str(
            "\n## Items\n\n| Item | Named by | What is left of its values |\n| --- | --- | --- |\n",
        );
    }
    review
        .items
        .iter()
        .for_each(|item| out.push_str(&row(item)));
    out
}

fn row(item: &ReviewedItem) -> String {
    let open = if item.is_modelled { "" } else { " (TBD)" };
    let by: Vec<_> = item.requirements.iter().map(|r| r.label.as_str()).collect();
    let values: Vec<_> = item.values.iter().map(range).collect();
    let (name, by, values) = (&item.name, by.join(", "), values.join("; "));
    format!("| `{name}`{open} | {by} | {values} |\n")
}

/// `35 <= mass <= 60 [kg]`
fn range(value: &ReviewedValue) -> String {
    let at = |limit: &Limit| (limit.at * 1e9).round() / 1e9;
    let low = value.low.as_ref().map(|l| format!("{} <= ", at(l)));
    let high = value.high.as_ref().map(|l| format!(" <= {}", at(l)));
    let unit = match value.unit.is_empty() {
        true => String::new(),
        false => format!(" [{}]", value.unit),
    };
    let nothing = if value.is_empty { ": nothing" } else { "" };
    let hidden = if value.is_seen == Some(false) {
        " (hidden inside)"
    } else {
        ""
    };
    let (low, high) = (low.unwrap_or_default(), high.unwrap_or_default());
    format!("`{low}{}{high}{unit}`{nothing}{hidden}", value.name)
}
