//! A product core lists its modules flat (R1: every core part is a module), so the
//! `flat_god_assembly` warning does not fire on it: a card bus with eleven base cards stays lint
//! clean. Found on the OreSat run with Haiku 4.5, which could not get past the warning.

use sysml_dsl::prelude::*;

#[sysml::package(name = "BusLine")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod bus_line {
    use super::*;

    /// A card on the bus.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Card {
        #[sysml::attr(budget = "mass", default = 0.1, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// The eleven cards every satellite flies.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct BusCore {
        #[sysml::part]
        pub card1: Card,
        #[sysml::part]
        pub card2: Card,
        #[sysml::part]
        pub card3: Card,
        #[sysml::part]
        pub card4: Card,
        #[sysml::part]
        pub card5: Card,
        #[sysml::part]
        pub card6: Card,
        #[sysml::part]
        pub card7: Card,
        #[sysml::part]
        pub card8: Card,
        #[sysml::part]
        pub card9: Card,
        #[sysml::part]
        pub card10: Card,
        #[sysml::part]
        pub card11: Card,
    }

    /// The first satellite.
    #[sysml::product(core = BusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct SatA {}
}

#[test]
fn a_wide_product_core_is_not_a_flat_god_assembly() {
    let model = Model::new(vec![bus_line::sysml_package()]);
    let report = sysml_analyze::lint_model("bus", &model);
    let codes: Vec<_> = report.findings.iter().map(|f| f.code.as_str()).collect();
    assert!(!codes.contains(&"flat_god_assembly"), "{codes:?}");
    assert!(report.clean, "{:#?}", report.findings);
}
