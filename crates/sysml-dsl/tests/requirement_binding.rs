//! C3.1 / D6: `#[sysml::satisfy(req = R, bind(req_attr = self.design.path, total = budget(mass)))]`
//! binds requirement attributes to design values of the satisfying part. `rustc` checks that
//! both sides exist and share dimension and unit (see the `bad_bind_*` trybuild cases); the
//! binding is emitted as a typed satisfy usage whose attribute redefinitions bind the
//! requirement's attributes, passes the strict OMG audit and is lifted back into the IR.

use sysml_dsl::ir::{BudgetRole, PackageMember, RequirementBinding, SatisfyStmt};
use sysml_dsl::prelude::*;

#[sysml::package(name = "BindingDemo")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod binding_demo {
    use super::*;

    /// Tool power and mass limits.
    #[sysml::requirement(id = "BIND-001")]
    #[sysml::require_constraint(actual_power_w <= max_power_w && total_mass_kg <= max_mass_kg)]
    #[derive(Debug, Clone, Copy)]
    pub struct ToolLimits {
        #[sysml::attr(default = 500.0, unit = "W")]
        pub max_power_w: Quantity<f64>,
        #[sysml::attr(default = 2.0, unit = "kg")]
        pub max_mass_kg: Quantity<f64>,
        #[sysml::attr(unit = "W", evidence)]
        pub actual_power_w: Quantity<f64>,
        #[sysml::attr(unit = "kg", evidence)]
        pub total_mass_kg: Quantity<f64>,
    }

    /// Winding temperature limit at rated power (the temperature is only measured).
    #[sysml::requirement(id = "BIND-002")]
    #[sysml::require_constraint(winding_temp_k <= max_winding_temp_k && rated_power_w <= max_rated_power_w)]
    #[derive(Debug, Clone, Copy)]
    pub struct MotorThermal {
        #[sysml::attr(default = 420.0, unit = "K")]
        pub max_winding_temp_k: Quantity<f64>,
        #[sysml::attr(default = 450.0, unit = "W")]
        pub max_rated_power_w: Quantity<f64>,
        #[sysml::attr(unit = "K", evidence)]
        pub winding_temp_k: Quantity<f64>,
        #[sysml::attr(unit = "W", evidence)]
        pub rated_power_w: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::satisfy(req = MotorThermal, id = "BIND-002", bind(rated_power_w = self.rated_power))]
    #[derive(Debug, Clone, Copy)]
    pub struct Motor {
        #[sysml::attr(budget = "power", default = 400.0, unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::attr(budget = "mass", default = 0.4, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::satisfy(req = ToolLimits, id = "BIND-001", bind(actual_power_w = self.motor.rated_power, total_mass_kg = budget(mass)))]
    #[derive(Debug, Clone, Copy)]
    pub struct Tool {
        #[sysml::part]
        pub housing: Housing,
        #[sysml::part]
        pub motor: Motor,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Housing {
        #[sysml::attr(budget = "mass", default = 0.9, unit = "kg")]
        pub mass: Quantity<f64>,
    }
}

fn tool_satisfy(model: &Model) -> SatisfyStmt {
    model
        .packages
        .iter()
        .find_map(|p| {
            p.members.iter().find_map(|m| match m {
                PackageMember::PartDef(d) if d.name == "Tool" => d.satisfies.first().cloned(),
                _ => None,
            })
        })
        .expect("Tool satisfies ToolLimits")
}

#[test]
fn binding_emits_audits_strict_and_round_trips() {
    let model = Model::new(vec![binding_demo::sysml_package()]);
    let sat = tool_satisfy(&model);
    let expected = vec![
        RequirementBinding {
            attribute: "actualPowerW".into(),
            value: Some("motor.ratedPower".into()),
            total: None,
        },
        RequirementBinding {
            attribute: "totalMassKg".into(),
            value: None,
            total: Some(BudgetRole::Mass),
        },
    ];
    assert_eq!(sat.bindings, expected);
    assert!(sat.is_typed);

    let sysml = sysml_emit::emit_model(&model);
    assert!(
        sysml.contains("satisfy requirement : ToolLimits {"),
        "{sysml}"
    );
    assert!(
        sysml.contains("attribute :>> actualPowerW = Tool::motor.ratedPower;"),
        "{sysml}"
    );
    assert!(
        sysml.contains(
            "attribute :>> totalMassKg { @SysmlStdBudget::BudgetTotal { role = \"mass\"; } }"
        ),
        "{sysml}"
    );

    let audit = sysml_analyze::audit_model_with_stdlib("binding", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
        "{audit:#?}\n{sysml}"
    );
    assert!(audit.orphan_requirements.is_empty());

    let lifted = sysml_lift::lift_sysml_units(&[("binding.sysml".to_string(), sysml)]);
    assert!(lifted.parse_errors.is_empty(), "{:#?}", lifted.parse_errors);
    let back = tool_satisfy(&lifted.model);
    assert_eq!(back.bindings, expected);
    assert!(back.is_typed);
}

#[test]
fn field_tables_carry_sysml_names_and_units() {
    use binding_demo::*;
    use sysml_dsl::core_contracts::{field_entry, SysmlFields};
    assert_eq!(
        field_entry(Motor::SYSML_FIELDS, "rated_power"),
        ("rated_power", "ratedPower", "W")
    );
    assert_eq!(field_entry(Tool::SYSML_FIELDS, "motor").1, "motor");
    assert_eq!(
        field_entry(ToolLimits::SYSML_FIELDS, "total_mass_kg").2,
        "kg"
    );
}

#[test]
fn bound_constraints_evaluate_on_design_values_and_report_unbound_evidence() {
    use sysml_analyze::design_space::{DesignSpace, SpaceOptions};
    use sysml_ir::Verdict;
    let model = Model::new(vec![binding_demo::sysml_package()]);
    let space = DesignSpace::new(&model, &SpaceOptions::default()).unwrap();
    assert!(!space.has_space());
    let ids: Vec<&str> = space.constraints.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "BIND-002@Motor#1",
            "BIND-002@Motor#2",
            "BIND-001@Tool#1",
            "BIND-001@Tool#2"
        ]
    );
    let e = space.evaluate(&space.base_point());
    let v: Vec<Verdict> = e.outcomes.iter().map(|o| o.verdict).collect();
    // winding temp: unbound evidence -> unknown; 400 W <= 450 W; 400 W <= 500 W;
    // budget(mass) of Tool = 0.9 + 0.4 = 1.3 kg <= 2.0 kg.
    assert_eq!(
        v,
        [
            Verdict::Unknown,
            Verdict::Pass,
            Verdict::Pass,
            Verdict::Pass
        ],
        "{:?}",
        e.outcomes
    );
    assert!((e.outcomes[3].margin.unwrap() - 0.7).abs() < 1e-9);
    assert_eq!(e.unbound.len(), 1, "{:?}", e.unbound);
    assert_eq!(e.unbound[0].attribute, "windingTempK");
    assert_eq!(
        space.constraints[0].limit_attribute.as_deref(),
        Some("maxWindingTempK")
    );
}

#[sysml::package(name = "UnusualNames")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod unusual_names {
    use super::*;

    /// The stroke is long enough.
    #[sysml::requirement(id = "BIND-003")]
    #[sysml::require_constraint(stroke >= 1.0)]
    #[derive(Debug, Clone, Copy)]
    pub struct Stroke {
        #[sysml::attr(unit = "m", evidence)]
        pub stroke: Quantity<f64>,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Rod {
        #[sysml::attr(default = 2.0, unit = "m")]
        pub end: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::satisfy(req = Stroke, id = "BIND-003", bind(stroke = self.rod.end))]
    #[derive(Debug, Clone, Copy)]
    pub struct Piston {
        #[sysml::part(name = "piston rod")]
        pub rod: Rod,
    }
}

/// `end` is a word of SysML, and `piston rod` is two: each is in quotes in the path, and still
/// leads to its value.
#[test]
fn a_bound_path_quotes_its_names() {
    use sysml_analyze::design_space::{DesignSpace, SpaceOptions};
    let model = Model::new(vec![unusual_names::sysml_package()]);
    let sysml = sysml_emit::emit_model(&model);
    assert!(
        sysml.contains("attribute :>> stroke = Piston::'piston rod'.'end';"),
        "{sysml}"
    );
    let audit = sysml_analyze::audit_model_with_stdlib("names", &model, None, None, true);
    assert!(audit.ok && audit.validation_errors == 0, "{audit:#?}");

    let lifted = sysml_lift::lift_sysml_units(&[("names.sysml".to_string(), sysml)]);
    for model in [&model, &lifted.model] {
        let space = DesignSpace::new(model, &SpaceOptions::default()).unwrap();
        let outcomes = space.evaluate(&space.base_point()).outcomes;
        let verdicts: Vec<_> = outcomes.iter().map(|o| o.verdict).collect();
        assert_eq!(verdicts, [sysml_ir::Verdict::Pass], "{outcomes:?}");
    }
}
