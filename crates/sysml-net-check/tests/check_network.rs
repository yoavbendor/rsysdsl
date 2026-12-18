//! `check_network!` at item level: these models compile, so the test binary builds. Models
//! that must not compile are the `compile_fail` examples in the crate documentation.

use sysml_net_check::check_network;

// The reference network.
check_network!(files = ["../sysml-net/sysml/NetSensorsRef.sysml"]);

// A broadcast-storm study: a second trunk closes a loop, allowed on the link.
check_network!(
    files = ["../sysml-net/sysml/NetSensorsRef.sysml"],
    sysml = r#"
        package StormStudy {
            private import NetSensorsRef::*;
            private import SysmlStdNet::*;
            part storm :> baseline8 {
                interface trunk2 : EthLink connect sw1.p7 to sw2.p7 {
                    attribute :>> allow = ("l2_loop: broadcast storm study");
                }
            }
        }
    "#,
    root = "storm",
);

#[test]
fn the_checked_models_compile() {}
