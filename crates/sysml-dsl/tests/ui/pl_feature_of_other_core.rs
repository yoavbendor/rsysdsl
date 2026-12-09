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

    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct OtherCore {
        #[sysml::part]
        pub mod_b: ModB,
    }

    #[sysml::feature(core = OtherCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatX {}

    // BUG: FeatX is a product feature of `OtherCore`, not of `Core`.
    #[sysml::product(core = Core, features(FeatX))]
    #[derive(Debug, Clone, Copy)]
    pub struct Product {}
}

fn main() {}
