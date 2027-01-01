//! `req Light on Drone { require mass <= 42.0 [kg] }`: the `mass` is that of the `Drone`.

use sysml_micro::{MicroReport, MicroSession, WasmRunner};

fn session(text: &str) -> (MicroSession, MicroReport) {
    let mut session = MicroSession::new();
    let report = session.apply_patch(&format!("pkg P {{ {text} }}"), false);
    (session, report)
}

/// Whether the requirement `Light` holds in the compiled model.
#[track_caller]
fn holds(text: &str) -> bool {
    let (session, report) = session(text);
    assert!(report.ok, "{:#?}", report.diagnostics);
    let compiled = session.emit_wasm();
    sysml_micro::validate_wasm_bytes(&compiled.bytes).expect("valid");
    let mut vm = WasmRunner::new(&compiled.bytes, 1_000_000).expect("starts");
    vm.call_void("init_defaults").unwrap();
    vm.call_i32("req_Light").unwrap() == 1
}

const DRONE: &str =
    "part Drone { attr mass = 50.0 [kg]; attr isRaining = true; attr speed = 3.0 [m/s] }";

#[test]
fn each_way_to_name_a_value_of_the_subject() {
    for name in ["mass", "drone.mass", "Drone.mass", "subject.mass"] {
        let req = |limit: &str| {
            format!("{DRONE} req Light \"R-1\" on Drone {{ require {name} <= {limit} [kg] }}")
        };
        assert!(!holds(&req("42.0")), "{name}");
        assert!(holds(&req("60.0")), "{name}");
        assert!(
            !holds(&req("60.0").replace("60.0 [kg]", "60.0 [g]")),
            "{name}"
        );
    }
}

/// What the requirement has itself comes first.
#[test]
fn an_attribute_of_the_requirement_is_its_own() {
    let own = "part Drone { attr mass = 50.0 [kg]; attr dry = 1.0 [kg]
                 satisfy Light id: \"R-1\" (bind mass = dry) }
               req Light \"R-1\" on Drone { attr mass = 0.0 [kg]; require mass <= 42.0 [kg] }";
    assert!(holds(own));
    assert!(!holds(&own.replace("mass <=", "drone.mass <=")));
}

#[test]
fn the_part_that_satisfies_it_is_the_one_that_is_judged() {
    let req = "req Light \"R-1\" on Drone { require mass <= 42.0 [kg] }";
    let small = "part Small :> Drone { attr :>> mass = 40.0 [kg]; satisfy Light id: \"R-1\" }";
    assert!(holds(&format!("{DRONE} {req} {small}")));
    let heavy = small.replace("40.0", "43.0");
    assert!(!holds(&format!("{DRONE} {req} {heavy}")));
}

#[test]
fn a_requirement_applies_only_under_its_conditions() {
    let when = |condition: &str| {
        holds(&format!(
            "{DRONE} req Light \"R-1\" on Drone {{ assume {condition}; require mass <= 42.0 [kg] }}"
        ))
    };
    assert!(!when("isRaining"));
    assert!(when("not isRaining"));
    assert!(!when("speed >= 2.0 [m/s]"));
    assert!(when("speed >= 4.0 [m/s]"));
    assert!(when("isRaining; assume speed >= 4.0 [m/s]"));
}

#[test]
fn a_condition_is_checked_like_a_limit() {
    for (condition, code) in [
        ("speed >= 2.0 [kg]", "mixed_units_constraint"),
        ("sped >= 2.0 [m/s]", "bad_constraint_field"),
        ("speed", "not_a_condition"),
    ] {
        let (_, report) = session(&format!(
            "{DRONE} req Light \"R-1\" on Drone {{ assume {condition}; require mass <= 42.0 [kg] }}"
        ));
        let found = report.diagnostics.iter().find(|d| d.code == code);
        assert!(
            !report.ok && found.is_some(),
            "{condition}: {:#?}",
            report.diagnostics
        );
    }
}

#[test]
fn an_item_that_is_not_modelled_is_told() {
    let (_, report) = session(&format!(
        "{DRONE} req Light \"R-1\" on Dron {{ require mass <= 42.0 [kg] }}"
    ));
    let d = report.diagnostics.iter().find(|d| d.code == "unknown_name");
    let d = d.unwrap_or_else(|| panic!("{:#?}", report.diagnostics));
    assert!(d.problem.contains("it is about `Dron`"), "{d:#?}");
    assert_eq!(d.fix, "did you mean `Drone`?");
}

#[test]
fn sysml_says_whose_value_it_is() {
    let (session, _) = session(&format!(
        "{DRONE} req Light \"R-1\" on Drone {{ assume isRaining; require mass <= 42.0 [kg] }}"
    ));
    let text = session.emit_sysml();
    for line in [
        "subject theDrone : Drone;",
        "assume constraint { theDrone.isRaining }",
        "require constraint { theDrone.mass <= 42.0 [kg] }",
        "attribute isRaining : Boolean",
    ] {
        assert!(text.contains(line), "no `{line}` in\n{text}");
    }
}

/// A part often has a `drone`, and `by drone` means that one.
#[test]
fn the_subject_does_not_hide_a_part_of_the_same_name() {
    let (_, report) = session(&format!(
        "{DRONE} req Light \"R-1\" on Drone {{ require mass <= 42.0 [kg] }}
         part Fleet {{ part drone: Drone; satisfy Light id: \"R-1\" by drone }}"
    ));
    assert!(report.ok, "{:#?}", report.diagnostics);
}

/// The lines of SysML of `text` that are conditions.
fn conditions(text: &str) -> Vec<String> {
    let (session, report) = session(text);
    assert!(report.ok, "{text}: {:#?}", report.diagnostics);
    let sysml = session.emit_sysml();
    let inside = sysml.lines().filter_map(|l| {
        let (before, rest) = l.split_once('{')?;
        let is_one = before.contains("constraint") || before.contains("return");
        let text = rest.trim().trim_end_matches('}').trim();
        is_one.then(|| text.to_string())
    });
    inside.collect()
}

const WHOLE: &str = "part Cell { attr temp = 300.0 [K] }
    part Base { attr length = 2.0 [m] }
    part Drone :> Base { attr mass = 50.0 [kg]; part cell : Cell; }
    part Weather { attr wind = 3.0 [m/s]; attr mass = 1.0 [kg] }";

/// Each name in a condition is written as the value that it means.
#[test]
fn sysml_names_the_owner_of_each_value() {
    let of = |more: &str, formula: &str| {
        let req = format!("req Light \"R-1\" on Drone {{ {more} require {formula} }}");
        // In a package of its own, and one inside of it.
        let plain = conditions(&format!("{WHOLE} {req}"));
        let inner = conditions(&format!("pkg Q {{ {WHOLE} {req} }}"));
        assert_eq!(plain, inner);
        assert_eq!(plain.len(), 1, "{plain:?}");
        plain[0].clone()
    };
    for (formula, sysml) in [
        ("mass <= 42.0 [kg]", "theDrone.mass <= 42.0 [kg]"),
        ("Drone.mass <= 42.0 [kg]", "theDrone.mass <= 42.0 [kg]"),
        ("subject.mass <= 42.0 [kg]", "theDrone.mass <= 42.0 [kg]"),
        ("drone.mass <= 42.0 [kg]", "theDrone.mass <= 42.0 [kg]"),
        ("theDrone.mass <= 42.0 [kg]", "theDrone.mass <= 42.0 [kg]"),
        ("length <= 42.0 [m]", "theDrone.length <= 42.0 [m]"),
        ("cell.temp <= 400.0 [K]", "theDrone.cell.temp <= 400.0 [K]"),
        (
            "max(mass, 1.0 [kg]) <= 42.0 [kg]",
            "RealFunctions::max(theDrone.mass, 1.0 [kg]) <= 42.0 [kg]",
        ),
    ] {
        assert_eq!(of("", formula), sysml, "{formula}");
    }
    // A function can be called as a value of the drone.
    let called = format!(
        "{WHOLE} calc mass(x: kg) -> kg {{ x }}
         req Light \"R-1\" on Drone {{ require mass(length * 1.0 [kg/m]) <= 42.0 [kg] }}"
    );
    let called = conditions(&called);
    let expected = "mass(theDrone.length * 1.0 [kg/m]) [kg] <= 42.0 [kg]";
    assert!(called.iter().any(|c| c == expected), "{called:?}");
    // What the requirement has itself, and what its actors have, is not of the drone.
    let own = "attr mass = 0.0 [kg];";
    assert_eq!(of(own, "mass <= 42.0 [kg]"), "mass <= 42.0 [kg]");
    let wind = "actor env : Weather;";
    assert_eq!(
        of(wind, "env.mass <= mass"),
        "env.mass <= theDrone.mass",
        "{wind}"
    );
    let cell = "actor cell : Weather;";
    assert_eq!(of(cell, "cell.mass <= mass"), "cell.mass <= theDrone.mass");
}

#[test]
fn sysml_names_the_owner_in_a_test_too() {
    let text = format!(
        "{WHOLE} req Light \"R-1\" on Drone {{ require mass <= 42.0 [kg] }}
         verify Weigh on Drone {{ verifies Light; pass if mass <= 41.0 [kg]; }}"
    );
    let (session, report) = session(&text);
    assert!(report.ok, "{:#?}", report.diagnostics);
    let sysml = session.emit_sysml();
    assert!(sysml.contains("theDrone.mass <= 41.0 [kg]"), "{sysml}");
}

/// A condition that only the requirement's own values are in says nothing of a design.
#[test]
fn a_limit_that_no_value_reaches() {
    let is_linked = |body: &str| {
        let text = format!(
            "{WHOLE} part Small :> Drone {{ satisfy Light id: \"R-1\" }}
             req Light \"R-1\" on Drone {{ {body} }}"
        );
        let (_, report) = session(&text);
        !report.diagnostics.iter().any(|d| d.code == "not_linked")
    };
    assert!(is_linked("require mass <= 60.0 [kg]"));
    assert!(is_linked("require drone.mass <= 60.0 [kg]"));
    assert!(is_linked("require cell.temp <= 400.0 [K]"));
    assert!(!is_linked(
        "attr load = 0.0 [kg]; require load <= 60.0 [kg]"
    ));
    assert!(!is_linked(
        "attr mass = 0.0 [kg]; require mass <= 60.0 [kg]"
    ));
    assert!(is_linked("attr load = 0.0 [kg]; require mass <= 60.0 [kg]"));
}

#[test]
fn a_value_of_a_part_inside_of_the_subject() {
    let hot = |limit: &str| {
        holds(&format!(
            "{WHOLE} req Light \"R-1\" on Drone {{ require cell.temp <= {limit} [K] }}"
        ))
    };
    assert!(hot("400.0") && !hot("200.0"));
}
