//! The tables of a switch at their limits, one frame at a time: what each frame put in at a port
//! comes out as, and where. Rate limits, MAC learning, mirrors, tags and ports that go down.

use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::packet::{Packet, DEFAULT_WINDOW};
use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::sim::{LiveSim, RunSummary};

const A: [u8; 6] = [2, 0, 0, 0, 0, 1];
const B: [u8; 6] = [2, 0, 0, 0, 0, 2];
const C: [u8; 6] = [2, 0, 0, 0, 0, 3];
const GROUP: [u8; 6] = [1, 0, 94, 1, 2, 3];
const ALL: [u8; 6] = [0xff; 6];
const US: u64 = 1_000;
const MS: u64 = 1_000_000;
const MARK: [u8; 6] = [0x88, 0xb5, 1, 2, 3, 4];

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

/// A frame of 124 bytes, 128 with its checksum. `tag`: the priority byte's upper half and the VLAN.
fn frame(dst: [u8; 6], src: [u8; 6], tag: Option<(u8, u16)>) -> Vec<u8> {
    let mut b = [dst, src].concat();
    if let Some((high, vid)) = tag {
        let tci = (u16::from(high) << 12) | vid;
        b.extend([0x81, 0x00]);
        b.extend(tci.to_be_bytes());
    }
    b.extend([0x88, 0xb6]);
    b.resize(124, 0x5a);
    b
}

fn names(ports: &[&str]) -> Vec<String> {
    ports.iter().map(|&p| p.into()).collect()
}

fn domain(fid: u16, ports: &[&str]) -> VlanDomain {
    VlanDomain {
        fid,
        ports: names(ports),
    }
}

/// Three ports in VLAN 1, which is also the VLAN of a frame without a tag. Nothing is flooded.
fn tables() -> L2Forwarding {
    L2Forwarding {
        vlans: [(1, domain(10, &["p1", "p2", "p3"]))].into(),
        pvids: names(&["p1", "p2", "p3"])
            .into_iter()
            .map(|p| (p, 1))
            .collect(),
        ..L2Forwarding::default()
    }
}

fn station(fid: u16, mac: [u8; 6], port: &str) -> StaticMacEntry {
    StaticMacEntry {
        fid,
        mac,
        port: port.into(),
    }
}

fn learning(capacity: u32, age_ns: u64, prevent_moves: bool) -> Option<MacLearning> {
    Some(MacLearning {
        capacity,
        age_ns,
        prevent_moves,
    })
}

/// One switch `sw` with a station `e1`, `e2`, `e3` at each port.
fn network(l2: L2Forwarding, tcam: Vec<TcamRule>) -> Network {
    let mut net = Network::new("net");
    net.add_node(
        "sw",
        Bridge {
            l2: Some(l2),
            tcam,
            ..Bridge::with_ports(3)
        },
    );
    for i in 1..=3 {
        let name = format!("e{i}");
        net.add_node(&name, EcuPart::default());
        net.connect(
            &format!("l{i}"),
            (name.as_str(), "eth"),
            ("sw", &format!("p{i}")),
        );
    }
    net.sim.duration_s = ms(100.0);
    net.sim.warmup_s = Seconds(0.0);
    net
}

/// A frame that left a switch: the port, and its bytes.
type Sent = (String, Vec<u8>);

/// Put `frames` (when, at which station) into `net`, and take what the switches send.
fn run(net: Network, frames: &[(u64, &str, Vec<u8>)]) -> (RunSummary, Vec<Sent>) {
    let mut live = LiveSim::new(net).unwrap();
    let capture = Capture::default();
    live.capture_ports(&["net.sw*.*".into()], Box::new(capture.clone()));
    for (at, node, bytes) in frames {
        let packet = Arc::new(Packet::from_external(bytes.clone(), DEFAULT_WINDOW));
        live.inject_external(*at, node, "eth", packet, 0).unwrap();
    }
    let summary = live.finish().unwrap();
    live.finish_capture().unwrap();
    let records = capture.0.lock().unwrap();
    let sent = records
        .iter()
        .filter(|r| r.direction == Direction::Egress)
        .map(|r| {
            let port = r.port.strip_prefix("net.").unwrap();
            (port.to_string(), r.packet.bytes().to_vec())
        })
        .collect();
    (summary, sent)
}

/// The ports the frames left by, as `p2 p3`.
fn ports(sent: &[Sent]) -> String {
    let ports: Vec<_> = sent
        .iter()
        .map(|(p, _)| p.strip_prefix("sw.").unwrap())
        .collect();
    ports.join(" ")
}

fn through(l2: L2Forwarding, frames: &[(u64, &str, Vec<u8>)]) -> String {
    ports(&run(network(l2, vec![]), frames).1)
}

/// How much the queue of a port held at most, with the checksum of the frame.
fn queued(summary: &RunSummary, port: &str, queue: u8) -> f64 {
    let path = format!("net.sw.egress[{port}].queues[{queue}]");
    let all = summary.ports.iter().flat_map(|p| &p.queues);
    all.clone()
        .find(|q| q.path == path)
        .unwrap_or_else(|| panic!("{path} in {:?}", all.map(|q| &q.path).collect::<Vec<_>>()))
        .max_occupancy_b
}

// ---- rate limits ----

#[test]
fn a_rate_limit_lets_a_frame_through_as_soon_as_it_is_paid_for() {
    // 128 bytes each 1 ms: 1.024 Mbit/s, written as half of 2.048.
    let limited = |burst_bytes, at: &[u64]| {
        let meter = IngressMeter {
            traffic: MeterTraffic::Broadcast,
            rate_numerator_bps: 2_048_000,
            rate_denominator: 2,
            burst_bytes,
        };
        let l2 = L2Forwarding {
            flood_broadcast: names(&["p2"]),
            ingress_meters: [("p1".into(), vec![meter])].into(),
            ..tables()
        };
        let frames: Vec<_> = at.iter().map(|&t| (t, "e1", frame(ALL, A, None))).collect();
        through(l2, &frames).split_whitespace().count()
    };
    let (almost, full) = (MS - 1, MS);
    assert_eq!(limited(127, &[0]), 0);
    assert_eq!(limited(128, &[0, almost]), 1);
    assert_eq!(limited(128, &[0, full]), 2);
    // A frame that was refused costs nothing, and the time before it still counts.
    assert_eq!(limited(128, &[0, almost, full]), 2);
    assert_eq!(limited(128, &[0, full, full + almost]), 2);
    assert_eq!(limited(128, &[0, full, 2 * full]), 3);
    // Two at once, and the third when one of them is paid for.
    assert_eq!(limited(256, &[0, 10 * US, 20 * US]), 2);
    assert_eq!(limited(256, &[0, 10 * US, full]), 3);
    assert_eq!(limited(256, &[0, 10 * US, almost]), 2);
}

// ---- MAC learning ----

#[test]
fn a_learned_station_is_known_until_its_age_and_no_longer() {
    let l2 = || L2Forwarding {
        learning: learning(8, 5 * MS, false),
        ..tables()
    };
    let (learn, ask) = (frame(C, A, None), frame(A, B, None));
    for (after, found) in [(5 * MS - 1, "p1"), (5 * MS, "")] {
        let frames = [(MS, "e1", learn.clone()), (MS + after, "e2", ask.clone())];
        assert_eq!(through(l2(), &frames), found, "{after}");
    }
    // Hearing it again starts its age again, with moves refused too.
    for prevent in [false, true] {
        let l2 = L2Forwarding {
            learning: learning(8, 5 * MS, prevent),
            ..tables()
        };
        let frames = [
            (MS, "e1", learn.clone()),
            (5 * MS, "e1", learn.clone()),
            (8 * MS, "e2", ask.clone()),
        ];
        assert_eq!(through(l2, &frames), "p1");
    }
}

#[test]
fn a_station_moves_when_it_may_or_when_its_age_is_over() {
    for (prevent, moved_after, found) in [
        (false, 2 * MS, "p3"),
        (true, 2 * MS, "p1"),
        (true, 5 * MS - 1, "p1"),
        (true, 5 * MS, "p3"),
    ] {
        let l2 = L2Forwarding {
            learning: learning(8, 5 * MS, prevent),
            ..tables()
        };
        let moved = 20 * MS + moved_after;
        let frames = [
            (20 * MS, "e1", frame(C, A, None)),
            (moved, "e3", frame(C, A, None)),
            (moved + 10 * US, "e2", frame(A, B, None)),
        ];
        // Just before its age, the address is still the old one's for less than 10 us.
        let found = if moved_after == 5 * MS - 1 { "" } else { found };
        assert_eq!(through(l2, &frames), found, "{prevent} {moved_after}");
    }
}

#[test]
fn a_full_address_table_takes_a_new_station_only_for_an_old_one() {
    let asks = |second_after: u64| {
        let l2 = L2Forwarding {
            learning: learning(1, 5 * MS, false),
            ..tables()
        };
        let second = 20 * MS + second_after;
        through(
            l2,
            &[
                (20 * MS, "e1", frame(C, A, None)),
                (second, "e2", frame(C, B, None)),
                (second + 10 * US, "e3", frame(A, C, None)),
                (second + 50 * US, "e3", frame(B, C, None)),
            ],
        )
    };
    assert_eq!(asks(MS), "p1");
    assert_eq!(asks(5 * MS), "p2");
}

#[test]
fn a_group_or_a_fixed_station_takes_no_place_in_the_address_table() {
    for first in [GROUP, C] {
        let l2 = L2Forwarding {
            learning: learning(1, 50 * MS, false),
            static_entries: vec![station(10, C, "p3")],
            ..tables()
        };
        let frames = [
            (MS, "e3", frame(B, first, None)),
            (2 * MS, "e1", frame(B, A, None)),
            (3 * MS, "e2", frame(A, B, None)),
        ];
        assert_eq!(through(l2, &frames), "p1", "{first:?}");
    }
}

#[test]
fn a_link_that_goes_down_takes_only_its_own_stations_with_it() {
    let mut net = network(
        L2Forwarding {
            learning: learning(8, 90 * MS, false),
            ..tables()
        },
        vec![],
    );
    let link = net.link_mut("l1").unwrap();
    link.disconnected_at_s = Some(Seconds(0.010));
    link.reconnected_at_s = Some(Seconds(0.011));
    let frames = [
        (MS, "e1", frame(C, A, None)),
        (2 * MS, "e2", frame(C, B, None)),
        (3 * MS, "e3", frame(A, C, None)),
        (50 * MS, "e3", frame(A, C, None)),
        (51 * MS, "e3", frame(B, C, None)),
    ];
    let (_, sent) = run(net, &frames);
    assert_eq!(ports(&sent[..1]), "p1");
    assert_eq!(ports(&sent[1..]), "p2");
}

// ---- priorities and tags ----

#[test]
fn a_priority_rule_of_a_port_looks_at_the_drop_eligible_bit_only_if_told() {
    for (include_dei, high, queue) in [
        (false, 0b1010, 6),
        (false, 0b1011, 5),
        (true, 0b1010, 6),
        (true, 0b1011, 6),
    ] {
        let mut queues = [None; 8];
        queues[5] = Some(6);
        let priority = IngressPriority {
            queues,
            include_dei,
        };
        let l2 = L2Forwarding {
            static_entries: vec![station(10, B, "p2")],
            ingress_priority: [("p1".into(), priority)].into(),
            ..tables()
        };
        let mut net = network(l2, vec![]);
        net.sim.trace_level = TraceLevel::Full;
        let bytes = frame(B, A, Some((high, 1)));
        let packet = Arc::new(Packet::from_external(bytes, DEFAULT_WINDOW));
        let mut live = LiveSim::new(net).unwrap();
        // The station sends it with the priority its tag says.
        live.inject_external(0, "e1", "eth", packet, 5).unwrap();
        let summary = live.finish().unwrap();
        assert_eq!(queued(&summary, "p2", queue), 128.0, "{include_dei} {high}");
    }
}

fn to_port(port: &str, tag: VlanEdit) -> TcamEgress {
    TcamEgress {
        port: port.into(),
        queue: None,
        tag,
    }
}

/// A rule for every frame: `outputs` in place of what the tables say.
fn vector(
    mode: PortVectorMode,
    allow_ingress: bool,
    outputs: Vec<TcamEgress>,
    mirror: Option<TcamEgress>,
) -> TcamRule {
    TcamRule {
        name: "all".into(),
        offset: 0,
        value: vec![0],
        mask: vec![0],
        action: TcamAction::ForwardVector {
            mode,
            allow_ingress,
            outputs,
            queue: None,
            mirror,
        },
        ..TcamRule::default()
    }
}

#[test]
fn a_tag_that_names_no_vlan_is_in_the_vlan_of_the_port() {
    let l2 = |mode: Option<VlanTagMode>| L2Forwarding {
        static_entries: vec![station(10, B, "p2")],
        egress_tags: mode
            .map(|m| (1, [("p2".into(), m)].into()))
            .into_iter()
            .collect(),
        ..tables()
    };
    let sent = |mode, tag| {
        let (_, sent) = run(network(l2(mode), vec![]), &[(0, "e1", frame(B, A, tag))]);
        let [(port, bytes)] = &sent[..] else {
            panic!("{sent:?}")
        };
        assert_eq!(port, "sw.p2");
        (bytes[12..16].to_vec(), bytes.len())
    };
    let (tagged, untagged) = (Some(VlanTagMode::Tagged), Some(VlanTagMode::Untagged));
    let bare = vec![0x88, 0xb6, 0x5a, 0x5a];
    // What comes in | what the port sends: as it came, with a tag, without one.
    let zero = Some((0b1010, 0));
    assert_eq!(sent(None, zero), (vec![0x81, 0, 0xa0, 0], 124));
    assert_eq!(sent(tagged, zero), (vec![0x81, 0, 0xa0, 1], 124));
    assert_eq!(sent(untagged, zero), (bare.clone(), 120));
    assert_eq!(sent(tagged, None), (vec![0x81, 0, 0, 1], 128));
    assert_eq!(sent(untagged, None), (bare.clone(), 124));
    let one = Some((0b1010, 1));
    assert_eq!(sent(tagged, one), (vec![0x81, 0, 0xa0, 1], 124));
    assert_eq!(sent(untagged, one), (bare, 120));
}

#[test]
fn a_frame_that_got_a_tag_is_longer_in_the_queue() {
    for (tag, bytes) in [
        (VlanEdit::KeepWire, 128.0),
        (VlanEdit::Tag, 132.0),
        (VlanEdit::PushService { vid: Some(300) }, 132.0),
        (VlanEdit::PushService { vid: None }, 132.0),
        (VlanEdit::Insert { vid: 1, pcp: 0 }, 132.0),
    ] {
        let rule = vector(
            PortVectorMode::Replace,
            false,
            vec![to_port("p2", tag)],
            None,
        );
        let (summary, sent) = run(
            network(tables(), vec![rule]),
            &[(0, "e1", frame(B, A, None))],
        );
        assert_eq!(ports(&sent), "p2");
        assert_eq!(sent[0].1.len() as f64 + 4.0, bytes, "{tag:?}");
        assert_eq!(queued(&summary, "p2", 0), bytes, "{tag:?}");
    }
}

#[test]
fn copies_share_the_place_of_the_frame_and_one_alone_takes_its_own() {
    // 128 bytes come in, 132 go out with a tag.
    let sent = |outputs: &[&str], shared_b| {
        let outputs = outputs.iter().map(|p| to_port(p, VlanEdit::Tag)).collect();
        let rule = vector(PortVectorMode::Replace, false, outputs, None);
        let mut net = network(tables(), vec![rule]);
        net.part_mut::<Bridge>("sw").unwrap().shared_buffer_b = Some(Bytes(shared_b));
        ports(&run(net, &[(0, "e1", frame(B, A, None))]).1)
    };
    assert_eq!(sent(&["p2", "p3"], 127.0), "");
    assert_eq!(sent(&["p2", "p3"], 128.0), "p2 p3");
    assert_eq!(sent(&["p2"], 131.0), "");
    assert_eq!(sent(&["p2"], 132.0), "p2");
}

#[test]
fn a_rule_that_changes_the_vlan_needs_the_port_in_the_new_one() {
    let sent = |vid, tag| {
        let l2 = L2Forwarding {
            vlans: [
                (1, domain(10, &["p1", "p2"])),
                (2, domain(20, &["p1", "p2", "p3"])),
            ]
            .into(),
            ..tables()
        };
        let l2 = L2Forwarding {
            pvids: [("p1".into(), 1)].into(),
            ..l2
        };
        let outputs = vec![to_port("p2", tag), to_port("p3", tag)];
        let rule = vector(PortVectorMode::Replace, false, outputs, None);
        let net = network(l2, vec![rule]);
        let (_, sent) = run(net, &[(0, "e1", frame(B, A, vid))]);
        let tags: Vec<_> = sent.iter().map(|(_, b)| b[12..16].to_vec()).collect();
        (ports(&sent), tags)
    };
    let one = Some((0b1010, 1));
    let (to_2, to_0) = (vec![0x81, 0, 0xa0, 2], vec![0x81, 0, 0xa0, 0]);
    let p2 = |tags| ("p2".to_string(), tags);
    assert_eq!(
        sent(one, VlanEdit::Replace(2)),
        ("p2 p3".to_string(), vec![to_2.clone(), to_2])
    );
    // A tag that names no VLAN: the frame stays in the one it was in.
    assert_eq!(sent(one, VlanEdit::Replace(0)), p2(vec![to_0]));
    assert_eq!(
        sent(None, VlanEdit::Insert { vid: 0, pcp: 5 }),
        p2(vec![vec![0x81, 0, 0xa0, 0]])
    );
}

#[test]
fn a_frame_in_vlan_0_gets_no_tag() {
    let l2 = L2Forwarding {
        vlans: [(0, domain(10, &["p1", "p2", "p3"]))].into(),
        pvids: [("p1".into(), 0)].into(),
        ..L2Forwarding::default()
    };
    let rule = vector(
        PortVectorMode::Replace,
        false,
        vec![to_port("p2", VlanEdit::Tag)],
        None,
    );
    let bytes = frame(B, A, None);
    let (_, sent) = run(network(l2, vec![rule]), &[(0, "e1", bytes.clone())]);
    assert_eq!(sent, [("sw.p2".to_string(), bytes)]);
}

// ---- rules with ports ----

#[test]
fn a_rule_sends_a_frame_back_only_if_it_says_so_and_names_the_port() {
    let l2 = || L2Forwarding {
        flood_unknown_unicast: names(&["p1", "p2"]),
        ..tables()
    };
    let p1 = || to_port("p1", VlanEdit::KeepWire);
    let p3 = || to_port("p3", VlanEdit::KeepWire);
    use PortVectorMode::{Add, Replace};
    for (mode, back, outputs, expected) in [
        (Replace, false, vec![p1(), p3()], "p3"),
        (Replace, true, vec![p1(), p3()], "p1 p3"),
        (Add, true, vec![p3()], "p2 p3"),
        (Add, false, vec![p3()], "p2 p3"),
        (Add, true, vec![p1()], "p1 p2"),
    ] {
        let rule = vector(mode, back, outputs, None);
        let (_, sent) = run(network(l2(), vec![rule]), &[(0, "e1", frame(B, A, None))]);
        assert_eq!(ports(&sent), expected, "{mode:?} {back}");
    }
}

// ---- mirrors ----

/// A second switch `sw2` at p3, which expects mirrored frames at its own p1.
fn with_monitor_switch(mut l2: L2Forwarding, mirror: Option<TcamEgress>) -> Network {
    let envelope = MirrorEnvelope { prefix: MARK };
    l2.mirror_envelopes = [("p3".into(), envelope)].into();
    let rules = vec![vector(PortVectorMode::Add, false, vec![], mirror)];
    let mut net = network(l2, rules);
    net.add_node(
        "sw2",
        Bridge {
            l2: Some(L2Forwarding {
                vlans: [(1, domain(10, &["p1", "p2"]))].into(),
                pvids: [("p1".into(), 1)].into(),
                flood_unknown_unicast: names(&["p2"]),
                mirror_envelopes: [("p1".into(), envelope)].into(),
                ..L2Forwarding::default()
            }),
            ..Bridge::with_ports(2)
        },
    );
    net.links.retain(|link| link.name != "l3");
    net.connect("monitor", ("sw", "p3"), ("sw2", "p1"));
    net.connect("l3", ("e3", "eth"), ("sw2", "p2"));
    net
}

#[test]
fn a_mirrored_frame_is_wrapped_on_the_way_and_unwrapped_after_it() {
    // The mark takes 8 bytes, and the place of the tag.
    for (tag, on_the_way) in [(None, 136.0), (Some((0b1010, 1)), 132.0)] {
        let l2 = L2Forwarding {
            static_entries: vec![station(10, B, "p2")],
            ..tables()
        };
        let net = with_monitor_switch(l2, Some(to_port("p3", VlanEdit::KeepWire)));
        let bytes = frame(B, A, tag);
        let (summary, sent) = run(net, &[(0, "e1", bytes.clone())]);
        let of = |port: &str| {
            let mut of = sent.iter().filter(|(p, _)| p == port).map(|(_, b)| b);
            let first = of.next().unwrap_or_else(|| panic!("{port}: {sent:?}"));
            assert_eq!(of.next(), None);
            first.clone()
        };
        assert_eq!(of("sw.p2"), bytes);
        let wrapped = of("sw.p3");
        assert_eq!(wrapped[12..18], MARK);
        assert_eq!(wrapped.len() as f64 + 4.0, on_the_way);
        assert_eq!(queued(&summary, "p3", 0), on_the_way);
        assert_eq!(of("sw2.p2"), bytes);
        let after = summary
            .ports
            .iter()
            .find(|p| p.path == "net.sw2.egress[p2]");
        assert_eq!(after.unwrap().queues[0].max_occupancy_b, 128.0);
    }
}

#[test]
fn a_frame_that_only_looks_mirrored_is_dropped_where_mirrored_ones_arrive() {
    let l2 = || L2Forwarding {
        flood_unknown_unicast: names(&["p3"]),
        ..tables()
    };
    let mut wrapped = [B, A, MARK].concat();
    wrapped.extend([0, 0, 0x88, 0xb6]);
    wrapped.resize(124, 0);
    let mut other = wrapped.clone();
    other[17] ^= 1;
    for (bytes, leaves) in [
        (wrapped, vec!["sw.p3"]),
        (other, vec!["sw.p3"]),
        (frame(B, A, None), vec!["sw.p3", "sw2.p2"]),
    ] {
        let (_, sent) = run(with_monitor_switch(l2(), None), &[(0, "e1", bytes)]);
        let ports: Vec<_> = sent.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(ports, leaves);
    }
}

// ---- long ways ----

#[test]
fn a_frame_passes_32_switches_and_no_more() {
    for (switches, arrives) in [(32, true), (33, false)] {
        let mut net = Network::new("net");
        net.add_node("e1", EcuPart::default());
        net.add_node("e2", EcuPart::default());
        let mut before = ("e1".to_string(), "eth");
        for i in 1..=switches {
            let l2 = L2Forwarding {
                vlans: [(1, domain(10, &["p1", "p2"]))].into(),
                pvids: [("p1".into(), 1)].into(),
                static_entries: vec![station(10, B, "p2")],
                ..L2Forwarding::default()
            };
            let name = format!("sw{i}");
            net.add_node(
                &name,
                Bridge {
                    l2: Some(l2),
                    ..Bridge::with_ports(2)
                },
            );
            net.connect(
                &format!("l{i}"),
                (before.0.as_str(), before.1),
                (&name, "p1"),
            );
            before = (name, "p2");
        }
        net.connect("last", (before.0.as_str(), before.1), ("e2", "eth"));
        net.sim.duration_s = ms(100.0);
        net.sim.warmup_s = Seconds(0.0);
        let (_, sent) = run(net, &[(0, "e1", frame(B, A, None))]);
        assert_eq!(sent.len(), 32);
        let last = format!("sw{switches}.p2");
        assert_eq!(sent.last().unwrap().0 == last, arrives, "{switches}");
    }
}

#[test]
fn a_station_that_gets_a_mirrored_frame_is_not_its_listener() {
    let l2 = L2Forwarding {
        static_entries: vec![station(10, B, "p2")],
        ..tables()
    };
    let rules = vec![vector(
        PortVectorMode::Add,
        false,
        vec![],
        Some(to_port("p3", VlanEdit::KeepWire)),
    )];
    let (summary, sent) = run(network(l2, rules), &[(0, "e1", frame(B, A, None))]);
    let ports: Vec<_> = sent.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(ports, ["sw.p2", "sw.p3"]);
    assert_eq!(summary.external_delivered, 1);
}
