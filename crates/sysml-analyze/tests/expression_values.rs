//! What an expression is: its number, its unit, and why nothing can be said.

use sysml_analyze::expr_eval::{Evaluator, MapScope, RequirementScope, Scope, Value};
use sysml_ir::{Model, PackageMember, RequirementDef};

/// The value of `text` where `u`, `v` and `w` have no value yet.
fn value(text: &str) -> Value {
    let open = |name: &str, value: Value| (name.to_string(), value);
    let scope = MapScope(
        [
            open("t", Value::Bool(Some(true), Vec::new())),
            open("f", Value::Bool(Some(false), Vec::new())),
            open("u", Value::Bool(None, vec!["no u".into()])),
            open("v", Value::Bool(None, vec!["no v".into(), "no u".into()])),
            open("w", Value::Unknown(vec!["no w".into()])),
            open("plain", Value::number(3.0, None)),
            open("count", Value::number(3.0, Some("1"))),
        ]
        .into(),
    );
    Evaluator::empty()
        .value_of(&text.into(), &scope)
        .unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn error(text: &str) -> String {
    let scope = MapScope::default();
    let value = Evaluator::empty().value_of(&text.into(), &scope);
    value.expect_err(text).to_string()
}

fn truth(value: Option<bool>, why: &[&str]) -> Value {
    Value::Bool(value, why.iter().map(|w| w.to_string()).collect())
}

/// Its number and its unit.
fn number(value: &Value) -> (Option<f64>, Option<&str>) {
    match value {
        Value::Num(n) => (n.value, n.unit.as_deref()),
        other => panic!("no number: {other:?}"),
    }
}

#[test]
fn and_and_or_with_what_is_not_known() {
    let (yes, no) = (truth(Some(true), &[]), truth(Some(false), &[]));
    let open = truth(None, &["no u"]);
    for (text, expected) in [
        ("t and t", &yes),
        ("t and f", &no),
        ("f and f", &no),
        ("f and u", &no),
        ("u and f", &no),
        ("t and u", &open),
        ("u and t", &open),
        ("u and u", &open),
        ("t or f", &yes),
        ("f or t", &yes),
        ("f or f", &no),
        ("t or u", &yes),
        ("u or t", &yes),
        ("f or u", &open),
        ("u or f", &open),
    ] {
        assert_eq!(&value(text), expected, "{text}");
    }
    // Each reason once.
    assert_eq!(value("u and v"), truth(None, &["no u", "no v"]));
}

#[test]
fn comparisons_at_the_limit() {
    for (text, expected) in [
        ("2 < 2", false),
        ("2 <= 2", true),
        ("2 > 2", false),
        ("2 >= 2", true),
        ("1 < 2", true),
        ("1 > 2", false),
        ("3 > 2", true),
        ("t == t", true),
        ("t == f", false),
        ("t != f", true),
    ] {
        assert_eq!(value(text), truth(Some(expected), &[]), "{text}");
    }
    assert_eq!(value("t == u"), truth(None, &["no u"]));
    assert_eq!(value("t == w"), truth(None, &["no w"]));
    assert_eq!(value("w != \"red\""), truth(None, &["no w"]));
}

/// A branch is taken as it is; where the condition is open, only what both say counts.
#[test]
fn an_if_of_something_other_than_numbers() {
    let (yes, no) = (truth(Some(true), &[]), truth(Some(false), &[]));
    let red = Value::Str("red".into());
    for (text, expected) in [
        ("if t ? t else f", &yes),
        ("if f ? t else f", &no),
        ("if t ? \"red\" else \"blue\"", &red),
        ("if f ? \"blue\" else \"red\"", &red),
        ("if u ? \"red\" else \"red\"", &red),
        (
            "if u ? \"red\" else \"blue\"",
            &Value::Unknown(vec!["no u".into()]),
        ),
        ("if u ? t else f", &truth(None, &["no u"])),
        ("if u ? v else v", &truth(None, &["no u", "no v"])),
    ] {
        assert_eq!(&value(text), expected, "{text}");
    }
    assert_eq!(value("if u ? t else t").truth(), Some(true));
    assert_eq!(value("if u ? f else f").truth(), Some(false));
}

#[test]
fn an_if_of_numbers() {
    assert_eq!(number(&value("if u ? 2 [g] else 2 [g]")).0, Some(2.0));
    assert_eq!(number(&value("if u ? 2 [g] else 3 [g]")).0, None);
    // The plain number is one in the unit of the other branch.
    assert_eq!(
        number(&value("if f ? 2 [g] else plain")),
        (Some(3.0), Some("g"))
    );
    assert_eq!(
        number(&value("if f ? 2 [g] else 3 [kg]")),
        (Some(3000.0), Some("g"))
    );
}

#[test]
fn the_unit_of_what_is_computed() {
    assert_eq!(number(&value("2 [kg] + 500 [g]")), (Some(2.5), Some("kg")));
    for plain in ["1 + 1", "count + count", "plain + plain"] {
        assert_eq!(number(&value(plain)).1, None, "{plain}");
    }
    // Of a root nothing says the unit, so it can stand beside any.
    assert_eq!(number(&value("sqrt(4 [m])")), (Some(2.0), None));
    assert_eq!(value("sqrt(4 [m]) <= 2 [s]").truth(), Some(true));
    // And so can a number in a unit that nobody knows.
    assert_eq!(value("1 [foo] <= 2 [m]").truth(), Some(true));
}

#[test]
fn an_error_says_what_is_wrong() {
    assert_eq!(
        error("1 [kg] <= 2 [m]"),
        "dimension error: `1 [kg]` <= `2 [m]`: kg vs m"
    );
    assert!(error("1 +").starts_with("parse error "));
    assert_eq!(error("mass"), "unresolved reference `mass`");
    assert!(error("area(1)").starts_with("call error: "));
    assert!(error("not 1").starts_with("type error: "));
}

const MODEL: &str = r#"package P {
    calc def Twice { in x : ScalarValues::Real; return : ScalarValues::Real = x * 2.0; }
    requirement def R {
        attribute low : ScalarValues::Real = -3.0;
        attribute high : ScalarValues::Real = 3.0;
        attribute cell : ScalarValues::Real = 2000.0 [g];
        attribute sum : ScalarValues::Real = cell + cell;
        attribute work : ScalarValues::Real = 2.0 [N] * 3.0 [m];
        attribute six : ScalarValues::Real = 2.0 * 3.0;
        attribute isOn : ScalarValues::Boolean;
    }
}"#;

fn model() -> Model {
    let lifted = sysml_lift::lift_sysml_source("m.sysml", MODEL);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let mut model = lifted.model;
    for member in &mut model.packages[0].members {
        if let PackageMember::RequirementDef(r) = member {
            for a in &mut r.attributes {
                match a.name.as_deref() {
                    Some("sum" | "six") => a.unit = Some("kg".into()),
                    Some("work") => a.unit = Some("J".into()),
                    _ => {}
                }
                a.is_evidence = a.name.as_deref() == Some("isOn");
            }
        }
    }
    model
}

fn requirement(model: &Model) -> &RequirementDef {
    let found = model.packages[0].members.iter().find_map(|m| match m {
        PackageMember::RequirementDef(r) => Some(r),
        _ => None,
    });
    found.unwrap()
}

#[test]
fn the_attributes_of_a_requirement() {
    let model = model();
    let ev = Evaluator::new(&model);
    let mut scope = RequirementScope::new(&model, requirement(&model));
    let of = |scope: &RequirementScope, name: &str| {
        scope.lookup(&[name.to_string()], &ev).unwrap().unwrap()
    };
    let truth =
        |scope: &RequirementScope, text: &str| ev.value_of(&text.into(), scope).unwrap().truth();
    assert_eq!(
        scope.attribute_names(),
        ["cell", "high", "isOn", "low", "six", "sum", "work"]
    );
    assert!(scope.is_evidence("isOn") && !scope.is_evidence("cell"));
    assert_eq!(scope.literal_of("low"), Some(-3.0));
    assert_eq!(scope.literal_of("cell"), Some(2000.0));
    assert_eq!(scope.literal_of("sum"), None);
    // A number without a unit is a count, and 100 [%] are 1.
    assert_eq!(truth(&scope, "low == -300 [%]"), Some(true));
    assert_eq!(truth(&scope, "high == 300 [%]"), Some(true));
    // What is computed has the unit that it is computed in, and a plain result has the declared one.
    assert_eq!(number(&of(&scope, "cell")), (Some(2000.0), Some("g")));
    assert_eq!(truth(&scope, "sum == 4 [kg]"), Some(true));
    assert_eq!(number(&of(&scope, "six")), (Some(6.0), Some("kg")));
    assert_eq!(truth(&scope, "six == 6000 [g]"), Some(true));

    // The declared symbol, where it is the same unit.
    assert_eq!(number(&of(&scope, "work")), (Some(6.0), Some("J")));

    // A value of the design.
    for (is_on, number) in [(false, 0.0), (true, 1.0), (true, 2.0)] {
        scope.set_value("isOn", Value::number(number, None));
        assert_eq!(of(&scope, "isOn").truth(), Some(is_on));
    }
    scope.set_value("cell", Value::number(3.0, Some("kg")));
    assert_eq!(number(&of(&scope, "cell")), (Some(3000.0), Some("g")));
    scope.set_value("high", Value::number(50.0, Some("%")));
    assert_eq!(number(&of(&scope, "high")), (Some(50.0), Some("%")));
}

/// Calls one after the other do not nest.
#[test]
fn a_calculation_can_be_called_often() {
    let model = model();
    let ev = Evaluator::new(&model);
    for _ in 0..200 {
        let value = ev.value_of(&"Twice(2.0)".into(), &MapScope::default());
        assert_eq!(value.unwrap().as_f64(), Some(4.0));
    }
}
