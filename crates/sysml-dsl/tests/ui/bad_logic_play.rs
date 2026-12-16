// Boring in the plot to children, and the plot interesting to every audience.
use sysml_dsl::prelude::*;

#[sysml::package(name = "Play")]
#[sysml::logic_rule(id = "exclude", "boring(A, U) && interesting(A, U) => false")]
#[sysml::logic_fact(id = "aud1", "audience(critics)")]
#[sysml::logic_fact(id = "aud2", "audience(children)")]
pub mod play {
    use super::*;

    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("boring(plot, children)")]
    #[derive(Default)]
    pub struct SlowPlot;

    #[sysml::requirement(id = "R3")]
    #[sysml::require_logic("audience(U) => interesting(plot, U)")]
    #[derive(Default)]
    pub struct GrippingPlot;
}

fn main() {}
