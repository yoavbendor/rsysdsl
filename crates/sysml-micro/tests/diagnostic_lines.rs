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

/// A value that is set again is marked there and not where it is read, and a comment is never marked.
#[test]
fn what_is_wrong_is_marked_and_nothing_before_it() {
    at_marked_line(
        "pkg P {\n  part A { attr m = 1.0 [kg] }\n  part B :> A {\n    attr n = m [kg]\n    attr :>> m = 2.0 [foo] // here\n  }\n}",
        "bad_unit_symbol",
    );
    at_marked_line(
        "pkg P {\n  req R \"R1\" {\n    attr p = 1.0 [W]\n    /// Not more.\n    require q <= p // here\n  }\n}",
        "bad_constraint_field",
    );
    at_marked_line(
        "pkg P {\n  part A { attr y = 1.0 [W] }\n  action Go(a: &mut A) {\n    /// Of zz.\n    a.zz = 1.0 // here\n  }\n}",
        "unknown_action_field",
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
    let src = "pkg P {\n  part A {}\n  part B {\n    part A : A\n    part A2 : A\n  }\n}";
    let found = problems(src, true);
    let late = found.iter().find(|d| d.code == "audit").expect("an error");
    assert!(!late.element.contains("micro"), "{late:#?}");
    assert!(!late.problem.contains("micro.sysml"), "{late:#?}");
    assert_eq!(late.line, Some(3), "{late:#?}");
}

#[test]
fn behavior_errors_report_exact_lines_and_fixes() {
    let cases = [
        (
            "pkg P {\n  part Boiler {\n    attr temp = 300.0 [K]\n    attr power = 100.0 [W]\n    attr cap = 10.0 [J/K]\n  }\n  calc r1(power: W, cap: J/K) -> K/s (rate_of: Boiler::temp) {\n    power / cap\n  }\n  calc r2(power: W, cap: J/K) -> K/s (rate_of: Boiler::temp) { // here\n    power / cap\n  }\n}",
            "duplicate_rate",
        ),
        (
            "pkg P {\n  part Boiler {\n    attr temp = 300.0 [K]\n  }\n  calc r1(temp: K) -> K/s (rate_of: Boiler::missing) { // here\n    temp / 1.0 [s]\n  }\n}",
            "unknown_rate_field",
        ),
        (
            "pkg P {\n  part Boiler {\n    attr temp = 300.0 [K]\n  }\n  calc r1(temp: K) -> m/s (rate_of: Boiler::temp) { // here\n    1.0 [m/s]\n  }\n}",
            "bad_rate_unit",
        ),
        (
            "pkg P {\n  item Go {}\n  part Lamp { exhibit Mode }\n  state Mode on Lamp {\n    initial Off\n    mode Off\n    mode On entry: Ghost // here\n    on Go from Off -> On\n  }\n}",
            "unknown_action",
        ),
        (
            "pkg P {\n  part Lamp { exhibit Mode }\n  state Mode on Lamp {\n    initial Off\n    mode Off\n    mode On\n    after missingTime from Off -> On // here\n  }\n}",
            "unknown_after_duration",
        ),
        (
            "pkg P {\n  port Sig { out v: Real }\n  part A { port p: Sig }\n  part B { port p: Sig }\n  part Sys {\n    part a : A\n    part b : B\n    connect a.p -> b.p // here\n  }\n}",
            "bad_port_polarity",
        ),
        (
            "pkg P {\n  port P1 { out v: Real }\n  port P2 { in w: Real }\n  part A { port p: P1 }\n  part B { port p: P2 }\n  part Sys {\n    part a : A\n    part b : B\n    connect a.p -> b.p // here\n  }\n}",
            "bad_port_mismatch",
        ),
    ];
    for (src, code) in cases {
        at_marked_line(src, code);
        let found = problems(src, false);
        let d = found.iter().find(|d| d.code == code).unwrap();
        assert!(!d.fix.trim().is_empty(), "empty fix for {code}: {d:#?}");
        assert!(!d.element.contains("<micro>"), "{d:#?}");
        assert!(!d.problem.contains("micro.sysml"), "{d:#?}");
    }
}

#[test]
fn lint_and_freeze_diagnostics_report_exact_lines_and_fixes() {
    let lint_src = "pkg P {\n  item Go {}\n  part Lamp { exhibit Mode }\n  state Mode on Lamp {\n    initial Off\n    mode Off\n    mode On\n    mode Orphan // here\n    on Go from Off -> On\n  }\n}";
    let marked = lint_src
        .lines()
        .position(|l| l.ends_with("// here"))
        .unwrap()
        + 1;
    let found = problems(lint_src, false);
    let warn = found
        .iter()
        .find(|d| d.code == "lint")
        .unwrap_or_else(|| panic!("expected a lint warning in {found:#?}"));
    assert_eq!(
        warn.line,
        Some(marked),
        "expected exact line for lint warning: {warn:#?}"
    );
    assert!(!warn.fix.trim().is_empty(), "{warn:#?}");
    assert!(
        !warn.fix.contains("#[sysml::transition"),
        "lint fix leaked Rust macro syntax into .msysml: {warn:#?}"
    );
    assert!(!warn.element.contains("<micro>"), "{warn:#?}");
    assert!(!warn.problem.contains("micro.sysml"), "{warn:#?}");

    let mut session = MicroSession::new();
    let base = "pkg Safe {\n  part A { attr m = 1.0 [kg] }\n}\n";
    assert!(session.apply_patch(base, false).ok);
    session.freeze_package("Safe");
    let patch = "\n\npkg Safe {\n  part A { attr m = 2.0 [kg] }\n}\n";
    let rep = session.apply_patch(patch, false);
    assert!(!rep.ok);
    let frozen = rep
        .diagnostics
        .iter()
        .find(|d| d.code == "frozen_package")
        .unwrap_or_else(|| panic!("no frozen_package in {:#?}", rep.diagnostics));
    assert_eq!(frozen.line, Some(3), "{frozen:#?}");
    assert!(!frozen.fix.trim().is_empty(), "{frozen:#?}");
    assert!(!frozen.element.contains("<micro>"), "{frozen:#?}");
    assert!(!frozen.problem.contains("micro.sysml"), "{frozen:#?}");
}

#[test]
fn diagnostics_report_exact_column_spans() {
    let cases = [
        (
            "pkg P {\n  part A {\n    attr m = 5.0\n  }\n}",
            "missing_unit",
            "m",
        ),
        (
            "pkg P {\n  part A {}\n  part B {\n    part g : Ghost\n  }\n}",
            "unknown_type",
            "Ghost",
        ),
        (
            "pkg P {\n  req R \"R1\" {\n    attr p = 1.0 [W]\n    attr t = 1.0 [s]\n    require p <= t\n  }\n}",
            "mixed_units_constraint",
            "p <= t",
        ),
        (
            "pkg P {\n  port Sig { out v: Real }\n  part A { port p: Sig }\n  part B { port p: Sig }\n  part Sys {\n    part a : A\n    part b : B\n    connect a.p -> b.p\n  }\n}",
            "bad_port_polarity",
            "a.p -> b.p",
        ),
    ];
    for (src, code, expected_slice) in cases {
        let found = problems(src, false);
        let d = found
            .iter()
            .find(|d| d.code == code)
            .unwrap_or_else(|| panic!("no `{code}` in {found:#?}"));
        let line_text = src.lines().nth(d.line.unwrap() - 1).unwrap();
        let (cs, ce) = (d.col_start.unwrap(), d.col_end.unwrap());
        let actual: String = line_text.chars().skip(cs - 1).take(ce - cs).collect();
        assert_eq!(actual, expected_slice, "code={code} diag={d:#?}");
    }
}
