use sysml_emit::{emit_model, validate_sysml_units};
use sysml_lift::{compare_sysml_roundtrip, generate_rust_dsl, lift_sysml_units, CodegenOptions};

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
