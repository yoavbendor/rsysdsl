//! What a `///` says of an input of a calculation or an analysis is in the model.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Tub")]
#[sysml::import("ScalarValues::*")]
pub mod tub {
    use super::*;

    /// Water in the tub.
    #[sysml::calc]
    pub fn water(
        /// Inner floor of the tub,
        /// without the sump.
        area: f64,
        depth: f64,
    ) -> f64 {
        area * depth
    }

    #[sysml::calc(name = "Loss")]
    #[sysml::return_expr(ty = "Real", expr = "area * 2.0")]
    #[derive(Debug, Clone, Default)]
    pub struct Loss {
        /// Wall and door.
        #[sysml::in_param(ty = "Real")]
        pub area: f64,
    }

    #[sysml::analysis(name = "Fill")]
    #[derive(Debug, Clone, Default)]
    pub struct Fill {
        /// As the tap gives it.
        #[sysml::in_param(ty = "Real", value = "2.0")]
        pub flow: f64,
    }
}

const CALCS: &str = "\
    calc def water {
        doc /* Water in the tub. */
        in area : Real {
            doc /*
                Inner floor of the tub,
                without the sump.
            */
        }
        in depth : Real;
        return result : Real = area * depth;
    }

    calc def Loss {
        in area : Real {
            doc /* Wall and door. */
        }
        return : Real = area * 2.0;
    }

    analysis def Fill {
        in 'flow' : Real = 2.0 {
            doc /* As the tap gives it. */
        }
    }
";

#[test]
fn inputs_keep_their_descriptions() {
    let text = sysml_emit::emit_model(&Model::new(vec![tub::sysml_package()]));
    assert!(text.contains(CALCS), "{text}");
    assert_eq!(tub::water(2.0, 0.5), 1.0);
    let units = [("tub.sysml".to_string(), text.clone())];
    let report = sysml_analyze::validate::validate_sysml_units(&units);
    assert!(report.valid, "{report:#?}");
    let lifted = sysml_lift::lift_sysml_units(&units);
    assert!(lifted.unsupported.is_empty(), "{:#?}", lifted.unsupported);
    assert_eq!(sysml_emit::emit_model(&lifted.model), text);
}
