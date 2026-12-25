//! End-to-end compile-checked validation of `rsysdsl review` fix hints.
//!
//! Proves that applying the exact Rust DSL syntax recommended in `review_model`
//! `fix:` hints compiles with `rustc`, validates with OMG SysML v2, and clears
//! every targeted finding to `ReviewVerdict::Pass`.

#![allow(dead_code)]

use sysml_analyze::review::{review_model, ReviewOptions, ReviewVerdict};
use sysml_dsl::ir::TbdPhase;
use sysml_dsl::prelude::*;

#[sysml::package(name = "BrokenHintsDemo")]
mod broken_hints_demo {
    use sysml_dsl::prelude::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct UnusedSignal;

    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct UnusedPort;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PowerItem;

    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PowerPort {
        #[sysml::out_item]
        pub pwr: PowerItem,
    }

    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct RunSelfTest;

    #[sysml::requirement(id = "REQ-PWR")]
    #[derive(Debug, Clone, Copy)]
    pub struct MaxPowerReq {
        #[sysml::attr(default = 50.0, unit = "W")]
        pub max_power: Quantity<f64>,
    }

    #[sysml::requirement(id = "REQ-TEMP")]
    #[derive(Debug, Clone, Copy)]
    pub struct SafeTempReq {
        #[sysml::attr(default = 350.0, unit = "K")]
        pub max_temp: Quantity<f64>,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct LeftSensor {
        #[sysml::attr(default = 100.0, unit = "Hz")]
        pub rate: Quantity<f64>,
        #[sysml::attr(default = 0.5, unit = "W")]
        pub power: Quantity<f64>,
        #[sysml::attr(default = 3.3, unit = "V")]
        pub voltage: Quantity<f64>,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct RightSensor {
        #[sysml::attr(default = 100.0, unit = "Hz")]
        pub rate: Quantity<f64>,
        #[sysml::attr(default = 0.5, unit = "W")]
        pub power: Quantity<f64>,
        #[sysml::attr(default = 3.3, unit = "V")]
        pub voltage: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::satisfy(req = SafeTempReq, id = "REQ-TEMP")]
    #[derive(Debug, Clone, Copy)]
    pub struct SourceUnit {
        #[sysml::attr(tbd_value = "power TBD", tbd_resolve_by = "preliminary", unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::port]
        pub out_port: PowerPort,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SinkUnit {
        #[sysml::port]
        pub in_port: Conjugated<PowerPort>,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct BrokenAssembly {
        #[sysml::part]
        pub source: SourceUnit,
        #[sysml::part]
        pub sink: SinkUnit,
        #[sysml::part]
        pub left: LeftSensor,
        #[sysml::part]
        pub right: RightSensor,
    }
}

#[sysml::package(name = "FixedHintsDemo")]
mod fixed_hints_demo {
    use sysml_dsl::prelude::*;

    /// Power payload carried between source and sink.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PowerItem;

    /// Directed power delivery port.
    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PowerPort {
        #[sysml::out_item]
        pub pwr: PowerItem,
    }

    /// Abstract classification base for energy channels.
    #[sysml::interface(abstract)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct EnergyChannel {}

    /// Power bus connecting source output to sink input.
    #[sysml::interface]
    #[sysml::specializes(EnergyChannel)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PowerBus {
        #[sysml::end]
        pub supply: PowerPort,
        #[sysml::end]
        pub load: Conjugated<PowerPort>,
    }

    /// Startup self-test action allocated to SourceUnit.
    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct RunSelfTest;

    /// Maximum power budget requirement.
    #[sysml::requirement(id = "REQ-PWR")]
    #[sysml::require_constraint(actual_power <= max_power)]
    #[derive(Debug, Clone, Copy)]
    pub struct MaxPowerReq {
        #[sysml::attr(default = 50.0, unit = "W")]
        pub max_power: Quantity<f64>,
        #[sysml::attr(unit = "W", evidence)]
        pub actual_power: Quantity<f64>,
    }

    /// Maximum safe operating temperature requirement.
    #[sysml::requirement(id = "REQ-TEMP")]
    #[sysml::require_constraint(actual_temp <= max_temp)]
    #[derive(Debug, Clone, Copy)]
    pub struct SafeTempReq {
        #[sysml::attr(default = 350.0, unit = "K")]
        pub max_temp: Quantity<f64>,
        #[sysml::attr(unit = "K", evidence)]
        pub actual_temp: Quantity<f64>,
    }

    /// Verification case verifying both power and temperature requirements.
    #[sysml::verification]
    #[sysml::verify(req = MaxPowerReq)]
    #[sysml::verify(req = SafeTempReq)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct BenchVerification;

    /// Shared abstract base extracted per duplicate_part_shape fix hint.
    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseSensor {
        #[sysml::attr(default = 100.0, unit = "Hz")]
        pub rate: Quantity<f64>,
        #[sysml::attr(default = 0.5, unit = "W")]
        pub power: Quantity<f64>,
        #[sysml::attr(default = 3.3, unit = "V")]
        pub voltage: Quantity<f64>,
    }

    /// Left-side sensor specializing BaseSensor.
    #[sysml::part]
    #[sysml::specializes(BaseSensor)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct LeftSensor;

    /// Right-side sensor specializing BaseSensor.
    #[sysml::part]
    #[sysml::specializes(BaseSensor)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct RightSensor;

    /// Power source satisfying both requirements and performing RunSelfTest.
    #[sysml::part]
    #[sysml::satisfy(req = MaxPowerReq, id = "REQ-PWR", bind(actual_power = self.rated_power))]
    #[sysml::satisfy(req = SafeTempReq, id = "REQ-TEMP")]
    #[sysml::perform(self_test: RunSelfTest)]
    #[derive(Debug, Clone, Copy)]
    pub struct SourceUnit {
        #[sysml::attr(default = 24.0, unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::port]
        pub out_port: PowerPort,
    }

    /// Power sink consuming delivered power.
    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SinkUnit {
        #[sysml::port]
        pub in_port: Conjugated<PowerPort>,
    }

    /// Top-level assembly with wired power bus and specialized sensors.
    #[sysml::part]
    #[sysml::connect(interface = PowerBus, name = "mainPower", from = source.out_port, to = sink.in_port)]
    #[derive(Debug, Clone, Copy)]
    pub struct FixedAssembly {
        #[sysml::part]
        pub source: SourceUnit,
        #[sysml::part]
        pub sink: SinkUnit,
        #[sysml::part]
        pub left: LeftSensor,
        #[sysml::part]
        pub right: RightSensor,
    }
}

#[test]
fn applying_review_fix_hints_compiles_and_clears_all_targeted_findings() {
    let opts = ReviewOptions {
        load_stdlib: true,
        strict: false,
        maturity: Some(TbdPhase::Detailed),
        ..Default::default()
    };

    let broken_model = Model::new(vec![broken_hints_demo::sysml_package()]);
    let broken_rep = review_model("broken_hints_demo", &broken_model, &opts);
    assert_eq!(broken_rep.summary.verdict, ReviewVerdict::Fail);

    let broken_codes: Vec<&str> = broken_rep
        .findings
        .iter()
        .map(|f| f.code.as_str())
        .collect();
    for expected in [
        "orphan-requirement",
        "tbd-overdue",
        "duplicate_part_shape",
        "unperformed_action",
        "unused_definition",
        "unverified_requirement",
        "unconnected_port",
        "missing_doc",
    ] {
        assert!(
            broken_codes.contains(&expected),
            "expected `{expected}` in broken model findings; got {broken_codes:?}"
        );
    }

    // Verify every finding carries a non-empty actionable fix hint
    for f in &broken_rep.findings {
        assert!(!f.fix.trim().is_empty(), "empty fix hint for {}", f.code);
    }

    // Now verify the fixed model (applying those exact hints) compiles and passes cleanly
    let fixed_model = Model::new(vec![fixed_hints_demo::sysml_package()]);
    let fixed_rep = review_model("fixed_hints_demo", &fixed_model, &opts);
    let fixed_codes: Vec<&str> = fixed_rep.findings.iter().map(|f| f.code.as_str()).collect();
    assert_eq!(
        fixed_rep.summary.verdict,
        ReviewVerdict::Pass,
        "expected PASS after applying review fix hints; findings: {:#?}",
        fixed_rep.findings
    );
    assert_eq!(fixed_rep.summary.errors, 0);
    assert_eq!(fixed_rep.summary.warnings, 0);
    assert_eq!(fixed_rep.summary.verified_requirements, 2);
    for cleared in [
        "orphan-requirement",
        "tbd-overdue",
        "duplicate_part_shape",
        "unperformed_action",
        "unused_definition",
        "unverified_requirement",
        "unconnected_port",
        "missing_doc",
    ] {
        assert!(
            !fixed_codes.contains(&cleared),
            "expected `{cleared}` to be cleared after applying fix hint; remaining: {fixed_codes:?}"
        );
    }

    // Also verify the exact `rsysdsl review --files <emitted.sysml>` path (emit -> lift -> review)
    let emitted = sysml_emit::emit_model(&fixed_model);
    let lifted = sysml_lift::lift_sysml_units(&[("fixed.sysml".to_string(), emitted)]);
    assert!(
        lifted.parse_errors.is_empty(),
        "unexpected parse errors on emitted fixed model: {:?}",
        lifted.parse_errors
    );
    let lifted_rep = review_model("fixed_lifted", &lifted.model, &opts);
    assert_eq!(
        lifted_rep.summary.verdict,
        ReviewVerdict::Pass,
        "expected PASS after emit -> lift -> review; findings: {:#?}",
        lifted_rep.findings
    );
    assert_eq!(
        lifted_rep.summary.verified_requirements, 2,
        "verification def objective verify links must survive emit -> lift"
    );
}
