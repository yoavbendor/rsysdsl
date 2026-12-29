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

#[test]
fn shared_checks_cover_scaled_rate_units_port_mismatch_and_conjugated_polarity() {
    // Positive: compatible scaled rate unit (mK/s for K/s) passes both.
    let scaled_msysml = r#"
pkg P {
  part T { attr temp = 300.0 [K]; attr p = 10.0 [W] }
  calc r1(p: W) -> mK/s (rate_of: T::temp) { p }
}
"#;
    let scaled_ir = Model::new(vec![Package {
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
                return_unit: Some("mK/s".into()),
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    let mut s = MicroSession::new();
    let rep = s.apply_patch(scaled_msysml, false);
    assert!(
        !rep.diagnostics.iter().any(|d| d.code == "bad_rate_unit"),
        "{:#?}",
        rep.diagnostics
    );
    assert!(check_ir_behavior(&scaled_ir).is_empty());

    // Negative: incompatible port types (`bad_port_mismatch`)
    let mm_msysml = r#"
pkg P {
  port A {}
  port B {}
  part X { port p : A }
  part Y { port q : ~B }
  part Top { part x : X; part y : Y; connect x.p -> y.q }
}
"#;
    let mm_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PortDef(PortDef {
                name: "A".into(),
                ..Default::default()
            }),
            PackageMember::PortDef(PortDef {
                name: "B".into(),
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "X".into(),
                ports: vec![PortUsage {
                    name: "p".into(),
                    type_name: "A".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Y".into(),
                ports: vec![PortUsage {
                    name: "q".into(),
                    type_name: "B".into(),
                    conjugated: true,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Top".into(),
                parts: vec![
                    PartUsage {
                        name: Some("x".into()),
                        type_names: vec!["X".into()],
                        ..Default::default()
                    },
                    PartUsage {
                        name: Some("y".into()),
                        type_names: vec!["Y".into()],
                        ..Default::default()
                    },
                ],
                connections: vec![ConnectionUsage {
                    name: Some("c".into()),
                    from: Some("x.p".into()),
                    to: Some("y.q".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    assert_code_in_both("bad_port_mismatch", mm_msysml, &mm_ir);

    // Negative: conjugated-to-conjugated (`~Cmd -> ~Cmd`)
    let cc_msysml = r#"
pkg P {
  port Cmd {}
  part X { port p : ~Cmd }
  part Y { port q : ~Cmd }
  part Top { part x : X; part y : Y; connect x.p -> y.q }
}
"#;
    let cc_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PortDef(PortDef {
                name: "Cmd".into(),
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "X".into(),
                ports: vec![PortUsage {
                    name: "p".into(),
                    type_name: "Cmd".into(),
                    conjugated: true,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Y".into(),
                ports: vec![PortUsage {
                    name: "q".into(),
                    type_name: "Cmd".into(),
                    conjugated: true,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Top".into(),
                parts: vec![
                    PartUsage {
                        name: Some("x".into()),
                        type_names: vec!["X".into()],
                        ..Default::default()
                    },
                    PartUsage {
                        name: Some("y".into()),
                        type_names: vec!["Y".into()],
                        ..Default::default()
                    },
                ],
                connections: vec![ConnectionUsage {
                    name: Some("c".into()),
                    from: Some("x.p".into()),
                    to: Some("y.q".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    assert_code_in_both("bad_port_polarity", cc_msysml, &cc_ir);
}

#[test]
fn shared_checks_allow_symmetric_and_tbd_channels_and_catch_all_fsm_action_slots() {
    let ok_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PortDef(PortDef {
                name: "Bus".into(),
                is_symmetric: true,
                ..Default::default()
            }),
            PackageMember::PortDef(PortDef {
                name: "Mismatch".into(),
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "N".into(),
                ports: vec![
                    PortUsage {
                        name: "b".into(),
                        type_name: "Bus".into(),
                        ..Default::default()
                    },
                    PortUsage {
                        name: "m".into(),
                        type_name: "Mismatch".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Top".into(),
                parts: vec![
                    PartUsage {
                        name: Some("x".into()),
                        type_names: vec!["N".into()],
                        ..Default::default()
                    },
                    PartUsage {
                        name: Some("y".into()),
                        type_names: vec!["N".into()],
                        ..Default::default()
                    },
                ],
                connections: vec![
                    ConnectionUsage {
                        name: Some("sym".into()),
                        from: Some("x.b".into()),
                        to: Some("y.b".into()),
                        ..Default::default()
                    },
                    ConnectionUsage {
                        name: Some("tbd_ch".into()),
                        from: Some("x.m".into()),
                        to: Some("y.m".into()),
                        tbd: vec![sysml_ir::TbdMark::new(sysml_ir::TbdKind::Channel, "open")],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    assert!(check_ir_behavior(&ok_ir).is_empty());

    // All 4 FSM action slots (`entry`, `do`, `exit`, `effect`) + bad `from` state + inherited `after` duration.
    let fsm_ir = Model::new(vec![Package {
        name: "P".into(),
        members: vec![
            PackageMember::PartDef(PartDef {
                name: "Base".into(),
                attributes: vec![AttributeUsage {
                    name: Some("timeout".into()),
                    unit: Some("s".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Sub".into(),
                specializes: vec!["Base".into()],
                ..Default::default()
            }),
            PackageMember::StateDef(StateDef {
                name: "M".into(),
                subject_type: Some("Sub".into()),
                initial_state: Some("Idle".into()),
                states: vec![StateUsage {
                    name: "Idle".into(),
                    entry_action: Some(ActionUsage {
                        name: "en".into(),
                        type_name: Some("BadEntry".into()),
                        ..Default::default()
                    }),
                    do_action: Some(ActionUsage {
                        name: "do".into(),
                        type_name: Some("BadDo".into()),
                        ..Default::default()
                    }),
                    exit_action: Some(ActionUsage {
                        name: "ex".into(),
                        type_name: Some("BadExit".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
                transitions: vec![Transition {
                    source: "NoSuchFrom".into(),
                    target: "Idle".into(),
                    effect: Some("BadEffect".into()),
                    timing: Some(TimedTrigger {
                        kind: TriggerKind::After,
                        expr: Formula::from("timeout"),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }),
        ],
        ..Default::default()
    }]);
    let diags = check_ir_behavior(&fsm_ir);
    let action_hits = diags.iter().filter(|d| d.code == "unknown_action").count();
    assert_eq!(action_hits, 4, "expected 4 unknown_action hits: {diags:#?}");
    assert!(diags.iter().any(|d| d.code == "unknown_transition_state"));
    assert!(
        !diags.iter().any(|d| d.code == "unknown_after_duration"),
        "inherited timeout rejected: {diags:#?}"
    );
}

#[test]
fn shared_freeze_detects_added_and_removed_parts_in_both_frontends() {
    let base_src = "pkg Safety { part Limit { attr max_t = 350.0 [K] } }";
    let add_src = "pkg Safety { part Limit { attr max_t = 350.0 [K] }\n part Extra {} }";
    let mut s = MicroSession::new();
    assert!(s.apply_patch(base_src, false).ok);
    s.freeze_package("Safety");
    let rep = s.apply_patch(add_src, false);
    assert!(
        rep.diagnostics.iter().any(|d| d.code == "frozen_package"),
        "{:#?}",
        rep.diagnostics
    );

    let base = Model::new(vec![Package {
        name: "Safety".into(),
        members: vec![PackageMember::PartDef(PartDef {
            name: "Limit".into(),
            ..Default::default()
        })],
        ..Default::default()
    }]);
    let mut added = base.clone();
    added.packages[0]
        .members
        .push(PackageMember::PartDef(PartDef {
            name: "Extra".into(),
            ..Default::default()
        }));
    assert!(check_frozen_packages(&base, &added, &["Safety".into()])
        .iter()
        .any(|d| d.code == "frozen_package"));

    let mut removed = base.clone();
    removed.packages[0].members.clear();
    assert!(check_frozen_packages(&base, &removed, &["Safety".into()])
        .iter()
        .any(|d| d.code == "frozen_package"));
}
