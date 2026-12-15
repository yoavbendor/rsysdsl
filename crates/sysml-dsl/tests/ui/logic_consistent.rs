// Logic statements that can all hold: these packages must compile.
use sysml_dsl::prelude::*;

/// A<B, C<D, A<D, B>C: no cycle.
#[sysml::package(name = "FourRelations")]
#[sysml::logic_rule(id = "trans", "before(X, Y) && before(Y, Z) => before(X, Z)")]
#[sysml::logic_rule(id = "irrefl", "before(X, X) => false")]
pub mod four_relations {
    use super::*;

    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("before(a, b)")]
    #[derive(Default)]
    pub struct R1;

    #[sysml::requirement(id = "R2")]
    #[sysml::require_logic("before(c, d)")]
    #[derive(Default)]
    pub struct R2;

    #[sysml::requirement(id = "R3")]
    #[sysml::require_logic("before(a, d)")]
    #[derive(Default)]
    pub struct R3;

    #[sysml::requirement(id = "R4")]
    #[sysml::require_logic("before(c, b)")]
    #[derive(Default)]
    pub struct R4;
}

/// The play: boring to children in the plot, interesting to everyone in its ideas.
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

    #[sysml::requirement(id = "R2")]
    #[sysml::require_logic("audience(U) => interesting(ideas, U)")]
    #[derive(Default)]
    pub struct SharpIdeas;
}

fn main() {
    let doc = play::sysml_package();
    let text = format!("{doc:?}");
    assert!(text.contains("Logic: audience(U) => interesting(ideas, U)"), "{text}");
}
