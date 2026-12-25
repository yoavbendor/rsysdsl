//! # Power tools, as a product line in layers
//!
//! The same 18V cordless tool family as `examples/power_tools_family`, modeled the way
//! engineering and project management think of it (Pattern 11 of the modeling skill):
//!
//! | layer | package | holds |
//! |---|---|---|
//! | modules | `PowerToolsModules` | every module once, and named module variants |
//! | product core | `PowerToolsCore` | the cordless platform every tool has, wired once |
//! | product features | `PowerToolsFeatures` | Drilling, Hammer, Impact, Cutting, Work light: optional modules and their wiring to the core |
//! | products | `PowerToolsProducts` | Drill, Hammer Drill, Impact Driver, Circular Saw |
//!
//! `power_tools_family` stays as the "before" model: one package with every tool in it.
//! `rsysdsl product-matrix --model power-tools-line --format markdown` prints the matrix,
//! `rsysdsl emit --model power-tools-line --product CircularSaw` one tool's slice.

use sysml_dsl::prelude::*;

/// The module library.
#[sysml::package(name = "PowerToolsModules", layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod power_tools_modules {
    use super::*;

    /// DC power from the pack.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct DcPowerPort {}

    /// A rotating shaft.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct ShaftPort {}

    /// A logic-level command or status line.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct SignalPort {}

    /// Slide-on 18V lithium-ion pack, 2 Ah.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryPack {
        #[sysml::attr(budget = "mass", default = 0.40, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 129600.0, unit = "J")]
        pub energy_capacity: Quantity<f64>,
        #[sysml::port]
        pub power_out: DcPowerPort,
    }

    /// The 5 Ah pack: more runtime for the saw, heavier.
    #[sysml::module(variant_of = BatteryPack)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryPack5Ah {
        #[sysml::attr(redefines = "mass", default = 0.65, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(redefines = "energyCapacity", default = 324000.0, unit = "J")]
        pub energy_capacity: Quantity<f64>,
    }

    /// Three-phase MOSFET inverter and tool MCU on one board.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct MotorController {
        #[sysml::attr(budget = "mass", default = 0.08, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 30.0, unit = "A")]
        pub overcurrent_limit: Quantity<f64>,
        #[sysml::port]
        pub power_in: Conjugated<DcPowerPort>,
        #[sysml::port]
        pub motor_drive: DcPowerPort,
        #[sysml::port]
        pub trigger_in: Conjugated<SignalPort>,
        #[sysml::port]
        pub sensor_in: Conjugated<SignalPort>,
        #[sysml::port]
        pub guard_in: Conjugated<SignalPort>,
    }

    /// Brushless outer-rotor spindle motor.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BrushlessMotor {
        #[sysml::attr(budget = "mass", default = 0.45, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 500.0, unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::port]
        pub power_in: Conjugated<DcPowerPort>,
        #[sysml::port]
        pub shaft_out: ShaftPort,
    }

    /// The high-power winding for the saw and the hammer drill.
    #[sysml::module(variant_of = BrushlessMotor)]
    #[derive(Debug, Clone, Copy)]
    pub struct BrushlessMotorHighPower {
        #[sysml::attr(redefines = "mass", default = 0.62, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(redefines = "ratedPower", default = 1100.0, unit = "W")]
        pub rated_power: Quantity<f64>,
    }

    /// Variable-speed trigger switch with forward/reverse.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct TriggerSwitch {
        #[sysml::attr(budget = "mass", default = 0.03, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub cmd_out: SignalPort,
    }

    /// NTC thermistor on the motor winding.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct TemperatureSensor {
        #[sysml::attr(budget = "mass", default = 0.005, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 423.15, unit = "K")]
        pub max_measurable_temp: Quantity<f64>,
        #[sysml::port]
        pub reading_out: SignalPort,
    }

    /// Two-speed planetary gearbox.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct PlanetaryGearbox {
        #[sysml::attr(budget = "mass", default = 0.30, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(dimensionless, default = 18.0)]
        pub gear_ratio: f64,
        #[sysml::port]
        pub shaft_in: Conjugated<ShaftPort>,
        #[sysml::port]
        pub shaft_out: ShaftPort,
    }

    /// The all-metal gearbox of the hammer drill.
    #[sysml::module(variant_of = PlanetaryGearbox)]
    #[derive(Debug, Clone, Copy)]
    pub struct PlanetaryGearboxMetal {
        #[sysml::attr(redefines = "mass", default = 0.42, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// 13 mm keyless chuck.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct KeylessChuck {
        #[sysml::attr(budget = "mass", default = 0.25, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 0.013, unit = "m")]
        pub capacity: Quantity<f64>,
        #[sysml::port]
        pub shaft_in: Conjugated<ShaftPort>,
    }

    /// Ratchet hammer clutch between gearbox and chuck.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct HammerClutch {
        #[sysml::attr(budget = "mass", default = 0.12, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 0.0003, unit = "J")]
        pub impact_energy: Quantity<f64>,
    }

    /// Rotary anvil hammer for tangential impacts.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ImpactAnvil {
        #[sysml::attr(budget = "mass", default = 0.42, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 55.0, unit = "Hz")]
        pub impact_rate: Quantity<f64>,
        #[sysml::port]
        pub shaft_in: Conjugated<ShaftPort>,
    }

    /// 165 mm blade arbor.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BladeArbor {
        #[sysml::attr(budget = "mass", default = 0.48, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 0.165, unit = "m")]
        pub blade_diameter: Quantity<f64>,
        #[sysml::port]
        pub shaft_in: Conjugated<ShaftPort>,
    }

    /// Blade-guard interlock switch gating spin-up.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct GuardInterlock {
        #[sysml::attr(budget = "mass", default = 0.04, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(default = 0.012, unit = "s")]
        pub cutoff_latency: Quantity<f64>,
        #[sysml::port]
        pub status_out: SignalPort,
    }

    /// LED work light.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct LedWorkLight {
        #[sysml::attr(budget = "mass", default = 0.01, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub power_in: Conjugated<DcPowerPort>,
    }
}

/// The product core: the cordless platform every tool has.
#[sysml::package(name = "PowerToolsCore", layer = "core")]
#[sysml::import("PowerToolsModules::*")]
pub mod power_tools_core {
    use super::power_tools_modules::*;
    use super::*;

    /// The cordless platform: pack, controller, motor, trigger and winding sensor, wired once.
    #[sysml::product_core]
    #[sysml::connect(from = battery.power_out, to = controller.power_in)]
    #[sysml::connect(from = controller.motor_drive, to = motor.power_in)]
    #[sysml::connect(from = trigger.cmd_out, to = controller.trigger_in)]
    #[sysml::connect(from = temp_sensor.reading_out, to = controller.sensor_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct CordlessPlatform {
        #[sysml::part]
        pub battery: BatteryPack,
        #[sysml::part]
        pub controller: MotorController,
        #[sysml::part]
        pub motor: BrushlessMotor,
        #[sysml::part]
        pub trigger: TriggerSwitch,
        #[sysml::part]
        pub temp_sensor: TemperatureSensor,
    }
}

/// Product features: what a tool can do, delivered by optional modules wired to the core once.
#[sysml::package(name = "PowerToolsFeatures", layer = "features")]
#[sysml::import("PowerToolsModules::*")]
#[sysml::import("PowerToolsCore::*")]
pub mod power_tools_features {
    use super::power_tools_core::*;
    use super::power_tools_modules::*;
    use super::*;

    /// Drilling and screw driving: gearbox and chuck on the motor shaft.
    #[sysml::feature(core = CordlessPlatform, excludes(Impact, Cutting))]
    #[sysml::connect(from = core.motor.shaft_out, to = gearbox.shaft_in)]
    #[sysml::connect(from = gearbox.shaft_out, to = chuck.shaft_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct Drilling {
        #[sysml::part]
        pub gearbox: PlanetaryGearbox,
        #[sysml::part]
        pub chuck: KeylessChuck,
    }

    /// Drilling with the all-metal gearbox (takes the hammer clutch's shocks).
    #[sysml::feature(variant_of = Drilling, adapt(gearbox = PlanetaryGearboxMetal))]
    #[derive(Debug, Clone, Copy)]
    pub struct DrillingHeavyDuty {}

    /// Hammer drilling into masonry: needs a drilling drive train.
    #[sysml::feature(core = CordlessPlatform, requires(Drilling))]
    #[derive(Debug, Clone, Copy)]
    pub struct Hammer {
        #[sysml::part]
        pub hammer_clutch: HammerClutch,
    }

    /// Impact driving: the anvil on the motor shaft.
    #[sysml::feature(core = CordlessPlatform, excludes(Cutting))]
    #[sysml::connect(from = core.motor.shaft_out, to = anvil.shaft_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct Impact {
        #[sysml::part]
        pub anvil: ImpactAnvil,
    }

    /// Cutting: blade arbor and the blade-guard interlock reported to the controller.
    #[sysml::feature(core = CordlessPlatform)]
    #[sysml::connect(from = core.motor.shaft_out, to = arbor.shaft_in)]
    #[sysml::connect(from = guard.status_out, to = core.controller.guard_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct Cutting {
        #[sysml::part]
        pub arbor: BladeArbor,
        #[sysml::part]
        pub guard: GuardInterlock,
    }

    /// A work light, fed from the pack.
    #[sysml::feature(core = CordlessPlatform)]
    #[sysml::connect(from = core.battery.power_out, to = work_light.power_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct WorkLight {
        #[sysml::part]
        pub work_light: LedWorkLight,
    }
}

/// The products: core + product features + the module variants they pick.
#[sysml::package(name = "PowerToolsProducts", layer = "products")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("PowerToolsModules::*")]
#[sysml::import("PowerToolsCore::*")]
#[sysml::import("PowerToolsFeatures::*")]
pub mod power_tools_products {
    use super::power_tools_core::*;
    use super::power_tools_features::*;
    use super::power_tools_modules::*;
    use super::*;

    /// Fleet-tracking firmware: a software capability only the impact driver ships with.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct FleetTrackingFirmware {
        #[sysml::attr(default = 2.0, unit = "s")]
        pub report_period: Quantity<f64>,
    }

    /// Drill-driver.
    #[sysml::product(core = CordlessPlatform, features(Drilling, WorkLight))]
    #[derive(Debug, Clone, Copy)]
    pub struct Drill {}

    /// Hammer drill: heavy-duty drilling, the hammer clutch and the high-power motor.
    #[sysml::product(
        core = CordlessPlatform,
        features(DrillingHeavyDuty, Hammer, WorkLight),
        adapt(motor = BrushlessMotorHighPower)
    )]
    #[derive(Debug, Clone, Copy)]
    pub struct HammerDrill {}

    /// Impact driver, with fleet tracking.
    #[sysml::product(core = CordlessPlatform, features(Impact, WorkLight))]
    #[derive(Debug, Clone, Copy)]
    pub struct ImpactDriver {
        #[sysml::part]
        pub fleet_firmware: FleetTrackingFirmware,
    }

    /// Circular saw: the high-power motor on the 5 Ah pack.
    #[sysml::product(
        core = CordlessPlatform,
        features(Cutting),
        adapt(motor = BrushlessMotorHighPower, battery = BatteryPack5Ah)
    )]
    #[derive(Debug, Clone, Copy)]
    pub struct CircularSaw {}
}

/// The product line: the four layer packages.
pub fn build_model() -> Model {
    Model::new(vec![
        power_tools_modules::sysml_package(),
        power_tools_core::sysml_package(),
        power_tools_features::sysml_package(),
        power_tools_products::sysml_package(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_analyze::product_line::product_matrix;
    use sysml_analyze::{audit_model_with_stdlib, lint_model};
    use sysml_emit::emit_model;

    #[test]
    fn product_line_audits_strict_zero_warnings() {
        let model = build_model();
        let audit = audit_model_with_stdlib("power_tools_line", &model, None, None, true);
        assert!(
            audit.ok && audit.validation_warnings == 0,
            "{audit:#?}\n{}",
            emit_model(&model)
        );
    }

    #[test]
    fn product_line_lints_clean_with_only_the_product_specific_part_reported() {
        let report = lint_model("power_tools_line", &build_model());
        assert!(
            report.clean && report.summary.warning_count == 0,
            "{:#?}",
            report.findings
        );
        let pl: Vec<&str> = report
            .findings
            .iter()
            .map(|f| f.code.as_str())
            .filter(|c| c.starts_with("PL"))
            .collect();
        assert_eq!(pl, ["PL004"]);
    }

    /// The matrix against the hand-written key of the family.
    #[test]
    fn matrix_matches_the_hand_key() {
        let m = product_matrix(&build_model());
        assert_eq!(m.core.as_deref(), Some("CordlessPlatform"));
        assert_eq!(
            m.products,
            ["Drill", "HammerDrill", "ImpactDriver", "CircularSaw"]
        );
        let row = |u: &str| m.rows.iter().find(|r| r.usage == u).unwrap().cells.clone();
        assert_eq!(
            row("motor"),
            [
                "core",
                "core -> BrushlessMotorHighPower",
                "core",
                "core -> BrushlessMotorHighPower"
            ]
        );
        assert_eq!(
            row("battery"),
            ["core", "core", "core", "core -> BatteryPack5Ah"]
        );
        assert_eq!(
            row("gearbox"),
            [
                "Drilling",
                "DrillingHeavyDuty -> PlanetaryGearboxMetal",
                "-",
                "-"
            ]
        );
        assert_eq!(row("hammerClutch"), ["-", "Hammer", "-", "-"]);
        assert_eq!(row("guard"), ["-", "-", "-", "Cutting"]);
        assert_eq!(
            row("workLight"),
            ["WorkLight", "WorkLight", "WorkLight", "-"]
        );
        assert_eq!(row("fleetFirmware"), ["-", "-", "specific", "-"]);
    }

    /// `view --product-line`: picking a product highlights exactly the modules the matrix gives it
    /// (a module variant in place of its module), the core and its own product features.
    #[test]
    fn product_line_page_highlights_each_products_path() {
        let m = product_matrix(&build_model());
        let html = sysml_view::product_line_view::product_line_html(
            &m,
            "power tools",
            Some("HammerDrill"),
        );
        // (kind, name, products) of every box on the page.
        let nodes: Vec<(String, String, String)> = html
            .split("<g class=\"node ")
            .skip(1)
            .map(|g| {
                let kind = g.split('"').next().unwrap().to_string();
                let attr = |a: &str| {
                    g.split(&format!("{a}=\""))
                        .nth(1)
                        .unwrap()
                        .split('"')
                        .next()
                        .unwrap()
                        .to_string()
                };
                (kind, attr("data-name"), attr("data-p"))
            })
            .collect();
        let lit = |p: &str, kinds: &[&str]| -> Vec<String> {
            let mut v: Vec<String> = nodes
                .iter()
                .filter(|(k, _, ps)| kinds.contains(&k.as_str()) && ps.contains(&format!("|{p}|")))
                .map(|(_, n, _)| n.clone())
                .collect();
            v.sort();
            v
        };
        for (i, p) in m.products.iter().enumerate() {
            let mut want: Vec<String> = m
                .rows
                .iter()
                .filter(|r| r.cells[i] != "-")
                .map(|r| {
                    r.cells[i]
                        .split("->")
                        .nth(1)
                        .map(|v| v.trim().to_string())
                        .unwrap_or_else(|| r.module.clone())
                })
                .collect();
            want.sort();
            want.dedup();
            assert_eq!(lit(p, &["module", "module-variant"]), want, "{p}");
        }
        assert_eq!(
            lit("HammerDrill", &["feature", "feature-variant"]),
            ["Drilling", "DrillingHeavyDuty", "Hammer", "WorkLight"]
        );
        assert_eq!(
            lit("CircularSaw", &["feature", "feature-variant"]),
            ["Cutting"]
        );
        assert!(
            lit("HammerDrill", &["module-variant"]).contains(&"PlanetaryGearboxMetal".to_string())
        );
        assert!(!lit("HammerDrill", &["module"]).contains(&"PlanetaryGearbox".to_string()));
        // The product-specific part hangs from its product; the page opens on the asked product.
        assert!(html.contains("class=\"edge\" data-p=\"|ImpactDriver|\""));
        assert!(html.contains("pick('HammerDrill');"));
    }

    /// Each product's slice and the variation view are valid SysML on their own.
    #[test]
    fn product_slices_and_variation_view_audit_strict() {
        let model = build_model();
        for p in [
            Some("Drill"),
            Some("HammerDrill"),
            Some("ImpactDriver"),
            Some("CircularSaw"),
            None,
        ] {
            let view = sysml_emit::emit_cli::product_line_view(&model, p, p.is_none()).unwrap();
            let audit = audit_model_with_stdlib("power_tools_line_view", &view, None, None, true);
            assert!(
                audit.ok && audit.validation_warnings == 0,
                "{p:?}: {audit:#?}\n{}",
                emit_model(&view)
            );
        }
    }

    /// Per-product mass (reported to 10 g): the core counted once, features and variants added.
    #[test]
    fn per_product_mass_budgets() {
        let model = build_model();
        for (p, kg) in [
            ("Drill", 1.53),
            ("HammerDrill", 1.93),
            ("ImpactDriver", 1.40),
            ("CircularSaw", 1.91),
        ] {
            let slice = sysml_analyze::product_slice(&model, p).unwrap();
            let r = sysml_analyze::analyze_budgets(&slice, &Default::default());
            assert!((r.mass.total - kg).abs() < 0.006, "{p}: {}", r.mass.total);
        }
    }
}
