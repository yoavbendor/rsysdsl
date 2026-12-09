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
    #[sysml::connect(from = core.base_a.fluid_out, to = mod_a.fluid_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatA {
        #[sysml::part]
        pub mod_a: ModA,
    }

    #[sysml::feature(core = Core, requires(FeatA))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatB {
        #[sysml::part]
        pub mod_b: ModB,
    }

    #[sysml::product(core = Core, features(FeatA, FeatB))]
    #[derive(Debug, Clone, Copy)]
    pub struct Product {}
}

fn main() {}
