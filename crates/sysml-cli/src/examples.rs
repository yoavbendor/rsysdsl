//! The built-in examples: their models, and what their simulations say about the requirements.

use sysml_ir::{Model, VerificationReport};

struct Example {
    name: &'static str,
    model: fn() -> Model,
    verification: Option<fn() -> VerificationReport>,
}

const fn example(
    name: &'static str,
    model: fn() -> Model,
    verification: Option<fn() -> VerificationReport>,
) -> Example {
    Example {
        name,
        model,
        verification,
    }
}

fn flight_controller() -> Model {
    Model::new(vec![
        sysml_emit::iso26262_metadata_package(),
        embedded_flight_controller::flight_controller::sysml_package(),
    ])
}

const EXAMPLES: [Example; 8] = [
    example(
        "apollo11-model",
        apollo11_model::build_apollo11_model,
        Some(apollo11_sim::run_nominal_verification),
    ),
    example("embedded-flight-controller", flight_controller, None),
    example(
        "microwave",
        microwave::build_model,
        Some(microwave_sim::verification_report),
    ),
    example(
        "dishwasher",
        dishwasher::build_model,
        Some(dishwasher_sim::verification_report),
    ),
    example(
        "power-tools-family",
        power_tools_family::build_model,
        Some(power_tools_family_sim::verification_report),
    ),
    example("power-tools-line", power_tools_line::build_model, None),
    example(
        "ptp-switch",
        ptp_switch::build_model,
        Some(ptp_switch_sim::verification_report),
    ),
    example("networked-sensors", networked_sensors::model, None),
];

fn names(of: impl Fn(&&Example) -> bool) -> String {
    let names: Vec<_> = EXAMPLES.iter().filter(of).map(|e| e.name).collect();
    names.join(", ")
}

fn find(name: &str) -> Result<&'static Example, String> {
    let found = EXAMPLES.iter().find(|e| e.name == name);
    found.ok_or_else(|| format!("unknown model '{name}' (available: {})", names(|_| true)))
}

pub(crate) fn model(name: &str) -> Result<Model, String> {
    Ok((find(name)?.model)())
}

pub(crate) fn verification(name: &str) -> Result<VerificationReport, String> {
    let run = find(name)?.verification.ok_or_else(|| {
        let available = names(|e| e.verification.is_some());
        format!("`--verify` has no simulation for model '{name}' (available: {available})")
    })?;
    Ok(run())
}
