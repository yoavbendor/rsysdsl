// Statements that mean nothing are refused before any reasoning.
use sysml_dsl::prelude::*;

#[sysml::package(name = "Sloppy")]
#[sysml::logic_rule(id = "irrefl", "befor(X, X) => false")]
#[sysml::logic_rule(id = "loose", "before(X, Y) => before(X, Z)")]
pub mod sloppy {
    use super::*;

    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("before(a, b)")]
    #[derive(Default)]
    pub struct R1;
}

fn main() {}
