//! What the audit and the trace make of `not satisfy`, of actors, and of derived requirements.

use sysml_analyze::audit::AuditReport;

fn audit(body: &str) -> AuditReport {
    let text = format!(
        "package P {{ private import ScalarValues::*; private import SI::*;
    part def Drone {{ attribute mass : Real = 4.0 [kg]; }}
    part def Weather {{ attribute wind : Real = 5.0 [m/s]; }}
    {body} }}"
    );
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &text);
    assert_eq!(lifted.parse_errors, Vec::<String>::new());
    assert_eq!(lifted.unsupported, []);
    sysml_analyze::audit_model("m", &lifted.model, None)
}

fn rules(report: &AuditReport) -> Vec<&str> {
    let rules = report.findings.iter().map(|f| f.rule.as_str());
    rules
        .filter(|r| r.starts_with("requirement-") || r.starts_with("orphan"))
        .collect()
}

const LIGHT: &str = "requirement def <'R-1'> Light;";

/// It is an error of its own: somebody has looked, and the design does not do it.
#[test]
fn what_the_design_does_not_satisfy() {
    for denied in [
        "part x : Drone { not satisfy requirement : Light; }",
        "part def Heavy :> Drone { not satisfy requirement : Light; }",
        "part x : Drone; not satisfy requirement : Light by x;",
    ] {
        let report = audit(&format!("{LIGHT} {denied}"));
        assert_eq!(rules(&report), ["requirement-not-satisfied"], "{denied}");
        assert!(!report.ok);
        assert_eq!(report.satisfied_requirements, 0);
        let both = "part def Other :> Drone { satisfy requirement : Light; }";
        let report = audit(&format!("{LIGHT} {denied} {both}"));
        assert_eq!(rules(&report), Vec::<&str>::new(), "{denied}");
    }
    assert_eq!(rules(&audit(LIGHT)), ["orphan-requirement"]);
}

/// A concern is a question of somebody, and nothing has to satisfy it.
#[test]
fn a_concern_is_no_requirement() {
    let report = audit("concern def Safety { doc /* Nobody gets hurt. */ }");
    assert_eq!(report.total_requirements, 0);
    assert_eq!(rules(&report), Vec::<&str>::new());
}

#[test]
fn a_condition_on_an_actor_is_judged() {
    let model = |limit: &str, wind: &str| {
        audit(&format!(
            "requirement def <'R-1'> Light {{ subject d : Drone; actor env : Weather;
               assume constraint {{ env.wind <= {wind} [m/s] }}
               require constraint {{ d.mass <= {limit} [kg] }} }}
             part x : Drone {{ satisfy requirement : Light; }}"
        ))
    };
    let verdict = |r: &AuditReport| format!("{:?}", r.requirement_evaluations[0].verdict);
    assert_eq!(verdict(&model("5.0", "9.0")), "Pass");
    assert_eq!(verdict(&model("3.0", "9.0")), "Fail");
    // The wind is stronger than it is asked for.
    assert_eq!(verdict(&model("3.0", "2.0")), "Pass");
}

#[test]
fn a_derivation_leads_from_one_to_the_other() {
    let text = "package P {
        requirement def <'R-1'> Whole; requirement def <'R-2'> Share; requirement def <'R-3'> Other;
        requirement whole : Whole; requirement share : Share;
        #derivation connection { end #original ::> whole; end #derive ::> share; }
    }";
    let model = sysml_lift::lift_sysml_source("m.sysml", text).model;
    let of = |name: &str| sysml_analyze::compute_blast_radius("m", &model, name);
    assert_eq!(of("Whole").refined_by_downstream, ["Share"]);
    assert_eq!(of("Share").refines_upstream, ["whole"]);
    let other = of("Other");
    assert!(other.refined_by_downstream.is_empty() && other.refines_upstream.is_empty());
}
