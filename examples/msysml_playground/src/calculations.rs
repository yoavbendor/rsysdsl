//! What the page calculates from a model without errors. What cannot be calculated is a warning with
//! its reason: an empty place on the page would look as if there were nothing to calculate.

use sysml_ir::{Model, Severity};
use sysml_micro::MicroDiagnostic;

use crate::margins::{evaluate_margins, RequirementMargin};
use crate::symbols::SymbolSpan;
use crate::trade::{evaluate_trade_study, TradeStudySummary};

#[derive(Default)]
pub struct Calculations {
    pub margins: Vec<RequirementMargin>,
    pub trade_study: Option<TradeStudySummary>,
    pub warnings: Vec<MicroDiagnostic>,
}

fn warning(code: &str, element: &str, problem: String, at: Option<&SymbolSpan>) -> MicroDiagnostic {
    MicroDiagnostic {
        code: code.into(),
        severity: Severity::Warning,
        element: element.into(),
        problem,
        fix: "give the values that it needs, or change what the message names".into(),
        line: at.map(|s| s.line),
        col_start: at.map(|s| s.col_start),
        col_end: at.map(|s| s.col_end),
    }
}

/// The margins of the requirements and the comparison of the variants.
pub fn calculate(model: &Model, symbols: &[SymbolSpan]) -> Calculations {
    let mut out = Calculations::default();
    match evaluate_margins(model) {
        Ok(margins) => out.margins = margins,
        Err(e) => out.warnings.push(warning(
            "margins",
            "requirements",
            format!("the margins cannot be calculated: {e}"),
            None,
        )),
    }
    match evaluate_trade_study(model) {
        Ok(study) => out.trade_study = study,
        Err(e) => out.warnings.push(warning(
            "trade_study",
            "variants",
            format!("the variants cannot be compared: {e}"),
            symbols.iter().find(|s| s.kind == "variation"),
        )),
    }
    for m in out.margins.iter().filter(|m| m.status == "unknown") {
        let at = symbols
            .iter()
            .find(|s| s.kind == "req" && s.name == m.req_name);
        let why = match m.reasons.join("; ") {
            none if none.is_empty() => "a value is missing".into(),
            reasons => reasons,
        };
        let problem = format!("{} on `{}` cannot be decided: {why}", m.id, m.satisfied_by);
        out.warnings
            .push(warning("margins", &m.req_name, problem, at));
    }
    out
}
