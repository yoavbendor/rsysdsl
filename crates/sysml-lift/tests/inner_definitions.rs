//! A definition inside a part becomes one beside it: Rust has no types inside a struct.

use sysml_ir::Model;

fn lift(source: &str) -> Model {
    let report = sysml_lift::lift_sysml_source("house.sysml", source);
    assert_eq!(report.parse_errors, Vec::<String>::new());
    assert_eq!(report.unsupported, []);
    report.model
}

/// `Lamp` has a `Bulb` of its own, which has a `Glass` of its own; the house has another `Bulb`.
const HOUSE: &str = include_str!("models/inner_definitions.sysml");

const BESIDE: &str = "package House {
    private import ScalarValues::*;
    part def Bulb { attribute mass : Real = 100.0; }
    part def LampBulbGlass { attribute mass : Real = 3.0; }
    part def LampBulb {
        attribute mode : LampMode = LampMode::on;
        part glass : LampBulbGlass;
    }
    enum def LampMode { enum on; enum off; }
    port def LampSocket { in attribute volts : Real; }
    action def LampShine { in item bulb : LampBulb; }
    part def Lamp {
        part bulb : LampBulb;
        port socket : ~LampSocket;
        satisfy requirement : Bright;
    }
    part def Lantern :> Lamp { part spare : LampBulb; }
    part def Desk { part mine : LampBulb; part other : Bulb; part glass : LampBulbGlass; }
    requirement def Bright { subject lamp : Lamp; }
}
package Shop {
    part shown : House::LampBulb;
}";

/// The lines of the model as SysML, in one order whatever the order of the definitions.
fn lines(source: &str) -> Vec<String> {
    let text = sysml_emit::emit_model(&lift(source));
    let mut lines: Vec<_> = text.lines().map(str::to_string).collect();
    lines.sort();
    lines
}

#[test]
fn every_reference_follows_the_definition() {
    assert_eq!(lines(HOUSE), lines(BESIDE));
}

#[test]
fn a_name_that_is_taken_is_not_used() {
    let source = "package P {
        part def AB; part def A { part def B; part b : B; } part def C { part x : AB; part y : A::B; }
    }";
    let text = sysml_emit::emit_model(&lift(source));
    for line in [
        "part def AB_",
        "part b : AB_;",
        "part x : AB;",
        "part y : AB_;",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}
