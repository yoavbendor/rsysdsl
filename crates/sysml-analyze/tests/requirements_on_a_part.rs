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

/// Wherever the part stands and wherever the `satisfy` does, the values of that part count.
#[test]
fn a_part_is_judged_wherever_it_stands() {
    for design in [
        "part def Own :> Drone { KG satisfy Light; } part own : Own;",
        "part def Own :> Drone { KG satisfy Light; } part def Fleet { part row { part own : Own; } }",
        "part own : Drone { KG satisfy Light; }",
        "part own : Drone { KG } satisfy Light by own;",
        "part def Own :> Drone { KG } satisfy Light by Own;",
        "package Deep { part own : Drone { KG satisfy Light; } }",
        "package Deep { part own : Drone { KG } satisfy Light by own; }",
        "package Deep { part def Own :> Drone { KG } } satisfy Light by Deep::Own;",
        "part def Fleet { part own : Drone { KG satisfy Light; } }",
        "part def Fleet { part row { part own : Drone { KG satisfy Light; } } }",
        "part fleet { part own : Drone { KG satisfy Light; } }",
        "part fleet { part own : Drone { KG } } satisfy Light by fleet.own;",
        "part fleet { part own : Drone { KG } satisfy Light by own; }",
        "requirement light : Light; part own : Drone { KG satisfy light; }",
        "requirement light : Light; part def Own :> Drone { KG satisfy light; }",
        "package Needs { requirement light : Light; } part def Own :> Drone { KG satisfy Needs::light; }",
        "package Deep { requirement light : Light; part def Own :> Drone { KG satisfy light; } }",
        "requirement light : Light; part own : Drone { KG } satisfy light by own;",
        "requirement both { requirement light : Light; } part own : Drone { KG satisfy light; }",
        "part def Own :> Drone { KG requirement light : Light; satisfy light; }",
        "part own : Drone { KG } requirement light : Light { satisfy Light by own; }",
        "part def own :> Drone; part own : own { KG satisfy Light; }",
        "part own : Drone { KG requirement light : Light; satisfy light; }",
    ] {
        let with = |kg: &str| design.replace("KG", &format!("attribute :>> mass = {kg} [kg];"));
        let found = audited(LIMIT, &with("43.0"));
        assert_eq!(found.len(), 1, "{design}: {found:#?}");
        assert!(found[0].starts_with("requirement-fails"), "{found:#?}");
        let found = audited(LIMIT, &with("41.0"));
        assert!(found.is_empty(), "{design}: {found:#?}");
    }
}

/// A requirement in use may set values of its own; those of the definition stay for the rest.
#[test]
fn a_requirement_in_use_has_its_own_values() {
    let condition =
        "attribute limit : Real default 42.0 [kg]; attribute spare : Real default 1.0 [kg];
        require constraint { uav.mass + spare <= limit }";
    for (own, is_met) in [
        ("requirement light : Light;", false),
        ("requirement light : Light { attribute :>> limit = 51.0 [kg]; }", true),
        ("requirement light : Light { attribute :>> limit = 50.5 [kg]; }", false),
        ("requirement light : Light { attribute :>> limit = 50.5 [kg]; attribute :>> spare = 0.1 [kg]; }", true),
    ] {
        for design in [
            format!("{own} part def Own :> Drone {{ satisfy light; }}"),
            format!("{own} part own : Drone {{ satisfy light; }}"),
            format!("part def Own :> Drone {{ {own} satisfy light; }}"),
            format!("part own : Drone {{ {own} satisfy light; }}"),
            format!("requirement both {{ {own} }} part own : Drone {{ satisfy light; }}"),
            format!("requirement def Both {{ {own} }} part own : Drone {{ satisfy light; }}"),
            format!("package Deep {{ {own} part def Own :> Drone {{ satisfy light; }} }}"),
        ] {
            let found = audited(condition, &design);
            assert_eq!(found.is_empty(), is_met, "{design}: {found:#?}");
        }
    }
}

/// Two parts by one name for their requirement, each with a limit of its own.
#[test]
fn each_part_means_its_own_requirement() {
    let condition =
        "attribute limit : Real default 42.0 [kg]; require constraint { uav.mass <= limit }";
    let part = |name: &str, limit: f64| {
        format!(
            "part {name} : Drone {{ requirement light : Light {{ attribute :>> limit = {limit:?} [kg]; }}
             satisfy light; }}"
        )
    };
    let found = audited(
        condition,
        &[part("left", 60.0), part("right", 49.0)].concat(),
    );
    assert_eq!(
        found,
        ["requirement-fails: `right` does not meet `uav.mass <= limit`: misses by 1 kg"]
    );
    let found = audited(
        condition,
        &[part("left", 48.0), part("right", 60.0)].concat(),
    );
    assert_eq!(
        found,
        ["requirement-fails: `left` does not meet `uav.mass <= limit`: misses by 2 kg"]
    );
    // The name of a definition means the definition.
    let nested =
        "requirement both { requirement Light : Light { attribute :>> limit = 60.0 [kg]; } }
        part own : Drone { satisfy Light; }";
    assert_eq!(audited(condition, nested).len(), 1);
    // Two by one name in other requirements: none is guessed.
    let both = "requirement a { requirement light : Light { attribute :>> limit = 60.0 [kg]; } }
        requirement b { requirement light : Light { attribute :>> limit = 70.0 [kg]; } }
        part own : Drone { satisfy light; }";
    assert_eq!(audited(condition, both).len(), 1);
}
