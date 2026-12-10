use sysml_dsl::prelude::*;

#[sysml::package(name = "Pl")]
#[sysml::import("ScalarValues::*")]
pub mod pl {
    use super::*;

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseA {}

    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct Core {
        #[sysml::part]
        pub base_a: BaseA,
    }

    #[sysml::feature(core = Core)]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatA {}

    #[sysml::feature(variant_of = FeatA)]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatAHeavy {
        #[sysml::attr(default = 2, dimensionless)]
        pub load_count: i64,
    }

    #[sysml::feature(core = Core, requires(FeatAHeavy))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatB {}

    // BUG: FeatB requires the FeatAHeavy variant; its base FeatA does not satisfy it.
    #[sysml::product(core = Core, features(FeatA, FeatB))]
    #[derive(Debug, Clone, Copy)]
    pub struct Product {}
}

fn main() {}
