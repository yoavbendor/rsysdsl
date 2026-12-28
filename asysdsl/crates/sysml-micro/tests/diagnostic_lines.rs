//! Each problem says in which line of the `.msysml` text it is.

use sysml_micro::{MicroDiagnostic, MicroSession};

fn problems(src: &str, audit: bool) -> Vec<MicroDiagnostic> {
    MicroSession::new().apply_patch(src, audit).diagnostics
}

/// The line of the first problem `code` in `src`, where the line to find ends with `// here`.
fn at_marked_line(src: &str, code: &str) {
    let marked = src.lines().position(|l| l.ends_with("// here"));
    let found = problems(src, false);
    let of_code = found.iter().find(|d| d.code == code);
    let of_code = of_code.unwrap_or_else(|| panic!("no `{code}` in {found:#?}"));
    assert_eq!(of_code.line, marked.map(|l| l + 1), "{of_code:#?}");
}

#[test]
fn a_problem_has_the_line_of_what_is_wrong() {
    at_marked_line(
        "pkg P {\n  part A {\n    attr x = 1.0 [W]\n    attr m = 5.0 // here\n  }\n}",
        "missing_unit",
    );
    at_marked_line(
        "pkg P {\n  part A {}\n  part B :> A {\n    attr :>> nope = 2.0 [m] // here\n  }\n}",
        "bad_redefines_field",
    );
    at_marked_line(
        "pkg P {\n  part A {}\n  part B {\n    attr m = 1.0 [kg]\n    part g : Ghost // here\n  }\n}",
        "unknown_type",
    );
    at_marked_line(
        "pkg P {\n  req R \"R1\" {\n    attr p = 1.0 [W]\n    attr t = 1.0 [s]\n    require p <= t // here\n  }\n}",
        "mixed_units_constraint",
    );
    at_marked_line(
        "pkg P {\n  calc f(p: W, t: s) -> W {\n    let q = p * 2.0\n    q + t // here\n  }\n}",
        "mixed_units_calc",
    );
}

#[test]
fn the_right_one_of_two_packages_is_named() {
    at_marked_line(
        "pkg P {\n  part A { attr m = 1.0 [kg] }\n}\npkg Q {\n  part A {\n    attr m = 1.0 // here\n  }\n}",
        "missing_unit",
    );
}

#[test]
fn a_syntax_error_has_its_line_too() {
    let found = problems("pkg P {\n  part A {\n    widget x\n  }\n}", false);
    assert_eq!(found[0].line, Some(3), "{found:#?}");
}

/// What the check against the SysML library finds is about the generated text. It is told in terms
/// of the text that the author wrote.
#[test]
fn a_late_error_points_at_the_source_and_not_at_the_generated_text() {
    let src = "pkg P {\n  import Nowhere::*\n  part A {\n    attr m = 1.0 [kg]\n  }\n}";
    let found = problems(src, true);
    let late = found.iter().find(|d| d.code == "audit").expect("an error");
    assert!(!late.element.contains("micro"), "{late:#?}");
    assert!(!late.problem.contains("micro.sysml"), "{late:#?}");
    assert_eq!(late.line, Some(2), "{late:#?}");
}
