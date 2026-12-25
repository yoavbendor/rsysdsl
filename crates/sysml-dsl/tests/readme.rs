//! The model on the front page (`README.md`) compiles, runs and is valid SysML.

#[path = "readme/kitchen.rs"]
mod example;

use example::kitchen::{self, switch_off, Oven};
use sysml_dsl::prelude::*;

#[test]
fn the_readme_shows_this_model() {
    let page = include_str!("../../../README.md");
    let model = include_str!("readme/kitchen.rs");
    assert!(page.contains(&format!("```rust\n{model}```\n")));
}

#[test]
fn it_runs_and_is_valid() {
    let mut oven = Oven::default();
    switch_off(&mut oven);
    assert_eq!(oven.power, Quantity::new(0.0, "W"));

    let model = Model::new(vec![kitchen::sysml_package()]);
    let audit = sysml_analyze::audit_model_with_stdlib("kitchen", &model, None, None, true);
    assert!(audit.ok, "{audit:#?}");
}
