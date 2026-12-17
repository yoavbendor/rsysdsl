// A rule written on a requirement instead of on the package module.
use sysml_dsl::prelude::*;

#[sysml::package(name = "Window")]
pub mod window {
    use super::*;

    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("optics(pane, opaque)")]
    #[sysml::logic_rule(id = "one_value", "optics(W, A) && optics(W, B) && A != B => false")]
    #[derive(Default)]
    pub struct Privacy;
}

fn main() {}
