//! What the quick check accepts, the check against the SysML library accepts too.

use sysml_micro::{MicroReport, MicroSession};

fn audited(src: &str) -> MicroReport {
    let report = MicroSession::new().apply_patch(src, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
    report
}

fn first_code(src: &str) -> String {
    let report = MicroSession::new().apply_patch(src, false);
    let first = report.diagnostics.iter().find(|_| !report.ok);
    first.map(|d| d.code.clone()).unwrap_or_default()
}

const STATES: &str = "pkg P {
  item Ev { attr lv = 0.0 [m] }
  part H { attr p = 10.0 [W]; attr q = 1.0 [m]; attr ready = 1.0 [1] }
  action Do(h: &mut H) { h.p = h.p + 1.0 }
  state S on H {
    initial A
    mode A
    mode B entry: Do
    on Ev from A -> B when GUARD
    when p > 30.0 [W] and not (subject.q > 2.0) from B -> A
    after 2.0 [min] from B -> A effect: Do
  }
}";

#[test]
fn a_guard_can_name_the_values_of_the_part_and_of_the_event() {
    audited(&STATES.replace(
        "on Ev from A -> B when GUARD",
        "on Ev from A -> B when p > 3.0 and event.lv > q\n    on Ev from A -> B when subject.p > 3.0 or event.lv > subject.q",
    ));
}

#[test]
fn a_time_can_be_a_value_of_the_part() {
    audited(
        "pkg P { part S { attr hold = 5.0 [s] } part T :> S { attr :>> hold = 3.0 [s] }
          state M on T { initial A; mode A; mode B; mode C; mode D; mode E
            after hold from A -> B
            after subject.hold from B -> C
            after hold * 2.0 from C -> D
            after 2.0 * hold + 1.0 [s] from D -> E } }",
    );
}

#[test]
fn the_functions_of_the_library_can_be_called() {
    audited(
        "pkg P {
          calc root(x: m^2) -> m { sqrt(x) }
          calc wave(x: 1) -> 1 { sin(x) + cos(x) + tan(x) }
          calc most(x: W, y: W) -> W { max(min(x, y), abs(y)) }
          calc near(x: 1) -> 1 { round(x) + floor(x) }
        }",
    );
}

/// Words of SysML that are names here are quoted in the SysML text, also in formulas.
#[test]
fn a_value_can_be_named_like_a_word_of_sysml() {
    audited(
        "pkg P { item Go {} part S { attr exit = 1.0 [W]; attr flow = 2.0 [W]; attr to = exit + flow [W] }
          action Do(s: &mut S) { s.exit = s.flow }
          calc f(exit: W) -> W { exit * 2.0 }
          state M on S { initial A; mode A; mode B
            on Go from A -> B when flow > exit
            when to > 5.0 [W] from B -> A } }",
    );
}

#[test]
fn a_condition_is_true_or_false() {
    for guard in ["p", "p + 1.0", "3.0", "-p"] {
        let code = first_code(&STATES.replace("GUARD", guard));
        assert_eq!(code, "not_a_condition", "{guard}");
    }
    let req = "pkg P { req R \"R1\" { attr a = 1.0 [kg]; attr b = 2.0 [kg]; require a + b } }";
    assert_eq!(first_code(req), "not_a_condition");
}

#[test]
fn a_unit_in_a_formula_is_one_of_the_library() {
    for unit in ["ms", "watts"] {
        let src = STATES
            .replace("GUARD", "p > 3.0")
            .replace("2.0 [min]", &format!("2.0 [{unit}]"));
        assert_eq!(first_code(&src), "bad_unit_symbol", "{unit}");
    }
}

/// A `calc` would stand in the way of the function that everybody expects.
#[test]
fn a_calc_has_a_name_of_its_own() {
    let src = "pkg P { calc max(a: W, b: W) -> W { a } }";
    assert_eq!(first_code(src), "reserved_name");
}
