//! What the review says of requirements that contradict, repeat or measure nothing.

use sysml_micro::{Finding, RequirementReview};

/// Without the question about what can be seen: that has its own tests, in `observability.rs`.
fn review_requirements(text: &str) -> RequirementReview {
    let mut review = sysml_micro::review_requirements(text);
    let is_question = |f: &Finding| f.diagnostic.code == "req_seen_or_hidden";
    review.findings.retain(|f| !is_question(f));
    review
}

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
fn the_design_can_be_beyond_a_limit() {
    let battery =
        "part Battery { attr n = 3.0 [1]; attr cell = 2000.0 [g]; attr mass = n * cell [kg] }";
    let review = finds(&[battery, MASS], &[("req_not_met", 3)]);
    let problem = &review.findings[0].diagnostic.problem;
    assert!(problem.contains("`Battery.mass` is n * cell"), "{problem}");
    finds(&[&battery.replace("3.0", "2.0"), MASS], &[]);
    // A wish may be missed, and a value that is open is not judged.
    let wish = MASS.replace("on Battery", "on Battery @strength(goal)");
    finds(&[battery, &wish], &[]);
    let open = "part Battery { attr mass = TBD(\"weigh it\") [kg] }";
    assert!(!codes(&self::review(&[open, MASS]).findings).contains(&("req_not_met", 3)));
}

#[test]
fn the_design_can_have_the_wrong_truth() {
    let door = "part Door { attr isLocked: Boolean = false }";
    let req = r#"req A "R-1" on Door { require isLocked }"#;
    finds(&[door, req], &[("req_not_met", 3)]);
    finds(&[door, &req.replace("isLocked }", "not isLocked }")], &[]);
}

/// One in rain and one when it is dry do not contradict each other.
#[test]
fn requirements_under_conditions_that_exclude_each_other_agree() {
    let slow = r#"req Slow "R-1" on Drone { assume isRaining; require speed <= 1.0 [m/s] }"#;
    let fast =
        |when: &str| format!("req Fast \"R-2\" on Drone {{ {when} require speed >= 2.0 [m/s] }}");
    finds(&[slow, &fast("assume not isRaining;")], &[]);
    finds(
        &[slow, &fast("assume isRaining;")],
        &[("req_contradiction", 3)],
    );
    finds(
        &[slow, &fast("assume wind > 3.0 [m/s];")],
        &[("req_contradiction", 3)],
    );
    let review = finds(&[slow, &fast("")], &[("req_contradiction", 3)]);
    let problem = &review.findings[0].diagnostic.problem;
    assert!(
        problem.ends_with("can fulfil both when `isRaining`"),
        "{problem}"
    );
    let windy = |least: &str| format!("assume wind {least} [m/s];");
    let calm = slow.replace("isRaining", "wind <= 3.0 [m/s]");
    finds(&[&calm, &fast(&windy("> 3.0"))], &[]);
    finds(
        &[&calm, &fast(&windy(">= 3.0"))],
        &[("req_contradiction", 3)],
    );
}

#[test]
fn a_requirement_that_never_applies() {
    let req = r#"req A "R-1" on Drone { assume wind < 1.0 [m/s]; assume wind > 5.0 [m/s]; require speed <= 1.0 [m/s] }"#;
    finds(&[req], &[("req_never_applies", 2)]);
}

/// `Again` says less than `Mass` only if it applies no more often.
#[test]
fn a_copy_under_a_condition() {
    let when = |a: &str, b: &str| {
        let req = |name: &str, id: &str, when: &str| {
            format!("req {name} \"{id}\" on Battery {{ {when} require mass <= 5.0 [kg] }}")
        };
        [req("Mass", "R-1", a), req("Again", "R-2", b)]
    };
    let found = |a: &str, b: &str| {
        let [a, b] = when(a, b);
        let review = review(&[&a, &b]);
        let found = codes(&review.findings).into_iter();
        found.map(|(c, l)| (c.to_string(), l)).collect::<Vec<_>>()
    };
    let hot = "assume isHot;";
    assert_eq!(found(hot, hot), [("req_copy".to_string(), 3)]);
    assert_eq!(found("", hot), [("req_covered".to_string(), 3)]);
    assert_eq!(found(hot, ""), [("req_covered".to_string(), 2)]);
    assert_eq!(found(hot, "assume isWet;"), []);
}

#[test]
fn a_sum_that_is_too_small_only_under_a_condition() {
    let a = r#"req A "R-1" on Battery { assume isBig; require mass >= 5.0 [kg] }"#;
    let b = r#"req B "R-2" on Motor { require mass >= 5.0 [kg] }"#;
    let whole = |when: &str| {
        format!("req C \"R-3\" {{ {when} require Battery.mass + Motor.mass <= 9.0 [kg] }}")
    };
    finds(&[a, b, &whole("")], &[]);
    finds(
        &[a, b, &whole("assume Battery.isBig;")],
        &[("req_contradiction", 4)],
    );
}

/// The design is only judged where the requirement applies.
#[test]
fn a_condition_that_the_design_does_not_meet() {
    let battery = "part Battery { attr mass = 6.0 [kg]; attr isBig = true }";
    let req = |when: &str| {
        format!("req Mass \"R-1\" on Battery {{ assume {when}; require mass <= 5.0 [kg] }}")
    };
    finds(&[battery, &req("isBig")], &[("req_not_met", 3)]);
    finds(&[battery, &req("not isBig")], &[]);
}

/// The findings of a requirement of `limit` whose text is `text`.
fn told(text: &str, limit: &str) -> Vec<String> {
    let review = review_requirements(&format!(
        "pkg P {{\n  /// Source: letter, 3.4: \"{text}\"\n  req A \"R-1\" on Drone {{ {limit} }}\n}}"
    ));
    assert!(review.is_read, "{:#?}", review.findings);
    let of = |f: Finding| match code(&f) {
        "req_text_differs" => f.diagnostic.problem,
        other => other.to_string(),
    };
    review.findings.into_iter().map(of).collect()
}

#[test]
fn a_text_with_another_number_than_the_limit() {
    let kg = |limit: &str| format!("require mass <= {limit} [kg]");
    assert_eq!(
        told("The drone weighs at most 42 kg.", &kg("45.0")),
        ["the text says 42 kg, and the requirement asks for `45.0 [kg]`"]
    );
    let s = |limit: &str| format!("require flight >= {limit} [s]");
    for hours in [
        "2 hours",
        "two hours",
        "2h",
        "120 min",
        "7,200 seconds",
        "(2 h)",
    ] {
        let text = format!("It flies {hours}.");
        assert_eq!(told(&text, &s("120.0")).len(), 1, "{hours}");
        assert_eq!(told(&text, &s("7200.0")), Vec::<String>::new(), "{hours}");
    }
    let limit = "attr limit = 45.0 [kg]; require mass <= limit";
    assert_eq!(told("At most 42 kg.", limit).len(), 1);
    assert_eq!(told("At most 45 kg.", limit), Vec::<String>::new());
    let speed = "require speed <= 1.5 [m/s]";
    for text in ["1.5 m/s", "1.5 metres per second", "5.4 km/h"] {
        assert_eq!(told(text, speed), Vec::<String>::new(), "{text}");
    }
    assert_eq!(told("Below 60 °C.", "require cell <= 65.0 [°C]").len(), 1);
    assert_eq!(
        told("Below 60°C.", "require cell <= 60.0 [°C]"),
        Vec::<String>::new()
    );
}

/// Not every number of a text is the limit.
#[test]
fn a_text_with_more_numbers_than_the_limit() {
    let limit = "require mass <= 42.0 [kg]";
    for text in [
        "At most 42 kg, down from 45 kg.",
        "It is light for 3 hours.",
        "Section 3.4.1 of 12 pages, 5 of them empty.",
        "It weighs 40-45 kg.",
    ] {
        assert_eq!(told(text, limit), Vec::<String>::new(), "{text}");
    }
    // It computes with the number.
    let hours = "require flight >= 2.0 * 3600.0 [s]";
    assert_eq!(told("It flies 2 hours.", hours), Vec::<String>::new());
}

#[test]
fn a_reason_with_one_number_is_that_of_the_limit() {
    let why = |why: &str| {
        let text = format!(
            "pkg P {{ req A \"R-1\" on Drone @rationale(\"{why}\") {{ require power <= 80.0 [W] }} }}"
        );
        codes(&review_requirements(&text).findings).len()
    };
    assert_eq!(why("the supply gives 90 W"), 1);
    assert_eq!(why("the supply gives 100 W, and 20 W are kept"), 0);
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
        let review = sysml_micro::review_requirements(text);
        assert!(
            review.is_read && review.findings.is_empty(),
            "{:#?}",
            review.findings
        );
    }
}

const WHOLE: &str = r#"req Whole "R-1" on Drone { require mass <= 5.0 [kg] }"#;

fn part_of_whole(name: &str, limit: &str) -> String {
    format!(r#"req {name}Mass "R-{name}" on {name} refines Whole {{ require mass <= {limit} }}"#)
}

/// A lower one may be stricter: that is no copy, and not covered.
#[test]
fn a_lower_requirement_is_as_strict_as_the_higher_one() {
    let low = |limit: &str| {
        format!(r#"req Low "R-2" on Drone refines Whole {{ require mass <= {limit} }}"#)
    };
    finds(&[WHOLE, &low("4.0 [kg]")], &[]);
    finds(&[WHOLE, &low("5.0 [kg]")], &[]);
    let review = finds(
        &[WHOLE, &low("5001.0 [g]")],
        &[("req_looser_than_parent", 3)],
    );
    assert_eq!(review.findings[0].with[0].label, "R-1");
    assert_eq!(review.requirements[1].comes_from, ["R-1"]);
    // Through one between them that says no number.
    let between = r#"req Between "R-3" on Drone refines Whole { }"#;
    let low = low("6.0 [kg]").replace("refines Whole", "refines Between");
    finds(&[WHOLE, between, &low], &[("req_looser_than_parent", 4)]);
}

#[test]
fn a_limit_on_the_other_side_is_not_looser() {
    let least = r#"req Least "R-2" on Drone refines Whole { require mass >= 1.0 [kg] }"#;
    finds(&[WHOLE, least], &[]);
    // It is about another time than the one above it.
    let whole = r#"req Whole "R-1" on Drone { assume isFlying; require mass <= 5.0 [kg] }"#;
    let on_ground = r#"req Ground "R-2" on Drone refines Whole { assume not isFlying; require mass <= 6.0 [kg] }"#;
    finds(&[whole, on_ground], &[]);
}

#[test]
fn the_parts_fit_into_the_whole() {
    let all = |battery: &str, frame: &str| {
        [
            WHOLE.to_string(),
            part_of_whole("Battery", battery),
            part_of_whole("Frame", frame),
        ]
    };
    let lines = all("2.0 [kg]", "3000.0 [g]");
    finds(&lines.each_ref().map(String::as_str), &[]);
    let lines = all("2.0 [kg]", "3.5 [kg]");
    let review = finds(
        &lines.each_ref().map(String::as_str),
        &[("req_parts_exceed_whole", 2)],
    );
    let finding = &review.findings[0];
    assert!(finding.diagnostic.problem.contains("10 % above"));
    assert_eq!(finding.with.len(), 2);
    // Temperatures of parts do not add up.
    let hot = all("2.0 [K]", "4.0 [K]").map(|l| l.replace("mass", "temp").replace("[kg]", "[K]"));
    finds(&hot.each_ref().map(String::as_str), &[]);
    // Neither do those that are of other requirements.
    let free = all("2.0 [kg]", "3.5 [kg]").map(|l| l.replace(" refines Whole", ""));
    finds(&free.each_ref().map(String::as_str), &[]);
}

/// A sentence of the customer that others say in numbers.
#[test]
fn a_requirement_is_testable_by_those_below_it() {
    let high = r#"req High "R-1" on Drone { }"#;
    finds(&[high], &[("req_not_testable", 2)]);
    let low = r#"req Low "R-2" on Drone refines High { require mass <= 5.0 [kg] }"#;
    finds(&[high, low], &[]);
    let vague = r#"req Low "R-2" on Drone refines High { }"#;
    finds(
        &[high, vague],
        &[("req_not_testable", 2), ("req_not_testable", 3)],
    );
}

#[test]
fn a_test_passes_only_if_the_requirement_is_met() {
    let test = |body: &str| format!("verify Weigh on Drone {{ verifies Whole; {body} }}");
    finds(&[WHOLE, &test("pass if mass <= 5.0 [kg];")], &[]);
    finds(&[WHOLE, &test("pass if mass <= 4900.0 [g];")], &[]);
    for easy in ["mass <= 5.5 [kg]", "mass >= 1.0 [kg]"] {
        let test = test(&format!("pass if {easy};"));
        finds(&[WHOLE, &test], &[("test_passes_too_easily", 3)]);
    }
    finds(&[WHOLE, &test("")], &[("test_without_verdict", 3)]);
    let other = r#"req Long "R-2" on Drone { require length <= 1.0 [m] }"#;
    finds(
        &[WHOLE, other, &test("pass if length <= 1.0 [m];")],
        &[("req_no_test", 3), ("test_measures_other", 4)],
    );
}

#[test]
fn a_requirement_that_only_some_have_a_test_or_a_stakeholder_for() {
    let wanted = WHOLE.replace("{ require", "{ stakeholder pilot : Pilot; require");
    let other = r#"req Long "R-2" on Drone { require length <= 1.0 [m] }"#;
    let review = finds(&[&wanted, other], &[("req_no_stakeholder", 3)]);
    assert_eq!(review.requirements[0].stakeholders, ["Pilot"]);
    // Nobody has designed the pilot yet.
    assert!(review.model.contains("abstract part Pilot @tbd("));
    let low = part_of_whole("Battery", "2.0 [kg]");
    finds(&[&wanted, &low], &[]);
    let test = "verify Weigh on Battery { verifies BatteryMass; pass if mass <= 2.0 [kg]; }";
    finds(&[&wanted, &low, test], &[]);
    finds(
        &[
            &wanted,
            &low,
            &test.replace("verifies BatteryMass", "verifies Whole"),
        ],
        &[("req_no_test", 3), ("test_measures_other", 4)],
    );
}

#[test]
fn whoever_decides_sees_the_priorities() {
    let of = |name: &str, more: &str, limit: &str| {
        format!(r#"req {name} "R-{name}" on Drone {{ {more} require mass {limit} [kg] }}"#)
    };
    let (a, b) = (
        of("A", "attr priority = 1;", "<= 5.0"),
        of("B", "attr priority = 3;", ">= 7.0"),
    );
    let review = finds(&[&a, &b], &[("req_contradiction", 3)]);
    let problem = &review.findings[0].diagnostic.problem;
    assert!(
        problem.ends_with("`priority` is 3 here and 1 there"),
        "{problem}"
    );
    let review = finds(&[&a, &of("B", "", ">= 7.0")], &[("req_contradiction", 3)]);
    assert!(!review.findings[0].diagnostic.problem.contains("priority"));
}

/// The wind is not a value of the drone.
#[test]
fn an_actor_has_values_of_its_own() {
    let windy = r#"req Windy "R-1" on Drone { actor env : Weather; assume env.windSpeed <= 12.0 [m/s]; require mass <= 5.0 [kg] }"#;
    let storm = r#"req Storm "R-2" on Drone { actor sky : Weather; assume sky.windSpeed > 12.0 [m/s]; require mass >= 6.0 [kg] }"#;
    let review = finds(&[windy, storm], &[]);
    let names: Vec<_> = review.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["Drone", "Weather"]);
    assert_eq!(review.items[1].values[0].unit, "m/s");
    let both = storm.replace("> 12.0", ">= 10.0");
    finds(&[windy, &both], &[("req_contradiction", 3)]);
}

/// `current <= limit`: whatever the two are, they have one unit, and the other requirements tell it.
#[test]
fn values_that_are_compared_have_one_unit() {
    let lines = [
        r#"req A "R-1" on Box { require c <= d }"#,
        r#"req B "R-2" on Box { require d <= e }"#,
        r#"req C "R-3" on Box { require e <= 9.0 [V] }"#,
    ];
    let review = finds(&lines, &[]);
    let units: Vec<_> = review.items[0].values.iter().map(|v| &v.unit).collect();
    assert_eq!(units, ["V", "V", "V"]);
    let other = r#"req D "R-4" on Box { require c >= 1.0 [A] }"#;
    let review = review_requirements(&format!(
        "pkg P {{ {} }}",
        lines
            .iter()
            .chain([&other])
            .copied()
            .collect::<Vec<_>>()
            .join("\n")
    ));
    let clash = |f: &&Finding| f.diagnostic.code == "req_other_quantity";
    assert_eq!(review.findings.iter().filter(clash).count(), 1);
}

/// The example of `docs/MSYSML.md` that shows people, levels and tests. It shows no sources, and
/// the requirement on the battery has no test.
#[test]
fn the_example_of_the_guide() {
    let guide = include_str!("../../../docs/MSYSML.md");
    let (_, after) = guide.split_once("```msysml\nconcern Safety").unwrap();
    let (example, _) = after.split_once("```").unwrap();
    let review = review_requirements(&format!("pkg P {{\nconcern Safety{example}}}"));
    let found: Vec<_> = review.findings.iter().map(code).collect();
    assert_eq!(
        found,
        ["req_without_source", "req_without_source", "req_no_test"],
        "{:#?}",
        review.findings
    );
    assert_eq!(review.requirements[1].comes_from, ["SYS-001"]);
    assert_eq!(review.requirements[0].stakeholders, ["Customer"]);
}

/// The review of `lines`, each with the text that it has.
fn as_written(lines: &[&str]) -> RequirementReview {
    review_requirements(&format!("pkg P {{\n{}\n}}", lines.join("\n")))
}

/// The fix of the finding `code` in `lines`.
fn fix(lines: &[&str], code: &str) -> String {
    let mut found = as_written(lines).findings.into_iter().map(|f| f.diagnostic);
    let found = found.find(|d| d.code == code);
    found.unwrap_or_else(|| panic!("{lines:?}")).fix
}

#[test]
fn the_advice_fits_the_word() {
    let told = |text: &str| {
        let line = format!("req A \"R-1\" on Motor @rationale(\"{text}\") {{ }}");
        fix(&[&line], "req_not_testable")
    };
    for word in ["fast", "quickly"] {
        let fix = told(&format!("It starts {word}"));
        assert!(fix.contains("`require Motor.time <= 2.0 [s]`"), "{fix}");
    }
    assert!(told("It is light").contains("`require Motor.mass <= 5.0 [kg]`"));
    assert!(told("It is nice").contains("`require Motor.value <= limit`"));
}

/// A requirement about no item whose text names one.
#[test]
fn the_item_that_a_text_speaks_of() {
    let told = |text: &str| {
        let line = format!("req A \"R-9\" @rationale(\"{text}\") {{ }}");
        fix(&[MASS, &line], "req_about_nothing")
    };
    for (text, item) in [
        ("when it rains, the battery is off", "Battery"),
        ("now the Pump stops", "Pump"),
        ("now the (Pump) stops", "Pump"),
        ("It is so. And the Pump stops", "Pump"),
    ] {
        let fix = told(text);
        assert!(fix.contains(&format!("on {item}`")), "{text}: {fix}");
    }
    for text in [
        "It works. Then it stops",
        "the USB is on",
        "the Io is on",
        "the pump stops",
    ] {
        let fix = told(text);
        assert!(fix.contains("on Item {"), "{text}: {fix}");
    }
}

#[test]
fn a_requirement_with_the_name_of_an_item() {
    let named = r#"req Motor "R-1" on Motor { require mass <= 5.0 [kg] }"#;
    let found = review(&[named]).findings;
    assert_eq!(code(&found[0]), "req_named_as_item");
    let other = r#"req Motor "R-1" on Wheel { require mass <= 5.0 [kg] }"#;
    finds(&[other], &[]);
}

#[test]
fn names_that_differ_a_little() {
    let is_one = |a: &str, b: &str| {
        let of = |name: &str, id: u8, value: &str| {
            format!("req R{id} \"R-{id}\" on {name} {{ require {value} <= 5.0 [kg] }}")
        };
        let found = review(&[&of(a, 1, "mass"), &of(b, 2, "load")]).findings;
        found.iter().any(|f| code(f) == "req_items_alike")
    };
    for other in [
        "Bettery", "Battrey", "Batery", "Batttery", "Batteri", "battery", "Bat_tery",
    ] {
        assert!(
            is_one("Battery", other) && is_one(other, "Battery"),
            "{other}"
        );
    }
    for (a, b) in [
        ("Pablor", "Pedlor"),
        ("Charger", "Chragex"),
        ("Battery", "Batte"),
        ("Motor", "Rotors"),
        ("SensorA", "Sensors"),
        ("SensorA", "SensorB"),
        ("Sensor1", "Sensor2"),
        ("Sens1or", "Sens2or"),
        ("Fan", "Van"),
    ] {
        assert!(!is_one(a, b) && !is_one(b, a), "{a} {b}");
    }
}

#[test]
fn amounts_in_a_text_and_in_a_limit() {
    let none: [String; 0] = [];
    for (text, limit) in [
        ("It gives 2.01 MW.", "require power <= 2010000.0 [W]"),
        ("It works from -20 °C on.", "require temp >= -20.0 [°C]"),
        ("It works from -20 °C on.", "require temp >= (-20.0) [°C]"),
        ("At most 3 metres per second.", "require speed <= 3.0 [m/s]"),
        (
            "At most 7.2 kilometres per hour.",
            "require speed <= 2.0 [m/s]",
        ),
    ] {
        assert_eq!(told(text, limit), none, "{text}");
    }
    for (text, limit) in [
        ("It gives 2.02 MW.", "require power <= 2010000.0 [W]"),
        ("It works from 20 °C on.", "require temp >= -20.0 [°C]"),
        ("It works from 20 °C on.", "require temp >= (-20.0) [°C]"),
        ("At most 5 metres per second.", "require speed <= 3.0 [m/s]"),
    ] {
        assert_eq!(told(text, limit).len(), 1, "{text}");
    }
}

/// Two that come from the same place are two; and a lower one can have the text of the higher one.
#[test]
fn the_same_source_is_no_copy() {
    let of = |id: u8, text: &str, more: &str| {
        format!("req R{id} \"R-{id}\" on Motor {more} @rationale(\"{text}\") {{ }}")
    };
    let copies = |text: &str, more: &str| {
        let found = as_written(&[&of(1, text, ""), &of(2, text, more)]).findings;
        found.iter().filter(|f| code(f) == "req_copy").count()
    };
    assert_eq!(copies("Source: contract, section 3, page 12", ""), 0);
    assert_eq!(copies("The motor stops at once", ""), 1);
    assert_eq!(copies("The motor stops at once", "refines R1"), 0);
    let text = "The motor stops at once";
    let computed = of(2, text, "").replace("{ }", "{ require time <= 2.0 [s] }");
    let found = as_written(&[&of(1, text, ""), &computed]).findings;
    assert!(found.iter().any(|f| code(f) == "req_copy"), "{found:#?}");
}

#[test]
fn requirements_that_come_from_each_other() {
    let a = r#"req A "R-1" on Drone refines B { require mass <= 5.0 [kg] }"#;
    let b = r#"req B "R-2" on Drone refines C { require mass <= 5.0 [kg] }"#;
    let c = r#"req C "R-3" on Drone refines B { require mass <= 5.0 [kg] }"#;
    let review = review(&[a, b, c]);
    assert!(review.findings.iter().all(|f| code(f) != "req_copy"));
}

/// What the strictest limit of each part adds up to.
#[test]
fn the_parts_of_a_whole() {
    let low = |id: usize, item: &str, value: &str, limit: f64| {
        format!(
            "req L{id} \"R-1{id}\" on {item} refines Whole {{ require {value} <= {limit:?} [kg] }}"
        )
    };
    let is_too_much = |parts: &[String]| {
        let mut lines = vec![WHOLE];
        lines.extend(parts.iter().map(String::as_str));
        let found = review(&lines).findings;
        let found = found.iter().find(|f| code(f) == "req_parts_exceed_whole");
        found.map(|f| {
            let (before, _) = f.diagnostic.problem.split_once(" % above").unwrap();
            before.to_string()
        })
    };
    let items = ["Battery", "Frame", "Propeller"];
    let three = items.map(|item| low(item.len(), item, "mass", 2.0));
    let problem = is_too_much(&three).unwrap();
    assert!(problem.ends_with(" are 20"), "{problem}");
    assert_eq!(is_too_much(&three[..2]), None);
    assert_eq!(is_too_much(&[low(1, "Battery", "mass", 9.0)]), None);
    let payload = [
        low(1, "Battery", "payload", 9.0),
        low(2, "Frame", "payload", 9.0),
    ];
    assert_eq!(is_too_much(&payload), None);
    let (loose, tight) = (
        low(1, "Battery", "mass", 4.0),
        low(2, "Battery", "mass", 2.0),
    );
    let frame = low(3, "Frame", "mass", 2.5);
    // Of two that are as strict, the first one is named.
    let same = low(4, "Battery", "mass", 4.0);
    let found = review(&[WHOLE, &loose, &same, &frame]).findings;
    let found = found.iter().find(|f| code(f) == "req_parts_exceed_whole");
    assert_eq!(found.unwrap().with[0].label, "R-11");
    assert_eq!(
        is_too_much(&[loose.clone(), tight.clone(), frame.clone()]),
        None
    );
    assert_eq!(is_too_much(&[tight, loose, frame]), None);
}

/// A wish, and what nobody can test, need no test.
#[test]
fn who_needs_a_test() {
    let test = "verify Weigh on Drone { verifies Whole; pass if mass <= 5.0 [kg]; }";
    let long = r#"req Long "R-2" on Drone { require length <= 1.0 [m] }"#;
    finds(&[WHOLE, long, test], &[("req_no_test", 3)]);
    let wish = long.replace(" {", " @strength(goal) {");
    finds(&[WHOLE, &wish, test], &[]);
    let vague = r#"req Long "R-2" on Drone { }"#;
    finds(&[WHOLE, vague, test], &[("req_not_testable", 3)]);
}
