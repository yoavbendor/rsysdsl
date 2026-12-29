//! Shared planted-error suite verifying that `sysml-analyze::check_ir_behavior` and
//! `sysml-analyze::check_frozen_packages` reject identical defects across both `.msysml`
//! and directly constructed `sysml-ir` (Rust-authored) models.

use sysml_analyze::{check_frozen_packages, check_ir_behavior};
use sysml_ir::{
    ActionDef, ActionUsage, AttributeUsage, CalcDef, ConnectionUsage, Formula, Model, Package,
    PackageMember, PartDef, PartUsage, PortDef, PortUsage, StateDef, StateUsage, TimedTrigger,
    Transition, TriggerKind,
};
use sysml_micro::MicroSession;

fn assert_code_in_both(code: &str, msysml: &str, ir: &Model) {
    let mut session = MicroSession::new();
    let rep = session.apply_patch(msysml, false);
    assert!(
        rep.diagnostics.iter().any(|d| d.code == code),
        ".msysml missed `{code}`: {:#?}",
        rep.diagnostics
    );
    let ir_diags = check_ir_behavior(ir);
    assert!(
        ir_diags.iter().any(|d| d.code == code),
        "IR missed `{code}`: {ir_diags:#?}"
    );
}

#[test]
fn shared_checks_catch_duplicate_rate_and_bad_rate_field_and_unit() {
    let dup_msysml = r#"
pkg P {
  part T { attr temp = 300.0 [K]; attr p = 10.0 [W] }
  calc r1(p: W) -> K/s (rate_of: T::temp) { p }
  calc r2(p: W) -> K/s (rate_of: T::temp) { p }
}
"#;
    let dup_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PartDef(PartDef {
                name: "T".into(),
                attributes: vec![AttributeUsage {
                    name: Some("temp".into()),
                    unit: Some("K".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::CalcDef(CalcDef {
                name: "r1".into(),
                rate_of: Some("T::temp".into()),
                return_unit: Some("K/s".into()),
                ..Default::default()
            }),
            PackageMember::CalcDef(CalcDef {
                name: "r2".into(),
                rate_of: Some("T::temp".into()),
                return_unit: Some("K/s".into()),
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    assert_code_in_both("duplicate_rate", dup_msysml, &dup_ir);

    let bad_unit_msysml = r#"
pkg P {
  part T { attr temp = 300.0 [K] }
  calc r1(temp: K) -> W (rate_of: T::temp) { temp }
}
"#;
    let bad_unit_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PartDef(PartDef {
                name: "T".into(),
                attributes: vec![AttributeUsage {
                    name: Some("temp".into()),
                    unit: Some("K".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::CalcDef(CalcDef {
                name: "r1".into(),
                rate_of: Some("T::temp".into()),
                return_unit: Some("W".into()),
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    assert_code_in_both("bad_rate_unit", bad_unit_msysml, &bad_unit_ir);

    let unknown_field_msysml = r#"
pkg P {
  part T { attr temp = 300.0 [K] }
  calc r1(temp: K) -> K/s (rate_of: T::nope) { temp }
}
"#;
    let unknown_field_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PartDef(PartDef {
                name: "T".into(),
                ..Default::default()
            }),
            PackageMember::CalcDef(CalcDef {
                name: "r1".into(),
                rate_of: Some("T::nope".into()),
                return_unit: Some("K/s".into()),
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    assert_code_in_both(
        "unknown_rate_field",
        unknown_field_msysml,
        &unknown_field_ir,
    );
}

#[test]
fn shared_checks_catch_state_action_after_and_port_polarity() {
    let pol_msysml = r#"
pkg P {
  port Cmd {}
  part A { port p : Cmd }
  part B { port p : Cmd }
  part Top {
    part a : A
    part b : B
    connect a.p -> b.p
  }
}
"#;
    let pol_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PortDef(PortDef {
                name: "Cmd".into(),
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "A".into(),
                ports: vec![PortUsage {
                    name: "p".into(),
                    type_name: "Cmd".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "B".into(),
                ports: vec![PortUsage {
                    name: "p".into(),
                    type_name: "Cmd".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Top".into(),
                parts: vec![
                    PartUsage {
                        name: Some("a".into()),
                        type_names: vec!["A".into()],
                        ..Default::default()
                    },
                    PartUsage {
                        name: Some("b".into()),
                        type_names: vec!["B".into()],
                        ..Default::default()
                    },
                ],
                connections: vec![ConnectionUsage {
                    name: Some("link".into()),
                    from: Some("a.p".into()),
                    to: Some("b.p".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    assert_code_in_both("bad_port_polarity", pol_msysml, &pol_ir);

    let fsm_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PartDef(PartDef {
                name: "Fan".into(),
                ..Default::default()
            }),
            PackageMember::ActionDef(ActionDef {
                name: "Real".into(),
                ..Default::default()
            }),
            PackageMember::StateDef(StateDef {
                name: "M".into(),
                subject_type: Some("Fan".into()),
                initial_state: Some("Missing".into()),
                states: vec![StateUsage {
                    name: "Off".into(),
                    entry_action: Some(ActionUsage {
                        name: "entry".into(),
                        type_name: Some("NoSuchAction".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
                transitions: vec![Transition {
                    source: "Off".into(),
                    target: "Ghost".into(),
                    timing: Some(TimedTrigger {
                        kind: TriggerKind::After,
                        expr: Formula::from("missingTime"),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    let codes: Vec<_> = check_ir_behavior(&fsm_ir)
        .into_iter()
        .map(|d| d.code)
        .collect();
    for expected in [
        "unknown_initial_state",
        "unknown_action",
        "unknown_transition_state",
        "unknown_after_duration",
    ] {
        assert!(
            codes.iter().any(|c| c == expected),
            "missing `{expected}` in {codes:?}"
        );
    }
}

#[test]
fn shared_freeze_detects_modified_and_passes_unchanged_package() {
    let base = Model::new(vec![Package {
        name: "Safety".into(),
        members: vec![PackageMember::PartDef(PartDef {
            name: "Limit".into(),
            attributes: vec![AttributeUsage {
                name: Some("maxTemp".into()),
                value: Some(Formula::from("350.0")),
                unit: Some("K".into()),
                ..Default::default()
            }],
            ..Default::default()
        })],
        ..Default::default()
    }]);
    let same = base.clone();
    assert!(check_frozen_packages(&base, &same, &["Safety".into()]).is_empty());

    let mut changed = base.clone();
    if let PackageMember::PartDef(p) = &mut changed.packages[0].members[0] {
        p.attributes[0].value = Some(Formula::from("999.0"));
    }
    let hits = check_frozen_packages(&base, &changed, &["Safety".into()]);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].code, "frozen_package");
}

#[test]
fn shared_checks_allow_delegation_and_pass_all_golden_models() {
    let deleg_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PortDef(PortDef {
                name: "Cmd".into(),
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Child".into(),
                ports: vec![PortUsage {
                    name: "cmd".into(),
                    type_name: "Cmd".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Parent".into(),
                ports: vec![PortUsage {
                    name: "cmd".into(),
                    type_name: "Cmd".into(),
                    ..Default::default()
                }],
                parts: vec![PartUsage {
                    name: Some("child".into()),
                    type_names: vec!["Child".into()],
                    ..Default::default()
                }],
                connections: vec![ConnectionUsage {
                    name: Some("deleg".into()),
                    from: Some("cmd".into()),
                    to: Some("child.cmd".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    let diags = check_ir_behavior(&deleg_ir);
    assert!(diags.is_empty(), "delegation rejected: {diags:#?}");

    let golden_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../golden");
    let mut checked = 0usize;
    for entry in std::fs::read_dir(&golden_dir).unwrap().flatten() {
        let model_file = entry.path().join("model.sysml");
        if !model_file.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&model_file).unwrap();
        let lifted = sysml_lift::lift_sysml_units(&[(model_file.display().to_string(), text)]);
        let diags = check_ir_behavior(&lifted.model);
        assert!(
            diags.is_empty(),
            "golden model `{}` triggered false positive: {diags:#?}",
            entry.file_name().to_string_lossy()
        );
        checked += 1;
    }
    assert!(checked >= 10, "expected >= 10 golden models, got {checked}");
}
