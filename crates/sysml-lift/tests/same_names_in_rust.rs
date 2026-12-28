//! As `same_names`, through Rust that `rustc` compiles: a file of its own, because it is slow.

mod common;

use sysml_ir::Model;

const TWO_MOTORS: &str =
    include_str!("../../../docs/plans/2026-12-25-architecture/probes/two_motors.sysml");

/// `source` read beside the tool's library, which is then taken out again.
fn model(source: &str) -> Model {
    let library = sysml_emit::emit_model(&Model::new(sysml_std::std_packages()));
    let units = [
        ("m.sysml".into(), source.into()),
        ("library.sysml".into(), library),
    ];
    let report = sysml_lift::lift_sysml_units(&units);
    assert_eq!(report.parse_errors, Vec::<String>::new());
    let mut model = report.model;
    model.packages.retain(|p| !p.name.starts_with("SysmlStd"));
    model
}

/// The Rust that the lifter writes compiles and is the same model: each field has the type of its
/// own package.
#[test]
fn the_rust_of_a_model_with_shared_names_is_the_same_model() {
    let own = model(TWO_MOTORS);
    let options = sysml_lift::CodegenOptions {
        emit_main_emitter: true,
        ..Default::default()
    };
    let rust = sysml_lift::generate_rust_dsl(&own, &options);
    assert!(rust.contains("pub big: crate::right::Motor,"), "{rust}");
    assert_eq!(
        common::run_generated("same_names", &rust),
        // The generated crate has the line `sysml_checks!`; the text it was made from has no mark.
        sysml_emit::emit_model(&own.with_checks())
    );
}

/// Every kind of definition and every way to refer to one, through Rust that `rustc` compiles.
/// SysML to Rust, compiled and run, and back to SysML.
fn survives_rust(name: &str, source: &str) {
    let model = model(source);
    let options = sysml_lift::CodegenOptions {
        emit_main_emitter: true,
        ..Default::default()
    };
    let (rust, dropped) = sysml_lift::generate_rust_dsl_with_drops(&model, &options);
    assert!(dropped.is_empty(), "{dropped:#?}");
    let unit = |text: String| [(format!("{name}.sysml"), text)];
    let before = unit(sysml_emit::emit_model(&model));
    let after = unit(common::run_generated(name, &rust));
    let diff = sysml_lift::compare_sysml_roundtrip(&before, &after);
    assert!(diff.lossless, "{diff:#?}\n{}", after[0].1);
}

#[test]
fn definitions_of_every_kind_keep_their_meaning_in_rust() {
    let source = include_str!("models/same_names.sysml");
    survives_rust("same_names_everywhere", source);
}

#[test]
fn definitions_in_nested_packages_keep_their_meaning_in_rust() {
    let source = include_str!("models/same_names_nested.sysml");
    survives_rust("same_names_nested", source);
}

#[test]
fn definitions_inside_a_part_keep_their_meaning_in_rust() {
    let source = include_str!("models/inner_definitions.sysml");
    survives_rust("inner_definitions", source);
}

/// `Shop` does not import `House`: the SysML must have the full names, in Rust it is a `use`.
#[test]
fn a_type_of_a_package_that_is_not_imported_keeps_its_path() {
    let source = "package House { part def Lamp; }
        package Shop { part shown : House::Lamp; part def Red :> House::Lamp; }";
    survives_rust("not_imported", source);
}
