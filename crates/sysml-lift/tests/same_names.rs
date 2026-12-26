//! Two definitions with the same name in different packages are two definitions, in every
//! analysis. The models are those that gave wrong results in the architecture review of 2026-12-25.

mod common;

use sysml_analyze::budget::BudgetLimits;
use sysml_ir::Model;
use sysml_ir::Verdict;

const TWO_MOTORS: &str =
    include_str!("../../../docs/plans/2026-12-25-architecture/probes/two_motors.sysml");
const TWO_FORMULAS: &str =
    include_str!("../../../docs/plans/2026-12-25-architecture/probes/two_formulas.sysml");
const LIKE_LIBRARY: &str =
    include_str!("../../../docs/plans/2026-12-25-architecture/probes/named_like_library.sysml");

fn lift(sources: &[&str]) -> sysml_lift::LiftReport {
    let unit = |(i, s): (usize, &&str)| (format!("{i}.sysml"), s.to_string());
    let mut units: Vec<_> = sources.iter().enumerate().map(unit).collect();
    let library = Model::new(sysml_std::std_packages());
    units.push(("library.sysml".into(), sysml_emit::emit_model(&library)));
    sysml_lift::lift_sysml_units(&units)
}

fn model(source: &str) -> Model {
    let report = lift(&[source]);
    assert_eq!(report.parse_errors, Vec::<String>::new());
    report.model
}

/// The model with its packages in the other order: no result may depend on it.
fn both_orders(source: &str) -> [Model; 2] {
    let first = model(source);
    let mut second = first.clone();
    second.packages.reverse();
    [first, second]
}

fn mass(model: &Model) -> f64 {
    sysml_analyze::budget::analyze_budgets(model, &BudgetLimits::default())
        .mass
        .total
}

#[test]
fn each_motor_has_its_own_mass() {
    for m in both_orders(TWO_MOTORS) {
        assert_eq!(mass(&m), 101.0);
    }
}

#[test]
fn a_definition_named_like_the_library_one_it_specializes_counts() {
    for m in both_orders(LIKE_LIBRARY) {
        assert_eq!(mass(&m), 12.0);
    }
}

#[test]
fn each_requirement_uses_its_own_formula() {
    for m in both_orders(TWO_FORMULAS) {
        let evaluations = sysml_analyze::audit::evaluate_requirements(&m);
        let verdicts: Vec<_> = evaluations.iter().map(|e| e.verdict).collect();
        assert_eq!(verdicts, [Verdict::Fail, Verdict::Fail], "{evaluations:#?}");
    }
}

#[test]
fn satisfying_one_requirement_does_not_satisfy_its_namesake() {
    for m in both_orders(TWO_MOTORS) {
        let matrix = sysml_analyze::trace::build_trace_matrix("m", &m, None);
        let by = |id: &str| {
            let row = matrix.rows.iter().find(|r| r.req_id == id);
            row.expect("a row").satisfied_by.clone()
        };
        assert_eq!(by("L-1"), ["Left::Motor"]);
        assert_eq!(by("R-1"), Vec::<String>::new());
    }
}

#[test]
fn a_name_that_can_mean_two_definitions_is_an_error_with_both_paths() {
    let both = "package Both { private import Left::*; private import Right::*;
        part def Plant { part m : Motor; } }";
    let errors = lift(&[TWO_MOTORS, both]).parse_errors;
    let expected = "`Motor` in `Both::Plant` can mean `Left::Motor` or `Right::Motor`: \
                    write the full name";
    assert_eq!(errors, [expected]);
}

/// Two packages with a `Motor`, and the package `Top` with `members`.
fn with_top(members: &str) -> sysml_lift::LiftReport {
    let source = format!(
        "package Left {{ part def Motor {{ doc /* Small. */ }} }}
         package Right {{ part def Motor {{ doc /* Big. */ }} part def Pump; }}
         package Top {{ {members} }}"
    );
    lift(&[&source])
}

/// The type of the part `m` of `Top::Plant`, as the analyses see it.
fn type_of_m(members: &str) -> String {
    let report = with_top(members);
    assert_eq!(report.parse_errors, Vec::<String>::new(), "{members}");
    let scoped = sysml_ir::scope::unique_names(&report.model);
    let top = scoped.model.packages.iter().find(|p| p.name == "Top");
    let is_plant = |m: &sysml_ir::PackageMember| match m {
        sysml_ir::PackageMember::PartDef(d) if d.name == "Plant" => {
            Some(d.parts[0].type_names[0].clone())
        }
        _ => None,
    };
    let found = top.expect("Top").members.iter().find_map(is_plant);
    scoped.readable(&found.expect("Plant"))
}

#[test]
fn a_short_name_means_what_sysml_says() {
    let plant = "part def Plant { part m : Motor; }";
    let one = |imports: &str| type_of_m(&format!("{imports} {plant}"));
    assert_eq!(one("private import Left::*;"), "Left::Motor");
    assert_eq!(one("private import Right::Motor;"), "Right::Motor");
    assert_eq!(one("private import Right::**;"), "Right::Motor");
    // Its own package comes before an import.
    assert_eq!(one("private import Left::*; part def Motor;"), "Top::Motor");
}

#[test]
fn a_name_from_no_import_is_an_error_only_when_several_have_it() {
    let errors = |m: &str| with_top(m).parse_errors;
    let motor = errors("part def Plant { part m : Motor; }");
    assert_eq!(motor.len(), 1, "{motor:?}");
    assert!(motor[0].contains("`Left::Motor` or `Right::Motor`"));
    assert!(errors("part def Plant { part m : Pump; }").is_empty());
}

/// The definitions that need another name, without the tool's library beside the model.
fn renamed(source: &str) -> Vec<String> {
    let model = sysml_lift::lift_sysml_source("m.sysml", source).model;
    let scoped = sysml_ir::scope::unique_names(&model);
    scoped.shared().map(String::from).collect()
}

#[test]
fn a_definition_of_the_library_keeps_its_name() {
    let mine = "package Mine { part def Motor; }";
    for library in [
        "package SysmlStdX { part def Motor; }",
        "package SysmlStdX { package Inner { part def Motor; } }",
        "library package SysmlStdX { package Inner { part def P { attribute def Motor; } } }",
    ] {
        assert_eq!(
            renamed(&format!("{library} {mine}")),
            ["Mine::Motor"],
            "{library}"
        );
    }
}

/// `SysmlStdNet::Bridge` without the library must not be taken for the `Bridge` of the model.
#[test]
fn a_definition_named_like_one_that_is_not_there_is_not_taken_for_it() {
    let of = |members: &str| renamed(&format!("package Net {{ part def Bridge; {members} }}"));
    let expected = ["Net::Bridge"];
    assert_eq!(of("part def Mine :> SysmlStdNet::Bridge;"), expected);
    assert_eq!(
        of("part def Mine { attribute a = SysmlStdNet::Bridge(1); }"),
        expected
    );
    for clear in [
        "part def Mine :> Net::Bridge;",
        "part def Mine :> SysmlStdNet::Router;",
        // A value of an enumeration that is there.
        "enum def Kind { enum Bridge; } part def Mine { attribute k = Kind::Bridge; }",
    ] {
        assert_eq!(of(clear), Vec::<String>::new(), "{clear}");
    }
    // One of the library itself is what is meant.
    assert_eq!(
        renamed("package SysmlStdNet { part def Bridge; } package A { part def B :> X::Bridge; }"),
        Vec::<String>::new()
    );
}

#[test]
fn a_definition_is_found_by_its_path() {
    let model = with_top("").model;
    let scoped = sysml_ir::scope::unique_names(&model);
    let new = scoped.name_of("Left::Motor");
    assert_ne!(new, "Left::Motor");
    assert_eq!(scoped.readable(new), "Left::Motor");
    assert_eq!(scoped.name_of("Pump"), "Pump");
}

/// The path stands in a report where the analysis wrote its own name for a definition: also at the
/// start of a line, after the package, as a key, and next to other marks.
#[test]
fn a_report_has_the_paths_of_the_names() {
    let m = model(TWO_MOTORS);
    let report = sysml_ir::scope::analyze(&m, |m| {
        let left = m.packages.iter().find(|p| p.name == "Left").unwrap();
        let names = left.members.iter().filter_map(|member| match member {
            sysml_ir::PackageMember::PartDef(d) if d.name.ends_with("Motor") => Some(&d.name),
            _ => None,
        });
        let name = names.last().unwrap();
        assert_ne!(name, "Motor");
        let text = format!("- a\n{name}.mass, Left::{name}; not my{name}");
        std::collections::BTreeMap::from([(name.clone(), text)])
    });
    let (key, text) = report.first_key_value().unwrap();
    assert_eq!(key, "Left::Motor");
    let start = "- a\nLeft::Motor.mass, Left::Motor; not my";
    assert!(text.starts_with(start), "{text}");
    assert!(!text.ends_with("Left::Motor"), "{text}");
}

/// Each module of the generated Rust imports what it uses of the others, and nothing else.
#[test]
fn a_module_imports_what_it_uses() {
    let report = lift(&[
        "package Parts { part def Motor; part def Fan; part def Screw; }
        package Car {
            part def Wheel;
            part def Axle { part w : Wheel; part m : Parts::Motor; }
            package Inside { part def Seat { part s : Parts::Screw; } }
        }",
    ]);
    let rust = sysml_lift::generate_rust_dsl(&report.model, &Default::default());
    let of_parts = |l: &&str| l.contains("use crate::parts::");
    let imports: Vec<_> = rust.lines().map(str::trim).filter(of_parts).collect();
    let expected = ["use crate::parts::Motor;", "use crate::parts::Screw;"];
    assert_eq!(imports, expected, "{rust}");
}

#[test]
fn an_analysis_of_a_prepared_model_changes_nothing_more() {
    let m = model(TWO_MOTORS);
    let once = sysml_ir::scope::unique_names(&m).model.into_owned();
    let twice = sysml_ir::scope::unique_names(&once);
    assert_eq!(*twice.model, once);
}

#[test]
fn a_requirement_is_found_by_short_name_name_or_path() {
    let m = model(TWO_MOTORS);
    let find = |query: &str| sysml_analyze::blast_radius::compute_blast_radius("m", &m, query);
    for query in ["L-1", "Left::Timely"] {
        let found = find(query);
        assert_eq!(found.satisfied_by, ["Left::Motor"], "{query}");
        assert_eq!(found.req_name.as_deref(), Some("Left::Timely"));
    }
    assert_eq!(find("Right::Timely").satisfied_by, Vec::<String>::new());
    let both = find("Timely").ambiguous_matches;
    assert_eq!(both, ["Left::Timely", "Right::Timely"]);
}

/// The Rust that the lifter writes compiles and is the same model: each field has the type of its
/// own package.
#[test]
fn the_rust_of_a_model_with_shared_names_is_the_same_model() {
    let m = model(TWO_MOTORS);
    let mut own = m.clone();
    own.packages.retain(|p| !p.name.starts_with("SysmlStd"));
    let options = sysml_lift::CodegenOptions {
        emit_main_emitter: true,
        ..Default::default()
    };
    let rust = sysml_lift::generate_rust_dsl(&own, &options);
    assert!(rust.contains("pub big: crate::right::Motor,"), "{rust}");
    assert_eq!(
        common::run_generated("same_names", &rust),
        sysml_emit::emit_model(&own)
    );
}

/// Two packages with an action `Stop` for their `Fan`.
const TWO_STOPS: &str = "
package Left {
    private import ScalarValues::*;
    part def Fan { attribute speed : Real = 1.0; }
    action def Stop { inout fan : Fan; assign fan.speed := 0.0; }
}
package Right {
    private import ScalarValues::*;
    part def Pump { attribute speed : Real = 5.0; }
    action def Stop { inout pump : Pump; assign pump.speed := 9.0; }
}";

#[test]
fn each_action_keeps_its_own_steps() {
    let rust = sysml_lift::generate_rust_dsl(&model(TWO_STOPS), &Default::default());
    let (left, right) = rust.split_once("pub mod right").expect("two modules");
    assert!(left.contains("fan.speed = 0.0;"), "{left}");
    assert!(right.contains("pump.speed = 9.0;"), "{right}");
}

/// Every kind of definition and every way to refer to one, through Rust that `rustc` compiles.
/// SysML to Rust, compiled and run, and back to SysML.
fn survives_rust(name: &str, source: &str) {
    let mut model = model(source);
    model.packages.retain(|p| !p.name.starts_with("SysmlStd"));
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
