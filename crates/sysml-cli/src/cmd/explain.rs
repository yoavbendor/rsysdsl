//! `rsysdsl explain <code>`: what a code of a finding means and how it is usually repaired.

use std::fmt::Write;
use std::process::ExitCode;

use serde::Serialize;
use sysml_ir::codes::{self, Code, GROUPS};

use crate::output::{show, Format, Outcome};
use crate::tool::Tool;

#[derive(clap::Args)]
pub(crate) struct ExplainArgs {
    /// The code, as a finding names it: `E001`, `missing_unit`. Without one, every code is listed.
    code: Option<String>,

    /// Output format (`json` or `markdown`).
    #[arg(long, value_enum, default_value = "json")]
    format: Format,
}

#[derive(Serialize)]
struct Entry {
    code: &'static str,
    group: &'static str,
    meaning: &'static str,
    fix: &'static str,
}

#[derive(Serialize)]
struct Explanation {
    codes: Vec<Entry>,
}

pub(crate) fn cmd_explain(a: ExplainArgs, tool: &Tool) -> Outcome {
    let wanted = match &a.code {
        Some(id) => Some(codes::find(id).ok_or_else(|| unknown(id))?.id),
        None => None,
    };
    let of_group = |g: &'static codes::Group| {
        let shown = g.codes.iter();
        let shown = shown.filter(|c| wanted.is_none_or(|id| id == c.id));
        shown.map(|c| entry(g.name, c))
    };
    let report = Explanation {
        codes: GROUPS.iter().flat_map(of_group).collect(),
    };
    show(&report, a.format, markdown, None, tool.pretty)?;
    Ok(ExitCode::SUCCESS)
}

fn entry(group: &'static str, c: &Code) -> Entry {
    Entry {
        code: c.id,
        group,
        meaning: c.meaning,
        fix: c.fix,
    }
}

fn markdown(report: &Explanation) -> String {
    let mut out = String::new();
    let mut group = "";
    for e in &report.codes {
        if report.codes.len() > 1 && e.group != group {
            group = e.group;
            let _ = writeln!(out, "## {group}\n");
        }
        let _ = writeln!(out, "`{}`: {}\nfix: {}\n", e.code, e.meaning, e.fix);
    }
    out
}

/// The refusal of a code that there is not, with the ones that may be meant.
fn unknown(id: &str) -> String {
    let near = near(id);
    let hint = match near.is_empty() {
        true => "`rsysdsl explain` lists them all".into(),
        false => format!("did you mean `{}`?", near.join("`, `")),
    };
    format!("there is no code `{id}`; {hint}")
}

/// Codes that differ from `id` only in case and signs, or that contain it.
fn near(id: &str) -> Vec<&'static str> {
    let plain = |s: &str| -> String {
        let letters = s.chars().filter(char::is_ascii_alphanumeric);
        letters.map(|c| c.to_ascii_lowercase()).collect()
    };
    let asked = plain(id);
    let is_near = |c: &&Code| asked.len() > 2 && plain(c.id).contains(&asked);
    codes::all().filter(is_near).map(|c| c.id).take(5).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_that_there_is_not_is_answered_with_the_near_ones() {
        assert!(unknown("Missing-Unit").contains("did you mean `missing_unit`"));
        assert!(unknown("zz").contains("lists them all"));
    }
}
