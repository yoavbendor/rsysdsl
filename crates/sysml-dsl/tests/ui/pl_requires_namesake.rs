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

    // Another feature of that name.
    #[sysml::package(name = "Other")]
    pub mod other {
        use super::*;

        #[sysml::feature(core = Core)]
        #[derive(Debug, Clone, Copy)]
        pub struct FeatA {}
    }

    #[sysml::feature(core = Core, requires(FeatA))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatB {}

    // BUG: FeatB requires the `FeatA` of this package, not the one of `other`.
    #[sysml::product(core = Core, features(FeatB, other::FeatA))]
    #[derive(Debug, Clone, Copy)]
    pub struct Product {}
}

fn main() {}
