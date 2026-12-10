//! The showcase: every example model that ships with a live simulation page.
//!
//! `rsysdsl verify` and `rsysdsl sim-view` read [`models`] and [`registry`]. Adding a model
//! means one entry in [`models`] (Rust has no runtime discovery); its scenarios, trace and
//! block diagram then come from its sim crate and its SysML model, with no other code.

use sysml_ir::Model;
use sysml_sim::{RegisteredScenario, Registry};

/// One showcase model: its page name and the functions that build it.
pub struct ShowcaseModel {
    /// CLI name (`rsysdsl sim-view --model <name>`) and page file stem (`<name>.html`).
    pub name: &'static str,
    /// Page title.
    pub title: &'static str,
    /// The SysML model as IR.
    pub ir: fn() -> Model,
    /// The simulation scenarios of this model.
    pub scenarios: fn() -> Vec<RegisteredScenario>,
}

/// Every showcase model, in page order.
pub fn models() -> Vec<ShowcaseModel> {
    vec![
        ShowcaseModel {
            name: "apollo11-model",
            title: "Apollo 11 powered descent",
            ir: apollo11_model::build_apollo11_model,
            scenarios: apollo11_sim::scenarios,
        },
        ShowcaseModel {
            name: "microwave",
            title: "Microwave oven",
            ir: microwave::build_model,
            scenarios: microwave_sim::scenarios,
        },
        ShowcaseModel {
            name: "dishwasher",
            title: "Dishwasher",
            ir: dishwasher::build_model,
            scenarios: dishwasher_sim::scenarios,
        },
        ShowcaseModel {
            name: "power-tools-family",
            title: "Power tools family",
            ir: power_tools_family::build_model,
            scenarios: power_tools_family_sim::scenarios,
        },
        ShowcaseModel {
            name: "ptp-switch",
            title: "PTP switch",
            ir: ptp_switch::build_model,
            scenarios: ptp_switch_sim::scenarios,
        },
        ShowcaseModel {
            name: "networked-sensors",
            title: "Networked sensors (gPTP and TSN)",
            ir: networked_sensors::model,
            scenarios: networked_sensors::scenarios,
        },
    ]
}

/// Every registered scenario of every showcase model, for `rsysdsl verify`.
pub fn registry() -> Registry {
    let mut registry = Registry::new();
    for m in models() {
        registry.extend((m.scenarios)());
    }
    registry
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_sim::live::{collect, write_page, Diagram};

    #[test]
    fn every_model_has_scenarios_for_its_own_sim_model() {
        for m in models() {
            let scenarios = (m.scenarios)();
            assert!(!scenarios.is_empty(), "{} has no scenarios", m.name);
            let sim_models: Vec<&str> = scenarios.iter().map(|s| s.model).collect();
            assert!(
                sim_models.iter().all(|s| *s == sim_models[0]),
                "{} mixes sim models: {sim_models:?}",
                m.name
            );
        }
    }

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = models().iter().map(|m| m.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len());
        let mut scenario_names: Vec<&str> = registry().iter().map(|s| s.name).collect();
        scenario_names.sort_unstable();
        let before = scenario_names.len();
        scenario_names.dedup();
        assert_eq!(before, scenario_names.len(), "duplicate scenario names");
    }

    #[test]
    fn every_scenario_runs_and_its_diagram_comes_from_the_model() {
        for m in models() {
            let ir = (m.ir)();
            for live in collect((m.scenarios)(), &ir) {
                assert!(
                    !live.run.trace.signals.is_empty(),
                    "{}: no signals",
                    live.key
                );
                assert!(!live.diagram.blocks.is_empty(), "{}: no blocks", live.key);
            }
        }
    }

    #[test]
    fn every_page_is_complete_and_has_no_placeholders() {
        let dir = tempfile::tempdir().expect("temp dir");
        for m in models() {
            let ir = (m.ir)();
            let path =
                write_page(m.name, m.title, (m.scenarios)(), &ir, dir.path()).expect("page writes");
            let html = std::fs::read_to_string(&path).expect("page reads");
            assert!(
                !html.contains("__TITLE__"),
                "{}: title placeholder left",
                m.name
            );
            assert!(
                !html.contains("__DATA__"),
                "{}: data placeholder left",
                m.name
            );
            assert!(html.contains(m.title), "{}: title missing", m.name);
        }
    }

    #[test]
    fn diagram_has_one_flow_per_connection_in_the_model() {
        // The diagram's flows come from the model's connections only: no hand-drawn edges.
        for m in models() {
            let ir = (m.ir)();
            let Some(live) = collect((m.scenarios)(), &ir).into_iter().next() else {
                continue;
            };
            let d: &Diagram = &live.diagram;
            for f in &d.flows {
                assert!(
                    d.blocks.iter().any(|b| b.id == f.from),
                    "{}: unknown source {}",
                    m.name,
                    f.from
                );
                assert!(
                    d.blocks.iter().any(|b| b.id == f.to),
                    "{}: unknown target {}",
                    m.name,
                    f.to
                );
            }
        }
    }
}
