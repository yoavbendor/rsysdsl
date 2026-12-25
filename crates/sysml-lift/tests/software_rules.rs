//! The software/hardware rules of `rsysdsl lint` (`E003` timing, `E004` safety, `W001` allocation) on
//! SysML text: each fault is found, each remedy clears it, and a large model takes no time.

use std::fmt::Write;
use std::time::Instant;

use sysml_analyze::{check_software_rules, lint_model, Severity};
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
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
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
        (Severity::Error, "RuleDemo")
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

/// `code element: message` of each finding in a package with the text `members`: without the library
/// `SysmlStdSoftware`, and with it.
fn messages(members: &str) -> [Vec<String>; 2] {
    let text = format!(
        "package Car {{
            private import ScalarValues::*;
            private import SI::*;
            private import SysmlStdSoftware::*;
            private import ISO26262Metadata::*;
            {members}
        }}"
    );
    let of = |model: &Model| {
        let found = check_software_rules(model);
        let text =
            |d: &sysml_analyze::IrDiagnostic| format!("{} {}: {}", d.code, d.element, d.message);
        let mut found: Vec<_> = found.iter().map(text).collect();
        found.sort();
        found
    };
    let model = lift(&text);
    let mut packages = sysml_std::std_packages();
    packages.extend(model.packages.clone());
    [of(&model), of(&Model::new(packages))]
}

/// Checks that there is one finding for each of `expected`, and that it has the words. It must not
/// matter whether the library is loaded.
#[track_caller]
fn assert_found(members: &str, expected: &[&str]) {
    let [found, with_library] = messages(members);
    assert_eq!(found, with_library, "{members}");
    let is_right = found.len() == expected.len()
        && found
            .iter()
            .zip(expected)
            .all(|(f, words)| words.split('|').all(|w| f.contains(w)));
    assert!(
        is_right,
        "{members}\nexpected {expected:#?}\nfound {found:#?}"
    );
}

#[test]
fn a_task_must_fit_into_its_time() {
    for (values, expected) in [
        // As long as it may take, and due when it starts again.
        (
            "period = 10 [ms]; deadline = 10 [ms]; wcet = 10 [ms];",
            None,
        ),
        ("period = 10 [ms]; wcet = 10 [ms];", None),
        (
            "period = 0.01 [s]; deadline = 0.01 [s]; wcet = 5 [ms];",
            None,
        ),
        ("period = 10 [ms]; wcet = 0 [ms];", None),
        (
            "period = 10 [ms]; deadline = 10 [ms]; wcet = 20 [ms];",
            Some("wcet (0.02 s) > deadline (0.01 s)"),
        ),
        (
            "period = 10 [ms]; deadline = 20 [ms]; wcet = 1 [ms];",
            Some("deadline (0.02 s) > period (0.01 s)"),
        ),
        (
            "period = 10 [ms]; wcet = 20 [ms];",
            Some("wcet (0.02 s) > period (0.01 s)"),
        ),
        (
            "period = 0 [ms]; wcet = 5 [ms];",
            Some("non-positive period (0 s)"),
        ),
        (
            "period = 10 [ms]; wcet = -1 [ms];",
            Some("negative wcet (-0.001 s)"),
        ),
    ] {
        let values = values.replace("; ", "; attribute :>> ");
        let task = format!("part def Task :> SwTask {{ attribute :>> {values} }}");
        let expected = expected.map(|e| format!("E003 Task|{e}"));
        assert_found(&task, &expected.as_deref().into_iter().collect::<Vec<_>>());
    }
}

#[test]
fn a_node_must_have_time_for_its_tasks() {
    let node = |cores: &str, max: &str, members: &str| {
        format!(
            "part def Task :> SwTask {{ attribute :>> period = 10 [ms]; attribute :>> wcet = 2.5 [ms]; }}
            part def Ecu :> ComputeNode {{ {cores} {max} }}
            part def CarSystem {{ part ecu : Ecu; {members} }}"
        )
    };
    let half = "attribute :>> maxUtilization = 0.5;";
    let two = "part a : Task; part b : Task; allocate a to ecu; allocate b to ecu;";
    let three = format!("{two} part c : Task; allocate c to ecu;");
    assert_found(&node("", half, two), &[]);
    assert_found(
        &node("", half, &three),
        &["E003 Ecu|75.0% exceeds limit 50.0% (1 core"],
    );
    assert_found(&node("attribute :>> cores = 2;", half, &three), &[]);
    assert_found(&node("", "", &three), &[]);
    // A partition brings its tasks: here four of them, and one more in the partition inside.
    let partition = "part def Inner :> SwPartition { part t : Task; }
        part def Outer :> SwPartition { part t : Task[4]; part inner : Inner; ref part other : Task; }
        part def Whole { part ecu : Ecu; part p : Outer; allocate p to ecu; }";
    assert_found(
        &(node("", half, "") + partition),
        &["E003 Ecu|125.0% exceeds limit 50.0%"],
    );
    // One that contains itself is counted once.
    let endless = "part def Loop :> SwPartition { part t : Task[3]; part again : Loop; }
        part def Whole { part ecu : Ecu; part p : Loop; allocate p to ecu; }";
    assert_found(&(node("", half, "") + endless), &["E003 Ecu|75.0% exceeds"]);
    // A period of nothing is a fault of the task, not of the node.
    let never =
        "part def Never :> SwTask { attribute :>> period = 0 [ms]; attribute :>> wcet = 5 [ms]; }
        part def Whole { part ecu : Ecu; part t : Never; allocate t to ecu; }";
    assert_found(&(node("", half, "") + never), &["E003 Never|non-positive"]);
}

/// A requirement `GoalX` for each level, and partitions that need none.
const GOALS: &str = r#"
    item def Cmd :> SwData;
    port def CmdPort :> SwDataPort { out item payload : Cmd; }
    requirement def GoalQM { @SafetyGoal { asil = "QM"; safeState = "SafeStop"; } }
    requirement def GoalA { @SafetyGoal { asil = "ASIL_A"; safeState = "SafeStop"; } }
    requirement def GoalB { @SafetyGoal { asil = "ASIL_B"; safeState = "SafeStop"; } }
    requirement def GoalC { @SafetyGoal { asil = "ASIL_C"; safeState = "SafeStop"; } }
    requirement def GoalD { @SafetyGoal { asil = "ASIL_D"; safeState = "SafeStop"; } }
    part def Ecu :> ComputeNode;
    part def Brake :> SwPartition { port cmdIn : ~CmdPort; satisfy requirement : GoalD; }
"#;

#[test]
fn a_partition_that_matters_for_safety_must_be_on_a_node() {
    let with = |def: &str| {
        format!(
            "{GOALS} part def Whole {{ part ecu : Ecu; part b : Brake; allocate b to ecu; }} {def}"
        )
    };
    let of = |goal: &str| {
        with(&format!(
            "part def P :> SwPartition {{ satisfy requirement : {goal}; }}"
        ))
    };
    assert_found(&of("GoalQM"), &[]);
    for level in ["A", "B", "C", "D"] {
        assert_found(
            &of(&format!("Goal{level}")),
            &[&format!("W001 P|(ASIL_{level})")],
        );
    }
    // Only partitions run on a node.
    assert_found(
        &with("part def Second :> ComputeNode { satisfy requirement : GoalD; }"),
        &[],
    );
    // A part that has nothing to do with the library, even if it is called like something there.
    assert_found(&with("part def Case { satisfy requirement : GoalD; }"), &[]);
    // Split into two: each half has the level that the split gives it.
    let split = |left: &str| {
        with(&format!(
            r#"part def P :> SwPartition {{ satisfy requirement : GoalD; }}
            part def Q :> SwPartition {{ satisfy requirement : GoalD; }}
            part def Split {{ @AsilDecomposition {{ parentAsil = "ASIL_D"; leftAsil = "{left}"; rightAsil = "ASIL_D"; leftPart = "P"; rightPart = "Q"; }} }}"#
        ))
    };
    assert_found(&split("QM"), &["W001 Q|(ASIL_D)"]);
    assert_found(&split("ASIL_B"), &["W001 P|(ASIL_B)", "W001 Q|(ASIL_D)"]);
}

#[test]
fn data_from_a_source_that_nobody_trusts_is_found() {
    let system = |defs: &str, parts: &str| {
        format!(
            "{GOALS} {defs}
            part def Whole {{ part ecu : Ecu; part brake : Brake; allocate brake to ecu; {parts} }}"
        )
    };
    let source = "part def Source :> SwPartition { port cmdIn : ~CmdPort; port cmdOut : CmdPort; ";
    let from = |rest: &str, link: &str| {
        let parts = format!(
            "part source : Source; allocate source to ecu; connection link connect {link};"
        );
        system(&format!("{source} {rest} }}"), &parts)
    };
    let link = "source.cmdOut to brake.cmdIn";
    let found = "E004 link|`Brake` (ASIL_D)|`Source` (QM)";
    assert_found(&from("", link), &[found]);
    // It does not matter which end is written first, also without a port that is known.
    assert_found(&from("", "brake.cmdIn to source.cmdOut"), &[found]);
    assert_found(&from("", "source.unknown to brake.unknown"), &[found]);
    assert_found(&from("", "brake.unknown to source.unknown"), &[]);
    // One with a level is trusted, unless an AI decides in it.
    assert_found(&from("satisfy requirement : GoalB;", link), &[]);
    let ai = from("satisfy requirement : GoalB;", link)
        .replace("Source :> SwPartition", "Source :> AiComponent");
    assert_found(&ai, &["E004 link|`Source` (ASIL_B, AI component)"]);
    // Through a bus.
    let bus = "part def Bus :> BusChannel { port cmdIn : ~CmdPort; port cmdOut : CmdPort; }";
    let parts = "part source : Source; part bus : Bus;
        connection into connect source.cmdOut to bus.cmdIn;
        connection onward connect bus.cmdOut to brake.cmdIn;";
    assert_found(
        &system(&format!("{source} }} {bus}"), parts),
        &["E004 into|`Source` (QM)"],
    );
    // The port gets its type where it is redefined.
    let parts = "part source : Source; part late : Late; allocate late to ecu;
        connection link connect late.cmdIn to source.cmdOut;";
    for port in ["cmdIn", "Base::cmdIn"] {
        let defs = format!(
            "{source} }} part def Base :> SwPartition {{ port cmdIn; }}
            part def Late :> Base {{ port :>> {port} : ~CmdPort; satisfy requirement : GoalD; }}"
        );
        assert_found(&system(&defs, parts), &["E004 link|`Late` (ASIL_D)"]);
    }
}

#[test]
fn only_the_safe_state_is_a_fallback() {
    let of = |state: &str| {
        let machine = format!("exhibit state mode {{ state Outer {{ state {state}; }} }}");
        findings(&lift(&system(&machine, "ASIL_D", DIRECT)))
    };
    assert_eq!(of("Nominal"), ["E004 link"]);
    assert_eq!(of("safeStop"), [""; 0]);
}

#[test]
fn a_part_can_be_of_a_type_of_the_library() {
    let [_, found] = messages(&format!(
        "{GOALS} part def Whole {{
            part ecu : Ecu; part brake : Brake; allocate brake to ecu;
            part ai : AiComponent; connection link connect ai.cmd to brake.cmdIn;
        }}"
    ));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("(QM, AI component)"), "{found:?}");
}

/// The author's own definition with a name from the library is not the library's.
#[test]
fn a_name_from_the_library_may_be_used_for_something_else() {
    let times = "attribute :>> period = 10 [ms]; attribute :>> wcet = 20 [ms];";
    let own =
        "part def SwTask { attribute period : DurationValue; attribute wcet : DurationValue; }";
    assert_found(&format!("{own} part def Task :> SwTask {{ {times} }}"), &[]);
    let qualified = format!("{own} part def Task :> SysmlStdSoftware::SwTask {{ {times} }}");
    assert_found(&qualified, &["E003 Task|wcet"]);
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
