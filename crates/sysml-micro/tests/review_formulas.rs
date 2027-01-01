//! What the review reads in the formulas of requirements: the limits that they leave, in whatever way
//! these are written, and whether a design meets them.

use sysml_micro::{review_requirements, Limit, MicroSession, RequirementReview, ReviewedValue};

/// The review of `text` in a package, without what it says of sources, IDs and questions.
fn review(text: &str) -> RequirementReview {
    let mut review = review_requirements(&format!("pkg P {{\n{text}\n}}"));
    assert!(review.is_read, "{text}: {:#?}", review.findings);
    let aside = ["req_without_source", "req_without_id", "req_seen_or_hidden"];
    let is_aside = |code: &str| aside.contains(&code);
    review.findings.retain(|f| !is_aside(&f.diagnostic.code));
    review
}

fn codes(text: &str) -> Vec<String> {
    let codes = review(text).findings.into_iter();
    codes.map(|f| f.diagnostic.code).collect()
}

fn value<'r>(review: &'r RequirementReview, name: &str) -> &'r ReviewedValue {
    let mut values = review.items.iter().flat_map(|i| &i.values);
    let found = values.find(|v| v.name == name);
    found.unwrap_or_else(|| panic!("no {name}: {:#?}", review.items))
}

/// One requirement on a battery, with what its `body` says.
fn battery(body: &str) -> RequirementReview {
    review(&format!("req A \"R-1\" on Battery {{ {body} }}"))
}

/// What `body` leaves of the `mass` of a battery, in kg, and whether all of it was read.
fn leaves(body: &str) -> (Option<f64>, Option<f64>, bool) {
    let review = battery(body);
    let mass = value(&review, "mass");
    let kg = if mass.unit == "g" { 1000.0 } else { 1.0 };
    let at = |l: &Option<Limit>| l.as_ref().map(|l| (l.at / kg * 1e9).round() / 1e9);
    let is_compared = review.requirements[0].is_compared;
    (at(&mass.low), at(&mass.high), is_compared)
}

const AT_MOST_5: (Option<f64>, Option<f64>, bool) = (None, Some(5.0), true);
const NOT_READ: (Option<f64>, Option<f64>, bool) = (None, None, false);

#[test]
fn a_limit_is_the_same_in_every_way_to_write_it() {
    for formula in [
        "mass <= 5.0 [kg]",
        "5.0 [kg] >= mass",
        "-mass >= -5.0 [kg]",
        "2.0 * mass <= 10.0 [kg]",
        "mass * 2.0 <= 10.0 [kg]",
        "mass / 2.0 <= 2.5 [kg]",
        "mass + 1.0 [kg] <= 6.0 [kg]",
        "mass - 1.0 [kg] <= 4.0 [kg]",
        "1.0 [kg] - mass >= -4.0 [kg]",
        "2.0 * (mass + 1.0 [kg]) <= 12.0 [kg]",
        "mass <= 2.0 * 2.5 [kg]",
        "mass <= (2.0 * 2500.0) [g]",
        "mass <= (10000.0 / 2.0) [g]",
        "mass <= (2500.0 [g] * 2.0) [g]",
        "mass <= (10000.0 [g] / 2.0) [g]",
        "mass <= (2.0 * 2500.0 [g]) [g]",
        "mass <= (10000.0 / 2.0 [1]) [g]",
        "mass <= (10000.0 * 0.5 [1]) [g]",
        "mass - mass + mass <= 5.0 [kg]",
        "not (mass > 5.0 [kg])",
        "not (not (mass <= 5.0 [kg]))",
    ] {
        assert_eq!(
            leaves(&format!("require {formula}")),
            AT_MOST_5,
            "{formula}"
        );
    }
}

#[test]
fn a_limit_in_an_attribute_of_the_requirement() {
    let limit = |attrs: &str| leaves(&format!("{attrs} require mass <= limit"));
    assert_eq!(limit("attr limit = 5.0 [kg];"), AT_MOST_5);
    assert_eq!(limit("attr limit = 5000.0 [g];"), AT_MOST_5);
    assert_eq!(limit("attr limit = 2.0 * 2500.0 [g];"), AT_MOST_5);
    assert_eq!(
        limit("attr share = 0.5 [1]; attr limit = 10000.0 * share [g];"),
        AT_MOST_5
    );
    assert_eq!(
        limit("attr half = 2.5 [kg]; attr limit = 2.0 * half [kg];"),
        AT_MOST_5
    );
    // It is read, but the limit is open.
    let open = (None, None, true);
    assert_eq!(limit("attr limit = TBD(\"ask\") [kg];"), open);
    // By mistake.
    assert_eq!(limit("attr limit = limit [kg];"), NOT_READ);
    let total = "attr total = mass + 0.0 [g]; require total <= 5000.0 [g]";
    assert_eq!(leaves(total), AT_MOST_5);
}

/// 10 in 2 ms are 5000 in a second, and that is not to be taken for kHz once more.
#[test]
fn a_rate_is_computed_once() {
    let review = battery("require rate <= (10.0 / 2.0 [ms]) [kHz]");
    let high = value(&review, "rate").high.as_ref().unwrap();
    let unit = &value(&review, "rate").unit;
    let hertz = if unit == "kHz" { 1000.0 } else { 1.0 };
    assert!((high.at * hertz - 5000.0).abs() < 1e-6, "{high:?} {unit}");
}

/// A value of the requirement that is 0, and that nothing binds to a design.
#[test]
fn a_requirement_that_measures_nothing() {
    let found = |body: &str| {
        let text = format!("req A \"R-1\" on Tank {{ {body} }}");
        let found = codes(&text).into_iter();
        found.filter(|c| c == "req_measures_nothing").count()
    };
    let load = "attr load = 0.0 [kg]; attr limit = 5.0 [kg]; require ";
    for formula in [
        "load <= limit",
        "limit >= load",
        "not (load > limit)",
        "load <= limit and isOn",
        "isOn or load <= limit",
    ] {
        assert_eq!(found(&format!("{load}{formula}")), 1, "{formula}");
    }
    assert_eq!(found(&format!("{load}mass <= load")), 0);
    let measured = "attr load = 0.0 [kg] @evidence; require load <= 5.0 [kg]";
    assert_eq!(found(measured), 0);
    assert_eq!(found("attr load = 3.0 [kg]; require load <= 5.0 [kg]"), 0);
}

#[test]
fn several_conditions_in_one_formula() {
    let both = (Some(1.0), Some(5.0), true);
    let leaves = |formula: &str| leaves(&format!("require {formula}"));
    assert_eq!(leaves("mass <= 5.0 [kg] and mass >= 1.0 [kg]"), both);
    assert_eq!(leaves("not (mass > 5.0 [kg] or mass < 1.0 [kg])"), both);
    // One of them is enough, so neither is a limit.
    assert_eq!(leaves("mass <= 5.0 [kg] or mass <= 1.0 [kg]"), NOT_READ);
    assert_eq!(
        leaves("not (mass > 5.0 [kg] and mass > 1.0 [kg])"),
        NOT_READ
    );
    // Half of it is read.
    let half = (None, Some(5.0), false);
    for formula in [
        "mass <= 5.0 [kg] and mass * mass <= 9.0",
        "mass * mass <= 9.0 and mass <= 5.0 [kg]",
        "not (mass > 5.0 [kg] or mass * mass > 9.0)",
        "not (mass * mass > 9.0 or mass > 5.0 [kg])",
        "mass * mass <= 9.0; require mass <= 5.0 [kg]",
        "mass <= 5.0 [kg]; require mass * mass <= 9.0",
    ] {
        assert_eq!(leaves(formula), half, "{formula}");
    }
}

#[test]
fn what_is_no_limit_of_one_value() {
    for formula in [
        "mass * mass <= 25.0",
        "mass <= 5.0 [kg] / 0.0",
        "5.0 [kg] / mass <= 1.0",
        "mass / cell <= 2.0",
        "mass != 5.0 [kg]",
        "sqrt(mass) <= 5.0",
    ] {
        assert_eq!(leaves(&format!("require {formula}")), NOT_READ, "{formula}");
    }
    let hot = battery("require temp <= 60.0 [°C]");
    assert!(!hot.requirements[0].is_compared);
    assert!(value(&hot, "temp").high.is_none());
}

/// The strictest one counts, and the first of two that are as strict.
#[test]
fn the_strictest_limit_of_several() {
    let of = |limits: [&str; 3]| {
        let lines = limits.iter().enumerate().map(|(i, limit)| {
            format!("req R{i} \"R-{i}\" on Battery {{ require mass {limit} [kg] }}\n")
        });
        let review = review(&lines.collect::<String>());
        let mass = value(&review, "mass");
        let shown = |l: &Option<Limit>| l.as_ref().map(|l| (l.at, l.by.clone()));
        (shown(&mass.low), shown(&mass.high), mass.is_empty)
    };
    let by = |at: f64, by: &str| Some((at, by.to_string()));
    let high = |limits, limit| assert_eq!(of(limits), (None, limit, false), "{limits:?}");
    high(["<= 5.0", "<= 4.0", "<= 6.0"], by(4.0, "R-1"));
    high(["<= 4.0", "<= 5.0", "<= 6.0"], by(4.0, "R-0"));
    high(["<= 5.0", "<= 5.0", "<= 5.0"], by(5.0, "R-0"));
    high(["<= 5.0", "< 5.0", "< 5.0"], by(5.0, "R-1"));
    high(["< 5.0", "<= 5.0", "<= 5.0"], by(5.0, "R-0"));
    high(["<= 5.0", "< 6.0", "<= 7.0"], by(5.0, "R-0"));
    let low = |limits, limit| assert_eq!(of(limits), (limit, None, false), "{limits:?}");
    low([">= 1.0", ">= 2.0", ">= 0.5"], by(2.0, "R-1"));
    low([">= 2.0", ">= 1.0", ">= 0.5"], by(2.0, "R-0"));
    low([">= 2.0", "> 2.0", ">= 2.0"], by(2.0, "R-1"));
    // `< 5` and `>= 5` leave nothing, `<= 5` and `>= 5` leave 5.
    assert!(of(["<= 5.0", "< 5.0", ">= 5.0"]).2);
    assert!(!of(["<= 5.0", "<= 5.0", ">= 5.0"]).2);
}

/// A wish, a remark, and a limit that only sometimes applies are none that always hold.
#[test]
fn only_what_is_always_required_limits_a_value() {
    let high = |req: &str| value(&review(req), "mass").high.as_ref().map(|l| l.at);
    let limit = "require mass <= 5000.0 [g] }";
    assert_eq!(
        high(&format!("req A \"R-1\" on Battery {{ {limit}")),
        Some(5000.0)
    );
    for req in [
        format!("req A \"R-1\" on Battery @strength(goal) {{ {limit}"),
        format!("req A \"R-1\" on Battery @strength(info) {{ {limit}"),
        format!("req A \"R-1\" on Battery {{ assume isHot; {limit}"),
    ] {
        assert_eq!(high(&req), None, "{req}");
    }
}

fn two(a: &str, b: &str) -> Vec<String> {
    codes(&format!(
        "req A \"R-1\" on Tank {{ require {a} }}\nreq B \"R-2\" on Tank {{ require {b} }}"
    ))
}

#[test]
fn limits_at_zero_and_with_rounding() {
    let none: [&str; 0] = [];
    assert_eq!(two("flow <= 0.0 [W]", "flow >= 0.0 [W]"), none);
    assert_eq!(
        two("flow < 0.0 [W]", "flow >= 0.0 [W]"),
        ["req_contradiction"]
    );
    // `<= 0` allows more than `< 0`, and is no copy of it.
    for (a, b) in [
        ("flow < 0.0 [W]", "flow <= 0.0 [W]"),
        ("flow <= 0.0 [W]", "flow < 0.0 [W]"),
    ] {
        assert_eq!(two(a, b), ["req_covered"], "{a}, {b}");
    }
    // 100000000.4 + 200000000.3 is not 300000000.7 to the last digit.
    let sum = "(100000000.4 + 200000000.3) [W]";
    assert_eq!(
        two("flow <= 300000000.7 [W]", &format!("flow >= {sum}")),
        none
    );
    for side in ["<=", ">="] {
        let (a, b) = (
            format!("flow {side} 300000000.7 [W]"),
            format!("flow {side} {sum}"),
        );
        assert_eq!(two(&a, &b), ["req_copy"]);
        assert_eq!(two(&b, &a), ["req_copy"]);
    }
}

#[test]
fn truths_and_choices() {
    let none: [&str; 0] = [];
    let copy = ["req_copy"];
    let apart = ["req_contradiction"];
    assert_eq!(two("isOpen == false", "not isOpen"), copy);
    assert_eq!(two("isOpen != false", "isOpen"), copy);
    assert_eq!(two("isOpen == true", "isOpen"), copy);
    assert_eq!(two("isOpen != false", "not isOpen"), apart);
    assert_eq!(two("color == \"red\"", "color == \"blue\""), apart);
    assert_eq!(two("color == \"red\"", "\"red\" == color"), copy);
    assert_eq!(two("color != \"red\"", "color != \"blue\""), none);
    assert_eq!(two("color == \"red\"", "color != \"red\""), apart);
    assert_eq!(
        two("color == \"red\"", "color != \"blue\""),
        ["req_covered"]
    );
    let modes = |a: &str, b: &str| {
        let text = format!(
            "enum Mode {{ Off, On, Idle }}\nreq A \"R-1\" on Tank {{ require {a} }}\nreq B \"R-2\" on Tank {{ require {b} }}"
        );
        codes(&text)
    };
    assert_eq!(modes("mode == Mode::Off", "mode == Mode::On"), apart);
    assert_eq!(modes("mode == Mode::Off", "mode == Mode::Off"), copy);
    assert_eq!(modes("mode != Mode::Off", "mode != Mode::On"), none);
    assert_eq!(
        modes("mode == Mode::Off", "mode != Mode::On"),
        ["req_covered"]
    );
}

#[test]
fn one_requirement_that_excludes_itself_says_how() {
    let problem = |body: &str| {
        let review = battery(body);
        assert_eq!(review.findings.len(), 1, "{:#?}", review.findings);
        review.findings[0].diagnostic.problem.clone()
    };
    let one = problem("require mass >= 5.0 [kg] and mass <= 2.0 [kg]");
    assert_eq!(
        one,
        "nothing can fulfil `mass >= 5.0 [kg] and mass <= 2.0 [kg]`"
    );
    let two = problem("require mass >= 5.0 [kg]; require mass <= 2.0 [kg]");
    assert!(
        two.starts_with("`mass <= 2.0 [kg]` and `mass >= 5.0 [kg]` exclude each other"),
        "{two}"
    );
}

/// Limits of a battery and a motor, and of both together.
fn whole(battery: &str, motor: &str, both: &str) -> bool {
    let text = format!(
        "req A \"R-1\" on Battery {{ require mass {battery} [kg] }}
         req B \"R-2\" on Motor {{ require mass {motor} [kg] }}
         req C \"R-3\" {{ require Battery.mass + Motor.mass {both} [kg] }}"
    );
    let found = codes(&text);
    assert!(
        found.is_empty() || found == ["req_contradiction"],
        "{found:?}"
    );
    !found.is_empty()
}

#[test]
fn a_whole_that_its_parts_cannot_make() {
    assert!(whole("<= 2.0", "<= 2.0", "== 9.0"));
    assert!(!whole("<= 2.0", ">= 2.0", "== 9.0"));
    assert!(!whole(">= 0.0", ">= 0.0", "<= 0.0"));
    assert!(!whole(">= 2.0", ">= 3.0", "<= 5.0"));
    // Large numbers, with and without rounding.
    assert!(whole(">= 500000000.0", ">= 500000000.0", "<= 900000000.0"));
    assert!(!whole(">= 100000000.4", ">= 200000000.3", "<= 300000000.7"));
    // Small ones are as exact.
    assert!(whole(
        ">= 0.0000000002",
        ">= 0.0000000002",
        "<= 0.0000000003"
    ));
}

// ---- a design ----

/// Whether a battery of `mass` meets `limit`.
fn meets(mass: &str, limit: &str) -> bool {
    let text = format!(
        "part Battery {{ attr cell = 2000.0 [g]; attr mass = {mass}; }}
         req A \"R-1\" on Battery {{ require mass {limit} }}"
    );
    let found = codes(&text);
    let unmet = found.iter().any(|c| c == "req_not_met");
    !unmet
}

#[test]
fn a_design_meets_a_limit_or_not() {
    for (mass, limit, is_met) in [
        ("5.0 [kg]", "<= 5.0 [kg]", true),
        ("5.0 [kg]", "< 5.0 [kg]", false),
        ("4.0 [kg]", "< 5.0 [kg]", true),
        ("6.0 [kg]", "<= 5.0 [kg]", false),
        ("6.0 [kg]", ">= 5.0 [kg]", true),
        ("4.0 [kg]", ">= 5.0 [kg]", false),
        ("5.0 [kg]", "== 5.0 [kg]", true),
        ("6.0 [kg]", "== 5.0 [kg]", false),
        (
            "100000000.4 + 200000000.3 [kg]",
            "<= 300000000.7 [kg]",
            true,
        ),
        // It is computed.
        ("-6.0 [kg]", ">= 0.0 [kg]", false),
        ("-(-6.0) [kg]", "<= 5.0 [kg]", false),
        ("-(-6.0) [kg]", "<= 6.0 [kg]", true),
        ("cell + cell + cell [kg]", "<= 5.0 [kg]", false),
        ("cell + cell + cell [kg]", "<= 6.0 [kg]", true),
        ("4.0 * cell - cell [kg]", "<= 5.0 [kg]", false),
        ("4.0 * cell - cell [kg]", "<= 6.0 [kg]", true),
        ("cell / 0.5 [kg]", "<= 3.0 [kg]", false),
        ("cell / 0.5 [kg]", "<= 4.0 [kg]", true),
        ("(4000.0 [g] + cell) [kg]", "<= 5.0 [kg]", false),
        ("(4000.0 [g] + cell) [kg]", "<= 6.0 [kg]", true),
        // By mistake from itself: nobody knows it.
        ("mass [kg]", "<= 5.0 [kg]", true),
        ("sqrt(cell) [kg]", "<= 0.0 [kg]", true),
    ] {
        assert_eq!(meets(mass, limit), is_met, "{mass} {limit}");
    }
}

/// A design is not judged by a requirement of which nobody can say whether it applies.
#[test]
fn a_condition_that_cannot_be_told() {
    let met = |when: &str| {
        let text = format!(
            "part Battery {{ attr mass = 6.0 [kg]; attr isBig = true; attr isHot = true }}
             req A \"R-1\" on Battery {{ {when} require mass <= 5.0 [kg] }}"
        );
        !codes(&text).contains(&"req_not_met".to_string())
    };
    assert!(!met("") && !met("assume isBig;"));
    assert!(met("assume isBig or isHot;"));
    assert!(met("assume isBig; assume isBig or isHot;"));
}

#[test]
fn a_design_with_a_choice() {
    let met = |is: &str, wanted: &str| {
        let text = format!(
            "enum Mode {{ Off, On }}
             part Tank {{ attr mode : Mode = Mode::{is}; attr color : String = \"{is}\"; }}
             req A \"R-1\" on Tank {{ require {wanted} }}"
        );
        !codes(&text).contains(&"req_not_met".to_string())
    };
    assert!(met("On", "mode == Mode::On") && !met("Off", "mode == Mode::On"));
    assert!(!met("On", "mode != Mode::On") && met("Off", "mode != Mode::On"));
    assert!(met("On", "color == \"On\"") && !met("Off", "color == \"On\""));
}

/// `not` is only of what follows it, so this asks whether `not mass` is above 5 kg.
#[test]
fn a_not_without_brackets_is_told() {
    let review = battery("require not mass > 5.0 [kg]");
    assert_eq!(review.findings.len(), 1, "{:#?}", review.findings);
    let d = &review.findings[0].diagnostic;
    assert_eq!(d.code, "not_a_condition");
    assert!(d.fix.contains("put what `not` is of in brackets"), "{d:?}");
    let none: [&str; 0] = [];
    for fine in [
        "not (mass > 5.0 [kg])",
        "not isOpen",
        "not isOpen == true",
        "not isOpen == isHot",
        "isHot == not isOpen",
        "isHot == (mass > 5.0 [kg])",
        "isHot != (if isOpen then false else isBig)",
    ] {
        let text = format!("req A \"R-1\" on Battery {{ require {fine} }}");
        assert_eq!(codes(&text), none, "{fine}");
    }
    let wanted = "attr wanted : Boolean = true; require isHot == wanted";
    assert_eq!(
        codes(&format!("req A \"R-1\" on Battery {{ {wanted} }}")),
        none
    );
}

/// Also outside of the review; a value that the enumeration does not have is told.
#[test]
fn a_value_of_an_enumeration_is_known() {
    let found = |wanted: &str| -> Vec<String> {
        let text = format!(
            "pkg P {{ enum Mode {{ Off, On }}
             part Tank {{ attr mode : Mode = Mode::On; satisfy A id: \"R-1\"; }}
             req A \"R-1\" on Tank {{ require mode == {wanted} }} }}"
        );
        let report = MicroSession::new().apply_patch(&text, false);
        let codes = report.diagnostics.into_iter().map(|d| d.code);
        codes.filter(|c| c == "bad_constraint_field").collect()
    };
    let none: [&str; 0] = [];
    assert_eq!(found("Mode::On"), none);
    assert_eq!(found("P::Mode::On"), none);
    assert_eq!(found("Mode::Idle"), ["bad_constraint_field"]);
    assert_eq!(found("Made::On"), ["bad_constraint_field"]);
}
