//! `adapt(usage = Variant)` on a multiplicity usage (`pub solar: [SolarModule; 4]`): one product
//! swaps every module of that usage for a variant (a newer processor on all its solar cards). The
//! check sees through the array to the module, and the product slice audits on its own.

use sysml_dsl::prelude::*;

#[sysml::package(name = "SatLine")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod sat_line {
    use super::*;

    /// A solar module.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModule {
        #[sysml::attr(budget = "mass", default = 0.1, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// The solar module with the newer processor.
    #[sysml::module(variant_of = SolarModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModuleV2 {
        #[sysml::attr(redefines = "mass", default = 0.12, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// What every satellite has.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct SatCore {
        #[sysml::part]
        pub solar: [SolarModule; 4],
    }

    /// The first satellite.
    #[sysml::product(core = SatCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct SatA {}

    /// The second satellite: every solar module is the newer one.
    #[sysml::product(core = SatCore, adapt(solar = SolarModuleV2))]
    #[derive(Debug, Clone, Copy)]
    pub struct SatB {}
}

#[test]
fn adapt_reaches_a_multiplicity_usage() {
    let model = Model::new(vec![sat_line::sysml_package()]);
    let sysml = sysml_emit::emit_model(&model);
    assert!(sysml.contains("part solar[4] : SolarModule;"), "{sysml}");
    assert!(sysml.contains("part : SolarModuleV2 :>> solar;"), "{sysml}");
    let pl: Vec<_> = sysml_analyze::lint_model("sat", &model)
        .findings
        .into_iter()
        .filter(|f| f.code.starts_with("PL"))
        .collect();
    assert!(pl.is_empty(), "{pl:#?}");
    let audit = sysml_analyze::audit_model_with_stdlib("sat", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{sysml}"
    );
    let slice = sysml_ir::products::product_slice(&model, "SatB").unwrap();
    let audit = sysml_analyze::audit_model_with_stdlib("SatB", &slice, None, None, true);
    assert!(audit.ok && audit.validation_warnings == 0, "{audit:#?}");
}
