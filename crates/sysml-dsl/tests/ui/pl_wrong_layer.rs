use sysml_dsl::prelude::*;

#[sysml::package(name = "PlModules", layer = "modules")]
pub mod pl_modules {
    use super::*;

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseA {}

    // BUG: a product core does not belong in the module library.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct Core {
        #[sysml::part]
        pub base_a: BaseA,
    }
}

fn main() {}
