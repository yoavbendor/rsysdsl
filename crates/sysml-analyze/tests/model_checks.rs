//! `sysml_checks!`: one planted mistake for each check, and what the modeler reads about it.
//! `a_good_model` uses the line itself, so its tests run here too.

use std::panic::{catch_unwind, AssertUnwindSafe};

use sysml_analyze::model_checks::{lint_problems, ModelChecks};
use sysml_analyze::{lint_model, LintReport};
use sysml_emit::checks::Allowed;
use sysml_ir::{Model, PackageMember, TbdKind, TbdMark};

const PUMP: &str = r#"
package Pumps {
    private import ScalarValues::*;
    requirement def <'REQ-1'> Quiet { doc /* The pump is quiet. */ }
    part def Pump {
        doc /* Moves water. */
        satisfy requirement quiet : Quiet;
    }
    part def Station {
        doc /* One pump. */
        part pump : Pump;
    }
}
"#;

fn lifted(text: &str) -> Model {
    let report = sysml_lift::lift_sysml_units(&[("pumps.sysml".into(), text.into())]);
    assert!(report.parse_errors.is_empty(), "{:?}", report.parse_errors);
    report.model
}

mod a_good_model {
    pub fn build_model() -> sysml_ir::Model {
        super::lifted(super::PUMP)
    }

    sysml_emit::sysml_checks!(build_model);
}

mod a_good_product_line {
    pub fn build_model() -> sysml_ir::Model {
        super::lifted(super::PUMP_LINE)
    }

    sysml_emit::sysml_checks!(mod line = build_model);
}

const PUMP_LINE: &str = include_str!("../../../tests/fixtures/product-line/pump_line.sysml");

/// `module` is one of its own for each test: the report file is named after it, and tests run at the
/// same time.
fn checks(module: &'static str, build: fn() -> Model) -> ModelChecks {
    ModelChecks {
        module,
        build,
        library: &[],
        allowed: &[],
    }
}

/// What a failed check says.
fn failure(check: impl FnOnce()) -> String {
    let error = catch_unwind(AssertUnwindSafe(check)).expect_err("the check finds the mistake");
    *error.downcast::<String>().unwrap()
}

/// Short, with advice, and with a file that has the rest.
fn assert_helps(message: &str, problem: &str) {
    assert!(message.contains(problem), "{message}");
    assert!(message.contains("   fix: "), "{message}");
    assert!(message.lines().count() < 30, "{message}");
    assert!(!message.contains("part def"), "no model text: {message}");
    let file = message.lines().last().unwrap();
    let file = file.strip_prefix("full report: ").expect(message);
    let report = std::fs::read_to_string(file).unwrap();
    assert!(report.contains(problem), "{report}");
    assert!(report.contains("--- SysML ---\npackage"), "{report}");
}

#[test]
fn a_requirement_that_no_part_meets_fails() {
    let model = || lifted(&PUMP.replace("satisfy requirement quiet : Quiet;", ""));
    let message = failure(|| checks("a_requirement_that_no_part_meets_fails", model).audit());
    assert_helps(&message, "[orphan-requirement] REQ-1");
    assert!(message.contains("#[sysml::satisfy(req = Quiet, id = \"REQ-1\")]"));
}

#[test]
fn a_name_that_does_not_exist_fails() {
    let model = || lifted(&PUMP.replace("part pump : Pump;", "part pump : Pumpe;"));
    assert_helps(
        &failure(|| checks("a_name_that_does_not_exist_fails", model).audit()),
        "`Pumpe`",
    );
}

/// A state machine with a state that nothing leads to.
fn with_an_unreachable_state() -> Model {
    let modes = "state def Modes {
        entry; then off;
        state off; state on; state lost;
        transition first off then on;
        transition first on then off;
    }
    part def Station {";
    lifted(&PUMP.replace("part def Station {", modes))
}

#[test]
fn a_lint_warning_fails() {
    let message = failure(|| checks("a_lint_warning_fails", with_an_unreachable_state).lint());
    assert_helps(&message, "[unreachable_state]");
}

#[test]
fn a_gap_without_a_reason_fails() {
    fn model() -> Model {
        let mut model = lifted(PUMP);
        for member in &mut model.packages[0].members {
            if let PackageMember::PartDef(part) = member {
                part.tbd = vec![TbdMark::new(TbdKind::Element, " ")];
            }
        }
        model
    }
    let message = failure(|| checks("a_gap_without_a_reason_fails", model).gaps());
    assert_helps(&message, "is open (TBD) without a reason");
}

#[test]
fn a_mistake_in_one_product_names_that_product() {
    let model = || {
        let right = "approvalSticker : ApprovalSticker;";
        lifted(&PUMP_LINE.replace(right, "approvalSticker : Sticker;"))
    };
    let message =
        failure(|| checks("a_mistake_in_one_product_names_that_product", model).products());
    assert_helps(&message, "product `ProductA`: ");
    assert!(!message.contains("ProductB"), "{message}");
}

#[test]
fn many_problems_are_cut_short_in_the_message_and_not_in_the_file() {
    fn model() -> Model {
        let many: String = (1..=40)
            .map(|i| format!("requirement def <'R-{i}'> Limit{i} {{ doc /* A limit. */ }}\n"))
            .collect();
        lifted(&PUMP.replace("part def Pump {", &format!("{many}part def Pump {{")))
    }
    let message = failure(|| {
        checks(
            "many_problems_are_cut_short_in_the_message_and_not_in_the_file",
            model,
        )
        .audit()
    });
    assert_helps(&message, "[orphan-requirement] R-1 ");
    assert!(message.contains("40 problem(s)"), "{message}");
    assert!(message.contains("... and 28 more"), "{message}");
    let file = message.lines().last().unwrap().split_once(": ").unwrap().1;
    assert!(std::fs::read_to_string(file).unwrap().contains("R-40"));
}

fn unreachable_report() -> (LintReport, String) {
    let report = lint_model("pumps", &with_an_unreachable_state());
    let finding = report
        .findings
        .iter()
        .find(|f| f.code == "unreachable_state");
    let element = finding.unwrap().element.clone();
    (report, element)
}

#[test]
fn an_allowed_warning_passes_and_only_that_one() {
    let (report, element) = unreachable_report();
    assert_eq!(lint_problems(&report, &[]).len(), 1);
    let allow = [Allowed::new("unreachable_state", &element, "a later stage")];
    assert_eq!(lint_problems(&report, &allow), []);

    let other = [Allowed::new("unreachable_state", "Other", "a later stage")];
    let problems = lint_problems(&report, &other);
    assert_eq!(problems.len(), 2, "the warning, and the unused allowance");
    assert!(problems[1].what.contains("which the model does not have"));
}

#[test]
fn an_error_cannot_be_allowed() {
    let (mut report, element) = unreachable_report();
    for f in &mut report.findings {
        f.severity = sysml_ir::Severity::Error;
    }
    let allow = [Allowed::new("unreachable_state", &element, "a later stage")];
    let problems = lint_problems(&report, &allow);
    assert!(problems.iter().any(|p| p.what.contains(&element)));
}

#[test]
#[should_panic(expected = "say the reason")]
fn an_allowance_needs_a_reason() {
    Allowed::new("W001", "Pump", "  ");
}
