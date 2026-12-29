//! Coverage tests for `crates/sysml-net/src/sim/external.rs` (error branches, external mode
//! toggles, gPTP channeling, L2-less unicast/multicast forwarding, and drop paths).

use std::sync::{Arc, Mutex};

use sysml_net::net::packet::Packet;
use sysml_net::net::reference::EcuPart;
use sysml_net::net::{Bridge, Network, Seconds};
use sysml_net::sim::NetSim;
use sysml_net::wire;

fn eth_frame(dst: [u8; 6], src: [u8; 6], ethertype: u16, payload_len: usize) -> Vec<u8> {
    let mut b = vec![0u8; 14 + payload_len];
    b[0..6].copy_from_slice(&dst);
    b[6..12].copy_from_slice(&src);
    b[12..14].copy_from_slice(&ethertype.to_be_bytes());
    b
}

fn two_switch_net(tcam_only: bool) -> Network {
    let mut net = Network::new("ext_cov");
    net.sim.duration_s = Seconds(0.005);
    net.add_node("cam", EcuPart::default());
    net.add_node(
        "sw1",
        Bridge {
            tcam_only,
            ..Bridge::with_ports(3)
        },
    );
    net.add_node("sw2", Bridge::with_ports(2));
    net.add_node("ecu", EcuPart::default());
    net.add_node("mon", EcuPart::default());
    net.connect("l1", ("cam", "eth"), ("sw1", "p1"));
    net.connect("l2", ("sw1", "p2"), ("sw2", "p1"));
    net.connect("l3", ("sw2", "p2"), ("ecu", "eth"));
    net.connect("l4", ("sw1", "p3"), ("mon", "eth"));
    net.gptp.grandmaster = Some("ecu".into());
    net
}

#[test]
fn external_validation_and_mode_toggles() {
    let spec = two_switch_net(false).to_spec().unwrap();
    let mut sim = NetSim::new(spec).unwrap();

    // Short packet rejected
    let tiny = Arc::new(Packet::whole(vec![0u8; 10]));
    assert!(sim.inject_external(0, "cam", "eth", tiny, 0).is_err());

    // Unknown node / port rejected
    let ok_pkt = Arc::new(Packet::whole(eth_frame([0x02; 6], [0x04; 6], 0x0800, 46)));
    assert!(sim
        .inject_external(0, "ghost", "eth", ok_pkt.clone(), 0)
        .is_err());
    assert!(sim.inject_external(0, "cam", "nope", ok_pkt, 0).is_err());

    // Port external mode get/set
    assert_eq!(
        sim.port_external_mode("cam", "eth").unwrap(),
        (false, false)
    );
    sim.set_port_external_mode("cam", "eth", true, true)
        .unwrap();
    assert_eq!(sim.port_external_mode("cam", "eth").unwrap(), (true, true));
    assert!(sim
        .set_port_external_mode("cam", "nope", true, false)
        .is_err());

    // gPTP injection error paths
    let bad_ethertype = eth_frame([0x01, 0x80, 0xc2, 0, 0, 0x0e], [0x02; 6], 0x0800, 46);
    assert!(sim
        .inject_external_ptp(0, "cam", "eth", bad_ethertype)
        .is_err());

    let short_ptp = eth_frame([0x01, 0x80, 0xc2, 0, 0, 0x0e], [0x02; 6], 0x88f7, 10);
    assert!(sim.inject_external_ptp(0, "cam", "eth", short_ptp).is_err());

    let mut wrong_dom = eth_frame([0x01, 0x80, 0xc2, 0, 0, 0x0e], [0x02; 6], 0x88f7, 44);
    wrong_dom[14] = 0x10; // Sync (not pdelay)
    wrong_dom[18] = 99; // unknown domainNumber
    assert!(sim.inject_external_ptp(0, "cam", "eth", wrong_dom).is_err());

    // Unlinked port rejected for gPTP injection
    let mut unlinked = two_switch_net(false);
    unlinked.add_node("spare", EcuPart::default());
    let mut sim_u = NetSim::new(unlinked.to_spec().unwrap()).unwrap();
    let sync = eth_frame([0x01, 0x80, 0xc2, 0, 0, 0x0e], [0x02; 6], 0x88f7, 44);
    assert!(sim_u.inject_external_ptp(0, "spare", "eth", sync).is_err());

    sim.set_external_ptp_tx_handler(Box::new(|_| {}));
    sim.clear_external_ptp_tx_handler();
}

#[test]
fn external_without_l2_forwards_multicast_unicast_and_drops_on_tcam_only() {
    let spec = two_switch_net(false).to_spec().unwrap();
    let ecu_idx = spec.node_index("ecu").unwrap();
    let ecu_mac = spec.nodes[ecu_idx].ports[0]
        .mac
        .unwrap_or_else(|| wire::port_mac(ecu_idx, 0));
    let src_mac = [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x01];

    let mut sim = NetSim::new(spec).unwrap();
    let delivered = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let d_clone = delivered.clone();
    sim.set_external_rx_handler(Box::new(move |ev| {
        d_clone.lock().unwrap().push((ev.node, ev.id));
    }));

    // Multi-hop unicast to ecu (exercises shortest_first_hop through sw2)
    let uni = Arc::new(Packet::whole(eth_frame(ecu_mac, src_mac, 0x0800, 64)));
    let id_uni = sim.inject_external(1_000, "cam", "eth", uni, 3).unwrap();

    // Multicast/broadcast flood (exercises dst[0] & 1 == 1 and shared slot fan-out)
    let mcast = Arc::new(Packet::whole(eth_frame([0xff; 6], src_mac, 0x0800, 64)));
    let id_mcast = sim.inject_external(2_000, "cam", "eth", mcast, 2).unwrap();

    // Unknown unicast dropped cleanly
    let unknown_uni = Arc::new(Packet::whole(eth_frame(
        [0x02, 0xde, 0xad, 0, 0, 1],
        src_mac,
        0x0800,
        64,
    )));
    let _id_drop = sim
        .inject_external(3_000, "cam", "eth", unknown_uni, 0)
        .unwrap();

    let summary = sim.run();

    let got = delivered.lock().unwrap();
    assert!(
        got.iter().any(|(n, id)| n == "ecu" && *id == id_uni),
        "delivered={got:?} summary={summary:?}"
    );
    assert!(
        got.iter().any(|(n, id)| n == "mon" && *id == id_mcast),
        "delivered={got:?} summary={summary:?}"
    );

    // tcam_only switch drops external frames without L2
    let tcam_spec = two_switch_net(true).to_spec().unwrap();
    let mut tcam_sim = NetSim::new(tcam_spec).unwrap();
    let tcam_rx = Arc::new(Mutex::new(0usize));
    let tr = tcam_rx.clone();
    tcam_sim.set_external_rx_handler(Box::new(move |_| {
        *tr.lock().unwrap() += 1;
    }));
    let pkt = Arc::new(Packet::whole(eth_frame(ecu_mac, src_mac, 0x0800, 64)));
    tcam_sim
        .inject_external(1_000, "cam", "eth", pkt, 0)
        .unwrap();
    tcam_sim.run();
    assert_eq!(*tcam_rx.lock().unwrap(), 0);
}
