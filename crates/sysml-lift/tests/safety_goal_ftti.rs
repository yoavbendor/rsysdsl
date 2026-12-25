//! FTTI is optional: a safety goal without `fttiMs` lifts back to `None` (never 0) and one with
//! `fttiMs` keeps its value; both survive emit -> lift -> emit unchanged.

use sysml_analyze::collect_tbd_ledger;
use sysml_emit::{emit_model, iso26262_metadata_package};
use sysml_ir::{Model, Package, PackageMember, RequirementDef, SafetyGoalMeta, TbdKind, TbdMark};
use sysml_lift::lift_sysml_source;

fn goal(name: &str, ftti: Option<u32>) -> PackageMember {
    PackageMember::RequirementDef(RequirementDef {
        name: name.into(),
        safety_goal: Some(SafetyGoalMeta {
            asil: "ASIL_B".into(),
            safe_state: "Off".into(),
            ftti_ms: ftti,
        }),
        tbd: if ftti.is_none() {
            vec![TbdMark::new(TbdKind::Value, "FTTI not given in the source")]
        } else {
            Vec::new()
        },
        ..Default::default()
    })
}

#[test]
fn ftti_round_trips_in_both_forms() {
    let pkg = Package {
        name: "Goals".into(),
        members: vec![goal("WithFtti", Some(50)), goal("WithoutFtti", None)],
        ..Default::default()
    };
    let model = Model::new(vec![iso26262_metadata_package(), pkg]);
    let text = emit_model(&model);
    assert!(text.contains("fttiMs = 50;"), "{text}");
    assert_eq!(
        text.matches("fttiMs =").count(),
        1,
        "no fttiMs for the absent form:\n{text}"
    );

    let lifted = lift_sysml_source("goals.sysml", &text);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let mut found = Vec::new();
    for p in &lifted.model.packages {
        for m in &p.members {
            if let PackageMember::RequirementDef(r) = m {
                if let Some(sg) = &r.safety_goal {
                    found.push((r.name.clone(), sg.ftti_ms));
                }
            }
        }
    }
    found.sort();
    assert_eq!(
        found,
        vec![
            ("WithFtti".to_string(), Some(50)),
            ("WithoutFtti".to_string(), None)
        ]
    );
    assert_eq!(collect_tbd_ledger(&lifted.model).len(), 1);
    // The library metadata defs are not lifted; the user package must re-emit identically.
    let again = emit_model(&lifted.model);
    let goals = |t: &str| {
        t[t.find("package Goals").unwrap()..t.find("library package TbdMetadata").unwrap()]
            .to_string()
    };
    assert_eq!(goals(&again), goals(&text));
}
