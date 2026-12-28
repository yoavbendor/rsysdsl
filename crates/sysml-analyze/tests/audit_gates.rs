//! What the audit lets through. One small model clears every gate; then one fault at a time, and each
//! has to stop it at the right phase, for its own reason and no other.

use sysml_analyze::audit::{apply_maturity, audit_model_with_lib, AuditReport};
use sysml_ir::{Model, Severity, TbdPhase, Verdict, VerificationReport, VerificationVerdict};

const LAMP: &str = "\
package Lamp {
    metadata def SafetyGoal {
        attribute asil;
        attribute safeState;
        attribute fttiMs;
    }
    state def Mode {
        entry; then lit;
        state lit;
        state dark;
        transition first lit then dark;
        transition first dark then lit;
    }
    requirement def <'R-1'> MaxMass {
        doc /* The lamp weighs at most two units. */
        attribute mass;
        attribute limit = 2.0;
        require constraint { mass <= limit }
    }
    requirement def <'R-2'> Dark {
        doc /* Without power the lamp is dark. */
        @SafetyGoal { asil = \"ASIL_B\"; safeState = \"dark\"; fttiMs = 100; }
        attribute seconds;
        require constraint { seconds <= 1.0 }
    }
    part def Lamp {
        attribute weight = 1.5;
        attribute delay = 0.5;
        exhibit state mode : Mode;
        satisfy requirement light : MaxMass { attribute :>> mass = weight; }
        satisfy requirement : Dark { attribute :>> seconds = delay; }
    }
}
";

fn read(text: &str) -> Model {
    let lifted = sysml_lift::lift_sysml_source("lamp.sysml", text);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    assert!(lifted.unsupported.is_empty(), "{:?}", lifted.unsupported);
    lifted.model
}

fn verdicts(of: &[(&str, &str, Verdict)]) -> VerificationReport {
    let one = |&(id, name, status): &(&str, &str, Verdict)| VerificationVerdict {
        req_id: id.into(),
        req_name: name.into(),
        status,
        scenario: "s".into(),
        satisfied_by: "Lamp".into(),
        evidence: serde_json::Value::Null,
        message: String::new(),
    };
    VerificationReport::from_verdicts("Lamp", of.iter().map(one).collect())
}

fn all_pass() -> VerificationReport {
    verdicts(&[("R-1", "", Verdict::Pass), ("", "Dark", Verdict::Pass)])
}

fn audit(text: &str, verified: Option<&VerificationReport>, strict: bool) -> AuditReport {
    audit_model_with_lib("lamp", &read(text), verified, None, strict)
}

fn change(from: &str, to: &str) -> String {
    assert!(LAMP.contains(from), "{from}");
    LAMP.replace(from, to)
}

#[test]
fn the_whole_model_clears_every_gate() {
    let report = audit(LAMP, Some(&all_pass()), true);
    assert!(report.ok, "{:?}", report.findings);
    assert_eq!(report.findings, []);
    assert_eq!(
        (report.total_requirements, report.satisfied_requirements),
        (2, 2)
    );
    assert_eq!(report.readiness.achieved_phase, TbdPhase::Release);
    assert_eq!(report.readiness.blockers_for_next_phase, [""; 0]);
}

#[test]
fn each_fault_stops_the_model_at_its_phase() {
    let tbd = |phase: &str| {
        let mark = "@TbdMetadata::TBD { category = \"value\"; reason = \"?\"; resolveBy = ";
        change(
            "attribute delay = 0.5;",
            &format!("attribute delay = 0.5 {{ {mark}\"{phase}\"; }} }}"),
        )
    };
    for (text, reached, blocker, rule) in [
        (
            change(
                "satisfy requirement : Dark { attribute :>> seconds = delay; }",
                "",
            ),
            TbdPhase::Concept,
            "1 orphan requirement(s): R-2 (Dark)",
            "orphan-requirement",
        ),
        (
            change("'R-2'", "'R-1'"),
            TbdPhase::Concept,
            "duplicate requirement ID(s) across model",
            "duplicate-requirement-id",
        ),
        (
            tbd("preliminary"),
            TbdPhase::Concept,
            "1 TBD(s) due by `preliminary`",
            "tbd-overdue",
        ),
        (
            change("{ attribute :>> seconds = delay; }", ";"),
            TbdPhase::Concept,
            "1 uncoupled requirement(s) (no bind/verify): R-2 (Dark)",
            "uncoupled-requirement",
        ),
        (
            change("require constraint { mass <= limit }", ""),
            TbdPhase::Concept,
            "1 prose-only leaf requirement(s): R-1 (MaxMass)",
            "prose-only-requirement",
        ),
        (
            "package Bare { part def Lamp; }".into(),
            TbdPhase::Concept,
            "model defines parts but zero requirements",
            "no-requirements",
        ),
        (
            tbd("detailed"),
            TbdPhase::Preliminary,
            "1 TBD(s) due by `detailed`",
            "tbd-overdue",
        ),
        (
            change("attribute mass;", "attribute mass = 2.0;"),
            TbdPhase::Preliminary,
            "1 hollow requirement(s): R-1 (MaxMass)",
            "hollow-requirement-strict",
        ),
        (
            change("safeState = \"dark\"", "safeState = \"cold\""),
            TbdPhase::Preliminary,
            "1 missing safe state(s): Lamp::Dark",
            "missing-safe-state",
        ),
        (
            tbd("release"),
            TbdPhase::Detailed,
            "1 open TBD(s) remain",
            "tbd-overdue",
        ),
    ] {
        let mut report = audit(&text, Some(&all_pass()), false);
        assert_eq!(report.readiness.achieved_phase, reached, "{blocker}");
        assert_eq!(report.readiness.blockers_for_next_phase, [blocker]);
        // At the maturity it does not reach, the audit fails when it is strict, and only then.
        let ok = report.ok;
        apply_maturity(&mut report, TbdPhase::Release, false);
        assert!(
            report.findings.iter().any(|f| f.rule == rule),
            "{rule}: {:?}",
            report.findings
        );
        assert_eq!(report.ok, ok);
        apply_maturity(&mut report, TbdPhase::Release, true);
        assert!(!report.ok, "{rule}");
    }
}

#[test]
fn a_release_needs_a_verdict_for_each_constrained_requirement() {
    use Verdict::{Fail, Pass, Unknown};
    let first = ("R-1", "MaxMass", Pass);
    for (second, open) in [
        (("R-2", "Dark", Pass), 0),
        (("R-2", "", Pass), 0),
        (("", "Dark", Pass), 0),
        (("R-2", "Dark", Fail), 1),
        (("R-2", "Dark", Unknown), 1),
        (("R-3", "Other", Pass), 1),
    ] {
        let report = audit(LAMP, Some(&verdicts(&[first, second])), false);
        assert_eq!(
            report.unverified_constrained_requirements.len(),
            open,
            "{second:?}"
        );
        assert_eq!(report.ok, open == 0);
        let reached = if open == 0 {
            TbdPhase::Release
        } else {
            TbdPhase::Detailed
        };
        assert_eq!(report.readiness.achieved_phase, reached);
    }
    // Without a report nothing is verified. That fails no audit, and clears no release.
    let report = audit(LAMP, None, true);
    assert!(report.ok);
    assert_eq!(
        report.readiness.unverified_at_release,
        ["R-2 (Dark)", "R-1 (MaxMass)"]
    );
    assert_eq!(
        report.readiness.blockers_for_next_phase,
        ["2 unverified constrained requirement(s): R-2 (Dark), R-1 (MaxMass)"]
    );
}

#[test]
fn a_strict_audit_fails_on_warnings() {
    // A type that nobody declares is a warning; a constraint over a name nobody declares an error in it.
    for (text, rule) in [
        (
            change(
                "attribute weight = 1.5;",
                "attribute weight : Nowhere = 1.5;",
            ),
            "openmbee:",
        ),
        (
            change("mass <= limit", "mass <= nothing"),
            "requirement-evaluation-error",
        ),
    ] {
        let severities = |strict| {
            let report = audit(&text, None, strict);
            let found = report.findings.iter().filter(|f| f.rule.starts_with(rule));
            (report.ok, found.map(|f| f.severity).collect::<Vec<_>>())
        };
        assert_eq!(severities(false), (true, vec![Severity::Warning]), "{rule}");
        assert_eq!(severities(true), (false, vec![Severity::Error]), "{rule}");
    }
    // The second alone, without a name that validation warns of.
    let report = audit(&change("mass <= limit", "limit <= true"), None, true);
    let rules: Vec<_> = report.findings.iter().map(|f| f.rule.as_str()).collect();
    assert_eq!(
        (report.ok, rules),
        (false, vec!["requirement-evaluation-error"])
    );
    // Text that does not parse fails any audit.
    let broken = [(
        "m.sysml".to_string(),
        "package P { part def ; ; }}".to_string(),
    )];
    let report =
        sysml_analyze::audit::audit_units_with_lib(&broken, &Model::default(), None, None, false);
    assert!(!report.ok && !report.validation_ok);
    assert!(report
        .findings
        .iter()
        .any(|f| f.severity == Severity::Error));
}

#[test]
fn verdicts_are_counted() {
    let requirement = |name: &str, constraint: &str| {
        format!("requirement def {name} {{ attribute x = 1.0; attribute y; require constraint {{ {constraint} }} }}\n")
    };
    let mut text = String::from("package P {\n");
    for (constraint, count) in [
        ("x < 2.0", 1),
        ("x > 2.0", 2),
        ("y > 2.0", 3),
        ("z > 2.0", 4),
    ] {
        for n in 0..count {
            text += &requirement(&format!("R{count}{n}"), constraint);
        }
    }
    let counts = audit(&(text + "}"), None, false).verification.requirements;
    assert_eq!(
        (counts.pass, counts.fail, counts.unknown, counts.error),
        (1, 2, 3, 4)
    );
}

#[test]
fn abstract_and_marked_requirements_may_be_prose() {
    let mark =
        "@TbdMetadata::TBD { category = \"value\"; reason = \"?\"; resolveBy = \"release\"; }";
    for (keyword, body, prose) in [("", "", 1), ("abstract ", "", 0), ("", mark, 0)] {
        let text = format!("package P {{ {keyword}requirement def R {{ doc /* why */ {body} }} }}");
        let found = audit(&text, None, false)
            .readiness
            .prose_only_leaf_requirements;
        assert_eq!(found.len(), prose, "{keyword}{body}");
    }
}

#[test]
fn a_library_defines_neither_requirements_nor_parts_of_the_model() {
    let body = "requirement def R; part def Q; calc def C { return : Real = 1.0; } calc def D { return : Real = 2.0; }";
    for (package, own) in [
        ("package P", true),
        ("library package P", false),
        ("library package L { package P", false),
    ] {
        let end = if package.contains('{') { "} }" } else { "}" };
        let report = audit(&format!("{package} {{ {body} {end}"), None, false);
        assert_eq!(
            (report.total_requirements, report.total_calcs),
            (usize::from(own), 2),
            "{package}"
        );
    }
    for (package, missing) in [
        ("package P", true),
        ("library package P", false),
        ("package SysmlStdX", false),
    ] {
        let report = audit(&format!("{package} {{ part def Q; }}"), None, false);
        assert_eq!(report.readiness.zero_requirements, missing, "{package}");
    }
}

/// What an audit says of requirements that are not met: of a design they fail a strict audit, and
/// only that one.
fn failures(text: &str) -> Vec<(String, String)> {
    let found = |strict| {
        let report = audit(text, None, strict);
        let rules = ["requirement-fails", "requirement-not-judged"];
        let found = report.findings.into_iter();
        let found: Vec<_> = found.filter(|f| rules.contains(&f.rule.as_str())).collect();
        let errors = found.iter().filter(|f| f.severity == Severity::Error);
        assert_eq!(report.ok, errors.count() == 0, "{found:?}");
        found
    };
    let (strict, loose) = (found(true), found(false));
    for f in &strict {
        let by_design = !f.message.starts_with("the requirement's own values");
        assert_eq!(f.severity == Severity::Error, by_design, "{f:?}");
    }
    assert!(loose.iter().all(|f| f.severity == Severity::Warning));
    assert_eq!(strict.len(), loose.len());
    strict.into_iter().map(|f| (f.element, f.message)).collect()
}

#[test]
fn a_design_that_breaks_its_requirement_is_reported() {
    assert_eq!(failures(LAMP), []);
    let heavy = change("attribute weight = 1.5;", "attribute weight = 5.0;");
    let [(element, message)] = failures(&heavy).try_into().unwrap();
    assert_eq!(element, "R-1 (MaxMass)");
    assert_eq!(message, "`Lamp` does not meet `mass <= limit`: misses by 3");
}

/// 1 kg against at most 500 g: too much by 500 g, and the limit has to become 1000 g.
#[test]
fn what_is_missed_is_in_the_unit_of_the_limit() {
    for (constraint, limit, unit, missed, needed) in [
        ("mass <= limit", 500.0, "g", 500.0, 1000.0),
        ("limit >= mass", 500.0, "g", 500.0, 1000.0),
        ("(mass + mass) <= limit", 500.0, "g", 1500.0, 2000.0),
        ("mass >= limit", 1500.0, "g", 500.0, 1000.0),
        ("mass <= limit", 0.25, "kg", 0.75, 1.0),
    ] {
        let text = format!(
            "package P {{
                requirement def <'R-1'> Mass {{
                    doc /* The weight of the lamp. */
                    attribute mass : Real [1] = 0.0 [kg];
                    attribute limit : Real [1] = {limit} [{unit}];
                    require constraint {{ {constraint} }}
                }}
                part def Lamp {{
                    attribute weight : Real [1] = 1.0 [kg];
                    satisfy requirement : Mass {{ attribute :>> mass = weight; }}
                }}
            }}"
        );
        let findings = audit(&text, None, false).findings;
        let failed = findings.iter().find(|f| f.rule == "requirement-fails");
        let expected = format!("`Lamp` does not meet `{constraint}`: misses by {missed} {unit}");
        assert_eq!(failed.unwrap().message, expected);
        // A limit is moved when no choice meets it.
        let choice = "part def Bulb; variation part def Choice :> Bulb { variant part led : Bulb; }
                part def Lamp { part bulb : Choice; ";
        let text = text.replace("part def Lamp {", choice);
        let model = sysml_lift::lift_sysml_source("m.sysml", &text).model;
        let report = sysml_analyze::refute_requirements(&model, &Default::default());
        let limits: Vec<_> = report
            .relaxations
            .iter()
            .map(|r| r.required_limit)
            .collect();
        assert_eq!(limits, [Some(needed)], "{constraint}");
    }
}

#[test]
fn a_part_can_supply_a_value_of_the_same_name() {
    let same = |part: &str| {
        LAMP.replace("weight = 1.5", "mass = 5.0")
            .replace("mass = weight", &format!("mass = {part}::mass"))
    };
    let [(_, message)] = failures(&same("Lamp")).try_into().unwrap();
    assert_eq!(message, "`Lamp` does not meet `mass <= limit`: misses by 3");
    let base = same("Device").replace("part def Lamp {", "part def Lamp :> Device {");
    let base = base.replace("        attribute mass = 5.0;\n", "");
    let base = base.replace(
        "    part def Lamp",
        "    part def Device { attribute mass = 5.0; }\n    part def Lamp",
    );
    let [(_, message)] = failures(&base).try_into().unwrap();
    assert_eq!(message, "`Lamp` does not meet `mass <= limit`: misses by 3");
}

#[test]
fn a_supplied_value_that_cannot_be_evaluated_is_reported() {
    let other = change("weight = 1.5", "weight = true");
    let [(element, message)] = failures(&other).try_into().unwrap();
    assert_eq!(element, "R-1 (MaxMass)");
    let start = "`mass <= limit` cannot be evaluated for `Lamp`: ";
    assert!(message.starts_with(start), "{message}");
}

#[test]
fn a_requirement_that_no_design_supplies_is_judged_by_its_own_values() {
    let own = change("attribute mass;", "attribute mass default 9.0;");
    // `Lamp` binds `mass`, so the 9 is never used.
    assert_eq!(failures(&own), []);
    let alone = own.replace("{ attribute :>> mass = weight; }", ";");
    let [(element, message)] = failures(&alone).try_into().unwrap();
    assert_eq!(element, "R-1 (MaxMass)");
    assert_eq!(
        message,
        "the requirement's own values do not meet `mass <= limit`"
    );
}

#[test]
fn a_choice_that_meets_the_requirement_is_enough() {
    let choice = |light: &str| {
        change(
            "part def Lamp {\n        attribute weight = 1.5;",
            &format!(
                "part def Bulb {{ attribute w default 9.0; }}
    part def Led :> Bulb {{ attribute :>> w = {light}; }}
    part def Halogen :> Bulb {{ attribute :>> w = 7.0; }}
    variation part def BulbChoice :> Bulb {{ variant part led : Led; variant part halogen : Halogen; }}
    part def Lamp {{
        part bulb : BulbChoice;
        attribute weight = bulb.w;"
            ),
        )
    };
    assert_eq!(failures(&choice("1.0")), []);
    let [(_, message)] = failures(&choice("4.0")).try_into().unwrap();
    assert_eq!(
        message,
        "no variant of `Lamp` meets `mass <= limit`: misses by 2 at best"
    );
}
