//! Gate 1 — Rust Compile-Time Safety & Anti-Semantic-Leakage (`trybuild`).
//!
//! Proves that:
//! - Broken port polarity / mismatched port types fail `rustc`.
//! - Invalid cross-kind specialization (`part :> port`) fails `rustc`.
//! - Mismatched requirement IDs fail `rustc`.
//! - Non-action `perform` targets fail `rustc`.
//! - Non-existent state transition targets fail `rustc`.
//! - Hidden imperative `fn`, raw `impl`, or unannotated `struct` inside `#[sysml::package]` fail `rustc`.
//! - Unknown fields in `#[sysml::require_constraint(...)]` or `#[sysml::transition(..., guard = ...)]` fail `rustc`.
//! - Calling an opaque unmodeled Rust function inside `#[sysml::calc]` fails `rustc`.
//! - Unknown or OMG-unresolvable `#[sysml::attr(unit = ...)]` symbols fail `rustc`.
//! - Numeric attributes without a unit declaration, empty TBD reasons and a bare `custom_unit` fail `rustc` (S7.1).
//! - Product-line layering: core/feature parts that are not modules, `adapt` to a non-variant, a
//!   product feature of another core, unmet `requires`/`excludes`, and items in the wrong layer.
//! - Dimensionally inconsistent constraints and transition guards (e.g. `K` vs `W`) fail `rustc`.

#[test]
fn gate1_compile_time_safety() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/valid_system.rs");
    // Structural & traceability safety
    t.compile_fail("tests/ui/bad_port_polarity.rs");
    t.compile_fail("tests/ui/bad_values_field_without_form.rs");
    t.compile_fail("tests/ui/bad_values_enum_payload.rs");
    t.compile_fail("tests/ui/bad_values_unit_twice.rs");
    t.compile_fail("tests/ui/bad_type_text.rs");
    t.compile_fail("tests/ui/bad_port_mismatch.rs");
    t.compile_fail("tests/ui/bad_port_siblings.rs");
    t.compile_fail("tests/ui/bad_port_interface_end.rs");
    t.compile_fail("tests/ui/bad_specialization_kind.rs");
    t.compile_fail("tests/ui/bad_requirement_id.rs");
    t.compile_fail("tests/ui/bad_perform_target.rs");
    t.compile_fail("tests/ui/bad_state_transition.rs");
    // Anti-semantic-leakage locks (Track A)
    t.compile_fail("tests/ui/hidden_fn_in_package.rs");
    t.compile_fail("tests/ui/hidden_impl_in_package.rs");
    t.compile_fail("tests/ui/unannotated_struct_in_package.rs");
    t.compile_fail("tests/ui/bad_constraint_field.rs");
    t.compile_fail("tests/ui/opaque_call_in_calc.rs");
    t.compile_fail("tests/ui/bad_guard_field.rs");
    t.compile_fail("tests/ui/action_unmodeled_step.rs");
    t.compile_fail("tests/ui/flow_wrong_item.rs");
    t.compile_fail("tests/ui/flow_wrong_field.rs");
    t.compile_fail("tests/ui/flow_wrong_path.rs");
    t.compile_fail("tests/ui/bind_wrong_type.rs");
    t.compile_fail("tests/ui/in_place_details.rs");
    t.compile_fail("tests/ui/usage_wrong_keys.rs");
    t.compile_fail("tests/ui/state_unmodeled_action.rs");
    t.compile_fail("tests/ui/transition_triggers.rs");
    // ISO 26262 safety contracts (Track C)
    t.compile_fail("tests/ui/bad_asil_decomposition.rs");
    t.compile_fail("tests/ui/missing_asil_independence.rs");
    // Phase 1 hierarchy & reuse contracts (abstract, redefines, variation, allocate)
    t.pass("tests/ui/valid_hierarchy.rs");
    t.compile_fail("tests/ui/bad_redefines_field.rs");
    t.compile_fail("tests/ui/bad_interface_no_ends.rs");
    // Product lines: modules -> product core + product features -> products (R1-R4, R6)
    t.pass("tests/ui/valid_product_line.rs");
    t.compile_fail("tests/ui/pl_core_part_not_module.rs");
    t.compile_fail("tests/ui/pl_adapt_not_variant.rs");
    t.compile_fail("tests/ui/pl_feature_of_other_core.rs");
    t.compile_fail("tests/ui/pl_requires_missing.rs");
    t.compile_fail("tests/ui/pl_requires_namesake.rs");
    t.compile_fail("tests/ui/pl_requires_variant_base_selected.rs");
    t.compile_fail("tests/ui/pl_excludes_selected.rs");
    t.compile_fail("tests/ui/pl_connect_bad_inherited.rs");
    t.compile_fail("tests/ui/pl_wrong_layer.rs");
    t.compile_fail("tests/ui/bad_item_redefines.rs");
    t.compile_fail("tests/ui/bad_variation_member.rs");
    // S1: compile-time unit & dimension safety
    t.compile_fail("tests/ui/bad_unit_symbol.rs");
    t.compile_fail("tests/ui/bad_unit_dimensionless.rs");
    // S7.1: every numeric attribute declares its unit; every escape hatch has a reason
    t.compile_fail("tests/ui/bad_missing_unit.rs");
    t.compile_fail("tests/ui/bad_action_parameter.rs");
    t.compile_fail("tests/ui/mixed_units_parameter.rs");
    // C1.1: budget role tags must match the attribute's dimension
    t.compile_fail("tests/ui/bad_budget_role_dimension.rs");
    t.compile_fail("tests/ui/bad_budget_role_latency_unit.rs");
    t.compile_fail("tests/ui/bad_budget_role_cost_unit.rs");
    t.compile_fail("tests/ui/bad_empty_tbd_reason.rs");
    t.compile_fail("tests/ui/bad_bare_custom_unit.rs");
    // S7.2: `tbd_value` and a default are mutually exclusive
    t.compile_fail("tests/ui/bad_tbd_value_with_default.rs");
    // S7.3: #[sysml::tbd] needs a reason and a known phase, and is never dropped silently
    t.compile_fail("tests/ui/bad_tbd_marker.rs");
    t.compile_fail("tests/ui/bad_tbd_no_reason.rs");
    t.compile_fail("tests/ui/bad_tbd_on_action.rs");
    // S7.4: a TBD channel still checks its field paths
    t.compile_fail("tests/ui/bad_tbd_channel_path.rs");
    // C3.1 / D6: requirement <-> design bindings are checked by rustc
    t.pass("tests/ui/valid_bind.rs");
    t.compile_fail("tests/ui/bad_bind_req_field.rs");
    t.compile_fail("tests/ui/bad_bind_design_path.rs");
    t.compile_fail("tests/ui/bad_bind_dimension.rs");
    t.compile_fail("tests/ui/bad_bind_unit_scale.rs");
    t.compile_fail("tests/ui/bad_bind_budget_role.rs");
    // C3.2 / D7: an aggregate needs an additive role
    t.compile_fail("tests/ui/bad_budget_aggregate_role.rs");
    t.compile_fail("tests/ui/bad_unit_not_in_omg.rs");
    t.compile_fail("tests/ui/bad_constraint_dimension.rs");
    t.compile_fail("tests/ui/bad_guard_dimension.rs");
    // Requirement subject & duplicate REQ_ID contracts
    t.compile_fail("tests/ui/bad_satisfy_subject.rs");
    t.compile_fail("tests/ui/bad_duplicate_req_id.rs");
    // A law moves a feature that exists, of a parameter that is there
    t.compile_fail("tests/ui/law_wrong_field.rs");
    // What stands after `after` is a time
    t.compile_fail("tests/ui/after_wrong_unit.rs");
}

/// Two units are converted where a factor leads from one to the other (`tests/one_unit.rs`). What is
/// refused: two dimensions, °C with K, and a whole number, which a factor would cut.
#[test]
fn mixed_units_do_not_compile() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/valid_units.rs");
    t.compile_fail("tests/ui/mixed_units_*.rs");
}

/// Rust drops the rest of a whole-number division and cuts a number in a cast. SysML does neither.
#[test]
fn numbers_that_rust_would_change_do_not_compile() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/valid_numbers.rs");
    t.compile_fail("tests/ui/whole_number_division.rs");
    t.compile_fail("tests/ui/lossy_cast.rs");
}
