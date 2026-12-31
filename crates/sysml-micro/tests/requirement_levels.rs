//! Where a requirement comes from, who wants it, what does not meet it, and when a test passes.

use sysml_micro::{MicroReport, MicroSession, WasmRunner};

fn session(text: &str) -> (MicroSession, MicroReport) {
    let mut session = MicroSession::new();
    let report = session.apply_patch(&format!("pkg P {{ {text} }}"), false);
    (session, report)
}

const MODEL: &str = "
  concern Safety { stakeholder pilot : Pilot; }
  part Pilot {}
  part Weather { attr windSpeed = 5.0 [m/s]; }
  part Site { part weather : Weather; part drone : Drone; }
  part Drone { attr mass = 4.0 [kg]; satisfy Whole; not satisfy Low; }
  req Whole \"R-1\" on Drone {
    attr priority = 1;
    stakeholder pilot : Pilot;
    actor env : Weather;
    concern Safety;
    assume env.windSpeed <= 12.0 [m/s];
    require mass <= 5.0 [kg];
  }
  req Low \"R-2\" on Drone refines Whole { require mass <= 3.0 [kg]; }
  verify Weigh on Drone { verifies Whole; pass if mass <= 5000.0 [g]; }
";

#[track_caller]
fn sysml(text: &str) -> String {
    let (session, report) = session(text);
    assert!(report.diagnostics.is_empty(), "{:#?}", report.diagnostics);
    session.emit_sysml()
}

#[test]
fn all_of_it_is_in_the_sysml() {
    let text = sysml(MODEL);
    for line in [
        "concern def Safety {",
        "stakeholder pilot : Pilot;",
        "actor env : Weather;",
        "frame concern : Safety;",
        "assume constraint { env.windSpeed <= 12.0 [m/s] }",
        "not satisfy requirement : Low;",
        "#refinement dependency Low to Whole;",
        "PassIf(theDrone.mass <= 5000.0 [g])",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

/// What we write is SysML that the lifter reads without a loss, and it says the same.
#[test]
fn the_sysml_comes_back() {
    let text = sysml(MODEL);
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &text);
    assert_eq!(lifted.parse_errors, Vec::<String>::new());
    assert_eq!(lifted.unsupported, []);
    let again = sysml_emit::emit_model(&lifted.model);
    assert_eq!(again.replace("m / s", "m/s"), text);
}

#[track_caller]
fn finds(text: &str, expected: &[(&str, &str)]) {
    let (_, report) = session(text);
    let found = report.diagnostics.iter();
    let found: Vec<_> = found
        .map(|d| (d.code.as_str(), d.element.trim_start_matches("P::")))
        .collect();
    assert_eq!(found, expected, "{:#?}", report.diagnostics);
}

#[test]
fn names_that_nothing_has() {
    for (right, wrong, at) in [
        ("refines Whole", "refines Whol", "Low"),
        (
            "stakeholder pilot : Pilot;\n    actor",
            "stakeholder pilot : Pillot;\n    actor",
            "Whole",
        ),
        ("env : Weather", "env : Wether", "Whole"),
        ("concern Safety;", "concern Safty;", "Whole"),
        ("not satisfy Low", "not satisfy Lows", "Drone"),
        ("verifies Whole", "verifies Whol", "Weigh"),
        (
            "{ stakeholder pilot : Pilot; }",
            "{ stakeholder pilot : Pillot; }",
            "Safety",
        ),
    ] {
        assert!(MODEL.contains(right), "{right}");
        let (_, report) = session(&MODEL.replacen(right, wrong, 1));
        let unknown = report.diagnostics.iter().find(|d| d.code == "unknown_name");
        let unknown = unknown.unwrap_or_else(|| panic!("{wrong}: {:#?}", report.diagnostics));
        assert_eq!(unknown.element, format!("P::{at}"));
        assert!(unknown.fix.contains("did you mean"), "{unknown:?}");
        assert!(!report.ok);
    }
}

#[test]
fn a_requirement_does_not_come_from_itself() {
    let req = |name: &str, of: &str| {
        format!("req {name} \"{name}-1\" on Drone refines {of} {{ require mass <= 5.0 [kg]; }}")
    };
    let part = "part Drone { attr mass = 4.0 [kg]; satisfy A; satisfy B; satisfy C; }";
    let text = [
        part.to_string(),
        req("A", "B"),
        req("B", "C"),
        req("C", "A"),
    ]
    .join("\n");
    finds(&text, &[("refines_loop", "A")]);
    let text = text.replace("satisfy B; satisfy C; ", "");
    let own = text.lines().take(2).collect::<Vec<_>>().join("\n");
    finds(
        &own.replace("refines B", "refines A"),
        &[("refines_loop", "A")],
    );
}

#[test]
fn satisfied_and_not_satisfied() {
    let text = MODEL.replace("not satisfy Low", "not satisfy Whole");
    let (_, report) = session(&text);
    let codes: Vec<_> = report
        .diagnostics
        .iter()
        .map(|d| d.code.to_string())
        .collect();
    assert!(
        codes.contains(&"satisfied_and_not".to_string()),
        "{codes:?}"
    );
    assert!(!report.ok);
}

#[test]
fn when_a_test_passes_is_checked_like_a_requirement() {
    let with = |formula: &str| MODEL.replace("mass <= 5000.0 [g]", formula);
    finds(
        &with("mass <= 5.0 [m]"),
        &[("mixed_units_constraint", "Weigh")],
    );
    finds(
        &with("mas <= 5.0 [kg]"),
        &[("bad_constraint_field", "Weigh")],
    );
    finds(
        &MODEL.replace("env.windSpeed <= 12.0 [m/s]", "env.windSpeed <= 12.0 [kg]"),
        &[("mixed_units_constraint", "Whole")],
    );
}

/// Whether the requirement `Whole` holds in the compiled model.
#[track_caller]
fn holds(text: &str) -> bool {
    let (session, report) = session(text);
    assert!(report.ok, "{:#?}", report.diagnostics);
    let compiled = session.emit_wasm();
    sysml_micro::validate_wasm_bytes(&compiled.bytes).expect("valid");
    let mut vm = WasmRunner::new(&compiled.bytes, 1_000_000).expect("starts");
    vm.call_void("init_defaults").unwrap();
    vm.call_i32("req_Whole").unwrap() == 1
}

/// The requirement is judged with the wind that the model has.
#[test]
fn a_condition_on_an_actor() {
    assert!(holds(MODEL));
    let heavy = MODEL.replace("mass = 4.0 [kg]", "mass = 9.0 [kg]");
    assert!(!holds(&heavy));
    let storm = heavy.replace("windSpeed = 5.0", "windSpeed = 20.0");
    assert!(holds(&storm), "it asks for nothing in a storm");
}

#[test]
fn a_second_word_after_not_and_pass() {
    for (text, says) in [
        ("part A { not Low; }", "expected `satisfy` after `not`"),
        ("verify V { pass mass <= 1; }", "pass if"),
        (
            "verify V { pass if a <= 1; pass if b <= 1; }",
            "with `and` for more",
        ),
    ] {
        let (_, report) = session(text);
        let d = &report.diagnostics[0];
        assert!(!report.ok && d.problem.contains(says), "{d:?}");
    }
}
