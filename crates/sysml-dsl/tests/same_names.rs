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

    /// Answer in time.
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
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdMechanics::*")]
pub mod top {
    use super::*;
    use crate::left::Motor as SmallMotor;

    /// Has a `Motor` and a `Timely` of its own.
    #[sysml::package(name = "Inner")]
    pub mod inner {
        use super::*;

        /// Neither small nor big.
        #[sysml::part(specializes = "PhysicalComponent")]
        #[sysml::satisfy(crate::right::Timely)]
        pub struct Motor {
            #[sysml::attr(redefines = "mass", default = 7.0, unit = "kg")]
            pub mass: Quantity<f64>,
        }

        /// The big one, though this package has a `Motor`.
        #[sysml::part]
        pub struct Plant {
            #[sysml::part]
            pub big: crate::right::Motor,
            #[sysml::part]
            pub own: Motor,
        }
    }

    /// One small and one big motor, and one of the package inside.
    #[sysml::part]
    pub struct Plant {
        #[sysml::part]
        pub small: SmallMotor,
        #[sysml::part]
        pub big: Option<crate::right::Motor>,
        #[sysml::part]
        pub inner: inner::Motor,
    }

    /// A kind of big motor.
    #[sysml::part]
    #[sysml::specializes(crate::right::Motor)]
    pub struct BigMotor {}
}

/// Only names a type; what else the model has decides how.
#[sysml::package(name = "Plain")]
pub mod plain {
    use super::*;

    /// One motor.
    #[sysml::part]
    pub struct Plant {
        #[sysml::part]
        pub motor: crate::right::Motor,
    }
}

/// As [`plain`], with a name that the author wrote and that can mean two definitions.
#[sysml::package(name = "Unclear")]
pub mod unclear {
    use super::*;

    /// One motor.
    #[sysml::part]
    pub struct Plant {
        #[sysml::part(ty = "Motor")]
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
    for line in [
        "part small : Left::Motor;",
        "part big[0..1] : Right::Motor;",
        "part inner : Top::Inner::Motor;",
        "part big : Right::Motor;",
        "part own : Motor;",
        "part def BigMotor :> Right::Motor",
        "satisfy requirement : Right::Timely;",
    ] {
        assert!(text.contains(line), "`{line}` is not in\n{text}");
    }
}

/// `Plain` does not import `Right`, so SysML needs the path. Without that definition in the model
/// (it could be of a library) nobody knows better than the author.
#[test]
fn a_definition_of_a_package_that_is_not_imported_has_its_path() {
    let plain = |others: Vec<Package>| {
        let packages = others.into_iter().chain([plain::sysml_package()]);
        sysml_emit::emit_model(&Model::new(packages.collect()))
    };
    let alone = plain(vec![]);
    assert!(alone.contains("part motor : Motor;"), "{alone}");
    let with_it = plain(vec![right::sysml_package()]);
    assert!(with_it.contains("part motor : Right::Motor;"), "{with_it}");
}

#[test]
fn only_the_satisfied_requirement_is_satisfied() {
    let matrix = sysml_analyze::trace::build_trace_matrix("m", &model(), None);
    let satisfied = |id: &str| {
        let row = matrix.rows.iter().find(|r| r.req_id == id);
        row.expect("a row").satisfied_by.clone()
    };
    assert_eq!(satisfied("L-1"), ["Left::Motor"]);
    assert_eq!(satisfied("R-1"), ["Top::Inner::Motor"]);
}

#[test]
fn a_type_that_can_be_two_definitions_is_an_error() {
    let mut unclear = model();
    unclear.packages.push(unclear::sysml_package());
    let report = sysml_analyze::lint::lint_model("m", &unclear);
    let found = report.findings.iter().find(|f| f.code == "ambiguous_name");
    let message = &found.expect("a finding").message;
    assert!(
        message.contains("`Left::Motor` or `Right::Motor`"),
        "{message}"
    );
}
