//! Guardrail parity tests for `sysml-micro`:
//! - Full 4-layer product line (`power_tools_line` equivalent) passes strict OMG audit + all 4 product slices
//! - Multi-domain thermal/safety model (`use std`, ISO 26262, Horn logic, calc, action, state) passes strict OMG audit
//! - Transactional live patch commit and rollback
//! - 38 planted-bug refusal cases matching `rustc`'s compile-time error classes

use sysml_micro::MicroSession;

const POWER_TOOLS_LINE_MSYSML: &str = include_str!("fixtures/power_tools_line.msysml");

const THERMAL_SAFETY_MSYSML: &str = include_str!("fixtures/thermal_safety.msysml");

fn assert_refuses(case_name: &str, src: &str, expected_code: &str) {
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, false);
    assert!(
        !report.ok,
        "case `{case_name}` unexpectedly passed! expected `{expected_code}`"
    );
    let found = report.diagnostics.iter().any(|d| d.code == expected_code);
    assert!(
        found,
        "case `{case_name}` expected error `{expected_code}`, got: {:#?}",
        report.diagnostics
    );
    for d in &report.diagnostics {
        assert!(
            !d.fix.trim().is_empty(),
            "case `{case_name}` missing fix hint"
        );
    }
}

#[test]
fn power_tools_line_passes_strict_omg_audit_and_all_four_products() {
    let mut session = MicroSession::new();
    let report = session.apply_patch(POWER_TOOLS_LINE_MSYSML, true);
    assert!(
        report.ok,
        "power_tools_line failed:\n{:#?}\n\nSysML:\n{}",
        report.diagnostics,
        session.emit_sysml()
    );
    assert!(report.stdlib_audited);
    assert_eq!(report.product_count, 4);
    assert_eq!(report.error_count, 0);
}

#[test]
fn thermal_safety_model_passes_strict_omg_audit_and_exports_sysml_and_rust() {
    let mut session = MicroSession::new();
    let report = session.apply_patch(THERMAL_SAFETY_MSYSML, true);
    assert!(
        report.ok,
        "thermal_safety failed:\n{:#?}\n\nSysML:\n{}",
        report.diagnostics,
        session.emit_sysml()
    );
    assert!(report.stdlib_audited);
    assert!(session.emit_sysml().contains("package ThermalSystem"));
    let (rs, dropped) = session.emit_rust();
    assert!(dropped.is_empty(), "{dropped:#?}");
    assert!(rs.contains("HeaterCore") || rs.contains("thermal_system"));
}

#[test]
fn transactional_patch_commits_valid_and_rolls_back_invalid() {
    let mut session = MicroSession::new();
    let r0 = session.apply_patch(POWER_TOOLS_LINE_MSYSML, false);
    assert!(r0.ok, "{:#?}", r0.diagnostics);
    let r1 = session.apply_patch(
        "in pkg PowerToolsModules { set BatteryPack.mass = 0.45 [kg] }",
        false,
    );
    assert!(r1.ok, "{:#?}", r1.diagnostics);
    let committed_sysml = session.emit_sysml();
    assert!(committed_sysml.contains("0.45"));

    let bad_patch = "in pkg PowerToolsModules { set BatteryPack.mass = 0.50 [kN] }";
    let r2 = session.apply_patch(bad_patch, false);
    assert!(!r2.ok && r2.rolled_back);
    assert!(r2
        .diagnostics
        .iter()
        .any(|d| d.code == "bad_unit_not_in_omg"));
    assert_eq!(
        session.emit_sysml(),
        committed_sysml,
        "rollback must restore exact prior model"
    );
}

#[test]
fn all_38_rustc_equivalent_guardrails_refuse_planted_bugs() {
    // 1. missing_unit
    assert_refuses(
        "missing_unit",
        "pkg P { part A { attr m = 5.0 } }",
        "missing_unit",
    );
    // 2. bad_unit_not_in_omg
    assert_refuses(
        "bad_unit_not_in_omg",
        "pkg P { part A { attr f = 10.0 [kN] } }",
        "bad_unit_not_in_omg",
    );
    // 3. bad_unit_symbol
    assert_refuses(
        "bad_unit_symbol",
        "pkg P { part A { attr x = 1.0 [fooBar] } }",
        "bad_unit_symbol",
    );
    // 4. bad_tbd_no_reason
    assert_refuses(
        "bad_tbd_no_reason",
        "pkg P { part A { attr m = TBD(\"\") [kg] } }",
        "bad_tbd_no_reason",
    );
    // 5. bad_tbd_value_with_default
    assert_refuses(
        "bad_tbd_value_with_default",
        "pkg P { part A { attr m = TBD(\"open\") [kg] default 2.0 } }",
        "bad_tbd_value_with_default",
    );
    // 6. bad_tbd_marker
    assert_refuses(
        "bad_tbd_marker",
        "pkg P { part A { attr m = TBD(\"open\", by: someday) [kg] } }",
        "bad_tbd_marker",
    );
    // 7. bad_budget_role_dimension
    assert_refuses(
        "bad_budget_role_dimension",
        "pkg P { part A { attr m = 1.0 [W] @role(mass) } }",
        "bad_budget_role_dimension",
    );
    // 8. bad_specialization_kind
    assert_refuses(
        "bad_specialization_kind",
        "pkg P { port Pt {} part A :> Pt {} }",
        "bad_specialization_kind",
    );
    // 9. specialization_cycle
    assert_refuses(
        "specialization_cycle",
        "pkg P { part A :> B {} part B :> A {} }",
        "specialization_cycle",
    );
    // 10. bad_redefines_field
    assert_refuses(
        "bad_redefines_field",
        "pkg P { part Base { attr x = 1.0 [m] } part Sub :> Base { attr :>> nope = 2.0 [m] } }",
        "bad_redefines_field",
    );
    // 11. bad_variation_member
    assert_refuses(
        "bad_variation_member",
        "pkg P { part Base {} part Stranger {} variation V : Base { S: Stranger } }",
        "bad_variation_member",
    );
    // 12. E001
    assert_refuses("E001", "pkg P { port Pt {} part A { port p : Pt } part S { part a : A; connect a.p -> missing.p } }", "E001");
    // 13. bad_port_mismatch
    assert_refuses("bad_port_mismatch", "pkg P { port P1 {} port P2 {} part A { port p : P1 } part B { port q : ~P2 } part S { part a : A; part b : B; connect a.p -> b.q } }", "bad_port_mismatch");
    // 14. bad_port_polarity
    assert_refuses("bad_port_polarity", "pkg P { port Pt {} part A { port p : Pt } part B { port q : Pt } part S { part a : A; part b : B; connect a.p -> b.q } }", "bad_port_polarity");
    // 15. no_interface_ends
    assert_refuses("no_interface_ends", "pkg P { port Pt {} abstract interface Empty {} part A { port p : Pt } part B { port q : ~Pt } part S { part a : A; part b : B; connect a.p -> b.q via Empty } }", "no_interface_ends");
    // 16. interface_end_mismatch
    assert_refuses("interface_end_mismatch", "pkg P { port P1 {} port P2 {} interface I { end x : P2; end y : ~P2 } part A { port p : P1 } part B { port q : ~P1 } part S { part a : A; part b : B; connect a.p -> b.q via I } }", "interface_end_mismatch");
    // 17. mixed_units_constraint
    assert_refuses(
        "mixed_units_constraint",
        "pkg P { req R \"R1\" { attr p = 10.0 [W]; attr t = 2.0 [s]; require p <= t } }",
        "mixed_units_constraint",
    );
    // 18. mixed_units_guard
    assert_refuses("mixed_units_guard", "pkg P { item Ev {} part H { attr p = 10.0 [W]; attr t = 2.0 [s] } state S on H { initial A; mode A; mode B; on Ev from A -> B when p > t } }", "mixed_units_guard");
    // 19. mixed_units_calc
    assert_refuses(
        "mixed_units_calc",
        "pkg P { calc bad(p: W, t: s) -> W { p + t } }",
        "mixed_units_calc",
    );
    // 20. mixed_units_action
    assert_refuses("mixed_units_action", "pkg P { part H { attr p = 10.0 [W]; attr t = 2.0 [s] } action Bad(h: &mut H) { h.p = h.t } }", "mixed_units_action");
    // 21. after_wrong_unit
    assert_refuses(
        "after_wrong_unit",
        "pkg P { state S { initial A; mode A; mode B; after 5.0 [kg] from A -> B } }",
        "after_wrong_unit",
    );
    // 22. opaque_call_in_calc
    assert_refuses(
        "opaque_call_in_calc",
        "pkg P { calc bad(x: W) -> W { secret_fn(x) } }",
        "opaque_call_in_calc",
    );
    // 23. bad_state_transition
    assert_refuses(
        "bad_state_transition",
        "pkg P { item Ev {} state S { initial A; mode A; on Ev from A -> Ghost } }",
        "bad_state_transition",
    );
    // 24. state_unmodeled_action
    assert_refuses(
        "state_unmodeled_action",
        "pkg P { state S { initial A; mode A entry: MissingAct } }",
        "state_unmodeled_action",
    );
    // 25. bad_duplicate_req_id
    assert_refuses(
        "bad_duplicate_req_id",
        "pkg P { req R1 \"DUP-1\" {} req R2 \"DUP-1\" {} }",
        "bad_duplicate_req_id",
    );
    // 26. bad_requirement_id
    assert_refuses(
        "bad_requirement_id",
        "pkg P { req R1 \"ID-1\" {} part A { satisfy R1 id: \"ID-2\" } }",
        "bad_requirement_id",
    );
    // 27. bad_satisfy_subject
    assert_refuses("bad_satisfy_subject", "pkg P { part Subj {} part Other {} req R1 \"R1\" on Subj {} part B :> Other { satisfy R1 } }", "bad_satisfy_subject");
    // 28. bad_bind_dimension
    assert_refuses("bad_bind_dimension", "pkg P { part A { attr p = 5.0 [W] } req R1 \"R1\" on A { attr m = 1.0 [kg] } part B :> A { satisfy R1 (bind m = p) } }", "bad_bind_dimension");
    // 29. logic_contradiction
    assert_refuses("logic_contradiction", "pkg P { logic_fact f1 \"before(a, b)\" logic_fact f2 \"before(b, c)\" logic_rule r1 \"before(X, Y) && before(Y, Z) => before(X, Z)\" logic_rule r2 \"before(a, c) => false\" }", "logic_contradiction");
    // 30. bad_asil_decomposition
    assert_refuses("bad_asil_decomposition", "pkg P { req G \"G1\" @safety_goal(asil: AsilD, safe_state: \"Off\") {} part A {} part B {} part S @independent(a, b) @asil_decompose(goal: G, left: a(AsilB), right: b(AsilA)) { part a : A; part b : B } }", "bad_asil_decomposition");
    // 31. missing_asil_independence
    assert_refuses("missing_asil_independence", "pkg P { req G \"G1\" @safety_goal(asil: AsilD, safe_state: \"Off\") {} part A {} part B {} part S @asil_decompose(goal: G, left: a(AsilB), right: b(AsilB)) { part a : A; part b : B } }", "missing_asil_independence");
    // 32. pl_wrong_layer
    assert_refuses(
        "pl_wrong_layer",
        "pkg M (layer: modules) { product Bad {} }",
        "pl_wrong_layer",
    );
    // 33. pl_core_part_not_module
    assert_refuses("pl_core_part_not_module", "pkg M (layer: modules) { part NotMod {} } pkg C (layer: core) { import M::*; core Base { part x : NotMod } }", "pl_core_part_not_module");
    // 34. pl_adapt_not_variant
    assert_refuses("pl_adapt_not_variant", "pkg M (layer: modules) { module A {} module Unrelated {} } pkg C (layer: core) { import M::*; core Base { part a : A } } pkg Pr (layer: products) { import M::*; import C::*; product P (core: Base, adapt: { a = Unrelated }) {} }", "pl_adapt_not_variant");
    // 35. pl_excludes_selected
    assert_refuses("pl_excludes_selected", "pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base, excludes: [F2]) {} feature F2 (core: Base) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1, F2]) {} }", "pl_excludes_selected");
    // 36. pl_requires_missing
    assert_refuses("pl_requires_missing", "pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base) {} feature F2 (core: Base, requires: [F1]) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F2]) {} }", "pl_requires_missing");
    // 37. pl_requires_variant_base_selected
    assert_refuses("pl_requires_variant_base_selected", "pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base) {} feature F1v (variant_of: F1) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1, F1v]) {} }", "pl_requires_variant_base_selected");
    // 38. pl_connect_bad_inherited
    assert_refuses("pl_connect_bad_inherited", "pkg M (layer: modules) { port Pt {} module A { port p : ~Pt } } pkg C (layer: core) { import M::*; core Base { part a : A } } pkg F (layer: features) { import M::*; import C::*; feature F1 (core: Base) { part a : A; connect core.nope.p -> a.p } }", "pl_connect_bad_inherited");
}

#[test]
fn frozen_package_blocks_agent_tampering() {
    let mut session = MicroSession::new();
    let base = r#"
pkg Reqs {
  req MaxPower "P-1" {
    attr limit = 100.0 [W]
    attr actual = 50.0 [W]
    require actual <= limit
  }
}
pkg Design {
  part Unit {
    attr power = 50.0 [W]
  }
}
"#;
    assert!(session.apply_patch(base, false).ok);
    session.freeze_package("Reqs");
    assert!(session.is_frozen("Reqs"));
    assert!(!session.is_frozen("Design"));

    let before = session.emit_sysml();
    let tamper = session.apply_patch("in pkg Reqs { set MaxPower.limit = 999.0 [W] }", false);
    assert!(!tamper.ok);
    assert!(tamper
        .diagnostics
        .iter()
        .any(|d| d.code == "frozen_package"));
    assert_eq!(session.emit_sysml(), before);

    let ok_edit = session.apply_patch("in pkg Design { set Unit.power = 75.0 [W] }", false);
    assert!(ok_edit.ok);
}
