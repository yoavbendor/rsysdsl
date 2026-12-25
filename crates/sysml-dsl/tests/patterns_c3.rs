//! C3.6: the PATTERNS.md Pattern 9 snippet (requirement <-> design binding, aggregate roles,
//! a variation bound at a usage site, a continuous range) compiles here, passes the strict OMG
//! audit and gives the documented `refute` results. The snippet text is checked against
//! PATTERNS.md so the two cannot drift apart.

use sysml_dsl::prelude::*;

// --- BEGIN PATTERN 9 ---
#[sysml::package(name = "KitModel")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod kit_model {
    use super::*;

    /// KIT-001: a kit runs >= 300 s at rated power and weighs <= 2.7 kg (source: spec §2).
    #[sysml::requirement(id = "KIT-001")]
    #[sysml::require_constraint(actual_runtime_s >= min_runtime_s && total_mass_kg <= max_mass_kg)]
    #[derive(Debug, Clone, Copy)]
    pub struct KitLimits {
        #[sysml::attr(default = 300.0, unit = "s")]
        pub min_runtime_s: Quantity<f64>,
        #[sysml::attr(default = 2.7, unit = "kg")]
        pub max_mass_kg: Quantity<f64>,
        /// Supplied by the design through `bind(...)` (never a copied number).
        #[sysml::attr(unit = "s", evidence)]
        pub actual_runtime_s: Quantity<f64>,
        #[sysml::attr(unit = "kg", evidence)]
        pub total_mass_kg: Quantity<f64>,
    }

    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct Pack {
        #[sysml::attr(unit = "J")]
        pub energy_capacity: Quantity<f64>,
        #[sysml::attr(budget = "mass", unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(Pack)]
    #[derive(Debug, Clone, Copy)]
    pub struct Pack2Ah {
        #[sysml::attr(redefines = "energyCapacity", default = 129600.0, unit = "J")]
        pub energy_capacity: Quantity<f64>,
        #[sysml::attr(redefines = "mass", default = 0.40, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(Pack)]
    #[derive(Debug, Clone, Copy)]
    pub struct Pack5Ah {
        #[sysml::attr(redefines = "energyCapacity", default = 324000.0, unit = "J")]
        pub energy_capacity: Quantity<f64>,
        #[sysml::attr(redefines = "mass", default = 0.68, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// The product-line choice.
    #[sysml::variation(of = Pack)]
    #[derive(Debug, Clone, Copy)]
    pub enum PackOption {
        Compact(Pack2Ah),
        Pro(Pack5Ah),
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Motor {
        #[sysml::attr(budget = "mass", default = 0.42, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// Whole-tool figures from the datasheet: they REPLACE the parts' values (D7).
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Tool {
        #[sysml::attr(budget = "mass", budget_aggregate, default = 1.95, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(budget = "power", budget_aggregate, default = 550.0, unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::part]
        pub motor: Motor,
    }

    /// The design-space context: a tool on a pack chosen from the variation.
    #[sysml::part]
    #[sysml::satisfy(req = KitLimits, id = "KIT-001", bind(actual_runtime_s = self.runtime, total_mass_kg = budget(mass)))]
    #[derive(Debug, Clone, Copy)]
    pub struct Kit {
        #[sysml::part(variation = PackOption)]
        pub pack: Pack,
        #[sysml::part]
        pub tool: Tool,
        #[sysml::attr(
            unit = "s",
            budget = "none",
            expr = "pack.energyCapacity / tool.ratedPower"
        )]
        pub runtime: Quantity<f64>,
    }
}
// --- END PATTERN 9 ---

fn model() -> Model {
    Model::new(vec![kit_model::sysml_package()])
}

#[test]
fn pattern9_snippet_matches_patterns_md() {
    let src = include_str!("patterns_c3.rs");
    let snippet = src
        .split("// --- BEGIN PATTERN 9 ---\n")
        .nth(1)
        .and_then(|s| s.split("// --- END PATTERN 9 ---").next())
        .unwrap();
    let doc = include_str!("../../../.agents/skills/rsysdsl-modeling/references/PATTERNS.md");
    assert!(
        doc.contains(snippet.trim()),
        "PATTERNS.md Pattern 9 differs from the compiled snippet"
    );
}

#[test]
fn pattern9_audits_strict_and_refutes_as_documented() {
    let model = model();
    let audit = sysml_analyze::audit_model_with_stdlib("kit", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{}",
        sysml_emit::emit_model(&model)
    );

    // Pro pack: 324000 J / 550 W = 589 s and 1.95 + 0.68 = 2.63 kg <= 2.7 kg; Compact: 236 s.
    let rep = sysml_analyze::refute_with(&model, &sysml_analyze::RefuteOptions::default()).unwrap();
    assert_eq!(rep.status, sysml_analyze::Verdict::Pass, "{rep:#?}");
    assert_eq!(rep.witness_variants, ["pro"]);

    // Vary the tool's rating: the pro kit stays feasible up to 324000 J / 300 s = 1080 W.
    let rep = sysml_analyze::refute_with(
        &model,
        &sysml_analyze::RefuteOptions {
            ranges: vec!["Tool.ratedPower=400..1200".parse().unwrap()],
            ..Default::default()
        },
    )
    .unwrap();
    let b = rep
        .boundaries
        .iter()
        .find(|b| b.at.starts_with("pro"))
        .unwrap();
    assert!((b.value - 1080.0).abs() < 1e-3, "{b:?}");
    assert_eq!(b.feasible_side, "below");

    // A 2.5 kg limit on the kit (CLI --max-mass-kg) refutes it: core = KIT-001 runtime + limit.
    let rep = sysml_analyze::refute_with(
        &model,
        &sysml_analyze::RefuteOptions {
            limits: sysml_analyze::RefuteLimits {
                max_mass_kg: Some(2.5),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(rep.status, sysml_analyze::Verdict::Fail);
    let core: Vec<&str> = rep
        .minimal_unsat_core
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(core, ["KIT-001@Kit#1", "CLI-MAX-MASS"]);
}
