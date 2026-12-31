//! The resolved network holds the model's own ports, clocks, host stacks, bridges and NICs
//! (`spec::PortSpec`, `spec::NodeSpec`), so a setting is described once.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::reference::baseline8;
use sysml_net::net::*;
use sysml_net::spec::{FrameSizeLimits, NetSpec};

/// Baseline8 with every setting of one port and one clock away from its default.
fn network() -> Network {
    let mut net = baseline8();
    *net.port_mut("sw1", "p1").unwrap() = EthPort {
        name: "p1".into(),
        link_speed_bps: mbps(100.0),
        phy_tx_latency_s: ns(100.0),
        phy_rx_latency_s: ns(200.0),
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
    clock.initial_offset_s = ms(2.0);
    clock.drift_ppm = Some(3.0);
    clock.start_offset_s = Some(us(4.0));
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

/// Every setting of a bridge away from its default.
fn bridge(ports: Vec<EthPort>) -> Bridge {
    let mut l2 = L2Forwarding::default();
    let domain = VlanDomain {
        fid: 1,
        ports: ports.iter().map(|p| p.name.clone()).collect(),
    };
    l2.vlans.insert(1, domain);
    Bridge {
        kind: BridgeKind::Transparent,
        forwarding: ForwardingMode::CutThrough,
        fabric_latency: Dist {
            mean: us(5.0),
            ..Dist::default()
        },
        shared_buffer_b: Some(Bytes(1e5)),
        multicast_entries: Some(3),
        unknown_multicast: UnknownMulticast::Drop,
        loop_protection: LoopProtection::Rstp,
        allow: vec![Allow {
            check: "l2_loop".into(),
            reason: "test".into(),
        }],
        clock: PtpClock {
            drift_ppm: Some(2.0),
            ..PtpClock::default()
        },
        grandmaster_capable: true,
        power: PowerSupply::late(ms(20.0), ms(30.0)),
        ports,
        egress: Egress {
            shaper: ShaperKind::CreditBased,
            pcp_to_queue: None,
            preemption_enabled: true,
            queue_capacity_b: Some(Bytes(4e4)),
            cell_size_b: None,
            max_frames: None,
        },
        parser_depth_b: 64,
        tcam: vec![TcamRule {
            name: "deny".into(),
            ingress_ports: Vec::new(),
            match_envelope: false,
            normalize_untagged: false,
            counter: None,
            ingress_vlan: None,
            offset: 0,
            value: vec![1],
            mask: vec![255],
            action: TcamAction::Drop,
            ..sysml_net::net::TcamRule::default()
        }],
        tcam_only: true,
        l2: Some(l2),
        management: Some(SwitchManagement {
            ptp_first: true,
            inactive_rules: vec!["deny".into()],
            events: vec![ManagementEvent::default()],
            ..SwitchManagement::default()
        }),
    }
}

#[test]
fn a_bridge_and_a_nic_reach_the_run_and_come_back_whole() {
    let mut net = baseline8();
    let resolved = net.to_spec().unwrap();
    let sw2 = &resolved.nodes[resolved.node_index("sw2").unwrap()];
    // Ports as a resolved network has them, so that they come back unchanged.
    let model = bridge(sw2.ports.iter().map(|p| p.port.clone()).collect());
    let nic = Nic {
        tx_queues: 4,
        interrupt_coalescing_s: us(10.0),
        hw_timestamping: false,
        shaping_rate_bps: Some(mbps(400.0)),
        shaping_burst_b: Bytes(3000.0),
    };
    for n in &mut net.nodes {
        if n.name == "sw2" {
            n.part = Box::new(model.clone());
        }
        if let ("d1", DeviceMut::Sensor(s)) = (n.name.as_str(), n.part.device_mut()) {
            s.station.nic = nic;
        }
    }
    let spec = net.to_spec().unwrap();
    let sw2 = &spec.nodes[spec.node_index("sw2").unwrap()];
    let resolved = Bridge {
        clock: PtpClock::default(),
        grandmaster_capable: false,
        power: PowerSupply::default(),
        ports: Vec::new(),
        egress: Egress {
            queue_capacity_b: None,
            ..model.egress.clone()
        },
        ..model.clone()
    };
    assert_eq!(sw2.bridge.as_ref(), Some(&resolved));
    assert_eq!(sw2.clock, model.clock);
    assert!(sw2.grandmaster_capable);
    assert_eq!(sw2.power, model.power);

    let back = Network::from_spec(&spec).unwrap();
    let DeviceRef::Bridge(b) = back.node("sw2").unwrap().device() else {
        panic!("sw2 is a bridge");
    };
    assert_eq!(b, &model);
    let d1 = back.node("d1").unwrap().device();
    assert_eq!(d1.station().unwrap().nic, nic);

    let text = serde_json::to_string(&spec).unwrap();
    assert_eq!(serde_json::from_str::<NetSpec>(&text).unwrap(), spec);
    let json = serde_json::to_value(sw2.bridge.as_ref().unwrap()).unwrap();
    let keys: Vec<&String> = json.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "allow",
            "cut_through",
            "fabric_latency",
            "flood_unknown_multicast",
            "kind",
            "l2",
            "loop_protection",
            "management",
            "multicast_entries",
            "parser_depth_b",
            "preemption",
            "shaper",
            "shared_buffer_b",
            "tcam",
            "tcam_only"
        ]
    );
    assert_eq!(json["cut_through"], true);
    assert_eq!(json["flood_unknown_multicast"], false);
    assert_eq!(json["shaper"], "creditBased");
}

#[test]
fn an_unknown_shaper_name_is_reported_and_simulated_as_strict_priority() {
    let opts = ElaborateOptions {
        overrides: vec!["sw1.egress.shaper=bogus".parse().unwrap()],
        ..ElaborateOptions::default()
    };
    let spec = elaborate_units(&sysml_net::reference_units(), &opts).unwrap();
    let sw1 = &spec.nodes[spec.node_index("sw1").unwrap()];
    let shaper = sw1.bridge.as_ref().unwrap().egress.shaper;
    assert_eq!(shaper, ShaperKind::StrictPriority);
    let warned = |w: &&String| w.contains("sw1.egress.shaper") && w.contains("bogus");
    assert_eq!(spec.warnings.iter().filter(warned).count(), 1);
    assert!(Network::from_spec(&spec).is_ok());
}
