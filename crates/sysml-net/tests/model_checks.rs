//! `sysml_checks!` for networks: a good one passes (its tests run here too), and a mistake that
//! only the network check knows is found and explained.

use std::panic::catch_unwind;

use sysml_net::model_checks::expect_no_errors;
use sysml_net::net::reference::baseline8;
use sysml_net::net::Network;

mod reference {
    pub fn network() -> sysml_net::net::Network {
        super::baseline8()
    }

    sysml_net::sysml_checks!(network);
}

/// Two bridges with a second cable between them, and nothing that stops a frame from going round.
fn with_a_loop() -> Network {
    let mut net = baseline8();
    let trunk = net.links.iter().find(|l| l.name == "trunk").unwrap();
    let mut second = trunk.clone();
    second.name = "trunk2".into();
    net.links.push(second);
    net
}

#[test]
fn a_mistake_is_explained_in_short() {
    let error = catch_unwind(|| expect_no_errors(with_a_loop)).expect_err("the check finds it");
    let message = error.downcast::<String>().unwrap();
    assert!(message.starts_with("baseline8: "), "{message}");
    assert!(message.contains("[shared_port]"), "{message}");
    assert!(message.contains("   fix: "), "{message}");
}
