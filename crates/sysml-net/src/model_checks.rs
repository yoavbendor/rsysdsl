//! `sysml_checks!` for a network: what [`sysml_emit::sysml_checks`] does for every model, and the
//! network check of `rsysdsl net-check` (addresses that clash, loops, overfull links and buffers).

use crate::net::Network;

#[doc(hidden)]
pub use sysml_emit;
#[doc(hidden)]
pub use sysml_ir::Model as IrModel;

/// The SysML form of a network.
pub fn sysml_model(network: fn() -> Network) -> IrModel {
    let model = network().to_sysml_model();
    model.unwrap_or_else(|why| panic!("the network has no SysML form: {why}"))
}

/// Fails with the errors of the network check, one line for each.
pub fn expect_no_errors(network: fn() -> Network) {
    let network = network();
    let spec = network.to_spec();
    let spec = spec.unwrap_or_else(|why| panic!("{}: {why}", network.name));
    let (findings, _) = crate::check::check_all(&spec);
    let errors: Vec<String> = findings
        .iter()
        .filter(|f| f.is_error())
        .map(|f| {
            let (check, at) = (&f.check, f.elements.join(", "));
            format!(
                "[{check}] {at}: {}\n   fix: correct one of them; a fault on purpose says so on one of them: `allow = (\"{check}: <reason>\")`\n",
                f.message
            )
        })
        .collect();
    let count = errors.len();
    assert!(
        errors.is_empty(),
        "{}: {count} problem(s)\n{}",
        network.name,
        errors.concat()
    );
}

/// Check the network that a function builds, and let the emit program write it as SysML.
///
/// Put it once beside the function: `sysml_net::sysml_checks!(network);`. The crate needs
/// `sysml-analyze` as a dev-dependency. The arguments are those of [`sysml_emit::sysml_checks`].
#[macro_export]
macro_rules! sysml_checks {
    (mod $name:ident = $network:ident $($rest:tt)*) => {
        pub mod $name {
            use super::$network;
            $crate::sysml_checks!($network $($rest)*);
        }
    };
    ($network:ident $($rest:tt)*) => {
        #[doc(hidden)]
        #[allow(dead_code)]
        pub fn sysml_model() -> $crate::model_checks::IrModel {
            $crate::model_checks::sysml_model($network)
        }

        /// The network, for a program that runs or draws it.
        #[allow(dead_code)]
        pub fn checked_network() -> $crate::net::Network {
            $crate::net::Network {
                checked: true,
                ..$network()
            }
        }

        $crate::model_checks::sysml_emit::sysml_checks!(
            @importing [("SysmlStdNet.sysml", $crate::STD_NET_SYSML)] sysml_model $($rest)*
        );

        #[cfg(test)]
        mod network_checks {
            #[test]
            fn no_clash_loop_or_overload() {
                $crate::model_checks::expect_no_errors(super::$network);
            }
        }
    };
}
