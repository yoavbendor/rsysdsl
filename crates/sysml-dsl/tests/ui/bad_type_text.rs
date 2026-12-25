use sysml_dsl::prelude::*;

#[sysml::package(name = "House")]
pub mod house {
    use super::*;

    /// A lamp.
    #[sysml::part]
    pub struct Lamp;

    /// A motor.
    #[sysml::part]
    pub struct Motor;

    /// BUG: the text and the Rust type are two definitions.
    #[sysml::part]
    pub struct Desk {
        #[sysml::part(ty = "House::Lamp")]
        pub light: Option<Motor>,
    }

    /// BUG: as `Desk`, with values.
    #[sysml::part(values)]
    #[derive(Debug, Clone, Default, PartialEq)]
    pub struct Rule {
        /// BUG: there is no such definition.
        #[sysml::reference(ty = Ruler)]
        pub others: Vec<String>,
    }
}

fn main() {}
