//! Exercise authored forwarding over the same timed ingress and egress path as TCAM.

use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::sim::{LiveSim, RunSummary};

const SOURCE: [u8; 6] = [2, 0, 0, 0, 0, 1];
const DEST: [u8; 6] = [2, 0, 0, 0, 0, 2];
const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 3];

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

fn fixture(bridge: Bridge, vid: u16, other_mac: [u8; 6]) -> Network {
    let mut net = Network::new("net");
    net.add_node("sw", bridge);
    for (name, port, mac, vlan) in [
        ("source", "p1", SOURCE, vid),
        ("dest", "p2", DEST, 1),
        ("other", "p3", other_mac, 1),
    ] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.mac = Some(mac);
        ecu.ecu.station.eth.native_vlan = vlan;
        ecu.ecu.station.clock.start_offset_s = Some(Seconds(0.0));
        ecu.ecu.station.clock.drift_ppm = Some(0.0);
        net.add_node(name, ecu);
        net.connect(name, (name, "eth"), ("sw", port));
    }
    net.sim.duration_s = ms(20.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net
}

fn domain(fid: u16, ports: &[&str]) -> VlanDomain {
    VlanDomain {
        fid,
        ports: ports.iter().map(|&name| name.into()).collect(),
    }
}

fn stream(net: &mut Network, name: &str, from: &str, to: &str, phase_s: f64, tagged: bool) {
    let stream = net.stream(name, from, to);
    stream.bytes_per_frame = Some(Bytes(128.0));
    stream.release = Some(Release {
        period_s: Some(Seconds(1.0)),
        phase_s: Seconds(phase_s),
        ..Release::default()
    });
    stream.packetization = Some(Packetization {
        pcp: 5,
        vlan_tagged: tagged,
        ..Packetization::default()
    });
}

fn run(net: Network) -> (RunSummary, Vec<CaptureRecord>) {
    let mut live = LiveSim::new(net).unwrap();
    let capture = Capture::default();
    live.capture_ports(&["net.sw*.*".into()], Box::new(capture.clone()));
    let summary = live.finish().unwrap();
    live.finish_capture().unwrap();
    let records = capture.0.lock().unwrap().clone();
    (summary, records)
}

fn static_switch() -> Bridge {
    Bridge {
        l2: Some(L2Forwarding {
            vlans: [
                (1, domain(10, &["p1", "p2", "p3"])),
                (3, domain(10, &["p1", "p3"])),
                (21, domain(20, &["p1", "p2", "p3"])),
            ]
            .into(),
            static_entries: vec![
                StaticMacEntry {
                    fid: 10,
                    mac: DEST,
                    port: "p2".into(),
                },
                StaticMacEntry {
                    fid: 20,
                    mac: DEST,
                    port: "p3".into(),
                },
            ],
            ..L2Forwarding::default()
        }),
        ..Bridge::with_ports(3)
    }
}

#[test]
fn a_static_unicast_entry_is_scoped_by_fid_and_filtered_by_vlan() {
    for (vid, egress) in [(1, Some("net.sw.p2")), (3, None), (21, Some("net.sw.p3"))] {
        let mut net = fixture(static_switch(), vid, OTHER);
        stream(&mut net, "data", "source", "dest", 0.001, true);
        let (summary, packets) = run(net);
        assert_eq!(packets[0].port, "net.sw.p1");
        assert_eq!(packets.get(1).map(|p| p.port.as_str()), egress, "VID {vid}");
        if let Some(output) = packets.get(1) {
            assert_eq!(output.packet.bytes(), packets[0].packet.bytes());
        }
        assert_eq!(summary.streams[0].frames_delivered, u64::from(vid == 1));
        assert_eq!(summary.streams[0].frames_lost, u64::from(vid != 1));
    }
}

#[test]
fn ingress_admission_uses_membership_and_an_explicit_pvid() {
    for (tagged, pvid, admitted) in [
        (true, None, false),
        (false, None, false),
        (false, Some(1), true),
    ] {
        let mut bridge = static_switch();
        if let Some(pvid) = pvid {
            bridge.l2.as_mut().unwrap().pvids.insert("p1".into(), pvid);
        }
        let mut net = fixture(bridge, 99, OTHER);
        stream(&mut net, "data", "source", "dest", 0.001, tagged);
        let (summary, packets) = run(net);
        assert_eq!(packets.len(), if admitted { 2 } else { 1 });
        assert_eq!(summary.streams[0].frames_delivered, u64::from(admitted));
        assert_eq!(summary.streams[0].frames_lost, u64::from(!admitted));
        if admitted {
            assert_eq!(packets[1].packet.bytes(), packets[0].packet.bytes());
            assert_eq!(&packets[1].packet.bytes()[12..14], &[0x08, 0x00]);
        }
    }
}

#[test]
fn tcam_queue_selection_composes_with_l2_and_keeps_wire_pcp() {
    let mut bridge = static_switch();
    bridge.tcam.push(TcamRule {
        name: "udp".into(),
        ingress_ports: vec!["p1".into()],
        match_envelope: false,
        normalize_untagged: false,
        counter: None,
        ingress_vlan: None,
        offset: 27,
        value: vec![17],
        mask: vec![0xff],
        action: TcamAction::SetQueue(6),
        ..sysml_net::net::TcamRule::default()
    });
    let mut net = fixture(bridge, 1, OTHER);
    stream(&mut net, "data", "source", "dest", 0.001, true);
    let (summary, packets) = run(net);
    assert_eq!(summary.streams[0].frames_delivered, 1);
    assert_eq!(packets[1].packet.bytes(), packets[0].packet.bytes());
    assert_eq!(&packets[1].packet.bytes()[14..16], &[0xa0, 1]);
    assert!(summary
        .ports
        .iter()
        .flat_map(|p| &p.queues)
        .any(|q| q.path == "net.sw.egress[p2].queues[6]" && q.frames == 1));
}

#[test]
fn tcam_redirect_checks_membership_of_the_rewritten_vlan() {
    for (vid, allowed) in [(3, false), (21, true)] {
        let mut bridge = static_switch();
        bridge.tcam.push(TcamRule {
            name: "udp".into(),
            ingress_ports: vec!["p1".into()],
            match_envelope: false,
            normalize_untagged: false,
            counter: None,
            ingress_vlan: None,
            offset: 27,
            value: vec![17],
            mask: vec![0xff],
            action: TcamAction::Forward {
                port: "p2".into(),
                queue: None,
                vlan: Some(vid),
            },
            ..sysml_net::net::TcamRule::default()
        });
        let mut net = fixture(bridge, 1, OTHER);
        net.port_mut("dest", "eth").unwrap().vlans = vec![1, 21];
        stream(&mut net, "data", "source", "dest", 0.001, true);
        let (summary, packets) = run(net);
        assert_eq!(packets.len(), if allowed { 2 } else { 1 });
        assert_eq!(summary.streams[0].frames_delivered, u64::from(allowed));
        if let Some(output) = packets.get(1) {
            assert_eq!(&output.packet.bytes()[14..16], &[0xa0, 21]);
        }
    }
}

#[test]
fn learned_unicast_tracks_moves_and_expires_in_simulation_time() {
    for prevent_moves in [false, true] {
        let mut bridge = static_switch();
        bridge.l2.as_mut().unwrap().learning = Some(MacLearning {
            capacity: 1,
            age_ns: 8_000_000,
            prevent_moves,
        });
        let mut net = fixture(bridge, 1, SOURCE);
        stream(&mut net, "learn", "source", "dest", 0.001, true);
        stream(&mut net, "early", "dest", "source", 0.003, true);
        stream(&mut net, "move", "other", "dest", 0.005, true);
        stream(&mut net, "after_move", "dest", "source", 0.007, true);
        stream(&mut net, "after_timeout", "dest", "source", 0.015, true);
        let (summary, packets) = run(net);
        let arrivals: Vec<_> = packets
            .iter()
            .filter(|p| p.direction == Direction::Egress && p.packet.bytes()[..6] == SOURCE)
            .map(|p| p.port.as_str())
            .collect();
        let move_egress = if prevent_moves {
            "net.sw.p1"
        } else {
            "net.sw.p3"
        };
        assert_eq!(arrivals, ["net.sw.p1", move_egress]);
        assert_eq!(
            summary
                .streams
                .iter()
                .find(|s| s.name == "after_timeout")
                .unwrap()
                .frames_lost,
            1
        );
    }
}

#[test]
fn invalid_pvid_and_static_port_fail_during_simulator_construction() {
    for pvid in [true, false] {
        let mut bridge = static_switch();
        let l2 = bridge.l2.as_mut().unwrap();
        if pvid {
            l2.pvids.insert("p2".into(), 3);
        } else {
            l2.static_entries[0].port = "missing".into();
        }
        let Some(err) = LiveSim::new(fixture(bridge, 1, OTHER)).err() else {
            panic!("invalid model compiled into a live simulator");
        };
        assert!(err.contains("sw.l2"), "{err}");
    }
}

fn flood_switch(ports: &[&str]) -> Bridge {
    Bridge {
        l2: Some(L2Forwarding {
            vlans: [(1, domain(10, ports))].into(),
            flood_unknown_unicast: ports.iter().map(|&p| p.into()).collect(),
            ..L2Forwarding::default()
        }),
        ..Bridge::with_ports(ports.len())
    }
}

#[test]
fn broadcast_floods_only_within_vlan_and_excludes_ingress() {
    let mut bridge = flood_switch(&["p1", "p2", "p3"]);
    let l2 = bridge.l2.as_mut().unwrap();
    l2.vlans
        .get_mut(&1)
        .unwrap()
        .ports
        .retain(|port| port != "p3");
    l2.flood_broadcast = vec!["p1".into(), "p2".into(), "p3".into()];
    let mut net = fixture(bridge, 1, OTHER);
    stream(&mut net, "broadcast", "source", "dest", 0.001, true);
    net.streams[0].broadcast = true;
    let (summary, packets) = run(net);
    assert_eq!(summary.streams[0].frames_delivered, 1);
    let paths: Vec<_> = packets.iter().map(|p| p.port.as_str()).collect();
    assert_eq!(paths, ["net.sw.p1", "net.sw.p2"]);
    assert_eq!(&packets[1].packet.bytes()[..6], &[0xff; 6]);
}

#[test]
fn a_multicast_link_drop_loses_only_that_listener() {
    let mut bridge = flood_switch(&["p1", "p2", "p3"]);
    let mac = [1, 0, 94, 0, 0, 29];
    bridge
        .l2
        .as_mut()
        .unwrap()
        .static_groups
        .push(StaticGroupEntry {
            fid: 10,
            mac,
            ports: vec!["p2".into(), "p3".into()],
        });
    let mut net = fixture(bridge, 1, OTHER);
    stream(&mut net, "left", "source", "dest", 0.001, true);
    stream(&mut net, "right", "source", "other", 0.001, true);
    for s in &mut net.streams {
        s.group = Some("group".into());
        s.group_mac = Some(mac);
    }
    // Every copy transmitted to the listener on p2 is lost on the link.
    let link = net
        .links
        .iter_mut()
        .find(|link| link.name == "dest")
        .unwrap();
    link.bit_error_rate = 1.0;
    let (summary, packets) = run(net);
    assert_eq!(
        summary
            .streams
            .iter()
            .map(|s| (s.name.as_str(), s.frames_delivered, s.frames_lost))
            .collect::<Vec<_>>(),
        [("left", 0, 1), ("right", 1, 0)]
    );
    let egress: Vec<_> = packets
        .iter()
        .filter(|p| p.direction == Direction::Egress)
        .collect();
    assert_eq!(
        egress.iter().map(|p| p.port.as_str()).collect::<Vec<_>>(),
        ["net.sw.p2", "net.sw.p3"]
    );
    assert!(egress.iter().all(|p| p.packet.bytes()[..6] == mac));
}

#[test]
fn unknown_unicast_copies_survive_an_early_drop_on_the_allocated_path() {
    for (link_a_down, link_c_down, queue_drop, expected_copies) in [
        (false, false, false, 4),
        (true, false, false, 2),
        (false, false, true, 2),
        (true, true, false, 0),
    ] {
        let mut net = Network::new("net");
        net.add_node("source", EcuPart::default());
        let mut dest = EcuPart::default();
        dest.ecu.station.eth.mac = Some(DEST);
        net.add_node("dest", dest);
        let mut root = flood_switch(&["p1", "p2", "p3"]);
        root.l2.as_mut().unwrap().flood_unknown_unicast = vec!["p2".into(), "p3".into()];
        net.add_node("sw1", root);
        let mut branch = flood_switch(&["p1", "p2"]);
        if queue_drop {
            branch.egress.queue_capacity_b = Some(Bytes(1.0));
        }
        net.add_node("sw2", branch);
        net.add_node("sw3", flood_switch(&["p1", "p2"]));
        let mut merge = flood_switch(&["p1", "p2", "p3"]);
        merge
            .l2
            .as_mut()
            .unwrap()
            .static_entries
            .push(StaticMacEntry {
                fid: 10,
                mac: DEST,
                port: "p3".into(),
            });
        net.add_node("sw4", merge);
        net.connect("source", ("source", "eth"), ("sw1", "p1"));
        net.connect("a", ("sw1", "p2"), ("sw2", "p1"))
            .bit_error_rate = if link_a_down { 1.0 } else { 0.0 };
        net.connect("b", ("sw2", "p2"), ("sw4", "p1"));
        let alternate = net.connect("c", ("sw1", "p3"), ("sw3", "p1"));
        alternate.propagation_delay_s = us(1.0);
        alternate.bit_error_rate = if link_c_down { 1.0 } else { 0.0 };
        net.connect("d", ("sw3", "p2"), ("sw4", "p2"));
        net.connect("dest", ("sw4", "p3"), ("dest", "eth"));
        stream(&mut net, "data", "source", "dest", 0.003, true);
        net.allocate("data", &["source", "a", "b", "dest"]);
        net.streams[0].bytes_per_frame = Some(kib(2.0));
        net.streams[0].packetization.as_mut().unwrap().udp_payload_b = kib(2.0);
        net.sim.duration_s = ms(20.0);
        net.sim.warmup_s = Seconds(0.0);
        let (summary, packets) = run(net);
        assert_eq!(
            summary.streams[0].frames_delivered,
            u64::from(expected_copies > 0)
        );
        assert_eq!(
            summary.streams[0].frames_lost,
            u64::from(expected_copies == 0)
        );
        let delivered = packets.iter().filter(|p| p.port == "net.sw4.p3").count();
        assert_eq!(delivered, expected_copies);
        if queue_drop {
            assert!(summary
                .ports
                .iter()
                .flat_map(|p| &p.queues)
                .any(|q| q.path == "net.sw2.egress[p2].queues[5]" && q.drops == 2));
        }
    }
}

fn vector_rule(
    mode: PortVectorMode,
    outputs: Vec<TcamEgress>,
    mirror: Option<TcamEgress>,
    offset: u16,
) -> TcamRule {
    TcamRule {
        name: "udpVector".into(),
        ingress_ports: vec!["p1".into()],
        match_envelope: false,
        normalize_untagged: false,
        counter: None,
        ingress_vlan: None,
        offset,
        value: vec![17],
        mask: vec![0xff],
        action: TcamAction::ForwardVector {
            mode,
            allow_ingress: false,
            outputs,
            queue: Some(6),
            mirror,
        },
        ..sysml_net::net::TcamRule::default()
    }
}

#[test]
fn tcam_vector_modes_apply_distinct_edits_to_each_selected_port() {
    for (mode, expected) in [
        (PortVectorMode::Replace, vec!["net.sw.p3"]),
        (PortVectorMode::Add, vec!["net.sw.p2", "net.sw.p3"]),
        (PortVectorMode::Intersect, vec![]),
    ] {
        let mut bridge = static_switch();
        bridge.tcam.push(vector_rule(
            mode,
            vec![TcamEgress {
                port: "p3".into(),
                queue: Some(7),
                tag: VlanEdit::Remove,
            }],
            None,
            27,
        ));
        let mut net = fixture(bridge, 1, OTHER);
        stream(&mut net, "data", "source", "dest", 0.001, true);
        let (summary, packets) = run(net);
        let outputs = &packets[1..];
        assert_eq!(
            outputs.iter().map(|r| r.port.as_str()).collect::<Vec<_>>(),
            expected
        );
        let original = packets[0].packet.bytes();
        for output in outputs {
            if output.port.ends_with("p2") {
                assert_eq!(output.packet.bytes(), original);
                assert!(summary
                    .ports
                    .iter()
                    .flat_map(|p| &p.queues)
                    .any(|q| q.path == "net.sw.egress[p2].queues[6]" && q.frames == 1));
            } else {
                assert_eq!(&output.packet.bytes()[..12], &original[..12]);
                assert_eq!(&output.packet.bytes()[12..], &original[16..]);
                assert!(summary
                    .ports
                    .iter()
                    .flat_map(|p| &p.queues)
                    .any(|q| q.path == "net.sw.egress[p3].queues[7]" && q.frames == 1));
            }
        }
        assert_eq!(
            summary.streams[0].frames_delivered,
            u64::from(mode == PortVectorMode::Add)
        );
    }
}

#[test]
fn a_vector_can_insert_a_tag_on_only_one_copy() {
    let mut bridge = static_switch();
    bridge.l2.as_mut().unwrap().pvids.insert("p1".into(), 1);
    bridge.tcam.push(vector_rule(
        PortVectorMode::Add,
        vec![TcamEgress {
            port: "p3".into(),
            queue: None,
            tag: VlanEdit::Insert { vid: 21, pcp: 3 },
        }],
        None,
        23,
    ));
    let mut net = fixture(bridge, 1, OTHER);
    stream(&mut net, "data", "source", "dest", 0.001, false);
    let (summary, packets) = run(net);
    assert_eq!(summary.streams[0].frames_delivered, 1);
    let [input, untagged, tagged] = &packets[..] else {
        panic!("expected two egresses")
    };
    assert_eq!(untagged.packet.bytes(), input.packet.bytes());
    let mut expected = input.packet.bytes().to_vec();
    expected.splice(12..12, [0x81, 0, 0x60, 21]);
    assert_eq!(tagged.packet.bytes(), expected);
    assert_eq!(
        tagged.packet.original_len(),
        input.packet.original_len() + 4
    );
}

#[test]
fn a_mirror_to_the_listener_does_not_count_as_delivery() {
    for normal_outputs in [false, true] {
        let mut bridge = static_switch();
        let normal = TcamEgress {
            port: "p2".into(),
            queue: None,
            tag: VlanEdit::Preserve,
        };
        let mirror = TcamEgress {
            port: "p2".into(),
            queue: Some(7),
            tag: VlanEdit::Replace(21),
        };
        bridge.tcam.push(vector_rule(
            PortVectorMode::Replace,
            if normal_outputs { vec![normal] } else { vec![] },
            Some(mirror),
            27,
        ));
        let mut net = fixture(bridge, 1, OTHER);
        stream(&mut net, "data", "source", "dest", 0.001, true);
        let (summary, packets) = run(net);
        assert_eq!(
            summary.streams[0].frames_delivered,
            u64::from(normal_outputs)
        );
        assert_eq!(summary.streams[0].frames_lost, u64::from(!normal_outputs));
        assert_eq!(packets.len(), if normal_outputs { 3 } else { 2 });
        let monitor = packets.last().unwrap();
        assert_eq!(&monitor.packet.bytes()[14..16], &[0xa0, 21]);
        assert!(summary
            .ports
            .iter()
            .flat_map(|p| &p.queues)
            .any(|q| q.path == "net.sw.egress[p2].queues[7]" && q.frames == 1));
    }
}

#[test]
fn queue_bounds_are_withheld_when_a_bridge_chooses_the_port_or_queue() {
    let bounds = |bridge: Bridge| {
        let mut net = fixture(bridge, 1, OTHER);
        stream(&mut net, "data", "source", "dest", 0.001, true);
        sysml_net::sim::burst_bounds(&net.to_spec().unwrap()).unwrap()
    };
    let rule = |action| Bridge {
        tcam: vec![TcamRule {
            action,
            ..vector_rule(PortVectorMode::Replace, vec![], None, 27)
        }],
        ..Bridge::with_ports(3)
    };
    for bridge in [Bridge::with_ports(3), rule(TcamAction::Count)] {
        assert!(!bounds(bridge).queues.is_empty());
    }
    for bridge in [static_switch(), rule(TcamAction::SetQueue(6))] {
        let report = bounds(bridge);
        assert!(report.queues.is_empty(), "{:?}", report.queues);
        assert!(report.notes[0].contains("net.sw"), "{:?}", report.notes);
    }
}

#[test]
fn the_loop_check_reads_the_l2_tables() {
    // Two parallel cables between two switches. The ports' own VLAN lists say VLAN 1 on both.
    let findings = |second: u16| {
        let bridge = || Bridge {
            l2: Some(L2Forwarding {
                vlans: [(5, domain(1, &["p1"]))].into(),
                ..L2Forwarding::default()
            }),
            ..Bridge::with_ports(2)
        };
        let mut net = Network::new("net");
        for name in ["a", "b"] {
            let mut bridge = bridge();
            let vlans = &mut bridge.l2.as_mut().unwrap().vlans;
            vlans
                .entry(second)
                .or_insert_with(|| domain(2, &[]))
                .ports
                .push("p2".into());
            net.add_node(name, bridge);
        }
        net.connect("one", ("a", "p1"), ("b", "p1"));
        net.connect("two", ("a", "p2"), ("b", "p2"));
        net.to_spec().unwrap().findings
    };
    assert_eq!(findings(6), []);
    let found = findings(5);
    assert_eq!(found.len(), 1);
    assert!(found[0].message.contains("VLAN 5"), "{found:?}");
}
