//! What the review says of requirements that contradict, repeat or measure nothing.

use sysml_micro::{review_requirements, Finding, RequirementReview};

/// The review of `lines`, each in a line of its own from line 2 on. Each has a source.
fn review(lines: &[&str]) -> RequirementReview {
    let lines: Vec<_> = lines.iter().map(|l| sourced(l)).collect();
    let review = review_requirements(&format!("pkg P {{\n{}\n}}", lines.join("\n")));
    assert!(review.is_read, "{:?}", review.findings);
    review
}

fn sourced(line: &str) -> String {
    let at = line.find(['{', '@']).unwrap();
    match line.starts_with("req ") {
        true => format!("{}@rationale(\"letter\") {}", &line[..at], &line[at..]),
        false => line.to_string(),
    }
}

fn codes(findings: &[Finding]) -> Vec<(&str, usize)> {
    let place = |f: &Finding| f.diagnostic.line.unwrap_or(0);
    findings.iter().map(|f| (code(f), place(f))).collect()
}

fn code(f: &Finding) -> &'static str {
    // The codes are few; this keeps the lifetime simple in the table above.
    Box::leak(f.diagnostic.code.to_string().into_boxed_str())
}

#[track_caller]
fn finds(lines: &[&str], expected: &[(&str, usize)]) -> RequirementReview {
    let review = review(lines);
    assert_eq!(codes(&review.findings), expected, "{:#?}", review.findings);
    review
}

const MASS: &str = r#"req Mass "R-1" on Battery { require mass <= 5.0 [kg] }"#;

#[test]
fn good_requirements_have_no_finding() {
    let review = finds(
        &[
            MASS,
            r#"req Charge "R-2" on Battery { require runtime >= 8.0 [h] and hasAlarm }"#,
            r#"req Total "R-3" { require Battery.mass + Motor.mass <= 9.0 [kg] }"#,
        ],
        &[],
    );
    assert!(review
        .requirements
        .iter()
        .all(|r| r.is_testable && r.is_compared));
    let names: Vec<_> = review
        .items
        .iter()
        .map(|i| (i.name.as_str(), i.is_modelled))
        .collect();
    assert_eq!(names, [("Battery", false), ("Motor", false)]);
    assert!(
        review.model.contains("abstract part Battery @tbd("),
        "{}",
        review.model
    );
    assert!(review.sysml.unwrap().contains("abstract part def Battery"));
}

#[test]
fn two_limits_that_exclude_each_other() {
    let review = finds(
        &[
            MASS,
            r#"req Heavy "R-2" on Battery { require mass >= 6000.0 [g] }"#,
        ],
        &[("req_contradiction", 3)],
    );
    let f = &review.findings[0];
    assert_eq!((f.with[0].label.as_str(), f.with[0].line), ("R-1", 2));
    let mass = &review.items[0].values[0];
    let limits = [&mass.low, &mass.high].map(|l| l.as_ref().unwrap());
    assert!(mass.is_empty);
    assert_eq!(
        limits.map(|l| (l.at, l.by.as_str())),
        [(6.0, "R-2"), (5.0, "R-1")]
    );
}

#[test]
fn the_limit_itself_can_be_met_only_if_both_allow_it() {
    let least = r#"req Least "R-2" on Battery { require mass >= 5.0 [kg] }"#;
    finds(&[MASS, least], &[]);
    let above = r#"req Above "R-2" on Battery { require mass > 5.0 [kg] }"#;
    finds(&[MASS, above], &[("req_contradiction", 3)]);
    let exact = r#"req Exact "R-2" on Battery { require mass == 6.0 [kg] }"#;
    finds(&[MASS, exact], &[("req_contradiction", 3)]);
}

#[test]
fn a_whole_that_is_less_than_its_parts() {
    let least = [
        r#"req A "R-1" on Battery { require mass >= 5.0 [kg] }"#,
        r#"req B "R-2" on Motor { require mass >= 5.0 [kg] }"#,
    ];
    let whole =
        |limit: &str| format!("req C \"R-3\" {{ require Battery.mass + Motor.mass {limit} [kg] }}");
    finds(&[least[0], least[1], &whole("<= 10.0")], &[]);
    let review = finds(
        &[least[0], least[1], &whole("<= 9.0")],
        &[("req_contradiction", 4)],
    );
    assert_eq!(review.findings[0].with.len(), 2);
    finds(
        &[least[0], least[1], &whole("== 9.0")],
        &[("req_contradiction", 4)],
    );
    finds(&[least[0], least[1], &whole(">= 9.0")], &[]);
}

#[test]
fn truths_and_choices_contradict() {
    let locked = r#"req A "R-1" on Door { require isLocked }"#;
    finds(
        &[locked, r#"req B "R-2" on Door { require not isLocked }"#],
        &[("req_contradiction", 3)],
    );
    finds(
        &[
            locked,
            r#"req B "R-2" on Door { require isLocked == false }"#,
        ],
        &[("req_contradiction", 3)],
    );
    finds(
        &[locked, r#"req B "R-2" on Hatch { require not isLocked }"#],
        &[],
    );
}

#[test]
fn one_requirement_that_nothing_can_fulfil() {
    finds(
        &[r#"req A "R-1" on Tank { require level >= 5.0 [m] and level <= 2.0 [m] }"#],
        &[("req_impossible", 2)],
    );
}

#[test]
fn a_wish_that_cannot_be_reached_is_a_tradeoff() {
    finds(
        &[
            MASS,
            r#"req Heavy "R-2" on Battery @strength(goal) { require mass >= 6.0 [kg] }"#,
        ],
        &[("req_tradeoff", 3)],
    );
}

#[test]
fn the_same_limit_twice_is_a_copy_in_any_unit() {
    finds(
        &[
            MASS,
            r#"req Again "R-2" on Battery { require 5000.0 [g] >= mass }"#,
        ],
        &[("req_copy", 3)],
    );
    finds(
        &[
            MASS,
            r#"req Weaker "R-2" on Battery { require mass <= 7.0 [kg] }"#,
        ],
        &[("req_covered", 3)],
    );
    finds(
        &[
            MASS,
            r#"req Other "R-2" on Motor { require mass <= 5.0 [kg] }"#,
        ],
        &[],
    );
}

#[test]
fn the_same_sentence_about_the_same_item_is_a_copy() {
    let text = |name: &str, doc: &str| {
        format!("  /// Source: {name}: \"{doc}\"\n  req {name} \"{name}\" on Door @tbd(\"no limit yet\") {{}}\n")
    };
    let both = |a: &str, b: &str| {
        let text = format!("pkg P {{\n{}{}}}", text("R1", a), text("R2", b));
        codes(&review_requirements(&text).findings)
            .iter()
            .any(|(code, _)| *code == "req_copy")
    };
    assert!(both("The door closes in 3 s.", "the door closes in 3 s"));
    assert!(!both("The door closes in 3 s.", "The door closes in 4 s."));
}

#[test]
fn what_nobody_can_trace() {
    finds(
        &[r#"req A "R-1" { require 1.0 <= 2.0 }"#],
        &[("req_about_nothing", 2)],
    );
    finds(
        &["req A on Battery { require mass <= 5.0 [kg] }"],
        &[("req_without_id", 2)],
    );
    let bare =
        review_requirements("pkg P {\nreq A \"R-1\" on Battery { require mass <= 5.0 [kg] }\n}");
    assert_eq!(codes(&bare.findings), [("req_without_source", 2)]);
}

#[test]
fn what_nobody_can_test() {
    let vague = review_requirements(
        "pkg P {\n  /// Source: letter: \"The door closes quickly.\"\n  req A \"R-1\" on Door {}\n}",
    );
    assert_eq!(codes(&vague.findings), [("req_not_testable", 3)]);
    assert!(vague.findings[0].diagnostic.problem.contains("\"quickly\""));
    finds(
        &[r#"req A "R-1" on Door { attr actual = 0.0 [s]; require actual <= 3.0 [s] }"#],
        &[("req_measures_nothing", 2)],
    );
}

#[test]
fn one_value_in_units_that_do_not_fit() {
    finds(
        &[
            MASS,
            r#"req Power "R-2" on Battery { require mass <= 5.0 [W] }"#,
        ],
        &[("req_other_quantity", 3)],
    );
}

#[test]
fn an_item_in_two_spellings() {
    let runtime = |item: &str| format!("req B \"R-2\" on {item} {{ require runtime >= 8.0 [h] }}");
    finds(&[MASS, &runtime("Batery")], &[("req_items_alike", 3)]);
    finds(&[MASS, &runtime("battery")], &[("req_items_alike", 3)]);
    finds(&[MASS, &runtime("Battery2")], &[]);
    finds(&[MASS, &runtime("Motor")], &[]);
    let pump = r#"req Mass "R-1" on Pump1 { require mass <= 5.0 [kg] }"#;
    finds(&[pump, &runtime("Pump11")], &[]);
}

#[test]
fn a_modelled_item_has_the_value_or_not() {
    let battery = "part Battery { attr mass = 4.0 [kg]; }";
    let review = finds(&[battery, MASS], &[]);
    assert!(review.items[0].is_modelled);
    assert!(!review.model.contains("abstract part Battery"));
    finds(
        &[
            battery,
            r#"req B "R-2" on Battery { require weight <= 5.0 [kg] }"#,
        ],
        &[("req_value_not_modelled", 3)],
    );
}

#[test]
fn the_checks_of_every_model_run_too() {
    let same_id = r#"req B "R-1" on Motor { require mass <= 5.0 [kg] }"#;
    let review = review(&[MASS, same_id]);
    assert_eq!(codes(&review.findings), [("bad_duplicate_req_id", 3)]);
}

#[test]
fn a_finding_stands_where_the_source_has_it() {
    let heavy = r#"req Heavy "R-2" on Battery { require mass >= 6.0 [kg] }"#;
    let review = review(&[MASS, heavy]);
    let d = &review.findings[0].diagnostic;
    let line = sourced(heavy);
    let marked = &line[d.col_start.unwrap() - 1..d.col_end.unwrap() - 1];
    assert_eq!(marked, "mass >= 6.0 [kg]");
}

#[test]
fn a_text_that_cannot_be_read_says_where() {
    let review =
        review_requirements("pkg P {\n  req A \"R-1\" on Battery { require mass <= 5.0 [kg]\n}");
    assert!(!review.is_read, "{review:#?}");
    assert_eq!(review.findings[0].diagnostic.line, Some(3));
}

#[test]
fn a_network_in_the_text_stays_in_the_model() {
    let net = "net N {\n  ecu a\n}";
    let text = format!("{net}\npkg P {{\n{}\n}}", sourced(MASS));
    let review = review_requirements(&text);
    assert!(review.findings.is_empty(), "{:#?}", review.findings);
    assert_eq!(review.requirements[0].line, 5);
    assert!(review.model.contains(net), "{}", review.model);
}

/// The page shows both.
#[test]
fn the_examples_of_the_page() {
    let robot = include_str!("../../../examples/requirements_desk/warehouse_robot.msysml");
    let found = review_requirements(robot).findings;
    let expected = [
        "req_contradiction",
        "req_copy",
        "req_contradiction",
        "req_not_testable",
        "req_about_nothing",
        "req_not_testable",
        "req_items_alike",
        "req_covered",
    ];
    assert_eq!(found.iter().map(code).collect::<Vec<_>>(), expected);
    let corrected =
        include_str!("../../../examples/requirements_desk/warehouse_robot_corrected.msysml");
    let first = include_str!("../../../examples/requirements_desk/first_requirement.msysml");
    for text in [corrected, first] {
        let review = review_requirements(text);
        assert!(
            review.is_read && review.findings.is_empty(),
            "{:#?}",
            review.findings
        );
    }
}
