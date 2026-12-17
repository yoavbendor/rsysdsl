// Two required statements clash: an error that names them, not the goal that also clashes.
use sysml_dsl::prelude::*;

#[sysml::package(name = "Window")]
#[sysml::logic_rule(id = "one_value", "optics(W, A) && optics(W, B) && A != B => false")]
pub mod window {
    use super::*;

    #[sysml::requirement(id = "G0", strength = "goal")]
    #[sysml::require_logic("optics(pane, frosted)")]
    #[derive(Default)]
    pub struct Soft;

    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("optics(pane, opaque)")]
    #[derive(Default)]
    pub struct Privacy;

    #[sysml::requirement(id = "R2", strength = "required")]
    #[sysml::require_logic("optics(pane, transparent)")]
    #[derive(Default)]
    pub struct View;
}

fn main() {}
