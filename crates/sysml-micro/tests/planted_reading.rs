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

/// `list` with a comma after the last entry says the same.
#[track_caller]
fn may_end_in_a_comma(src: &str, list: &str) {
    assert_eq!(src.matches(list).count(), 1, "{list}");
    let with_comma = src.replace(list, &format!("{list},"));
    assert_eq!(sysml(&with_comma), sysml(src), "{list}");
}

#[test]
fn a_list_may_end_in_a_comma() {
    let line = "pkg P {
      module Motor { attr power = 1.0 [kW] }
      module MotorHi (variant_of: Motor) :> Motor {}
      module Pump { attr power = 1.0 [kW] }
      module PumpHi (variant_of: Pump) :> Pump {}
      core Base { part motor : Motor; part pump : Pump }
      product Pro (core: Base, adapt: { motor = MotorHi, pump = PumpHi }) {}
    }";
    may_end_in_a_comma(line, "pump = PumpHi");
    may_end_in_a_comma(line, "adapt: { motor = MotorHi, pump = PumpHi }");
    let text = sysml(line);
    assert!(
        text.contains("MotorHi") && text.contains("PumpHi"),
        "{text}"
    );
    let safety = "pkg P {
      pkg Goals { req Stop \"SG-1\" @safety_goal(asil: AsilD, safe_state: \"off\") {} }
      part A @fmea(mode: \"open\", effect: \"late\", s: 9, o: 3, d: 4) {}
      part B {}
      part S @independent(a, b) @asil_decompose(goal: Goals::Stop, left: a(AsilB), right: b(AsilB)) {
        part a : A
        part b : B
      }
    }";
    may_end_in_a_comma(safety, "d: 4");
    may_end_in_a_comma(safety, "right: b(AsilB)");
}

#[test]
fn a_part_can_give_a_requirement_several_values_or_none() {
    let model = |given: &str| {
        format!(
            "pkg P {{ req R \"R1\" {{ attr a [kg]; attr b [kg]; require a <= b }}
               part X {{ attr m = 1.0 [kg]; attr n = 2.0 [kg]; satisfy R id: \"R1\" {given} }} }}"
        )
    };
    let two = model("(bind a = m, bind b = n)");
    let text = sysml(&two);
    assert!(
        text.contains("a = X::m") && text.contains("b = X::n"),
        "{text}"
    );
    may_end_in_a_comma(&two, "bind b = n");
    assert_eq!(sysml(&model("()")), sysml(&model("")));
}

#[test]
fn a_flow_can_have_values_and_no_name() {
    let text = sysml(
        "pkg P {
           item Water {}
           port Pipe { inout item w : Water }
           flowdef Stream { attr rate = 1.0 [kg/s]; attr share = 0.5 [1] }
           part A { port p : Pipe }
           part B { port p : Pipe }
           part S { part a : A; part b : B
             flow of Water from a.p.w to b.p.w
             flow from a.p.w to b.p.w }
         }",
    );
    for line in [
        "flow of Water from a.p.w to b.p.w;",
        "flow from a.p.w to b.p.w;",
        "attribute rate",
        "attribute share",
    ] {
        assert!(text.contains(line), "`{line}` is not in\n{text}");
    }
}

#[test]
fn a_tag_that_is_given_twice_is_refused() {
    for tag in [
        "@rationale(\"a\")",
        "@strength(goal)",
        "@safety_goal(asil: AsilD, safe_state: \"off\")",
        "@tbd(\"a\")",
    ] {
        let of = |tags: &str| check(&format!("pkg P {{ req A \"R1\" {tags} {{}} }}"));
        assert!(of(tag).ok, "{tag}: {:#?}", of(tag).diagnostics);
        let problem = &of(&format!("{tag} {tag}")).diagnostics[0].problem;
        assert!(problem.contains("is given twice"), "{tag}: {problem}");
    }
}

#[test]
fn a_block_without_its_end_says_so() {
    for open in ["pkg P { part A {}", "pkg P { enum Mode { on, off"] {
        let problem = &check(open).diagnostics[0].problem;
        assert!(problem.contains("expected `}`"), "{open}: {problem}");
    }
}

#[test]
fn an_import_of_a_package_or_of_all_in_it() {
    let text = |import: &str| {
        sysml(&format!(
            "pkg A {{ part X {{}} }} pkg B {{ {import} part Y :> X {{}} }}"
        ))
    };
    assert_eq!(text("import A"), text("import A::*;"));
    assert_eq!(text("import A::"), text("import A::*;"));
}

#[test]
fn a_value_of_a_part_in_the_subject_is_not_one_of_the_subject() {
    // `power` is in kilograms in `Car`, and in watts in its motor.
    let model = |limit: &str| {
        format!(
            "pkg P {{ part Motor {{ attr power = 1.0 [W] }}
               part Car {{ attr power = 1.0 [kg]; part motor : Motor; attr twice = motor.power + {limit} }} }}"
        )
    };
    assert!(check(&model("1.0 [W]")).ok);
    assert!(!check(&model("1.0 [kg]")).ok);
}

/// A formula ends where something else begins, also without a `;`.
#[test]
fn a_value_ends_before_what_follows() {
    let text = sysml(
        "pkg P { part A {
attr x = abs
(-2.0) [1]
attr y : Boolean = true
@evidence
attr z = 3.0 [1]
/// What w is.
attr w : String = \"a\"
/// What v is.
attr v : String = \"b\"
} }",
    );
    for doc in ["What w is.", "What v is."] {
        assert!(text.contains(doc), "no {doc}\n{text}");
    }
    assert!(text.contains("abs(- 2.0)"), "{text}");
    assert!(text.contains("y : Boolean default true {"), "{text}");
}

#[test]
fn a_bracket_or_an_arrow_too_many_is_named() {
    for (body, found) in [
        ("require a <= 3.0 [kg]);", "Sym(')')"),
        ("require a -> 3.0 [kg];", "Arrow"),
    ] {
        let report = check(&format!(
            "pkg P {{ req A \"R1\" {{ attr a = 1.0 [kg]; {body} }} }}"
        ));
        let problem = &report.diagnostics[0].problem;
        assert!(problem.contains(found), "{body}: {problem}");
    }
}

/// `step` begins a step only before a name.
#[test]
fn a_value_named_step() {
    let text = sysml(
        "pkg P { part A { attr step = 0.0 [1]; attr x = 0.0 [1]; }
action Go(a: A) {
step = step + 1.0
x = (2.0 + step)
step = abs(x
+ 1.0)
step Done
} }",
    );
    assert!(text.contains("Done"), "{text}");
    assert!(text.contains("abs(x + 1.0)"), "{text}");
}

#[test]
fn what_is_open_says_so_in_sysml() {
    for tag in ["@tbd", "@TBD"] {
        let text = sysml(&format!(
            "pkg P {{
port Plug {tag}(\"open plug\") {{}}
item Water {tag}(\"open water\") {{}}
interface Link {tag}(\"open link\") {{ end a : Plug end b : ~Plug }}
part A {tag}(\"open part\") {{ port p : Plug }}
part B {{ port p : ~Plug }}
part W {{ part a : A part b : B connect a.p -> b.p {tag}(\"open wire\") }}
state S on A {tag}(\"open state\") {{ initial off mode off }}
}}"
        ));
        for what in ["plug", "water", "link", "part", "wire", "state"] {
            let reason = format!("reason = \"open {what}\"");
            assert!(text.contains(&reason), "no {reason}\n{text}");
        }
    }
    let report = check("pkg P { part A @tbd() {} }");
    let found = report
        .diagnostics
        .iter()
        .any(|d| d.code == "bad_tbd_no_reason");
    assert!(found, "{:#?}", report.diagnostics);
}

#[test]
fn a_budget_with_and_without_a_comma() {
    let with = |tag: &str| check(&format!("pkg P {{ part A {{ attr a = 1.0 [W] {tag} }} }}"));
    assert!(with("@role(power, aggregate)").ok);
    let report = with("@role(power aggregate)");
    assert!(
        report.diagnostics[0].problem.contains("expected `)`"),
        "{report:#?}"
    );
}

#[test]
fn a_direction_before_a_value() {
    for direction in ["in", "out", "inout"] {
        let text = sysml(&format!(
            "pkg P {{ part A {{ {direction} attr a = 1.0 [W]; }} }}"
        ));
        assert!(text.contains(&format!("{direction} attribute a")), "{text}");
    }
}
