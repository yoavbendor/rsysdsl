use sysml_emit::{audit_model, build_trace_matrix, emit_model, lint_model, validate_sysml_units};
use sysml_lift::{
    compare_sysml_roundtrip, generate_rust_dsl, generate_rust_dsl_with_drops, lift_sysml_units,
    CodegenOptions, RustDropped,
};

#[test]
fn roundtrip_ignores_auto_injected_std_imports_and_handles_anonymous_portions() {
    let src = r#"
package DemoModel {
    part def Vehicle {
        attribute speed : Real;
        snapshot {
            attribute speed = 0;
        }
        then snapshot {
            attribute speed = 10;
        }
    }
}
"#;
    let units = vec![("demo.sysml".to_string(), src.to_string())];
    let lifted = lift_sysml_units(&units);
    assert!(
        lifted.parse_errors.is_empty(),
        "unexpected parse errors: {:?}",
        lifted.parse_errors
    );
    let reemitted = emit_model(&lifted.model);
    let val = validate_sysml_units(&[("reemitted.sysml".to_string(), reemitted.clone())]);
    assert!(
        val.valid,
        "reemitted anonymous snapshots should validate cleanly: {val:#?}\n{reemitted}"
    );
    let diff = compare_sysml_roundtrip(&units, &[("reemitted.sysml".to_string(), reemitted)]);
    assert!(
        diff.fidelity_ok && diff.missing_count == 0 && diff.extra_count == 0,
        "expected lossless roundtrip despite auto-injected ScalarValues::*: {diff:#?}"
    );
}

#[test]
fn codegen_lifts_undirected_port_empty_interface_and_untyped_usages() {
    let src = r#"
package LiftFixtures {
    port def MechPort {
        attribute torque : Real;
    }
    interface def EmptyControlIface {
    }
    part def Rig {
        port rawPort;
        item rawItem;
    }
}
"#;
    let units = vec![("fixtures.sysml".to_string(), src.to_string())];
    let lifted = lift_sysml_units(&units);
    assert!(lifted.parse_errors.is_empty());
    let rust = generate_rust_dsl(&lifted.model, &CodegenOptions::default());
    assert!(
        rust.contains("#[sysml::port(symmetric)]\n    #[derive(Debug, Clone, Default)]\n    pub struct MechPort"),
        "undirected port def should lift as symmetric:\n{rust}"
    );
    assert!(
        rust.contains("#[sysml::interface(abstract)]\n    #[derive(Debug, Clone, Default)]\n    pub struct EmptyControlIface"),
        "empty interface def should lift as abstract:\n{rust}"
    );
    assert!(
        rust.contains("#[sysml::port(name = \"rawPort\", untyped)]\n        pub raw_port: (),"),
        "untyped port usage should lift with untyped and ():\n{rust}"
    );
    assert!(
        rust.contains("#[sysml::item(name = \"rawItem\", untyped)]\n        pub raw_item: (),"),
        "untyped item usage should lift with untyped and ():\n{rust}"
    );
    assert!(
        !rust.contains("Unnamed"),
        "lifted Rust should never emit unresolved Unnamed type:\n{rust}"
    );
}

#[test]
fn nested_packages_verification_usage_and_vec_connect_codegen() {
    let src = r#"
package Outer {
    package InnerTypes {
        port def BusPort;
        connection def BusLink;
    }
    package InnerSystem {
        private import Outer::InnerTypes::*;
        part def Node {
            port bus : BusPort;
        }
        part def Hub {
            port bus : BusPort;
        }
        part def Cluster {
            part nodes : Node [1..*];
            part hub : Hub;
            connection : BusLink connect nodes.bus to hub.bus;
        }
        requirement brightnessReq {
            doc /* Minimum brightness requirement usage. */
        }
        verification def BrightnessTest {
            objective {
                verify brightnessReq;
            }
        }
    }
}
"#;
    let units = vec![("nested.sysml".to_string(), src.to_string())];
    let lifted = lift_sysml_units(&units);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);

    // 1. Re-emitted SysML should emit `verify brightnessReq;` (not `verify requirement : brightnessReq;`)
    let reemitted = emit_model(&lifted.model);
    assert!(
        reemitted.contains("verify brightnessReq;"),
        "expected RequirementUsage verify without `requirement :`:\n{reemitted}"
    );

    // 2. Lifted Rust should preserve nested packages, VerificationDef, and `[0]` indexing for Vec<Node>
    let rust = generate_rust_dsl(&lifted.model, &CodegenOptions::default());
    assert!(
        rust.contains("#[sysml::package(name = \"InnerTypes\")]\npub mod inner_types"),
        "expected nested InnerTypes package in Rust:\n{rust}"
    );
    assert!(
        rust.contains("#[sysml::package(name = \"InnerSystem\")]")
            && rust.contains("pub mod inner_system"),
        "expected nested InnerSystem package in Rust:\n{rust}"
    );
    assert!(
        rust.contains("#[sysml::verification]")
            && rust.contains("#[sysml::verify(req = BrightnessReq)]"),
        "expected VerificationDef in Rust:\n{rust}"
    );
    assert!(
        rust.contains("from = nodes[0].bus"),
        "expected Vec<Node> multiplicity endpoint to index [0]:\n{rust}"
    );
}

#[test]
fn lifts_and_reemits_part_nested_attribute_and_enum_defs() {
    let src = r#"
package NestedDefs {
    part def Engine {
        attribute def TorqueSpec {
            attribute peak : Real;
        }
        enum def FuelKind {
            enum gasoline;
            enum diesel;
        }
        enum fuel : FuelKind;
        attribute rating : TorqueSpec;
    }
}
"#;
    let units = vec![("nested_defs.sysml".to_string(), src.to_string())];
    let lifted = lift_sysml_units(&units);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    assert!(
        lifted.unsupported.is_empty(),
        "expected 0 unsupported constructs, got: {:?}",
        lifted.unsupported
    );
    let reemitted = emit_model(&lifted.model);
    assert!(
        reemitted.contains("attribute def TorqueSpec"),
        "{reemitted}"
    );
    assert!(reemitted.contains("enum def FuelKind"), "{reemitted}");
    let val = validate_sysml_units(&[("reemitted.sysml".to_string(), reemitted.clone())]);
    assert!(val.valid, "validation failed: {val:#?}\n{reemitted}");
    let diff = compare_sysml_roundtrip(&units, &[("reemitted.sysml".to_string(), reemitted)]);
    assert!(diff.fidelity_ok, "roundtrip diff failed: {diff:#?}");
}

#[test]
fn lifts_top_level_satisfy_and_nested_requirement_usages_for_audit_and_trace() {
    let src = r#"
package ReqPkg {
    part def Controller;
    part ctrl : Controller;
    requirement def <'REQ-1'> SubReq;
    requirement def <'REQ-0'> SystemReq {
        requirement sub : SubReq;
    }
    requirement subReq : SubReq;
    satisfy requirement : SystemReq by ctrl;
    satisfy subReq by ctrl;
}
"#;
    let units = vec![("reqs.sysml".to_string(), src.to_string())];
    let lifted = lift_sysml_units(&units);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    assert!(
        lifted.unsupported.is_empty(),
        "expected 0 unsupported constructs, got: {:?}",
        lifted.unsupported
    );
    let reemitted = emit_model(&lifted.model);
    assert!(
        reemitted.contains("satisfy requirement : SystemReq by ctrl;"),
        "{reemitted}"
    );
    assert!(reemitted.contains("satisfy subReq by ctrl;"), "{reemitted}");
    assert!(
        reemitted.contains("requirement sub : SubReq;"),
        "{reemitted}"
    );
    let val = validate_sysml_units(&[("reemitted.sysml".to_string(), reemitted.clone())]);
    assert!(val.valid, "validation failed: {val:#?}\n{reemitted}");

    let audit = audit_model("reqs", &lifted.model, None);
    let orphans: Vec<_> = audit
        .findings
        .iter()
        .filter(|f| f.rule == "orphan-requirement")
        .collect();
    assert!(
        orphans.is_empty(),
        "top-level satisfy should clear orphan-requirement findings: {orphans:#?}"
    );
    let trace = build_trace_matrix("reqs", &lifted.model, None);
    assert_eq!(trace.summary.satisfied_requirements, 2);
}

#[test]
fn lifts_inline_comments_and_flow_bind_and_clears_unconnected_port_lint() {
    let src = r#"
package FlowBindPkg {
    item def Fuel;
    port def FuelOut {
        out item fuel : Fuel;
    }
    port def FuelIn {
        in item fuel : Fuel;
    }
    part def Tank {
        attribute level : Real;
        port outlet : FuelOut;
    }
    part def Burner {
        attribute feed : Real;
        port inlet : FuelIn;
    }
    part def Propulsion {
        part tank : Tank {
            comment /* tank inline note */
        }
        part burner : Burner;
        flow of Fuel from tank.outlet.fuel to burner.inlet.fuel;
        bind tank.level = burner.feed;
    }
    action def Ignite {
        comment /* ignition note */
    }
    state def BurnerModes {
        comment /* mode note */
        state off;
    }
    requirement def <'R-1'> FuelFlowReq {
        comment /* req note */
    }
}
"#;
    let units = vec![("flow_bind.sysml".to_string(), src.to_string())];
    let lifted = lift_sysml_units(&units);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    assert!(
        lifted.unsupported.is_empty(),
        "expected 0 unsupported constructs, got: {:?}",
        lifted.unsupported
    );
    let reemitted = emit_model(&lifted.model);
    assert!(
        reemitted.contains("flow of Fuel from tank.outlet.fuel to burner.inlet.fuel;"),
        "{reemitted}"
    );
    assert!(
        reemitted.contains("bind tank.level = burner.feed;"),
        "{reemitted}"
    );
    assert!(reemitted.contains("tank inline note"), "{reemitted}");
    let val = validate_sysml_units(&[("reemitted.sysml".to_string(), reemitted.clone())]);
    assert!(val.valid, "validation failed: {val:#?}\n{reemitted}");

    let lint = lint_model("flow_bind", &lifted.model);
    assert!(
        !lint.findings.iter().any(|f| f.code == "unconnected_port"),
        "flow should satisfy unconnected_port lint check: {:#?}",
        lint.findings
    );
}

#[test]
fn untyped_port_emits_valid_sysml_and_review_units_keeps_source_filename() {
    use sysml_emit::{review_units, ReviewOptions, ReviewVerdict};

    let src = r#"
package UntypedPortPkg {
    part def Rig {
        port rawPort;
    }
}
"#;
    let units = vec![("rig.sysml".to_string(), src.to_string())];
    let lifted = lift_sysml_units(&units);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let reemitted = emit_model(&lifted.model);
    assert!(
        reemitted.contains("port rawPort;") && !reemitted.contains("port rawPort : ;"),
        "untyped port must emit without empty colon:\n{reemitted}"
    );
    let val = validate_sysml_units(&[("reemitted.sysml".to_string(), reemitted)]);
    assert!(val.valid, "validation failed: {val:#?}");

    let opts = ReviewOptions {
        load_stdlib: false,
        ..Default::default()
    };
    let rep = review_units("rig.sysml", &units, &lifted.model, &opts);
    assert_eq!(rep.summary.verdict, ReviewVerdict::Pass, "{:#?}", rep.findings);
    assert!(
        !rep.findings.iter().any(|f| f.element.contains(".sysml.sysml")),
        "review_units must never double .sysml extension: {:#?}",
        rep.findings
    );
}

#[test]
fn compare_tracks_flows_bindings_and_ignores_auto_modeling_metadata_and_codegen_hoists_nested_defs() {
    let with_flow_bind = r#"
package LiftComparePkg {
    item def Fuel;
    part def Tank {
        attribute def Temp {
            attribute celsius : Real;
        }
        enum def Mode {
            enum idle;
            enum run;
        }
        attribute t : Temp;
        enum m : Mode;
        attribute level : Real;
        port outp;
    }
    part def Engine {
        enum def Mode {
            enum cold;
            enum hot;
        }
        attribute feed : Real;
        port inp;
    }
    part def System {
        part tank : Tank;
        part engine : Engine;
        flow of Fuel from tank.outp to engine.inp;
        bind tank.level = engine.feed;
    }
}
"#;
    let without_bind = with_flow_bind.replace("bind tank.level = engine.feed;", "");
    let diff = compare_sysml_roundtrip(
        &[("orig.sysml".to_string(), with_flow_bind.to_string())],
        &[("reemit.sysml".to_string(), without_bind)],
    );
    assert!(
        !diff.fidelity_ok && diff.missing_count > 0,
        "dropping bind must be detected by compare_sysml_roundtrip: {diff:#?}"
    );

    let lifted = lift_sysml_units(&[("orig.sysml".to_string(), with_flow_bind.to_string())]);
    let rust = generate_rust_dsl(&lifted.model, &CodegenOptions::default());
    assert!(
        !rust.contains("pub struct Temp")
            && rust.contains("[sysml-lift] unsupported in Rust DSL (Tank): attribute def Temp;"),
        "attribute def must not be emitted as #[sysml::item]; it must be explicitly annotated:\n{rust}"
    );
    assert!(
        rust.contains("pub enum Mode")
            && rust.contains("[sysml-lift] unsupported in Rust DSL (Engine): colliding nested enum def Mode;"),
        "first nested enum def hoists and colliding second nested enum def is explicitly annotated:\n{rust}"
    );
    assert!(
        rust.contains("[sysml-lift] unsupported in Rust DSL (System): flow of Fuel")
            && rust.contains("[sysml-lift] unsupported in Rust DSL (System): bind tank.level = engine.feed;"),
        "unsupported flow/bind must be explicitly annotated in Rust output:\n{rust}"
    );

    // Every commented-out construct is also reported as a dropped one, with its kind and owner.
    let (_, dropped) = generate_rust_dsl_with_drops(&lifted.model, &CodegenOptions::default());
    assert_eq!(
        dropped.len(),
        4,
        "expected 4 dropped constructs: {dropped:#?}"
    );
    for (kind, name, owner) in [
        ("attribute_def", "Temp", "Tank"),
        ("enum_def", "Mode", "Engine"),
        ("flow", "tank.outp to engine.inp", "System"),
        ("binding", "tank.level = engine.feed", "System"),
    ] {
        assert!(
            dropped
                .iter()
                .any(|d| d.kind == kind && d.name == name && d.owner == owner),
            "missing dropped {kind} {name} in {owner}: {dropped:#?}"
        );
    }
}

#[test]
fn lift_reports_top_level_attribute_def_and_satisfy_as_rust_dropped() {
    let src = r#"
package DropDemo {
    attribute def Temp;
    requirement def MaxTempReq {
    }
    part def Sys {
    }
    satisfy MaxTempReq by Sys;
}
"#;
    let lifted = lift_sysml_units(&[("drop.sysml".to_string(), src.to_string())]);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let (rust, dropped) = generate_rust_dsl_with_drops(&lifted.model, &CodegenOptions::default());
    assert_eq!(dropped.len(), 2, "{dropped:#?}");
    assert!(
        dropped.contains(&RustDropped {
            kind: "attribute_def".to_string(),
            name: "Temp".to_string(),
            owner: "DropDemo".to_string(),
            reason: None,
        }),
        "{dropped:#?}"
    );
    assert!(
        dropped.contains(&RustDropped {
            kind: "satisfy".to_string(),
            name: "MaxTempReq".to_string(),
            owner: "DropDemo".to_string(),
            reason: None,
        }),
        "{dropped:#?}"
    );
    assert_eq!(
        rust.matches("[sysml-lift] unsupported in Rust DSL").count(),
        dropped.len(),
        "every dropped construct must have exactly one comment:\n{rust}"
    );
}

