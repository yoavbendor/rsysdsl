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

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Bracket {}

    // BUG: a product core is built from modules; `Bracket` is a plain part.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct OtherCore {
        #[sysml::part]
        pub bracket: Bracket,
    }
}

fn main() {}
