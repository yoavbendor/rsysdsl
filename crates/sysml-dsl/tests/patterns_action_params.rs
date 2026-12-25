//! The PATTERNS.md Pattern 3 snippet on action inputs and outputs, compiled and audited; the test also checks
//! the snippet is still in PATTERNS.md as written here, so the two cannot drift apart.

use sysml_dsl::prelude::*;

#[sysml::package(name = "PumpBehaviour")]
#[sysml::import("ScalarValues::*")]
pub mod pump {
    use super::*;

    /// A pressure reading.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PressureReading {}

    /// A command to the valve.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ValveCommand {}

    /// Reads the pressure sensor.
    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ReadPressure {
        #[sysml::out_param]
        pub reading: PressureReading,
    }

    /// Turns a reading into a valve command.
    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct RegulatePressure {
        #[sysml::in_param]
        pub reading: PressureReading,
        #[sysml::out_param]
        pub command: ValveCommand,
    }

    /// The pump controller reads and regulates.
    #[sysml::part]
    #[sysml::perform(read: ReadPressure)]
    #[sysml::perform(regulate: RegulatePressure)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PumpController {}
}

#[test]
fn action_inputs_and_outputs_compile_emit_and_audit() {
    let model = Model::new(vec![pump::sysml_package()]);
    let text = sysml_emit::emit_model(&model);
    assert!(text.contains("in reading : PressureReading"), "{text}");
    assert!(text.contains("out command : ValveCommand"), "{text}");
    let audit = sysml_analyze::audit_model_with_stdlib("pump", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{text}"
    );
}

#[test]
fn the_snippet_is_in_patterns_md() {
    let doc = include_str!("../../../.agents/skills/rsysdsl-modeling/references/PATTERNS.md");
    let me = include_str!("patterns_action_params.rs");
    let start = me.find("    /// A pressure reading.").unwrap();
    let end = me.find("    pub struct PumpController {}").unwrap()
        + "    pub struct PumpController {}".len();
    let snippet: String = me[start..end]
        .lines()
        .map(|l| l.strip_prefix("    ").unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        doc.contains(&snippet),
        "PATTERNS.md Pattern 3 no longer has the snippet:\n{snippet}"
    );
}
