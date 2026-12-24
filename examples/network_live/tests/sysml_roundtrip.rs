//! Every example network, written as SysML and read back, is the same network for the simulator.

use network_live::models::*;
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::Network;

#[test]
fn every_example_network_round_trips_through_sysml() {
    let networks: [(&str, Network); 6] = [
        ("ecu_logger_mipi", ecu_logger_mipi::model()),
        ("harmonic_burst_lab", harmonic_burst_lab::model()),
        ("managed_switch", managed_switch::managed_switch()),
        ("multi_ecu_adas_logger", multi_ecu_adas_logger::model()),
        ("multicast_fanout", multicast_fanout::multicast_fanout()),
        ("tcam_two_switch", tcam_two_switch::tcam_two_switch()),
    ];
    for (name, net) in networks {
        let text = net.to_sysml().unwrap_or_else(|e| panic!("{name}: {e}"));
        let units = [
            ("SysmlStdNet.sysml".into(), sysml_net::STD_NET_SYSML.into()),
            (format!("{name}.sysml"), text.clone()),
        ];
        let back = elaborate_units(&units, &ElaborateOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e}\n{text}"));
        let (a, b) = (
            format!("{:#?}", net.to_spec().unwrap()),
            format!("{back:#?}"),
        );
        for (x, y) in a.lines().zip(b.lines()) {
            assert_eq!(x, y, "{name}\n{text}");
        }
        assert_eq!(a, b, "{name}");
    }
}
