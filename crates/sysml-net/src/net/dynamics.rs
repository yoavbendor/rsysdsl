//! Dynamic attributes and the laws that move them (DESIGN 2026-12-18, step 3).
//!
//! A model part declares values that evolve during a run (a temperature, a drift) and a law
//! for them by implementing [`Dynamics`]. A [`crate::sim::LiveSim`] calls the law every law
//! step with what the simulation measured (the bandwidth each of the node's ports served) and
//! the environment, records each dynamic value under the node's path, and then takes any
//! parameter the law changed (for example a clock drift that follows temperature) into the run.
//!
//! The library laws here are exact for a step: a first-order linear law is integrated with
//! its closed form, not a numerical scheme, so the step length changes nothing while the
//! inputs are constant.

use sysml_dsl::sysml;

/// The bandwidth one port of the node served during the last law step (wire bits per second,
/// preamble and gap included).
#[derive(Debug, Clone, PartialEq)]
pub struct PortLoad {
    pub port: String,
    pub tx_bps: f64,
    pub rx_bps: f64,
}

/// What a law sees at the end of a law step.
#[derive(Debug, Clone)]
pub struct LawInputs<'a> {
    /// True time at the end of the step (s).
    pub t_s: f64,
    /// Length of the step (s).
    pub dt_s: f64,
    /// The environment's ambient temperature (°C).
    pub ambient_c: f64,
    /// The node's ports.
    pub ports: &'a [PortLoad],
}

impl LawInputs<'_> {
    /// Bandwidth served in both directions over all the node's ports (bit/s).
    pub fn served_bps(&self) -> f64 {
        self.ports.iter().map(|p| p.tx_bps + p.rx_bps).sum()
    }
}

/// A dynamic value for the record: name below the node's path, value, unit.
#[derive(Debug, Clone, PartialEq)]
pub struct DynamicValue {
    pub name: &'static str,
    pub value: f64,
    pub unit: &'static str,
}

/// The laws of a model part. Implement it and declare the node with
/// `net_node!(MyType, field: Kind, dynamics)`.
pub trait Dynamics {
    /// Advance the dynamic values over one law step.
    fn step(&mut self, inputs: &LawInputs);
    /// The dynamic values, recorded after every step under `<system>.<node>.<name>`.
    fn dynamic_values(&self) -> Vec<DynamicValue> {
        Vec::new()
    }
}

/// Exact step of the first-order law `dx/dt = (target - x) / tau` over `dt`.
pub fn first_order(x: f64, target: f64, tau_s: f64, dt_s: f64) -> f64 {
    if tau_s <= 0.0 {
        return target;
    }
    target + (x - target) * (-dt_s / tau_s).exp()
}

pub use thermal::{crystal_drift, heating, heating_step, Tempco, ThermalMass};

/// Heat and what it does to a clock. rustc and SysML have the same formulas: a law
/// (`rate_of = ..`) is what the simulation integrates and what the model says.
#[sysml::package(name = "SysmlStdThermal", library)]
#[allow(clippy::excessive_precision)]
pub mod thermal {
    use sysml_dsl::prelude::*;

    /// A body that heats with the power it dissipates and cools towards ambient.
    #[sysml::part]
    #[derive(Debug, Clone, PartialEq)]
    pub struct ThermalMass {
        /// Junction-to-ambient thermal resistance.
        #[sysml::attr(name = "thermalResistance", unit = "K/W")]
        pub thermal_resistance_k_per_w: f64,
        #[sysml::attr(name = "heatCapacity", unit = "J/K")]
        pub heat_capacity_j_per_k: f64,
        /// Power dissipated at zero traffic.
        #[sysml::attr(name = "idlePower", unit = "W")]
        pub idle_power_w: f64,
        /// Further power per Gbit/s served (W).
        #[sysml::attr(name = "powerPerGbps", dimensionless)]
        pub power_w_per_gbps: f64,
        /// Changes during a run; its value at the start of the run is the initial value (°C).
        #[sysml::attr(name = "temperature", dimensionless)]
        pub temperature_c: f64,
    }

    /// `C dT/dt = P - (T - T_ambient) / R`, with `P = idle + per_gbps * served Gbit/s`.
    #[sysml::calc(rate_of = ThermalMass::temperature_c)]
    pub fn heating(mass: &ThermalMass, served_gbps: f64, ambient_c: f64) -> f64 {
        let power = mass.idle_power_w + mass.power_w_per_gbps * served_gbps;
        let loss = (mass.temperature_c - ambient_c) / mass.thermal_resistance_k_per_w;
        (power - loss) / mass.heat_capacity_j_per_k
    }

    /// How an oscillator's frequency error follows its temperature.
    #[sysml::part]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Tempco {
        /// Drift at the reference temperature (ppm).
        #[sysml::attr(name = "baseDrift", dimensionless)]
        pub base_drift_ppm: f64,
        /// Reference temperature (°C).
        #[sysml::attr(name = "referenceTemperature", dimensionless)]
        pub reference_c: f64,
        /// ppm per K.
        #[sysml::attr(name = "linear", dimensionless)]
        pub linear_ppm_per_k: f64,
        /// ppm per K².
        #[sysml::attr(name = "quadratic", dimensionless)]
        pub quadratic_ppm_per_k2: f64,
    }

    /// `drift = base + linear (T - T0) + quadratic (T - T0)^2` (ppm).
    #[sysml::calc]
    pub fn crystal_drift(crystal: &Tempco, temperature_c: f64) -> f64 {
        let above = temperature_c - crystal.reference_c;
        crystal.base_drift_ppm
            + crystal.linear_ppm_per_k * above
            + crystal.quadratic_ppm_per_k2 * above * above
    }
}

impl ThermalMass {
    /// Steady temperature for a served bandwidth and an ambient temperature.
    pub fn steady_c(&self, served_bps: f64, ambient_c: f64) -> f64 {
        let p = self.idle_power_w + self.power_w_per_gbps * served_bps * 1e-9;
        ambient_c + p * self.thermal_resistance_k_per_w
    }

    /// Time constant `R C` (s).
    pub fn tau_s(&self) -> f64 {
        self.thermal_resistance_k_per_w * self.heat_capacity_j_per_k
    }

    /// Advance the temperature exactly over `dt_s` at constant load and ambient.
    pub fn step(&mut self, served_bps: f64, ambient_c: f64, dt_s: f64) {
        if self.tau_s() > 0.0 {
            heating_step(self, served_bps * 1e-9, ambient_c, dt_s);
        } else {
            self.temperature_c = self.steady_c(served_bps, ambient_c);
        }
    }
}

impl Tempco {
    pub fn drift_ppm(&self, temperature_c: f64) -> f64 {
        crystal_drift(self, temperature_c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_order_steps_compose_exactly() {
        let one = first_order(25.0, 60.0, 4.0, 10.0);
        let mut x = 25.0;
        for _ in 0..1000 {
            x = first_order(x, 60.0, 4.0, 0.01);
        }
        assert!((x - one).abs() < 1e-9, "{x} vs {one}");
        assert_eq!(first_order(25.0, 60.0, 0.0, 0.01), 60.0);
    }

    #[test]
    fn thermal_mass_reaches_its_steady_temperature() {
        let mut m = ThermalMass {
            thermal_resistance_k_per_w: 20.0,
            heat_capacity_j_per_k: 0.5,
            idle_power_w: 0.5,
            power_w_per_gbps: 1.0,
            temperature_c: 25.0,
        };
        // 0.5 W + 1 W/Gbit/s * 0.5 Gbit/s = 1 W -> 25 + 20 = 45 °C, tau = 10 s.
        assert!((m.steady_c(0.5e9, 25.0) - 45.0).abs() < 1e-12);
        m.step(0.5e9, 25.0, 10.0);
        let expect = 45.0 - 20.0 * (-1.0f64).exp();
        assert!((m.temperature_c - expect).abs() < 1e-12);
    }

    #[test]
    fn the_model_says_what_the_simulation_does() {
        let model = sysml_dsl::ir::Model::new(vec![thermal::sysml_package()]);
        let text = sysml_emit::emit_model(&model);
        for line in [
            "@LawMetadata::RateOf { feature = \"ThermalMass::temperature\"; }",
            "attribute loss = (mass.temperature - ambientC) / mass.thermalResistance;",
            "= (power - loss) / mass.heatCapacity;",
            "attribute above = temperatureC - crystal.referenceTemperature;",
        ] {
            assert!(text.contains(line), "missing `{line}` in:\n{text}");
        }
    }

    #[test]
    fn tempco_is_parabolic_around_the_reference() {
        let t = Tempco {
            base_drift_ppm: 5.0,
            reference_c: 25.0,
            linear_ppm_per_k: 0.0,
            quadratic_ppm_per_k2: -0.034,
        };
        assert_eq!(t.drift_ppm(25.0), 5.0);
        assert!((t.drift_ppm(35.0) - (5.0 - 3.4)).abs() < 1e-12);
        assert_eq!(t.drift_ppm(15.0), t.drift_ppm(35.0));
    }
}
