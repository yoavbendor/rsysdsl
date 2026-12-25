//! What stands in the `{ .. }` of a usage is checked like everything else.

use sysml_dsl::prelude::*;

#[sysml::package]
pub mod model {
    use sysml_dsl::prelude::*;

    #[sysml::metadata_def]
    pub struct Risk {
        #[sysml::attr(dimensionless)]
        pub level: f64,
    }

    #[sysml::port]
    pub struct Socket {
        #[sysml::attr(unit = "V", value = 230.0)]
        pub voltage: f64,
    }

    /// `Risk` has no `size`.
    #[sysml::part]
    #[sysml::metadata(Risk, set(size = 2.0))]
    #[derive(Debug, Clone, Default)]
    pub struct Heater;

    /// `Socket` has no `current`.
    #[sysml::part]
    #[derive(Debug, Clone, Default)]
    pub struct Kettle {
        #[sysml::port(set(current = 10.0 [A]))]
        pub plug: Socket,
    }
}

fn main() {}
