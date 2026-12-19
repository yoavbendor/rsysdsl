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

/// The surroundings of the network.
#[derive(Debug, Clone, PartialEq)]
pub struct Environment {
    pub ambient_c: f64,
}

impl Default for Environment {
    fn default() -> Self {
        Self { ambient_c: 25.0 }
    }
}

/// Exact step of the first-order law `dx/dt = (target - x) / tau` over `dt`.
pub fn first_order(x: f64, target: f64, tau_s: f64, dt_s: f64) -> f64 {
    if tau_s <= 0.0 {
        return target;
    }
    target + (x - target) * (-dt_s / tau_s).exp()
}

/// A body that heats with the power it dissipates and cools towards ambient:
/// `C dT/dt = P - (T - T_ambient) / R`, with `P = idle + per_gbps * served Gbit/s`.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalMass {
    /// Junction-to-ambient thermal resistance (K/W).
    pub thermal_resistance_k_per_w: f64,
    /// Heat capacity (J/K).
    pub heat_capacity_j_per_k: f64,
    /// Power dissipated at zero traffic (W).
    pub idle_power_w: f64,
    /// Further power per Gbit/s served (W).
    pub power_w_per_gbps: f64,
    /// Dynamic: the temperature (°C); its value at the start of the run is the initial value.
    pub temperature_c: f64,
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
        self.temperature_c = first_order(
            self.temperature_c,
            self.steady_c(served_bps, ambient_c),
            self.tau_s(),
            dt_s,
        );
    }
}

/// An oscillator's frequency error against temperature:
/// `drift = base + linear (T - T0) + quadratic (T - T0)^2` (ppm).
#[derive(Debug, Clone, PartialEq)]
pub struct Tempco {
    /// Drift at the reference temperature (ppm).
    pub base_drift_ppm: f64,
    pub reference_c: f64,
    pub linear_ppm_per_k: f64,
    pub quadratic_ppm_per_k2: f64,
}

impl Tempco {
    pub fn drift_ppm(&self, temperature_c: f64) -> f64 {
        let d = temperature_c - self.reference_c;
        self.base_drift_ppm + self.linear_ppm_per_k * d + self.quadratic_ppm_per_k2 * d * d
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
