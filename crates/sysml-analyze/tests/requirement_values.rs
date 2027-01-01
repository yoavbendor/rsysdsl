//! What the attributes of a requirement are when it is evaluated: their type, their value, and
//! which definition decides when one specializes another.

use sysml_analyze::expr_eval::{evaluate_constraint, AttrKind, Evaluator, RequirementScope};
use sysml_ir::{Model, PackageMember, RequirementDef, Verdict};

const REQS: &str = r#"package Reqs {
    package Deep {
        requirement def Base {
            attribute limit : Real default 100.0 [W];
            attribute margin : Real default 5.0 [W];
            attribute mass : Integer;
            attribute ratio : Integer;
            attribute share : Integer;
        }
    }
    requirement def Derived :> Deep::Base {
        attribute :>> margin {
            @TbdMetadata::TBD { category = "value"; reason = "not measured"; }
        }
        attribute locked : ScalarValues::Boolean;
        attribute doors : ScalarValues::Integer;
        attribute seats : Natural;
        attribute wheels : Positive;
        attribute :>> mass : ScalarValues::Real;
        attribute :>> ratio : Rational;
        attribute :>> share : Number;
        attribute mode : Mode;
    }
}"#;

fn model() -> Model {
    let lifted = sysml_lift::lift_sysml_source("m.sysml", REQS);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    lifted.model
}

fn derived(model: &Model) -> &RequirementDef {
    let mut members = model.packages.iter().flat_map(|p| &p.members);
    let found = members.find_map(|m| match m {
        PackageMember::RequirementDef(r) if r.name == "Derived" => Some(r),
        _ => None,
    });
    found.unwrap()
}

#[test]
fn an_attribute_has_the_kind_of_its_type() {
    let model = model();
    let scope = RequirementScope::new(&model, derived(&model));
    for (name, kind) in [
        ("locked", AttrKind::Bool),
        ("doors", AttrKind::Int),
        ("seats", AttrKind::Int),
        ("wheels", AttrKind::Int),
        // Whole numbers in the one it specializes.
        ("mass", AttrKind::Real),
        ("ratio", AttrKind::Real),
        ("share", AttrKind::Real),
    ] {
        assert_eq!(scope.kind_of(name), Some(kind), "{name}");
    }
}

#[test]
fn a_number_for_something_true_or_false_is_true_unless_it_is_zero() {
    let model = model();
    let mut scope = RequirementScope::new(&model, derived(&model));
    let is_locked = |scope: &RequirementScope| {
        evaluate_constraint(&Evaluator::new(&model), &"locked".into(), scope).verdict
    };
    scope.set("locked", 1.0);
    assert_eq!(is_locked(&scope), Verdict::Pass);
    scope.set("locked", 0.0);
    assert_eq!(is_locked(&scope), Verdict::Fail);
}

#[test]
fn a_requirement_has_the_values_of_the_one_it_specializes_in_an_inner_package() {
    let model = model();
    let scope = RequirementScope::new(&model, derived(&model));
    let verdict =
        |formula: &str| evaluate_constraint(&Evaluator::new(&model), &formula.into(), &scope);
    assert_eq!(verdict("limit <= 100.0 [W]").verdict, Verdict::Pass);
    // Open again in the derived one: the value of the base does not count.
    let open = verdict("margin <= 100.0 [W]");
    assert_eq!(open.verdict, Verdict::Unknown);
    assert!(open.reasons[0].contains("tbd_value"), "{:?}", open.reasons);
}

/// `mode == Mode::Off` is true or false, or unknown as long as nothing says the mode.
#[test]
fn a_value_of_an_enumeration() {
    let text = r#"package P {
        package Inner { enum def Mode { enum Off; enum On; } }
        requirement def R {
            attribute mode : Inner::Mode = Inner::Mode::On;
            attribute open : Inner::Mode;
            attribute color : ScalarValues::String;
            attribute size : Real = 3.0;
        }
    }"#;
    let lifted = sysml_lift::lift_sysml_source("m.sysml", text);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let model = lifted.model;
    let mut members = model.packages.iter().flat_map(|p| &p.members);
    let req = members.find_map(|m| match m {
        PackageMember::RequirementDef(r) => Some(r),
        _ => None,
    });
    let scope = RequirementScope::new(&model, req.unwrap());
    let evaluator = Evaluator::new(&model);
    for (constraint, verdict) in [
        ("mode == Mode::On", Verdict::Pass),
        ("mode == Inner::Mode::On", Verdict::Pass),
        ("mode == Mode::Off", Verdict::Fail),
        ("mode != Mode::Off", Verdict::Pass),
        ("open == Mode::Off", Verdict::Unknown),
        ("Mode::Off != open", Verdict::Unknown),
        ("color == \"red\"", Verdict::Unknown),
        ("mode == Mode::Idle", Verdict::Error),
        ("mode == Made::On", Verdict::Error),
        ("size == Mode::On", Verdict::Error),
    ] {
        let outcome = evaluate_constraint(&evaluator, &constraint.into(), &scope);
        assert_eq!(outcome.verdict, verdict, "{constraint}: {outcome:?}");
    }
}
