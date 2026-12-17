// The trade-off warning, made an error so its text is checked.
#![deny(deprecated)]
use sysml_dsl::prelude::*;

#[sysml::package(name = "Window")]
#[sysml::logic_rule(id = "one_value", "optics(W, A) && optics(W, B) && A != B => false")]
pub mod window {
    use super::*;

    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("optics(pane, opaque)")]
    #[derive(Default)]
    pub struct Privacy;

    #[sysml::requirement(id = "R2", strength = "goal", strength_evidence = "Priority: Medium")]
    #[sysml::require_logic("optics(pane, transparent)")]
    #[derive(Default)]
    pub struct View;
}

fn main() {}
fn _unused() {
    use sysml_dsl::core_contracts::SysmlRequirementCore;
    assert_eq!(<window::Privacy as SysmlRequirementCore>::STRENGTH, "required");
    assert_eq!(<window::View as SysmlRequirementCore>::STRENGTH, "goal");
    let doc = <window::View as sysml_dsl::ir::SysmlRequirement>::requirement_def().doc.unwrap();
    assert!(doc.contains("Strength: goal (Priority: Medium)"), "{doc}");
}
