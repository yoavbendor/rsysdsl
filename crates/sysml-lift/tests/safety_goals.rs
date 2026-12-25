//! `sysml_ir::safety_goals`: every way in which a model says which machine a safety goal is about.

use sysml_ir::safety_goals::goals;
use sysml_ir::scope::unique_names;

/// Whether the lamp's and the brake's `off` are safe, for a model with these `links` in it.
fn is_off_safe(links: &str) -> (bool, bool) {
    let text = format!(
        "package House {{
            requirement def <G1> Dark {{ @SafetyGoal {{ asil = \"ASIL_B\"; safeState = \"Off\"; }} }}
            part def Brake;
            state def LampState {{ ref part target : Lamp; entry; then on; state on; state off; }}
            state def BrakeState {{ ref part target : Brake; entry; then on; state on; state off; }}
            {links}
        }}"
    );
    let model = sysml_lift::lift_sysml_source("house.sysml", &text).model;
    let named = unique_names(&model);
    let goals = goals(&named.model);
    assert_eq!(goals.len(), 1, "{text}");
    let is_safe = |machine| goals[0].is_safe(machine, "off");
    (is_safe("LampState"), is_safe("BrakeState"))
}

#[test]
fn a_goal_is_about_the_machines_of_the_parts_that_satisfy_it() {
    for links in [
        "part def Lamp { satisfy Dark; }",
        "part def Lamp { satisfy G1; }",
        "part def Lamp; satisfy Dark by Lamp;",
        "part def Lamp; part house { part left : Lamp; } satisfy Dark by house.left;",
        "part def Lamp; requirement dark : Dark; satisfy dark by Lamp;",
        "part def Lamp { satisfy House::Dark; }",
        // Of the part that it is in, and of one that specializes it.
        "part def Bulb { satisfy Dark; } part def Lamp { part bulb : Bulb; }",
        "part def Light { satisfy Dark; } part def Lamp :> Light;",
        "part def Bulb; part def Lamp { part bulb : Bulb { satisfy Dark; } }",
    ] {
        assert_eq!(is_off_safe(links), (true, false), "{links}");
    }
}

#[test]
fn a_goal_that_no_machine_is_linked_to_is_about_all() {
    for links in [
        "part def Lamp;",
        "part def Lamp; part def Door { satisfy Dark; }",
    ] {
        assert_eq!(is_off_safe(links), (true, true), "{links}");
    }
}
