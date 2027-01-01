//! Requirements that read the values of their subject: `uav.mass <= 42.0 [kg]`.

/// What the audit says of `R-1`, which asks for `condition` of the `Drone` `uav`, in a model with
/// `design`.
fn audited(condition: &str, design: &str) -> Vec<String> {
    let text = format!(
        "package P {{
    private import ScalarValues::*;
    private import SI::*;
    requirement def <'R-1'> Light {{
        subject uav : Drone;
        {condition}
    }}
    part def Drone {{
        attribute mass : Real default 50.0 [kg];
        attribute isRaining : Boolean default true;
        part battery : Battery;
    }}
    part def Battery {{ attribute mass : Real default 10.0 [kg]; }}
    {design}
}}"
    );
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &text);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let report = sysml_analyze::audit_model("m", &lifted.model, None);
    let found = report.findings.iter();
    let found = found.filter(|f| f.rule.starts_with("requirement-"));
    found
        .map(|f| format!("{}: {}", f.rule, f.message))
        .collect()
}

const LIMIT: &str = "require constraint { uav.mass <= 42.0 [kg] }";
const HEAVY: &str = "part def Heavy :> Drone { satisfy Light; }";
const LIGHT: &str = "part def Small :> Drone {
        attribute :>> mass = 40.0 [kg];
        satisfy Light;
    }";

#[track_caller]
fn fails(condition: &str, design: &str, words: &[&str]) {
    let found = audited(condition, design);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].starts_with("requirement-fails"), "{found:#?}");
    for word in words {
        assert!(found[0].contains(word), "no {word} in {found:#?}");
    }
}

#[track_caller]
fn passes(condition: &str, design: &str) {
    assert_eq!(audited(condition, design), Vec::<String>::new());
}

#[test]
fn a_part_that_is_too_heavy_does_not_meet_the_limit() {
    fails(LIMIT, HEAVY, &["Heavy", "8"]);
    passes(LIMIT, LIGHT);
}

#[test]
fn a_part_of_the_subject_counts_too() {
    let of_battery =
        |limit: &str| format!("require constraint {{ uav.battery.mass <= {limit} [kg] }}");
    fails(&of_battery("9.0"), HEAVY, &["Heavy"]);
    passes(&of_battery("11.0"), HEAVY);
}

#[test]
fn a_usage_satisfies_with_its_own_values() {
    let usage = |mass: &str| {
        format!("part x : Drone {{ attribute :>> mass = {mass} [kg]; satisfy Light; }}")
    };
    fails(LIMIT, &usage("43.0"), &["x"]);
    passes(LIMIT, &usage("41.0"));
    let by = |mass: &str| {
        format!("part x : Drone {{ attribute :>> mass = {mass} [kg]; }} satisfy Light by x;")
    };
    fails(LIMIT, &by("43.0"), &["x"]);
    passes(LIMIT, &by("41.0"));
}

/// Nothing says that it satisfies the requirement, but the subject has the values.
#[test]
fn the_subject_is_judged_without_a_satisfy() {
    fails(LIMIT, "", &["`Drone` does not meet"]);
    passes("require constraint { uav.mass <= 60.0 [kg] }", "");
}

#[test]
fn a_requirement_asks_for_nothing_where_it_does_not_apply() {
    let when = |condition: &str| format!("assume constraint {{ {condition} }} {LIMIT}");
    fails(&when("uav.isRaining"), HEAVY, &["Heavy"]);
    passes(&when("not uav.isRaining"), HEAVY);
}

#[test]
fn a_requirement_on_its_subject_is_linked_to_the_design() {
    let text = format!(
        "package P {{
    requirement def <'R-1'> Light {{ subject uav : Drone; {LIMIT} }}
    part def Drone {{ attribute mass : Real default 50.0 [kg]; }}
    {HEAVY}
}}"
    );
    let model = sysml_lift::lift_sysml_source("m.sysml", &text).model;
    let findings = sysml_analyze::lint_model("m", &model).findings;
    for code in ["paper_satisfy", "tautological_requirement"] {
        assert!(findings.iter().all(|f| f.code != code), "{code}");
    }
}

/// `Drone::mass` is the value of the part that has it, and not of one that only has the same name.
#[test]
fn a_value_named_with_its_owner() {
    let design = |value: &str| {
        format!(
            "part def Small :> Drone {{
        attribute base : Real default 40.0 [kg];
        attribute :>> mass = {value};
        satisfy Light;
    }}"
        )
    };
    passes(LIMIT, &design("Small::base"));
    passes(LIMIT, &design("Drone::base"));
    let found = audited(LIMIT, &design("Battery::base"));
    assert!(found[0].contains("unresolved reference"), "{found:#?}");
}
