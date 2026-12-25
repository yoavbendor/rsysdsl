//! P0 (networked-sensor plan): streams, semantic metadata, allocations, ref bindings and
//! port / interface usage bodies must survive lift -> emit -> lift, and the round-trip
//! comparator must notice when any of them is lost.

use sysml_analyze::validate_sysml_units_with_lib;
use sysml_emit::emit_model;
use sysml_lift::{compare_sysml_roundtrip, lift_sysml_units};

const LIB: &str = include_str!("../../sysml-net/sysml/SysmlStdNet.sysml");
const REF: &str = include_str!("../../sysml-net/sysml/NetSensorsRef.sysml");

fn units() -> Vec<(String, String)> {
    vec![
        ("SysmlStdNet.sysml".to_string(), LIB.to_string()),
        ("NetSensorsRef.sysml".to_string(), REF.to_string()),
    ]
}

#[test]
fn plan_library_and_reference_config_lift_without_unsupported_constructs() {
    let lifted = lift_sysml_units(&units());
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    assert!(
        lifted.unsupported.is_empty(),
        "network constructs must lift: {:#?}",
        lifted.unsupported
    );
}

#[test]
fn plan_files_roundtrip_losslessly_and_reemit_valid_sysml() {
    let lifted = lift_sysml_units(&units());
    let reemitted = emit_model(&lifted.model);
    for needle in [
        "#stream flow sc1 of UdpDatagram from c1.eth to ecu2.eth",
        ":>> criticality = Criticality::control;",
        "allocate sc1 to trunk;",
        "ref :>> grandmaster = ecu1.clock;",
        "ref :>> inputs = (c1, c2);",
        "ref :>> localClock = clock;",
        "satisfy SyncWithin1us by gptp;",
        "metadata def <stream> StreamMetadata :> SemanticMetadata",
        "ref :>> baseType = streams meta SysML::Usage;",
        "abstract flow def Stream",
        "abstract flow streams : Stream[0..*] nonunique;",
        ":>> linkSpeed = 1.0E9 [bit/s];",
        "attribute :>> propagationDelay = 2.5E-8 [s];",
        ":>> maxOffset = 1.0E-6 [s];",
        "port p1 :> ports;",
        "attribute fabricLatency : DurationDistribution {",
        "attribute :>> release {",
    ] {
        assert!(
            reemitted.contains(needle),
            "re-emitted SysML lost `{needle}`:\n{reemitted}"
        );
    }
    assert!(
        !reemitted.contains("'bit / s'"),
        "compound units must stay operator expressions"
    );

    let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/omg/sysml.library");
    let val = validate_sysml_units_with_lib(
        &[("reemitted.sysml".to_string(), reemitted.clone())],
        Some(&lib),
    );
    assert!(
        val.valid && val.warning_count == 0,
        "re-emitted SysML must validate cleanly: {val:#?}"
    );

    let diff = compare_sysml_roundtrip(&units(), &[("reemitted.sysml".to_string(), reemitted)]);
    assert!(diff.fidelity_ok && diff.lossless, "{diff:#?}");
    assert!(
        diff.total_original_facts > 350,
        "{}",
        diff.total_original_facts
    );
}

/// Each mutation deletes one network construct from the "re-emitted" side; the comparator
/// must report the loss.
#[test]
fn comparator_detects_each_dropped_network_construct() {
    let lifted = lift_sysml_units(&units());
    let reemitted = emit_model(&lifted.model);
    let mutations: &[(&str, &str, &str)] = &[
        ("stream metadata", "#stream flow sc1", "flow sc1"),
        (
            "stream body value",
            "#stream flow cmd of UdpDatagram from ecu2.eth to act1.eth {\n            :>> criticality = Criticality::control;",
            "#stream flow cmd of UdpDatagram from ecu2.eth to act1.eth {\n            :>> criticality = Criticality::sensing;",
        ),
        ("allocation", "allocate sc1 to trunk;", ""),
        ("ref binding", "ref :>> grandmaster = ecu1.clock;", ""),
        (
            "port body value",
            ":>> linkSpeed = 1.0E9 [bit/s];",
            ":>> linkSpeed = 1.0E8 [bit/s];",
        ),
        (
            "interface body value",
            "interface trunk : EthLink connect sw1.p8 to sw2.p8 {\n            attribute :>> propagationDelay = 5.0E-8 [s];",
            "interface trunk : EthLink connect sw1.p8 to sw2.p8 {\n            attribute :>> propagationDelay = 9.0E-8 [s];",
        ),
        ("satisfy in part usage", "satisfy SyncWithin1us by gptp;", ""),
        ("requirement usage value", ":>> maxOffset = 1.0E-6 [s];", ":>> maxOffset = 2.0E-6 [s];"),
        ("port subsetting", "port p1 :> ports;", "port p1;"),
        (
            "metadata base type",
            "ref :>> baseType = streams meta SysML::Usage;",
            "",
        ),
    ];
    for (label, from, to) in mutations {
        assert!(
            reemitted.contains(from),
            "mutation anchor for {label} not found: `{from}`"
        );
        let mutated = reemitted.replacen(from, to, 1);
        let diff = compare_sysml_roundtrip(&units(), &[("mutated.sysml".to_string(), mutated)]);
        assert!(
            !diff.fidelity_ok && diff.missing_count > 0,
            "comparator missed a dropped {label}"
        );
    }
}

/// Anything the lifter cannot carry must make the round trip non-lossless, even though it is
/// absent from both lifted sides.
#[test]
fn unsupported_constructs_make_roundtrip_not_lossless() {
    let src = r#"
package P {
    part def A {
        attribute x : Real;
        exhibit state s;
        variation part v : A;
    }
}
"#;
    let units = vec![("p.sysml".to_string(), src.to_string())];
    let lifted = lift_sysml_units(&units);
    if lifted.unsupported.is_empty() {
        // Nothing unsupported in this fixture any more: the property is vacuous here.
        return;
    }
    let reemitted = emit_model(&lifted.model);
    let diff = compare_sysml_roundtrip(&units, &[("r.sysml".to_string(), reemitted)]);
    assert!(!diff.lossless, "{diff:#?}");
}

#[test]
fn flow_body_members_that_are_not_attributes_are_logged_not_dropped() {
    let src = r#"
package P {
    item def D;
    port def DP;
    part def N { port p : DP; }
    part sys {
        part a : N;
        part b : N;
        flow f of D from a.p to b.p {
            part extra : N;
        }
    }
}
"#;
    let lifted = lift_sysml_units(&[("p.sysml".to_string(), src.to_string())]);
    assert!(
        lifted
            .unsupported
            .iter()
            .any(|u| u.kind.starts_with("flow_member:")),
        "{:#?}",
        lifted.unsupported
    );
}

#[test]
fn audit_credits_satisfy_in_part_usages_and_exempts_library_requirement_templates() {
    let src = r#"
library package Lib {
    requirement def Template { doc /* reusable template */ }
    requirement def Unused { doc /* never instantiated */ }
}
package Sys {
    private import Lib::*;
    requirement def Local { doc /* model requirement, never satisfied */ }
    requirement r1 : Template;
    part def N;
    part top {
        part inner {
            part n : N;
            satisfy r1 by n;
        }
    }
}
"#;
    let lifted = lift_sysml_units(&[("s.sysml".to_string(), src.to_string())]);
    assert!(lifted.unsupported.is_empty(), "{:#?}", lifted.unsupported);
    let audit = sysml_analyze::audit_model("s", &lifted.model, None);
    // Library templates are not model requirements; the local unsatisfied def still is.
    assert_eq!(
        audit.orphan_requirements.len(),
        1,
        "{:?}",
        audit.orphan_requirements
    );
    assert!(audit.orphan_requirements[0].contains("Local"));
}

#[test]
fn audit_credits_definition_satisfied_through_typed_usage_in_nested_part() {
    let src = r#"
package Sys {
    requirement def SyncAccuracy { doc /* d */ }
    requirement sync1 : SyncAccuracy;
    part def N;
    part top { part n : N; satisfy sync1 by n; }
}
"#;
    let lifted = lift_sysml_units(&[("s.sysml".to_string(), src.to_string())]);
    let audit = sysml_analyze::audit_model("s", &lifted.model, None);
    assert!(
        audit.orphan_requirements.is_empty(),
        "{:?}",
        audit.orphan_requirements
    );
}
