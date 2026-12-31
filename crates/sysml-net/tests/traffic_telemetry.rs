//! What a live view counts per bucket agrees with the frames on the wire.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::{Bridge, Ecu, GptpDomain, GptpProfile, Network, SwitchManagement};
use sysml_net::sim::LiveSim;
use sysml_net::view::LiveView;

struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);
impl CaptureSink for Capture {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(r.clone());
        Ok(())
    }
}

#[test]
fn telemetry_uses_on_wire_domain_numbers_and_matches_packet_capture() {
    check_domains_against_capture(None);
    // The switch's own controller sends the timing messages here.
    check_domains_against_capture(Some(SwitchManagement::default()));
}

fn check_domains_against_capture(management: Option<SwitchManagement>) {
    let mut net = Network::new("dual");
    for node in ["gm3", "gm0", "leaf"] {
        net.add_node(node, Ecu::default());
    }
    let bridge = Bridge {
        management,
        ..Bridge::with_ports(3)
    };
    net.add_node("sw", bridge);
    for (node, port) in [("gm3", "p1"), ("gm0", "p2"), ("leaf", "p3")] {
        net.connect(node, (node, "eth"), ("sw", port));
    }
    net.gptp.grandmaster = Some("gm3".into());
    net.gptp.profile.domain_number = 3;
    net.other_domains.push(GptpDomain {
        name: "vehicle".into(),
        grandmaster: Some("gm0".into()),
        profile: GptpProfile::automotive().in_domain(0),
        ..Default::default()
    });
    let mut live = LiveSim::new(net).unwrap();
    let packets = Arc::new(Mutex::new(Vec::new()));
    live.capture_ports(&[], Box::new(Capture(packets.clone())));
    let mut view = LiveView::rolling(&live, 600);
    let mut counts = BTreeMap::new();
    for row in view.advance(&mut live, 20).unwrap() {
        for (_, domain, frames, _) in row.wire_activity {
            *counts.entry(domain.unwrap()).or_insert(0_u64) += frames;
        }
    }
    live.finish_capture().unwrap();
    let mut captured = BTreeMap::new();
    for r in packets
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.direction == Direction::Egress)
    {
        let bytes = r.packet.bytes();
        assert_eq!(&bytes[12..14], &[0x88, 0xf7]);
        *captured.entry(bytes[18]).or_insert(0_u64) += 1;
    }
    assert_eq!(counts.keys().copied().collect::<Vec<_>>(), [0, 3]);
    assert_eq!(counts, captured);
}

#[test]
fn forwarding_reports_real_same_bridge_admissions_and_clock_bindings() {
    let mut live = LiveSim::new(sysml_net::net::reference::baseline8()).unwrap();
    let mut view = LiveView::rolling(&live, 600);
    let bundle = view.bundle().clone();
    for clock in &bundle.clocks {
        assert!(!clock.ports.is_empty());
        for name in &clock.ports {
            assert!(bundle
                .ports
                .iter()
                .any(|p| p.node == clock.node && &p.name == name));
        }
    }
    let mut bridges = BTreeSet::new();
    for row in view.advance(&mut live, 20).unwrap() {
        for (a, b, _, frames, bytes) in row.forwarding {
            assert!(frames > 0 && bytes > 0);
            assert_ne!(a, b);
            assert_eq!(bundle.ports[a].node, bundle.ports[b].node);
            bridges.insert(bundle.ports[a].node);
        }
    }
    assert!(!bridges.is_empty());
}

/// The frames that the camera sends in the 100 ms, of one packet each. The
/// tenth is due at the end.
const SENT: u64 = 9;

const RULED: &str = "net N {
  duration 100 ms
  sensor cam [eth: 1 Gbps vlan 100]
  ecu host [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100] { IN_SWITCH }
  link l1 cam.eth <-> sw.a
  link l2 sw.b <-> host.eth
  stream video cam.eth -> host.eth vlan 100 pcp 5 { bytes 1000; period 10 ms }
}";

/// The data frames by port and queue, and the discarded frames by port, over a whole run.
fn queues_and_discards(in_switch: &str) -> (BTreeMap<(String, u8), u64>, BTreeMap<String, u64>) {
    let net = sysml_net::net::text::parse(&RULED.replace("IN_SWITCH", in_switch)).unwrap();
    let mut live = LiveSim::new(net).unwrap();
    let mut view = LiveView::new(&live, 10);
    let bundle = view.bundle().clone();
    let name = |p: usize| {
        let port = &bundle.ports[p];
        format!("{}.{}", bundle.nodes[port.node].name, port.name)
    };
    let (mut queues, mut discards) = (BTreeMap::new(), BTreeMap::new());
    for row in view.advance(&mut live, 10).unwrap() {
        for (port, queue, frames) in row.wire_queues {
            *queues.entry((name(port), queue)).or_default() += frames;
        }
        for (port, frames) in row.discards {
            *discards.entry(name(port)).or_default() += frames;
        }
    }
    (queues, discards)
}

#[test]
fn a_row_has_the_queue_of_each_frame_and_what_each_port_discards() {
    let at = |port: &str, queue: u8| ((port.to_string(), queue), SENT);
    let (queues, discards) = queues_and_discards("rule up -> requeue 3");
    assert_eq!(queues, [at("cam.eth", 5), at("sw.b", 3)].into());
    assert!(discards.is_empty());
    let limits = r#"port a frame_limits '{"rx_untagged": 100, "rx_tagged": 100, "tx": 1522}'"#;
    for dropping in ["rule none vlan 100 -> drop", limits] {
        let (queues, discards) = queues_and_discards(dropping);
        assert_eq!(queues, [at("cam.eth", 5)].into(), "{dropping}");
        assert_eq!(discards, [("sw.a".to_string(), SENT)].into(), "{dropping}");
    }
}
