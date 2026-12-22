//! The resolved network holds the model's own ports, clocks and host stacks
//! (`spec::PortSpec`, `spec::NodeSpec`), so a setting is described once.

use sysml_net::net::reference::baseline8;
use sysml_net::net::*;
use sysml_net::spec::{FrameSizeLimits, NetSpec};

/// Baseline8 with every setting of one port and one clock away from its default.
fn network() -> Network {
    let mut net = baseline8();
    *net.port_mut("sw1", "p1").unwrap() = EthPort {
        name: "p1".into(),
        link_speed_bps: 1e8,
        phy_tx_latency_s: 1e-7,
        phy_rx_latency_s: 2e-7,
        gptp_vlan: Some(9),
        frame_size_limits: Some(FrameSizeLimits {
            rx_untagged: 1518,
            rx_tagged: 1522,
            tx: 1522,
        }),
        mac: Some([2, 0, 0, 0, 0, 9]),
        ip: Some("10.0.0.9".parse().unwrap()),
        prefix_len: Some(24),
        vlans: vec![5, 7],
        native_vlan: 5,
        pcp_to_queue: Some([7, 6, 5, 4, 3, 2, 1, 0]),
        allow: vec![Allow {
            check: "mac_clash".into(),
            reason: "test".into(),
        }],
        live: Default::default(),
    };
    let clock = net.clock_mut("sw1").unwrap();
    clock.nominal_drift_ppm = 11.0;
    clock.initial_offset_s = 2e-3;
    clock.drift_ppm = Some(3.0);
    clock.start_offset_s = Some(4e-6);
    clock.servo.kp = 0.5;
    net
}

#[test]
fn a_port_and_a_clock_reach_the_run_and_come_back_whole() {
    let mut net = network();
    let spec = net.to_spec().unwrap();
    let sw1 = &spec.nodes[spec.node_index("sw1").unwrap()];
    let port = sw1.ports.iter().find(|p| p.name == "p1").unwrap();
    // The listed VLANs decide, so the native VLAN goes back to its default.
    net.port_mut("sw1", "p1").unwrap().native_vlan = 1;
    assert_eq!(&port.port, net.port_mut("sw1", "p1").unwrap());
    assert_eq!(&sw1.clock, net.clock_mut("sw1").unwrap());

    let mut back = Network::from_spec(&spec).unwrap();
    assert_eq!(back.port_mut("sw1", "p1"), net.port_mut("sw1", "p1"));
    assert_eq!(back.clock_mut("sw1"), net.clock_mut("sw1"));
}

#[test]
fn a_port_without_vlans_or_a_queue_map_gets_the_resolved_ones() {
    let mut net = baseline8();
    let port = net.port_mut("c1", "eth").unwrap();
    port.native_vlan = 100;
    port.prefix_len = Some(200);
    let spec = net.to_spec().unwrap();
    let port = &spec.nodes[spec.node_index("c1").unwrap()].ports[0];
    assert_eq!((port.vlans.as_slice(), port.native_vlan), (&[100][..], 1));
    assert_eq!(port.pcp_to_queue, Some([0, 1, 2, 3, 4, 5, 6, 7]));
    assert_eq!(port.prefix_len, Some(128));
}

#[test]
fn a_saved_network_keeps_its_names_and_reads_back() {
    let spec = network().to_spec().unwrap();
    let json = serde_json::to_value(&spec).unwrap();
    let node = json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "sw1")
        .unwrap();
    let keys = |v: &serde_json::Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(
        keys(&node["ports"][0]),
        [
            "allow",
            "frame_size_limits",
            "gptp_vlan",
            "ip",
            "link_speed_bps",
            "mac",
            "name",
            "pcp_to_queue",
            "phy_rx_latency_s",
            "phy_tx_latency_s",
            "prefix_len",
            "queue_capacity_b",
            "vlans"
        ]
    );
    let clock = &node["clock"];
    assert_eq!(clock["drift_bound_ppm"], 11.0);
    assert_eq!(clock["initial_offset_bound_s"], 2e-3);
    assert_eq!(clock["initial_offset_s"], 4e-6);
    assert_eq!(
        keys(clock).len(),
        9,
        "no run state in the file: {:?}",
        keys(clock)
    );
    let text = serde_json::to_string(&spec).unwrap();
    assert_eq!(serde_json::from_str::<NetSpec>(&text).unwrap(), spec);
}
