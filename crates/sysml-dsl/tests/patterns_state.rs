//! The first PATTERNS.md Pattern 4 snippet (a part, its guarded state machine and the test that drives it),
//! compiled and audited; the test also checks the snippet is still in PATTERNS.md as written here.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Thermal")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod thermal {
    use super::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ThermalAlert {
        #[sysml::attr(default = 0.0, unit = "K")]
        pub measured_temp: f64,
    }

    #[sysml::part]
    #[sysml::exhibit(name = "mode", state = PlantMode)]
    #[derive(Debug, Clone, Copy)]
    pub struct ThermalPlant {
        #[sysml::attr(default = 350.0, unit = "K")]
        pub shutdown_temp: Quantity<f64>,
    }

    #[sysml::state(subject = ThermalPlant)] // the guards may read `subject.<field>`
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PlantMode {
        #[sysml::initial]
        #[sysml::transition(
            on = ThermalAlert,
            guard = event.measured_temp > subject.shutdown_temp,
            to = SafeShutdown
        )]
        Operating,
        SafeShutdown,
    }
}
use thermal::*;

#[test]
fn plant_shuts_down_on_overtemp() {
    let plant = ThermalPlant::default();
    let mut mode = PlantMode::Operating;
    let normal = ThermalAlert {
        measured_temp: 300.0,
    };
    assert_eq!(mode.dispatch_with(&normal, &plant), StepOutcome::Ignored); // guard false
    assert_eq!(mode, PlantMode::Operating);
    let alert = ThermalAlert {
        measured_temp: 360.0,
    };
    assert_eq!(
        mode.dispatch_with(&alert, &plant),
        StepOutcome::Moved(PlantMode::SafeShutdown)
    );
}

#[test]
fn the_part_shows_its_states_in_the_model() {
    let model = Model::new(vec![thermal::sysml_package()]);
    let text = sysml_emit::emit_model(&model);
    assert!(text.contains("exhibit state mode : PlantMode"), "{text}");
    let audit = sysml_analyze::audit_model_with_stdlib("thermal", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{text}"
    );
}

#[test]
fn the_snippet_is_in_patterns_md() {
    let doc = include_str!("../../../.agents/skills/rsysdsl-modeling/references/PATTERNS.md");
    let here = include_str!("patterns_state.rs");
    let model = here.split("    use super::*;\n\n").nth(1).unwrap();
    let model = model.split("}\nuse thermal::*;").next().unwrap();
    let test = here.split("use thermal::*;\n\n").nth(1).unwrap();
    let test = test.split("\n\n#[test]").next().unwrap();
    for snippet in [unindented(model), test.to_string()] {
        assert!(
            doc.contains(snippet.trim()),
            "not in PATTERNS.md:\n{snippet}"
        );
    }
}

/// The lines of a module without its indentation.
fn unindented(text: &str) -> String {
    let lines = text.lines().map(|l| l.strip_prefix("    ").unwrap_or(l));
    lines.collect::<Vec<_>>().join("\n")
}
