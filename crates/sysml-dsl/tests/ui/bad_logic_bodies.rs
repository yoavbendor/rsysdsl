// a fits in b, b fits in a, both rigid convex, and b leaves room for a lining.
use sysml_dsl::prelude::*;

#[sysml::package(name = "Bodies")]
#[sysml::logic_rule(id = "antisym", "rigid_convex(P) && rigid_convex(Q) && fits(P, Q) && fits(Q, P) => congruent(P, Q)")]
#[sysml::logic_rule(id = "room", "fits_with_room(P, Q) => fits(P, Q)")]
#[sysml::logic_rule(id = "room_not_congruent", "fits_with_room(P, Q) && congruent(P, Q) => false")]
#[sysml::logic_fact(id = "kind", "rigid_convex(a)")]
#[sysml::logic_fact(id = "kind_b", "rigid_convex(b)")]
pub mod bodies {
    use super::*;

    #[sysml::requirement(id = "R2")]
    #[sysml::require_logic("fits(b, a)")]
    #[derive(Default)]
    pub struct BInA;

    #[sysml::requirement(id = "R3")]
    #[sysml::require_logic("fits_with_room(a, b)")]
    #[derive(Default)]
    pub struct ALined;
}

fn main() {}
