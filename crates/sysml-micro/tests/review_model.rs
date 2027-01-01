//! The model that the review writes: the requirements as they are, with the items that they name.

use sysml_micro::{review_requirements, Finding, MicroSession, RequirementReview};

fn review(text: &str) -> RequirementReview {
    let review = review_requirements(text);
    assert!(review.is_read, "{text}: {:#?}", review.findings);
    review
}

/// Whether the model of `text` is `model`, and has no errors of its own.
#[track_caller]
fn becomes(text: &str, model: &str) {
    let review = review(text);
    assert_eq!(review.model.trim_end(), model.trim_end(), "{text}");
    let report = MicroSession::new().apply_patch(&review.model, false);
    assert!(report.ok, "{:#?}", report.diagnostics);
    assert!(review.sysml.is_some());
}

/// The characters of `text` that a finding marks.
fn marked(text: &str, f: &Finding) -> String {
    let d = &f.diagnostic;
    let line = text.lines().nth(d.line.unwrap() - 1).unwrap();
    let (start, end) = (d.col_start.unwrap(), d.col_end.unwrap());
    line.chars().skip(start - 1).take(end - start).collect()
}

/// A value of another item becomes an attribute; one of the subject stays as it is.
#[test]
fn values_of_items_become_attributes() {
    becomes(
        r#"pkg P {
req Sum "R-1" { require Battery.mass + 2.0 * Motor.mass <= 9.0 [kg] and Motor.isOn }
req Two "R-2" on Battery {
  attr limit = 5.0 [kg];
  require battery.mass <= limit;
  require cell.temp <= 60.0 [K] and color == "red" and Battery.cell.temp >= 1.0 [K];
}
req Low "R-3" on Motor { attr mass = 1.0 [kg]; require mass <= 2.0 [kg] }
req Shown "R-4" on Lamp { exposes Lamp.light, heat; require Lamp.light <= 9.0 [W] and Battery.mass <= 7.0 [kg] }
}"#,
        r#"pkg P {
req Sum "R-1" {
    attr Battery_mass = 0.0 [kg];
    attr Motor_isOn : Boolean = false;
    attr Motor_mass = 0.0 [kg];
    require Battery_mass + 2.0 * Motor_mass <= 9.0 [kg] and Motor_isOn }
req Two "R-2" on Battery {
    attr cell_temp = 0.0 [K];
  attr limit = 5.0 [kg];
  require battery.mass <= limit;
  require cell_temp <= 60.0 [K] and color == "red" and cell_temp >= 1.0 [K];
}
req Low "R-3" on Motor { attr mass = 1.0 [kg]; require mass <= 2.0 [kg] }
req Shown "R-4" on Lamp {
    attr Battery_mass = 0.0 [kg];
    exposes Lamp.light, heat; require Lamp.light <= 9.0 [W] and Battery_mass <= 7.0 [kg] }

  abstract part Battery @tbd("named by R-1, R-2, R-4, not designed yet") {
    attr cell_temp = TBD("limited by R-2") [K];
    attr color : String = TBD("limited by R-2");
    attr mass = TBD("limited by R-1, R-2, R-4") [kg];
  }

  abstract part Motor @tbd("named by R-1, R-3, not designed yet") {
    attr isOn : Boolean = TBD("limited by R-1");
    attr mass = TBD("limited by R-1") [kg];
  }

  abstract part Lamp @tbd("named by R-4, not designed yet") {
    out attr heat = TBD("limited by R-4") [TBD("no requirement says its unit")];
    out attr light = TBD("limited by R-4") [W];
  }
}"#,
    );
}

/// What people are and what a design has are not written again.
#[test]
fn actors_choices_and_what_is_designed() {
    becomes(
        r#"pkg P {
enum Mode { Off, On }
part Drone { attr mass = 3.0 [kg] }
part Base { attr size = 4.0 [m] }
req Sum "R-1" on Drone { require mass <= 9.0 [kg] and drone.length >= 1.0 [m]; }
req Way "R-2" on Drone { stakeholder boss : Drone; actor env : Weather; actor home : Base; assume env.wind <= 3.0 [m/s]; require home.size >= 3.0 [m] and home.depth <= 2.0 [m] }
req More "R-3" on Ship { require mode == Mode::Off and plain == 3.0 and text == "" }
req Name "R-4" { require Ship.mode != Mode::On and Ship.text != "a" }
req Same "R-5" on Ship { attr plain = 1.0 [1]; require plain <= 2.0 and Ship.size == size }
}"#,
        r#"pkg P {
enum Mode { Off, On }
part Drone { attr mass = 3.0 [kg] }
part Base { attr size = 4.0 [m] }
req Sum "R-1" on Drone {
    attr length = 0.0 [m];
    require mass <= 9.0 [kg] and length >= 1.0 [m]; }
req Way "R-2" on Drone {
    attr Base_depth = 0.0 [m];
    stakeholder boss : Drone; actor env : Weather; actor home : Base; assume env.wind <= 3.0 [m/s]; require home.size >= 3.0 [m] and Base_depth <= 2.0 [m] }
req More "R-3" on Ship { require mode == Mode::Off and plain == 3.0 and text == "" }
req Name "R-4" {
    attr Ship_mode : Mode;
    attr Ship_text : String = "";
    require Ship_mode != Mode::On and Ship_text != "a" }
req Same "R-5" on Ship { attr plain = 1.0 [1]; require plain <= 2.0 and Ship.size == size }

  abstract part Weather @tbd("named by R-2, not designed yet") {
    attr wind = TBD("limited by R-2") [m/s];
  }

  abstract part Ship @tbd("named by R-3, R-4, R-5, not designed yet") {
    attr mode : Mode = TBD("limited by R-3, R-4");
    attr plain = TBD("limited by R-3") [1];
    attr size = TBD("limited by R-5") [1];
    attr text : String = TBD("limited by R-3, R-4");
  }
}"#,
    );
}

/// Each thing that is exposed keeps its name, and so does a value under the name that it is bound to.
#[test]
fn names_that_stay() {
    becomes(
        r#"pkg P {
req A "R-1" on Lamp { exposes light, Fan.speed; require light <= 9.0 [W] }
req B "R-2" on Lamp { exposes light, heat; require Lid.size <= 9.0 [m] }
}"#,
        r#"pkg P {
req A "R-1" on Lamp { exposes light, Fan.speed; require light <= 9.0 [W] }
req B "R-2" on Lamp {
    attr Lid_size = 0.0 [m];
    exposes light, heat; require Lid_size <= 9.0 [m] }

  abstract part Lamp @tbd("named by R-1, R-2, not designed yet") {
    out attr heat = TBD("limited by R-2") [TBD("no requirement says its unit")];
    out attr light = TBD("limited by R-1, R-2") [W];
  }

  abstract part Fan @tbd("named by R-1, not designed yet") {
    out attr speed = TBD("limited by R-1") [TBD("no requirement says its unit")];
  }

  abstract part Lid @tbd("named by R-2, not designed yet") {
    attr size = TBD("limited by R-2") [m];
  }
}"#,
    );
    let bound = review(
        "pkg P { part Box { attr own = 6.0 [kg]; attr more = 1.0 [kg]; satisfy A id: \"R-1\" (bind level = own) }
req A \"R-1\" { attr level = 0.0 [kg]; require Box.own <= 5.0 [kg] and Box.more <= 3.0 [kg] } }",
    );
    let line = "require level <= 5.0 [kg] and Box_more <= 3.0 [kg]";
    assert!(bound.model.contains(line), "{}", bound.model);
}

/// A kind of person that another package has.
#[test]
fn a_person_of_another_package() {
    let text = "pkg Q { part Pilot {} }
pkg P { req A \"R-1\" on Ship { stakeholder who : Q::Pilot; require size <= 3.0 [m] } }";
    let model = review(text).model;
    assert!(!model.contains("abstract part Q"), "{model}");
}

/// By mistake each is a kind of the other.
#[test]
fn kinds_of_each_other() {
    let text = "pkg P { part A :> B {} part B :> A {}
req R \"R-1\" on A { require x.y <= 3.0 [m] and z <= 3.0 [m] } }";
    let names: Vec<_> = review(text).items[0]
        .values
        .iter()
        .map(|v| v.name.clone())
        .collect();
    assert_eq!(names, ["x.y", "z"]);
}

/// What is said of it in the line of its package does not change whose it is.
#[test]
fn a_requirement_in_the_line_of_its_package() {
    becomes(
        r#"pkg P { req A "R-1" { require Box.size <= 3.0 [m] } }"#,
        r#"pkg P { req A "R-1" {
    attr Box_size = 0.0 [m];
    require Box_size <= 3.0 [m] } 
  abstract part Box @tbd("named by R-1, not designed yet") {
    attr size = TBD("limited by R-1") [m];
  }
}"#,
    );
}

/// Two in one line: each gets its own values.
#[test]
fn two_requirements_in_one_line() {
    let text = "pkg P { req A \"R-1\" { require Box.size <= 3.0 [m] } req B \"R-2\" { require Lid.mass <= 3.0 [kg] } }";
    let model = review(text).model;
    let (a, b) = model.split_once("req B").unwrap();
    assert!(a.contains("require Box_size <= 3.0 [m]"), "{model}");
    assert!(b.contains("require Lid_mass <= 3.0 [kg]"), "{model}");
}

/// Only the value with two units that do not fit gets a name of its own.
#[test]
fn a_value_beside_one_with_another_unit() {
    let text = "pkg P {
req A \"R-1\" on Box { require x <= 3.0 [kg] }
req B \"R-2\" on Box { require x <= 3.0 [V] and y <= 1.0 [m] }
}";
    let model = review(text).model;
    assert!(model.contains("attr x = 0.0 [V];"), "{model}");
    assert!(!model.contains("attr y = 0.0"), "{model}");
}

/// An item that requirements in several packages name is one item, and all of them find it.
#[test]
fn an_item_of_several_packages() {
    becomes(
        r#"pkg P {
pkg Q { req A "R-1" on Ship { require Ship.size <= 30.0 [m] } }
pkg R { req B "R-2" on Ship { require Ship.size >= 20.0 [m] } }
}"#,
        r#"pkg P {
pkg Q { req A "R-1" on Ship { require Ship.size <= 30.0 [m] } }
pkg R { req B "R-2" on Ship { require Ship.size >= 20.0 [m] } }

  abstract part Ship @tbd("named by R-1, R-2, not designed yet") {
    attr size = TBD("limited by R-1, R-2") [m];
  }
}"#,
    );
    // No package has both; `PQ` is not in `P`.
    becomes(
        r#"pkg P { req A "R-1" on Ship { require Ship.size <= 30.0 [m] } }
pkg PQ { req B "R-2" on Ship { require Ship.size >= 20.0 [m] } }"#,
        r#"pkg P { req A "R-1" on Ship { require Ship.size <= 30.0 [m] } 
  abstract part Ship @tbd("named by R-1, R-2, not designed yet") {
    attr size = TBD("limited by R-1, R-2") [m];
  }
}
pkg PQ {
  import P::*; req B "R-2" on Ship { require Ship.size >= 20.0 [m] } }"#,
    );
    let apart = r#"pkg P { req A "R-1" on Ship { require Ship.size <= 30.0 [m] } }
pkg PQ { req B "R-2" on Ship { require Ship.size >= 20.0 [m] } }"#;
    let codes = review(apart)
        .findings
        .into_iter()
        .map(|f| f.diagnostic.code);
    let codes: Vec<_> = codes.filter(|c| c != "req_without_source").collect();
    assert_eq!(codes, ["req_seen_or_hidden"]);
}

/// The names of a concern and of the people are items too; a requirement's own name is not.
#[test]
fn people_and_concerns() {
    let review = review(
        r#"pkg P {
concern Noise { stakeholder town : Town; }
req A "R-1" on Ship { stakeholder who : Captain; concern Noise; require size <= 30.0 [m] }
req B "R-2" on A { require speed <= 3.0 [m/s] }
}"#,
    );
    let named = |text: &str| review.model.contains(text);
    assert!(
        named("abstract part Town @tbd(\"named by Noise, not"),
        "{}",
        review.model
    );
    assert!(
        named("abstract part Captain @tbd(\"named by R-1, not"),
        "{}",
        review.model
    );
    assert!(!named("abstract part A "), "{}", review.model);
}

/// What the checks of every model find is marked in the text as the user wrote it.
#[test]
fn a_finding_marks_what_the_user_wrote() {
    let text = r#"pkg P {
req A "R-1" { require Battery.mass <= 9.0 [kg]; require Motor.size <= 3.0 [foo]; require Battery.mass >= 1.0 [bar] }
req B "R-2" on Motor { require Battery.mass <= 7.0 [kg]; require power <= 4.0 [fuu] }
part Box { attr x = 1.0 [baz] }
}"#;
    let review = review(text);
    let of_line = |line: usize| -> Vec<String> {
        let units = review
            .findings
            .iter()
            .filter(|f| f.diagnostic.line == Some(line) && f.diagnostic.code == "bad_unit_symbol");
        units
            .map(|f| marked(text, f))
            .filter(|m| !m.is_empty())
            .collect()
    };
    assert_eq!(
        of_line(2),
        ["Motor.size <= 3.0 [foo]", "Battery.mass >= 1.0 [bar]"]
    );
    assert_eq!(of_line(3), ["power <= 4.0 [fuu]"]);
    assert_eq!(of_line(4).len(), 1);
    // Nothing is told of what the review added itself.
    let added = |f: &&Finding| {
        let element = &f.diagnostic.element;
        element.starts_with("P::Motor") || element.starts_with("P::Battery")
    };
    assert_eq!(review.findings.iter().filter(added).count(), 0);
}

/// Also where the names in the model are shorter than those in the text, and where something was added.
#[test]
fn a_finding_between_names_that_change() {
    let text = r#"pkg P {
req A "R-1" on Motor { require Motor.arm.size <= 3.0 [foo]; require Motor.arm.width <= 1.0 [bar]; require Motor.arm.depth >= 1.0 [baz] }
}"#;
    let review = review(text);
    let found = review
        .findings
        .iter()
        .filter(|f| f.diagnostic.code == "bad_unit_symbol");
    let found: Vec<_> = found
        .map(|f| marked(text, f))
        .filter(|m| !m.is_empty())
        .collect();
    assert_eq!(
        found,
        [
            "Motor.arm.size <= 3.0 [foo]",
            "Motor.arm.width <= 1.0 [bar]",
            "Motor.arm.depth >= 1.0 [baz]"
        ]
    );
    // What was added stands behind the bracket that it was added to.
    let places = review
        .findings
        .iter()
        .map(|f| (f.diagnostic.col_start, f.diagnostic.col_end));
    let bracket = Some(text.lines().nth(1).unwrap().find('{').unwrap() + 2);
    let added = places.filter(|(start, end)| start == end && start.is_some());
    assert!(
        added.into_iter().all(|(start, _)| start == bracket),
        "{:#?}",
        review.findings
    );
}

fn units(reqs: &str) -> Vec<(String, String)> {
    let review = review(&format!("pkg P {{\n{reqs}\n}}"));
    let values = review.items.into_iter().flat_map(|i| i.values);
    values.map(|v| (v.name, v.unit)).collect()
}

/// Of which unit a value is, from whatever it is compared with.
#[test]
fn the_unit_of_a_value() {
    for (formula, unit) in [
        ("x <= 3.0 [V]", "V"),
        ("-x <= 3.0 [V]", "V"),
        ("x <= -(3.0 [V])", "V"),
        ("x + 1.0 [V] <= 3.0 [V]", "V"),
        ("3.0 [V] - x <= limit", "V"),
        ("x <= limit", "V"),
        ("x <= limit + 1.0", "V"),
        ("x <= 1.0 + limit", "V"),
        ("x <= 2.0 * limit", "V"),
        ("x <= limit / 2.0", "V"),
        ("2.0 * x <= 3.0 [V]", "V"),
        ("x / 2.0 <= 3.0 [V]", "V"),
        ("min(x, 2.0 [V]) <= 3.0 [V]", "V"),
        ("x <= max(1.0, limit)", "V"),
        ("x <= 3.0", "1"),
        ("x <= share", "1"),
        ("x <= 2.0 * share", "1"),
        ("(if isOn then x <= 3.0 [V] else true)", "V"),
        // A product or a root is of another unit, which nobody computes here.
        ("x <= limit * limit", ""),
        ("x <= limit / limit", ""),
        ("limit <= sqrt(x)", ""),
        ("x <= sqrt(limit)", ""),
        ("x <= limit * other", ""),
        ("x <= other * limit", ""),
        ("x * limit <= 3.0 [V]", ""),
        ("limit / x <= 3.0 [V]", ""),
    ] {
        let text = format!(
            "req A \"R-1\" on Box {{ attr limit = 5.0 [V]; attr share = 0.5; require {formula} }}"
        );
        let all = units(&text);
        let x = all.iter().find(|(name, _)| name == "x");
        assert_eq!(
            x.unwrap_or_else(|| panic!("{formula}: {all:?}")).1,
            unit,
            "{formula}"
        );
    }
}

/// A design or another requirement can say it too.
#[test]
fn the_unit_that_a_design_says() {
    let of = |text: &str, name: &str| {
        let all = units(text);
        all.into_iter().find(|(n, _)| n == name).unwrap().1
    };
    let base = "part Base { attr high = 3.0 [V]; attr count = 3.0 [1] } part Box :> Base { attr own = 1.0 [A] }";
    let req = |formula: &str| format!("{base}\nreq A \"R-1\" on Box {{ require {formula} }}");
    assert_eq!(of(&req("x <= high"), "x"), "V");
    assert_eq!(of(&req("x <= own"), "x"), "A");
    assert_eq!(of(&req("x <= count"), "x"), "1");
    // An attribute that is bound to a value has the unit that the requirement says.
    let bound = "part Box { satisfy A id: \"R-1\" (bind level = own) }
        req A \"R-1\" { attr limit = 0.0 [V]; attr level = 0.0 [A]; require level <= x and Lid.y >= level }";
    assert_eq!(of(bound, "own"), "A");
    assert_eq!(of(bound, "y"), "A");
}

/// A count that the design gives is no voltage.
#[test]
fn a_count_has_the_unit_one() {
    let text = "pkg P { part Box { attr count = 3.0 [1] }
req A \"R-1\" on Box { require x <= count }
req B \"R-2\" on Box { require x <= 3.0 [V] } }";
    let found = review(text).findings;
    let other = found
        .iter()
        .filter(|f| f.diagnostic.code == "req_other_quantity");
    assert_eq!(other.count(), 1, "{found:#?}");
}

/// Each pair of which nothing says the unit is asked for once, wherever it stands.
#[test]
fn a_question_for_the_unit() {
    let asked = |formula: &str| {
        let text = format!("pkg P {{\nreq A \"R-1\" on Box {{ require {formula} }}\n}}");
        let codes = review(&text)
            .findings
            .into_iter()
            .map(|f| f.diagnostic.code);
        codes.filter(|c| c == "req_no_unit").count()
    };
    for (formula, count) in [
        ("a <= b", 1),
        ("a <= b and c >= d", 2),
        ("isOn or a <= b", 1),
        ("not (a <= b)", 1),
        ("(if isOn then a <= b else c >= d)", 2),
        ("a <= b and b <= 3.0 [V]", 0),
        ("a <= b and a <= 3.0 [V]", 0),
        ("a <= 2.0", 0),
        ("a <= 2.0 * b", 0),
    ] {
        assert_eq!(asked(formula), count, "{formula}");
    }
    // The design has one of the two.
    let design =
        "pkg P {\npart Box { attr isHot = true }\nreq A \"R-1\" on Box { require isHot == x }\n}";
    let found = review(design).findings;
    assert!(found.iter().all(|f| f.diagnostic.code != "req_no_unit"));
}

/// Whose value a name is.
#[test]
fn the_item_of_a_value() {
    let design = "part Cell { attr temp = 300.0 [K] } part Base { part cell : Cell; }
        part Box :> Base { part lid : Lid; } part Lid { attr size = 1.0 [m] }";
    let of = |name: &str| -> Vec<String> {
        let text =
            format!("pkg P {{\n{design}\nreq A \"R-1\" on Box {{ require {name} <= 9.0 }}\n}}");
        let items = review(&text).items.into_iter();
        let all = items.flat_map(|i| {
            i.values
                .into_iter()
                .map(move |v| format!("{}:{}", i.name, v.name))
        });
        all.collect()
    };
    for (name, value) in [
        ("width", "Box:width"),
        ("box.width", "Box:width"),
        ("subject.width", "Box:width"),
        ("Box.width", "Box:width"),
        ("lid.size", "Lid:size"),
        ("lid.depth", "Lid:depth"),
        ("box.lid.size", "Lid:size"),
        ("cell.temp", "Cell:temp"),
        ("Lid.size", "Lid:size"),
        ("Rope.size", "Rope:size"),
        // `bus` is no `Box`, and `fox` neither: something in it that nobody has designed.
        ("bus.width", "Box:bus.width"),
        ("fox.width", "Box:fox.width"),
    ] {
        assert_eq!(of(name), [value], "{name}");
    }
}

/// `satisfy` says which value of the part an attribute of the requirement is.
#[test]
fn a_bound_attribute_is_a_value_of_the_part() {
    let text = |mass: &str, name: &str| {
        format!(
            "pkg P {{ pkg Q {{
part Box {{ attr own = {mass} [kg]; attr other = 9.0 [kg]; satisfy P::Q::{name} id: \"R-1\" (bind level = own) }}
req A \"R-1\" {{ attr level = 0.0 [kg]; require level <= 5.0 [kg] }}
req B \"R-2\" {{ attr level = 0.0 [kg]; require level <= 5.0 [kg] }}
}} }}"
        )
    };
    let told = |text: &str| -> Vec<String> {
        let found = review(text).findings.into_iter().map(|f| f.diagnostic);
        let found = found.filter(|d| d.code == "req_not_met");
        found.map(|d| d.problem).collect()
    };
    assert_eq!(told(&text("6.0", "A")).len(), 1);
    assert!(told(&text("6.0", "A"))[0].ends_with("`Box.own` is 6.0 [kg]"));
    assert_eq!(told(&text("4.0", "A")), Vec::<String>::new());
    let review = review(&text("6.0", "A"));
    assert_eq!(review.requirements[0].items, ["Box"]);
    assert_eq!(review.requirements[1].items, Vec::<String>::new());
    // A sum over the whole part.
    let sum = "pkg P { part Box { attr own = 6.0 [kg] @role(mass); satisfy A id: \"R-1\" (bind level = budget(mass)) }
req A \"R-1\" { attr level = 0.0 [kg]; require level <= 5.0 [kg] } }";
    let values = &self::review(sum).items[0].values;
    assert_eq!(values[0].name, "budget(mass)");
}

#[test]
fn a_plain_number_is_told_without_a_unit() {
    let text = "pkg P { part Box { attr count = 6.0 [1]; attr size = 7.0 [m] }
req A \"R-1\" on Box { require count <= 5.0 and size >= 9.0 [m] } }";
    let review = review(text);
    let problems = review
        .findings
        .iter()
        .map(|f| f.diagnostic.problem.as_str());
    let problems: Vec<_> = problems
        .filter(|p| p.contains("the design does not"))
        .collect();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems.iter().any(|p| p.ends_with("`Box.count` is 6.0")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.ends_with("`Box.size` is 7.0 [m]")),
        "{problems:?}"
    );
}

/// A requirement without a formula has nothing that could be compared.
#[test]
fn nothing_to_compare() {
    let review =
        review("pkg P {\nreq A \"R-1\" on Box { }\nreq B \"R-2\" on Box { exposes size }\n}");
    let all = review.requirements.iter();
    let all: Vec<_> = all.map(|r| (r.is_testable, r.is_compared)).collect();
    assert_eq!(all, [(false, false), (true, false)]);
}

/// Tests, requirements and items in packages inside of another.
#[test]
fn packages_inside_of_another() {
    let text = "pkg P { pkg Q {
req A \"R-1\" on Box { require size <= 5.0 [m] }
verify Measure on Box { verifies A; pass if size <= 5.0 [m] }
} }";
    let review = review(text);
    assert_eq!(review.requirements[0].verified_by, ["Measure"]);
}
