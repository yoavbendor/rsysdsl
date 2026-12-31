//! Wrong models that were once accepted, one test for each kind, and beside each the right models
//! that look like it and have to stay accepted.

use sysml_micro::{MicroDiagnostic, MicroReport, MicroSession};

fn check(src: &str) -> MicroReport {
    MicroSession::new().apply_patch(src, false)
}

/// `body` in a package with a part to write about.
fn with_heater(body: &str) -> String {
    format!(
        "pkg P {{ item Ev {{ attr level = 1.0 [K] }}
        part H {{ attr p = 10.0 [W]; attr t = 300.0 [K]; attr m = 1.0 [kg]; attr c = 5.0 [J/K] }}
        {body} }}"
    )
}

fn refusal(src: &str, code: &str) -> MicroDiagnostic {
    let report = check(src);
    let found = report.diagnostics.iter().find(|d| d.code == code);
    let found = found.unwrap_or_else(|| {
        panic!(
            "expected `{code}` for\n{src}\ngot {:#?}",
            report.diagnostics
        )
    });
    assert!(!report.ok);
    assert!(!found.fix.trim().is_empty());
    found.clone()
}

fn refused(body: &str, code: &str) -> MicroDiagnostic {
    refusal(&with_heater(body), code)
}

fn accepted(body: &str) {
    let src = with_heater(body);
    let report = check(&src);
    assert!(report.ok, "refused\n{src}\n{:#?}", report.diagnostics);
}

#[test]
fn a_second_definition_of_a_name_does_not_delete_the_first() {
    let d = refused("part H { attr q = 1.0 [W] }", "duplicate_definition");
    assert!(d.problem.contains("`H`"), "{}", d.problem);
    refused(
        "calc f(x: W) -> W { x } calc f(x: K) -> K { x }",
        "duplicate_definition",
    );
    refusal(
        "pkg A { part X {} } pkg A { part Y {} }",
        "duplicate_definition",
    );
}

#[test]
fn a_member_name_is_used_once() {
    for body in [
        "part S { attr a = 1.0 [W]; attr a = 2.0 [W] }",
        "part S { attr a = 1.0 [W]; part a : H }",
        "req R { attr a = 1.0 [W]; attr a = 2.0 [W] }",
        "calc f(x: W, x: W) -> W { x }",
        "state S on H { initial A; mode A; mode A; on Ev from A -> A }",
        "item I { attr a = 1.0 [W]; attr a = 2.0 [W] }",
        "port T { out e : Ev; attr e = 1.0 [W] }",
        "port T { out e : Ev } interface L { end a : T; end a : ~T }",
        "enum M { low; low }",
        "part A :> H {} part B :> H {} variation V : H { one: A; one: B }",
    ] {
        refused(body, "duplicate_member");
    }
}

#[test]
fn a_patch_still_replaces_a_definition() {
    let mut session = MicroSession::new();
    assert!(session.apply_patch(&with_heater(""), false).ok);
    let patch = "in pkg P { part H { attr p = 20.0 [W] } }";
    let report = session.apply_patch(patch, false);
    assert!(report.ok, "{:#?}", report.diagnostics);
    assert!(session.emit_sysml().contains("20.0"));
    // And a whole new version of the package.
    assert!(session.apply_patch(&with_heater(""), false).ok);
}

#[test]
fn a_law_is_in_the_unit_of_its_field_per_second() {
    refused(
        "calc r(p: W) -> kg (rate_of: H::m) { p * 0.0 [kg/W] }",
        "bad_rate_unit",
    );
    accepted("calc r(p: W) -> kg/s (rate_of: H::m) { p * 0.1 [kg/J] }");
    accepted("calc r(p: W, c: J/K) -> K/s (rate_of: H::t) { p / c }");
}

#[test]
fn a_law_is_about_a_field_that_exists() {
    let d = refused(
        "calc r(p: W) -> kg/s (rate_of: H::zz) { p * 0.1 [kg/J] }",
        "unknown_rate_field",
    );
    assert!(d.problem.contains("zz"), "{}", d.problem);
    refused(
        "calc r(p: W) -> kg/s (rate_of: Ghost::m) { p * 0.1 [kg/J] }",
        "unknown_rate_field",
    );
    refused(
        "calc r(p: W) -> kg/s (rate_of: H::m) { p * 0.1 [kg/J] }
         calc s(p: W) -> kg/s (rate_of: H::m) { p * 0.2 [kg/J] }",
        "duplicate_rate",
    );
}

#[test]
fn the_inputs_of_a_law_are_values_of_its_part() {
    let d = refused(
        "calc r(typo: W) -> kg/s (rate_of: H::m) { typo * 0.1 [kg/J] }",
        "unknown_rate_input",
    );
    assert!(d.problem.contains("`typo`"), "{}", d.problem);
    refused(
        "calc r(p: kg) -> kg/s (rate_of: H::m) { p * 0.1 [1/s] }",
        "bad_rate_input_unit",
    );
    // Another unit of the same quantity is converted.
    accepted("calc r(p: kW) -> kg/s (rate_of: H::m) { p * 0.1 [kg/J] }");
}

#[test]
fn a_call_passes_what_the_calc_takes() {
    let d = refused(
        "calc a(x: W) -> W { x } calc c(t: K) -> W { a(t) }",
        "bad_call_unit",
    );
    assert!(d.problem.contains("`t`"), "{}", d.problem);
    refused(
        "calc a(x: W) -> W { x } calc c(x: W) -> W { a(x, x) }",
        "bad_call_count",
    );
    // What a call gives has a unit too.
    refused(
        "calc a(x: W) -> W { x } calc c(x: W, t: K) -> K { a(x) + t }",
        "mixed_units_calc",
    );
    accepted("calc a(x: W) -> W { x } calc c(x: W) -> W { a(x) + a(2.0) }");
}

#[test]
fn an_action_changes_only_what_it_may() {
    let d = refused("action Do(h: &H) { h.p = 3.0 }", "write_to_read_only");
    assert!(d.fix.contains("&mut"), "{}", d.fix);
    refused(
        "action Do(h: &mut H) { h.zz = 3.0 }",
        "unknown_action_field",
    );
    accepted("action Do(h: &mut H) { h.p = 3.0 }");
}

#[test]
fn a_formula_that_cannot_be_read_is_refused_everywhere() {
    refused("calc c(x: W) -> W { x + * 3.0 }", "bad_expression_syntax");
    refused(
        "action Do(h: &mut H) { h.p = 3.0 + }",
        "bad_expression_syntax",
    );
    let guard = "state S on H { initial A; mode A; mode B; on Ev from A -> B when p > > 3.0 }";
    refused(guard, "bad_expression_syntax");
}

#[test]
fn a_part_does_not_contain_itself() {
    let d = refused("part S { part s : S }", "containment_cycle");
    assert!(d.problem.contains("`S`"), "{}", d.problem);
    refused(
        "part A { part b : B } part B { part a : A }",
        "containment_cycle",
    );
    refused("part A { part b : B } part B :> A {}", "containment_cycle");
    // A tree of any size ends somewhere.
    accepted("part Node { part children : Node[0..*] }");
}

#[test]
fn whole_numbers_are_not_divided() {
    let d = refused("calc c(x: W) -> W { x * (1/2) }", "integer_division");
    assert!(d.fix.contains("1.0"), "{}", d.fix);
    accepted("calc c(x: W) -> W { x * (1.0/2.0) + x / 2 }");
}

#[test]
fn a_redefined_value_stays_the_same_quantity() {
    let d = refused(
        "part S :> H { attr :>> p = 3.0 [kg] }",
        "bad_redefinition_unit",
    );
    assert!(d.problem.contains("[W]"), "{}", d.problem);
    accepted("part S :> H { attr :>> p = 3.0 [kW] }");
}

#[test]
fn a_number_has_to_fit() {
    let d = refused("part S { attr a = 1e999 [W] }", "bad_number");
    assert_eq!(d.line, Some(3), "{d:?}");
    refused("calc c(x: W) -> W { x * 1e999 }", "bad_number");
    refused("part S { attr a = 1e-999 [W] }", "bad_number");
    accepted("part S { attr a = 1e300 [W]; attr b = 0.0e5 [W] }");
}

#[test]
fn a_calc_does_not_call_itself() {
    refused("calc a(x: W) -> W { a(x) }", "calc_cycle");
    refused(
        "calc a(x: W) -> W { b(x) } calc b(x: W) -> W { a(x) }",
        "calc_cycle",
    );
}

/// Two packages may each have a `Motor`. A name means the one that its package can see.
#[test]
fn a_name_means_the_definition_that_its_package_sees() {
    let two = |field: &str| {
        format!(
            "pkg Left {{ part Motor {{ attr power = 1.0 [W] }}
               part Car {{ part m : Motor }}
               req R \"R1\" on Car {{ attr a = 1.0 [W]; attr b = 2.0 [W]; require a <= b }}
               part Best :> Car {{ satisfy R id: \"R1\" (bind a = {field}) }} }}
             pkg Right {{ part Motor {{ attr torque = 1.0 [N*m] }} }}"
        )
    };
    let report = check(&two("m.power"));
    assert!(report.ok, "{:#?}", report.diagnostics);
    refusal(&two("m.torque"), "bad_bind_design_path");

    let calcs = "pkg Left { calc f(x: W) -> W { x } calc g(x: W) -> W { f(x) } }
                 pkg Right { calc f(x: K) -> K { x } }";
    let report = check(calcs);
    assert!(report.ok, "{:#?}", report.diagnostics);
    let d = refusal(&calcs.replace("f(x) }", "f(1.0 [K]) }"), "bad_call_unit");
    assert!(d.element.starts_with("Left::g"), "{}", d.element);
}

#[test]
fn a_guard_reads_the_data_of_its_event() {
    let state = |guard: &str| {
        format!("state S on H {{ initial A; mode A; mode B; on Ev from A -> B when {guard} }}")
    };
    accepted(&state("event.level > 0.5 [K]"));
    refused(&state("event.level > p"), "mixed_units_guard");
    refused(&state("event.nope > 0.5"), "bad_constraint_field");
    refused(
        "state S on H { initial A; mode A; mode B; when event.level > 0.5 from A -> B }",
        "bad_constraint_field",
    );
}

#[test]
fn the_condition_of_a_when_is_checked() {
    let state = |when: &str| {
        format!("state S on H {{ initial A; mode A; mode B; when {when} from A -> B }}")
    };
    accepted(&state("t > 3.0"));
    refused(&state("nope > 3.0"), "bad_constraint_field");
    refused(&state("t > p"), "mixed_units_guard");
}

/// The words of the language are names where a name has to stand.
#[test]
fn a_value_can_be_named_like_a_keyword() {
    for name in ["on", "mode", "exit", "to", "initial", "after", "flow"] {
        let src = format!(
            "pkg P {{ item Ev {{}} part H {{ attr {name} = 1.0 [1]; attr x = 1.0 [1] }}
             action Off(h: &mut H) {{ h.{name} = h.{name} * 0.0 }}
             state S on H {{ initial A; mode A; mode B
               on Ev from A -> B when subject.{name} > 0.5
               on Ev from B -> A when x > 0.5 and {name} > 0.5
               when subject.{name} > 0.7 from A -> B
             }}
             req R \"R1\" on H {{ attr a = 0.0 [1]; attr b = 2.0 [1]; require a <= b }}
             part Z {{ part h : H; satisfy R id: \"R1\" by h (bind a = h.{name}) }} }}"
        );
        let report = check(&src);
        assert!(report.ok, "`{name}`: {:#?}", report.diagnostics);
    }
}

#[test]
fn a_value_is_not_computed_from_itself() {
    let src = "pkg P { part A { attr x = y + 1.0 [W]; attr y = x * 2.0 [W] } }";
    let report = MicroSession::new().apply_patch(src, false);
    assert!(!report.ok);
    assert!(
        report.diagnostics.iter().any(|d| d.code == "value_cycle"),
        "{report:#?}"
    );
}

/// No factor converts these two: one has another zero.
#[test]
fn degrees_and_kelvin_do_not_mix() {
    let src = "pkg P { req R \"R1\" { attr a = 20.0 [°C]; attr b = 300.0 [K]; require a <= b } }";
    let report = MicroSession::new().apply_patch(src, false);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "mixed_units_constraint"),
        "{report:#?}"
    );
}

/// Two mistakes of modellers, whose message has to say where the thing belongs.
#[test]
fn what_stands_in_the_wrong_place_is_told_the_right_one() {
    let told = |src: &str| {
        let report = MicroSession::new().apply_patch(src, false);
        assert_eq!(report.diagnostics.len(), 1, "{report:#?}");
        let found = &report.diagnostics[0];
        format!("{} {}", found.problem, found.fix)
    };
    let sum =
        told("pkg P { part A { attr r = 1.0 [W] @role(power); attr c = budget(power) [W] } }");
    assert!(sum.contains("(bind total = budget(power))"), "{sum}");
    let place = told("pkg P { part A {} satisfy R id: \"R-1\" }");
    assert!(place.contains("inside a part"), "{place}");
}

#[test]
fn a_port_is_of_a_kind_of_port() {
    accepted("port Q {} port R :> Q {} part S { port r : R }");
    refused("port R :> H {}", "bad_specialization_kind");
    let d = refused("part S { port r : Nowhere }", "unknown_type");
    assert!(d.problem.contains("`Nowhere`"), "{}", d.problem);
}

/// Both ends of an interface have to be the two ports, in either order.
#[test]
fn an_interface_fits_the_ports_it_connects() {
    let codes = |ends: &str, tbd: &str| -> Vec<String> {
        let src = format!(
            "pkg P {{ port P1 {{}} port P2 {{}} interface I {{ {ends} }}
               part A {{ port p : P1 }} part B {{ port q : ~P2 }}
               part S {{ part a : A; part b : B; connect a.p -> b.q via I {tbd} }} }}"
        );
        let all = check(&src).diagnostics.into_iter();
        all.map(|d| d.code.to_string()).collect()
    };
    let mismatch = "interface_end_mismatch".to_string();
    for right in ["end x : P1; end y : ~P2", "end x : ~P2; end y : P1"] {
        assert!(!codes(right, "").contains(&mismatch), "{right}");
    }
    for wrong in [
        "end x : P2; end y : ~P2",
        "end x : ~P1; end y : ~P2",
        "end x : P1; end y : ~P1",
        "end x : P1; end y : P2",
        "end x : ~P1; end y : P1",
        "end x : P2; end y : P1",
        "end x : ~P2; end y : P2",
        "end x : ~P2; end y : ~P1",
    ] {
        assert!(codes(wrong, "").contains(&mismatch), "{wrong}");
        // What is not decided yet is not wrong yet.
        assert!(!codes(wrong, "@tbd(\"later\")").contains(&mismatch));
    }
}

/// `core.` and the way to a port of a part of the core, however deep.
#[test]
fn a_feature_connects_to_the_parts_of_its_core() {
    let connected = |to: &str| {
        check(&format!(
            "pkg M (layer: modules) {{ port Pt {{}} module A {{ port p : ~Pt }}
               module D {{ port o : Pt }} module W {{ part a : A }} }}
             pkg C (layer: core) {{ import M::* core Base {{ part w : W; part a : A; port own : ~Pt }} }}
             pkg F (layer: features) {{ import M::* import C::*
               feature X (core: Base) {{ part d : D; connect d.o -> {to} }} }}"
        ))
    };
    for there in ["core.a.p", "core.w.a.p"] {
        let report = connected(there);
        assert!(report.ok, "{there}: {:#?}", report.diagnostics);
    }
    for nowhere in ["core.own", "core.w.p", "core"] {
        assert!(!connected(nowhere).ok, "{nowhere}");
    }
}

#[test]
fn a_calc_that_calls_itself_deep_in_a_formula_is_found() {
    for formula in [
        "if x > 1.0 then f(x) else 1.0",
        "if x > 1.0 then 1.0 else f(x)",
        "if f(x) > 1.0 then 1.0 else x",
        "-f(x)",
        "1.0 + f(x)",
        "f(x) * 2.0",
        "abs(f(x))",
    ] {
        refused(&format!("calc f(x: 1) -> 1 {{ {formula} }}"), "calc_cycle");
    }
}

#[test]
fn a_state_waits_for_a_time() {
    let state = |after: &str| {
        format!(
            "state S on W {{ initial A; mode A; mode B; after {after} from A -> B }}
            part W {{ attr d = 5.0 [s]; attr k = 5.0 [K]; exhibit S }}"
        )
    };
    accepted(&state("target.d"));
    let d = refused(&state("5.0"), "after_wrong_unit");
    assert!(d.problem.contains("has no time unit"), "{}", d.problem);
    refused(&state("target.k"), "after_wrong_unit");
}

/// Text, truth and a value of an enumeration have no unit, and a number below zero is a number.
#[test]
fn a_value_that_is_not_computed_has_no_unit_to_check() {
    accepted(
        "enum E { a; b } part S { attr e : E = E::a; attr s : String = \"x\"; attr t = \"x\"
           attr b : Boolean = true; attr c = false; attr m = -5.0 [W] }",
    );
    for number in ["5.0", "-5.0"] {
        let body = format!("req R \"R\" {{ attr a = 1.0 [W]; attr l = {number}; require a >= l }}");
        refused(&body, "mixed_units_constraint");
    }
}

/// `satisfy` of a requirement on `attributes`, by a part of 1 kg and 1 W.
fn satisfied(attributes: &str, bind: &str) -> MicroReport {
    check(&format!(
        "pkg P {{ part M {{ attr m = 1.0 [kg] @role(mass); attr p = 1.0 [W] @role(power) }}
           req R \"R\" on M {{ {attributes}; require a <= l }}
           part N :> M {{ satisfy R id: \"R\" {bind} }} }}"
    ))
}

#[test]
fn a_requirement_that_no_value_reaches_is_told() {
    let is_told = |attributes: &str, bind: &str| {
        let report = satisfied(attributes, bind);
        assert!(report.ok, "{:#?}", report.diagnostics);
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "not_linked" && d.fix.contains("(bind a = <value of the part>)"))
    };
    let plain = "attr a = 0.0 [kg]; attr l = 9.0 [kg]";
    assert!(is_told(plain, ""));
    assert!(!is_told(plain, "(bind a = m)"));
    assert!(!is_told("attr a [kg] @evidence; attr l = 9.0 [kg]", ""));
    // Measured, but not what is limited.
    assert!(is_told(&format!("{plain}; attr o [kg] @evidence"), ""));
    // One mistake is told once.
    let wrong = check(
        "pkg P { part M { attr m = 1.0 [kg] } req R \"R\" on M { attr l = 9.0 [kg]; require subject.m <= l }
           part N :> M { satisfy R id: \"R\" } }",
    );
    assert_eq!(wrong.diagnostics.len(), 1, "{:#?}", wrong.diagnostics);
}

#[test]
fn a_budget_is_in_the_unit_of_what_it_sums() {
    for (budget, right, wrong) in [
        ("mass", "g", "W"),
        ("power", "W", "kg"),
        ("waste_heat", "W", "kg"),
        ("latency", "s", "kg"),
    ] {
        let of = |unit: &str| {
            let attributes = format!("attr a = 0.0 [{unit}]; attr l = 9.0 [{unit}]");
            satisfied(&attributes, &format!("(bind a = budget({budget}))"))
        };
        assert!(of(right).ok, "{budget}: {:#?}", of(right).diagnostics);
        let report = of(wrong);
        let [d] = &report.diagnostics[..] else {
            panic!("{budget}: {:#?}", report.diagnostics);
        };
        assert_eq!(d.code, "bad_bind_dimension", "{budget}");
    }
}
