// The dog must get in, the cat must not get out, and the cat is smaller than the dog.
use sysml_dsl::prelude::*;

#[sysml::package(name = "PetWindow")]
#[sysml::logic_rule(id = "trans", "before(X, Y) && before(Y, Z) => before(X, Z)")]
#[sysml::logic_rule(id = "irrefl", "before(X, X) => false")]
#[sysml::logic_fact(id = "F1", "before(cat, dog)")]
pub mod pet_window {
    use super::*;

    /// The window is large enough to admit the dog.
    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("before(dog, window)")]
    #[derive(Default)]
    pub struct DogGetsIn;

    /// The window is small enough to keep the cat in.
    #[sysml::requirement(id = "R2")]
    #[sysml::require_logic("before(window, cat)")]
    #[derive(Default)]
    pub struct CatStaysIn;
}

fn main() {}
