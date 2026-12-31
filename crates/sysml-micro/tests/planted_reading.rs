//! What the reader makes of a text: bugs were planted in it, and no other test noticed them.

use sysml_micro::{MicroReport, MicroSession};

fn check(src: &str) -> MicroReport {
    MicroSession::new().apply_patch(src, false)
}

/// The SysML of a text without errors.
#[track_caller]
fn sysml(src: &str) -> String {
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, false);
    assert!(report.ok, "refused\n{src}\n{:#?}", report.diagnostics);
    session.emit_sysml()
}

fn with_require(require: &str) -> String {
    format!(
        "pkg P {{ req A \"R1\" {{ attr a : Boolean = true; attr b : Boolean = true; attr c : Boolean = true
           attr s : String = \"x\"
           require {require} }} }}"
    )
}

#[test]
fn signs_and_words_for_and_and_or() {
    let same = [
        ("a && b", "a and b"),
        ("a || b", "a or b"),
        ("(a || b) && (b || c)", "(a or b) and (b or c)"),
        ("a&&b||c", "a and b or c"),
    ];
    for (signs, words) in same {
        assert_eq!(
            sysml(&with_require(signs)),
            sysml(&with_require(words)),
            "{signs}"
        );
    }
    let quoted = sysml(&with_require("s != \"a && b || c\" && a"));
    assert!(quoted.contains("s != \"a && b || c\" and a"), "{quoted}");
}

#[test]
fn a_name_that_is_given_twice_is_marked_at_the_second() {
    let twice = [
        // `x` is used before it is declared again.
        "attr x = 1.0 [kg]\nattr y = x\nattr x = 2.0 [kg]",
        "part x : B\nattr y = 2.0 [kg]\nattr x = 2.0 [kg]",
    ];
    for body in twice {
        let report = check(&format!("pkg P {{ part B {{}} part A {{\n{body}\n}} }}"));
        let found = report
            .diagnostics
            .iter()
            .find(|d| d.code == "duplicate_member");
        assert_eq!(found.unwrap().line, Some(4), "{:#?}", report.diagnostics);
    }
}

#[test]
fn an_open_part_of_the_model_says_why_who_and_until_when() {
    let open = |tag: &str| {
        let report = check(&format!("pkg P {{ part A {tag} {{}} }}"));
        assert!(report.ok, "{tag}: {:#?}", report.diagnostics);
    };
    open("@tbd(\"a\")");
    open("@TBD(\"a\")");
    open("@tbd(reason: \"a\", owner: \"me\")");
    open("@tbd(\"a\", owner: \"me\", by: detailed)");
    for wrong in [
        "@tbd(\"a\" owner: \"me\")",
        "@tbd(\"a\"",
        "@tbd(who: \"me\")",
        "@tbd(by: 3)",
    ] {
        let src = format!("pkg P {{ part A {wrong} {{}} }}");
        assert_eq!(check(&src).diagnostics[0].code, "parse_error", "{wrong}");
    }
}

#[test]
fn a_formula_goes_on_in_the_next_line() {
    let one = sysml(&with_require("(a or b) and c"));
    for text in [
        "(a or b)\n and c",
        "(\n a or b\n) and\n c",
        "(a or b) and (\nc)",
    ] {
        let more = sysml(&with_require(text)).replace("and (c)", "and c");
        assert_eq!(more, one, "{text}");
    }
    let two = sysml(&with_require("a\n require (b or c)"));
    assert_eq!(two.matches("require constraint").count(), 2, "{two}");
}

#[test]
fn safety_levels_are_written_as_the_rust_models_have_them() {
    let text = sysml(
        r#"pkg P {
          pkg Goals { req Stop "SG-1" @safety_goal(asil: AsilD, safe_state: "off") {} }
          part A @fmea(mode: "open", effect: "late", s: 9, o: 3, d: 4, asil: "ASIL C") {}
          part B {}
          part S @independent(a, b) @asil_decompose(goal: Goals::Stop, left: a(AsilB), right: b(ASIL_B)) {
            part a : A
            part b : B
          }
        }"#,
    );
    let written = |line: &str| text.lines().any(|l| l.trim() == line);
    for line in [
        "asil = \"ASIL_D\";",
        "asil = \"ASIL_C\";",
        "goal = \"SG-1\";",
        "leftPart = \"A\";",
        "leftAsil = \"ASIL_B\";",
        "rightPart = \"B\";",
    ] {
        assert!(written(line), "`{line}` is not in\n{text}");
    }
}

#[test]
fn a_frozen_package_is_marked_among_others() {
    let mut session = MicroSession::new();
    session.freeze_package("Limits");
    let report = session.apply_patch("pkg A {}\n  pkg Limits { part L {} }", false);
    let d = &report.diagnostics[0];
    assert_eq!(d.code, "frozen_package");
    assert_eq!(
        (d.line, d.col_start, d.col_end),
        (Some(2), Some(3), Some(13))
    );
}
