//! Two types with the same name in different modules are two definitions of the model.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Left")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdMechanics::*")]
pub mod left {
    use super::*;

    /// Answer in time.
    #[sysml::requirement(id = "L-1")]
    #[sysml::require_constraint(measured <= limit)]
    pub struct Timely {
        #[sysml::attr(default = 1.0, unit = "s")]
        pub limit: Quantity<f64>,
        #[sysml::attr(default = 0.5, unit = "s")]
        pub measured: Quantity<f64>,
    }

    /// A small motor.
    #[sysml::part(specializes = "PhysicalComponent")]
    #[sysml::satisfy(req = Timely, id = "L-1")]
    pub struct Motor {
        #[sysml::attr(redefines = "mass", default = 1.0, unit = "kg")]
        pub mass: Quantity<f64>,
    }
}

#[sysml::package(name = "Right")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdMechanics::*")]
pub mod right {
    use super::*;

    /// Answer in time; nothing satisfies this one.
    #[sysml::requirement(id = "R-1")]
    #[sysml::require_constraint(measured <= limit)]
    pub struct Timely {
        #[sysml::attr(default = 1.0, unit = "s")]
        pub limit: Quantity<f64>,
        #[sysml::attr(default = 0.5, unit = "s")]
        pub measured: Quantity<f64>,
    }

    /// A big motor.
    #[sysml::part(specializes = "PhysicalComponent")]
    pub struct Motor {
        #[sysml::attr(redefines = "mass", default = 100.0, unit = "kg")]
        pub mass: Quantity<f64>,
    }
}

#[sysml::package(name = "Top")]
pub mod top {
    use super::*;

    /// One small and one big motor.
    #[sysml::part]
    pub struct Plant {
        #[sysml::part(ty = "Left::Motor")]
        pub small: crate::left::Motor,
        #[sysml::part(ty = "Right::Motor")]
        pub big: crate::right::Motor,
    }
}

/// As [`top`], without the full names. The macro does not know the package of a type.
#[sysml::package(name = "Unclear")]
pub mod unclear {
    use super::*;

    /// One motor.
    #[sysml::part]
    pub struct Plant {
        #[sysml::part]
        pub motor: crate::left::Motor,
    }
}

fn model() -> Model {
    Model::new(vec![
        left::sysml_package(),
        right::sysml_package(),
        top::sysml_package(),
    ])
}

#[test]
fn the_text_names_each_motor_by_its_path() {
    let text = sysml_emit::emit_model(&model());
    assert!(text.contains("part small : Left::Motor;"), "{text}");
    assert!(text.contains("part big : Right::Motor;"), "{text}");
}

#[test]
fn only_the_satisfied_requirement_is_satisfied() {
    let matrix = sysml_emit::trace::build_trace_matrix("m", &model(), None);
    let satisfied = |id: &str| {
        let row = matrix.rows.iter().find(|r| r.req_id == id);
        row.expect("a row").satisfied_by.clone()
    };
    assert_eq!(satisfied("L-1"), ["Left::Motor"]);
    assert_eq!(satisfied("R-1"), Vec::<String>::new());
}

#[test]
fn a_type_that_can_be_two_definitions_is_an_error() {
    let mut unclear = model();
    unclear.packages.push(unclear::sysml_package());
    let report = sysml_emit::lint::lint_model("m", &unclear);
    let found = report.findings.iter().find(|f| f.code == "ambiguous_name");
    let message = &found.expect("a finding").message;
    assert!(
        message.contains("`Left::Motor` or `Right::Motor`"),
        "{message}"
    );
}
