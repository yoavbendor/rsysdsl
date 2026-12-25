//! Every example network, written as SysML and read back, is the same network for the simulator.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions};

#[test]
fn every_example_network_round_trips_through_sysml() {
    for (name, net) in network_live::models::all() {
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
