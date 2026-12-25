//! The software/hardware rules of `rsysdsl lint` (`E003` timing, `E004` safety, `W001` allocation) on
//! SysML text: each fault is found, each remedy clears it, and a large model takes no time.

use std::fmt::Write;
use std::time::Instant;

use sysml_emit::{check_software_rules, lint_model, LintSeverity};
use sysml_ir::Model;

/// A camera feeds a brake. `brake`: what the brake is; `link`: what is between them.
fn system(brake: &str, asil: &str, link: &str) -> String {
    format!(
        r#"package Car {{
    private import SysmlStdSoftware::*;
    private import ISO26262Metadata::*;
    item def Cmd :> SwData;
    port def CmdPort :> SwDataPort {{ out item payload : Cmd; }}
    requirement def BrakeIntegrity {{ @SafetyGoal {{ asil = "{asil}"; safeState = "SafeStop"; }} }}
    state def BrakeMode {{ entry; then Nominal; state Nominal; state SafeStop; }}
    part def Vision :> AiComponent {{ port cmdOut : CmdPort; }}
    part def Monitor :> SafetyGuardrail {{ port cmdIn : ~CmdPort; port cmdOut : CmdPort; }}
    part def Brake :> SwPartition {{
        port cmdIn : ~CmdPort;
        satisfy requirement : BrakeIntegrity;
        {brake}
    }}
    part def Ecu :> ComputeNode;
    part def CarSystem {{
        part vision : Vision;
        part monitor : Monitor;
        part brake : Brake;
        part ecu : Ecu;
        allocation allocate brake to ecu;
        {link}
    }}
}}"#
    )
}

const DIRECT: &str = "connection link connect vision.cmdOut to brake.cmdIn;";
const MONITORED: &str = "connection seen connect vision.cmdOut to monitor.cmdIn;
        connection link connect monitor.cmdOut to brake.cmdIn;";

fn lift(source: &str) -> Model {
    let lifted = sysml_lift::lift_sysml_source("model.sysml", source);
    assert!(lifted.unsupported.is_empty(), "{:?}", lifted.unsupported);
    lifted.model
}

/// `code element` of each finding.
fn findings(model: &Model) -> Vec<String> {
    let found = check_software_rules(model);
    let mut found: Vec<_> = found
        .iter()
        .map(|d| format!("{} {}", d.code, d.element))
        .collect();
    found.sort();
    found
}

#[test]
fn every_fault_is_found() {
    let model = lift(include_str!(
        "../../../tests/fixtures/software/faulty.sysml"
    ));
    let expected = [
        "E003 ActuatorDrive",    // takes 5 ms, has 4 ms
        "E003 Ecu",              // 0.9 + 0.5 of one core that may be half used
        "E003 VisionDetect",     // due after 12 ms, starts again after 10 ms
        "E004 visionToActuator", // an AI component steers an ASIL D partition
        "W001 Logger",           // runs nowhere
    ];
    assert_eq!(findings(&model), expected);

    // `rsysdsl lint` reports the same, with the library loaded.
    let mut packages = sysml_std::std_packages();
    packages.push(sysml_emit::iso26262_metadata_package());
    packages.extend(model.packages);
    let lint = lint_model("faulty", &Model::new(packages));
    let ours = |code: &str| matches!(code, "E003" | "E004" | "W001");
    let found = lint.findings.iter().filter(|f| ours(&f.code));
    let mut found: Vec<_> = found.map(|f| format!("{} {}", f.code, f.element)).collect();
    found.sort();
    assert_eq!(found, expected);
    assert!(!lint.clean);
    let e004 = lint.findings.iter().find(|f| f.code == "E004").unwrap();
    assert_eq!(
        (e004.severity, e004.package.as_str()),
        (LintSeverity::Error, "RuleDemo")
    );
}

#[test]
fn a_monitor_in_between_a_fallback_state_or_a_low_asil_clears_e004() {
    let of = |brake, asil, link| findings(&lift(&system(brake, asil, link)));
    let fallback = "exhibit state mode : BrakeMode;";
    for asil in ["ASIL_C", "ASIL_D"] {
        assert_eq!(of("", asil, DIRECT), ["E004 link"]);
        assert!(of("", asil, MONITORED).is_empty());
        assert!(of(fallback, asil, DIRECT).is_empty());
    }
    assert!(of("", "ASIL_B", DIRECT).is_empty());
}

#[test]
fn models_without_software_get_no_findings() {
    assert!(findings(&Model::new(sysml_std::std_packages())).is_empty());
}

/// `groups` partitions in a row, each with a task and a requirement, on nodes of 8 cores.
fn chain(groups: usize, wcet: f64) -> String {
    let mut defs = String::new();
    let mut parts = String::new();
    for i in 0..groups {
        let node = i / 10;
        let _ = write!(
            defs,
            r#"
    requirement def Goal{i} {{ @SafetyGoal {{ asil = "ASIL_B"; safeState = "Stop"; }} }}
    part def Task{i} :> SwTask {{
        attribute :>> period = 0.02 [s];
        attribute :>> deadline = 0.015 [s];
        attribute :>> wcet = {wcet:?} [s];
    }}
    part def Comp{i} :> SwPartition {{
        part task : Task{i};
        port dataIn : ~DataPort;
        port dataOut : DataPort;
        satisfy requirement : Goal{i};
    }}"#
        );
        let _ = write!(parts, "\n        part comp{i} : Comp{i};");
        let _ = write!(
            parts,
            "\n        allocation allocate comp{i} to node{node};"
        );
        if i % 10 == 0 {
            let _ = write!(parts, "\n        part node{node} : Node;");
        }
        if i > 0 {
            let from = i - 1;
            let _ = write!(
                parts,
                "\n        connection link{i} connect comp{from}.dataOut to comp{i}.dataIn;"
            );
        }
    }
    format!(
        "package Chain {{
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdSoftware::*;
    private import ISO26262Metadata::*;
    item def Data :> SwData;
    port def DataPort :> SwDataPort {{ out item payload : Data; }}
    part def Node :> ComputeNode {{ attribute :>> cores = 8; attribute :>> maxUtilization = 0.85; }}{defs}
    part def ChainSystem {{{parts}
    }}
}}"
    )
}

/// The rules look at every connection and allocation of every part: they must not look at each of
/// them for each other one. The limit is some twenty times what a debug build takes.
#[test]
fn two_thousand_elements_are_checked_at_once() {
    let model = lift(&chain(400, 0.002));
    let start = Instant::now();
    assert!(findings(&model).is_empty());
    let took = start.elapsed();
    println!("rules on 2000 elements: {took:?}");
    assert!(took.as_millis() < 1000, "{took:?}");
    assert_eq!(findings(&lift(&chain(400, 0.016))).len(), 400 + 40);
}
