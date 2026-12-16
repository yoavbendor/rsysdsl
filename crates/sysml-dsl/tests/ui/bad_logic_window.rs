// One pane, two named values.
use sysml_dsl::prelude::*;

#[sysml::package(name = "Window")]
#[sysml::logic_rule(id = "one_value", "optics(W, A) && optics(W, B) && A != B => false")]
pub mod window {
    use super::*;

    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("optics(pane, opaque)")]
    #[derive(Default)]
    pub struct Privacy;

    #[sysml::requirement(id = "R2")]
    #[sysml::require_logic("optics(pane, transparent)")]
    #[derive(Default)]
    pub struct View;
}

fn main() {}
