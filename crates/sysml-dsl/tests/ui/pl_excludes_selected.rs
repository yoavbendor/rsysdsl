use sysml_dsl::prelude::*;

#[sysml::package(name = "Pl")]
pub mod pl {
    use super::*;

    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct FluidPort {}

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseA {
        #[sysml::port]
        pub fluid_out: FluidPort,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ModA {
        #[sysml::port]
        pub fluid_in: Conjugated<FluidPort>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ModB {}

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
    pub struct FeatAVariant {}

    #[sysml::feature(core = Core, excludes(FeatA))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatB {}

    // BUG: FeatB excludes FeatA, and a variant of FeatA is FeatA.
    #[sysml::product(core = Core, features(FeatAVariant, FeatB))]
    #[derive(Debug, Clone, Copy)]
    pub struct Product {}
}

fn main() {}
