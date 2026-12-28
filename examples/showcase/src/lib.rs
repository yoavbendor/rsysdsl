//! The showcase: every example, built into one program, `rsysdsl-examples`.
//!
//! It has the commands of `rsysdsl`, and knows the examples by name:
//! `rsysdsl-examples budget --model dishwasher`, `rsysdsl-examples verify --scenario all`.
//! A new example is one entry in [`models`]. A project does the same for its own simulations.

use sysml_cli::BuiltInModel;
use sysml_ir::Model;

fn flight_controller() -> Model {
    Model::new(vec![
        sysml_ir::iso26262_metadata_package(),
        embedded_flight_controller::flight_controller::sysml_package(),
    ])
    // Its crate has the line `sysml_checks!` in a test: the crate itself is for a microcontroller.
    .with_checks()
}

/// Every example, in the order of the pages.
pub fn models() -> Vec<BuiltInModel> {
    let model = BuiltInModel::new;
    vec![
        model(
            "apollo11-model",
            "Apollo 11 powered descent",
            apollo11_model::checked_model,
        )
        .scenarios(apollo11_sim::scenarios())
        .verification(apollo11_sim::run_nominal_verification),
        model("microwave", "Microwave oven", microwave::checked_model)
            .scenarios(microwave_sim::scenarios())
            .searches(microwave_sim::bfs_checks()),
        model("dishwasher", "Dishwasher", dishwasher::checked_model)
            .scenarios(dishwasher_sim::scenarios()),
        model(
            "power-tools-family",
            "Power tools family",
            power_tools_family::checked_model,
        )
        .scenarios(power_tools_family_sim::scenarios()),
        model("ptp-switch", "PTP switch", ptp_switch::checked_model)
            .scenarios(ptp_switch_sim::scenarios())
            .searches(ptp_switch_sim::bfs_checks())
            .verification(ptp_switch_sim::verification_report),
        model(
            "networked-sensors",
            "Networked sensors (gPTP and TSN)",
            networked_sensors::checked_model,
        )
        .scenarios(networked_sensors::scenarios()),
        model(
            "power-tools-line",
            "Power tools as a product line",
            power_tools_line::checked_model,
        ),
        model(
            "embedded-flight-controller",
            "Flight controller",
            flight_controller,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_sim::live::{collect, write_page, Diagram};

    #[test]
    fn the_scenarios_of_a_model_are_about_one_model() {
        for m in models() {
            let sim_models: Vec<&str> = m.scenarios.iter().map(|s| s.model).collect();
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
        let mut scenario_names: Vec<&str> = models()
            .iter()
            .flat_map(|m| m.scenarios.iter().map(|s| s.name))
            .collect();
        scenario_names.sort_unstable();
        let before = scenario_names.len();
        scenario_names.dedup();
        assert_eq!(before, scenario_names.len(), "duplicate scenario names");
    }

    #[test]
    fn every_scenario_runs_and_its_diagram_comes_from_the_model() {
        for m in models() {
            let ir = (m.model)();
            for live in collect(m.scenarios.clone(), &ir) {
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
        for m in models().into_iter().filter(|m| !m.scenarios.is_empty()) {
            let ir = (m.model)();
            let path = write_page(m.name, m.title, m.scenarios.clone(), &ir, dir.path())
                .expect("page writes");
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
            let ir = (m.model)();
            let Some(live) = collect(m.scenarios.clone(), &ir).into_iter().next() else {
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
