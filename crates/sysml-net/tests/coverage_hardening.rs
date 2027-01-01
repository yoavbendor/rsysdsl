//! Targeted coverage hardening for the coldest `sysml-net` modules:
//! `sim/classify.rs`, `sim/l2.rs`, `sim/live.rs`, `capture.rs`, `net/import.rs`, `net/codegen.rs`.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction, PcapNgWriter};
use sysml_net::net::codegen::rust_source;
use sysml_net::net::packet::{Packet, DEFAULT_WINDOW};
use sysml_net::net::reference::EcuPart;
use sysml_net::net::{
    kib, mbps, ms, BitsPerSecond, Bridge, Bytes, ClockServo, Egress, EndStation, EthPort,
    FrameSizeLimits, IngressMeter, IngressPriority, L2Forwarding, MacLearning, MeterTraffic,
    MirrorEnvelope, Network, Packetization, PortVectorMode, Release, Seconds, ShaperKind,
    StaticGroupEntry, StaticMacEntry, TcamAction, TcamEgress, TcamRule, VlanDomain, VlanEdit,
    VlanTagMode,
};
use sysml_net::packet::{PacketBytes, PacketProvenance};
use sysml_net::sim::{LiveSim, NetSim};
use sysml_net::spec::{Allow, NetSpec, NodeKind, TraceLevel};
use sysml_net::wire;
use sysml_sim::des::SimTimeNs;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(r.clone());
        Ok(())
    }
}

fn domain(fid: u16, ports: &[&str]) -> VlanDomain {
    VlanDomain {
        fid,
        ports: ports.iter().map(|&p| p.to_string()).collect(),
    }
}

fn ipv4_udp_frame(dst: [u8; 6], src: [u8; 6], vlan: Option<(u8, u16)>, len: usize) -> Vec<u8> {
    let eth_len = if vlan.is_some() { 18 } else { 14 };
    let ip_len = len - eth_len;
    let udp_len = ip_len - 20;
    let mut b = vec![0u8; len];
    b[0..6].copy_from_slice(&dst);
    b[6..12].copy_from_slice(&src);
    if let Some((pcp, vid)) = vlan {
        b[12..14].copy_from_slice(&[0x81, 0x00]);
        b[14..16].copy_from_slice(&((u16::from(pcp) << 13) | vid).to_be_bytes());
        b[16..18].copy_from_slice(&[0x08, 0x00]);
    } else {
        b[12..14].copy_from_slice(&[0x08, 0x00]);
    }
    let ip = &mut b[eth_len..eth_len + 20];
    ip[0] = 0x45;
    ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
    ip[8] = 64;
    ip[9] = 17;
    ip[12..16].copy_from_slice(&[10, 0, 0, 1]);
    ip[16..20].copy_from_slice(&[10, 0, 0, 2]);
    let csum = wire::checksum(ip, 0);
    ip[10..12].copy_from_slice(&csum.to_be_bytes());
    let udp = &mut b[eth_len + 20..eth_len + 28];
    udp[0..2].copy_from_slice(&1234u16.to_be_bytes());
    udp[2..4].copy_from_slice(&5678u16.to_be_bytes());
    udp[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    b
}

#[test]
fn classify_normalize_untagged_ingress_vlan_qinq_and_mirror_envelope() {
    const SRC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x11];
    const DST: [u8; 6] = [0x02, 0, 0, 0, 0, 0x22];
    const PREFIX: [u8; 6] = [0x88, 0xb5, 0xaa, 0xbb, 0xcc, 0xdd];

    let mut net = Network::new("qinq_mirror");
    // sw1: receives untagged frame on p1, matches via normalize_untagged at offset 16..18 (0x0800),
    // rewrites ingress_vlan to 100, pushes 802.1ad service tag 300 to p2 (dst),
    // and mirrors to p3 (sw2) wrapped in PREFIX envelope.
    let sw1 = Bridge {
        l2: Some(L2Forwarding {
            vlans: [(100, domain(10, &["p1", "p2", "p3"]))].into(),
            pvids: [("p1".into(), 100)].into(),
            mirror_envelopes: [("p3".into(), MirrorEnvelope { prefix: PREFIX })].into(),
            ..L2Forwarding::default()
        }),
        tcam: vec![TcamRule {
            name: "norm_qinq_mirror".into(),
            ingress_ports: vec!["p1".into()],
            match_envelope: false,
            normalize_untagged: true,
            counter: Some(7),
            ingress_vlan: Some(100),
            offset: 16,
            value: vec![0x08, 0x00],
            mask: vec![0xff, 0xff],
            action: TcamAction::ForwardVector {
                mode: PortVectorMode::Replace,
                allow_ingress: false,
                outputs: vec![TcamEgress {
                    port: "p2".into(),
                    queue: Some(6),
                    tag: VlanEdit::PushService { vid: Some(300) },
                }],
                queue: None,
                mirror: Some(TcamEgress {
                    port: "p3".into(),
                    queue: Some(2),
                    tag: VlanEdit::KeepWire,
                }),
            },
            ..sysml_net::net::TcamRule::default()
        }],
        ..Bridge::with_ports(3)
    };
    // sw2: receives enveloped mirror copy on p1, decodes envelope, matches via match_envelope,
    // and forwards mirror copy to p2 (monitor).
    let sw2 = Bridge {
        l2: Some(L2Forwarding {
            vlans: [(100, domain(10, &["p1", "p2"]))].into(),
            mirror_envelopes: [("p1".into(), MirrorEnvelope { prefix: PREFIX })].into(),
            ..L2Forwarding::default()
        }),
        tcam: vec![TcamRule {
            name: "match_env".into(),
            ingress_ports: vec!["p1".into()],
            match_envelope: true,
            normalize_untagged: false,
            counter: None,
            ingress_vlan: None,
            offset: 12,
            value: vec![0xcc, 0xdd],
            mask: vec![0xff, 0xff],
            action: TcamAction::ForwardVector {
                mode: PortVectorMode::Replace,
                allow_ingress: false,
                outputs: vec![TcamEgress {
                    port: "p2".into(),
                    queue: None,
                    tag: VlanEdit::KeepWire,
                }],
                queue: None,
                mirror: None,
            },
            ..sysml_net::net::TcamRule::default()
        }],
        ..Bridge::with_ports(2)
    };
    net.add_node("sw1", sw1);
    net.add_node("sw2", sw2);
    for (name, mac, bridge, port) in [
        ("src", SRC, "sw1", "p1"),
        ("dst", DST, "sw1", "p2"),
        ("mon", [0x02, 0, 0, 0, 0, 0x33], "sw2", "p2"),
    ] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.mac = Some(mac);
        ecu.ecu.station.eth.vlans = vec![100];
        net.add_node(name, ecu);
        net.connect(name, (name, "eth"), (bridge, port));
    }
    net.connect("mirror_trunk", ("sw1", "p3"), ("sw2", "p1"));
    net.sim.duration_s = ms(10.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;

    let mut live = LiveSim::new(net).unwrap();
    let cap = Capture::default();
    live.capture_ports(
        &[
            "qinq_mirror.sw1.p2".into(),
            "qinq_mirror.sw1.p3".into(),
            "qinq_mirror.sw2.p2".into(),
        ],
        Box::new(cap.clone()),
    );
    let raw = ipv4_udp_frame(DST, SRC, None, 128);
    let pkt = Arc::new(Packet::from_external(raw, DEFAULT_WINDOW));
    live.inject_external(0, "src", "eth", pkt, 3).unwrap();
    let summary = live.finish().unwrap();
    live.finish_capture().unwrap();
    assert_eq!(summary.external_delivered, 1);

    let recs = cap.0.lock().unwrap();
    let p2 = recs
        .iter()
        .find(|r| r.direction == Direction::Egress && r.port.ends_with("sw1.p2"))
        .expect("egress on sw1.p2");
    assert_eq!(&p2.packet.bytes()[12..16], &[0x88, 0xa8, 0x01, 0x2c]); // 802.1ad VID 300
    assert_eq!(&p2.packet.bytes()[16..18], &[0x08, 0x00]); // original untagged ethertype

    let p3 = recs
        .iter()
        .find(|r| r.direction == Direction::Egress && r.port.ends_with("sw1.p3"))
        .expect("enveloped mirror egress on sw1.p3");
    assert_eq!(&p3.packet.bytes()[12..18], &PREFIX);

    let mon_egress = recs
        .iter()
        .find(|r| r.direction == Direction::Egress && r.port.ends_with("sw2.p2"))
        .expect("decoded mirror egress on sw2.p2");
    assert_eq!(&mon_egress.packet.bytes()[12..14], &[0x81, 0x00]);
}

#[test]
fn l2_ingress_meters_and_ingress_priority() {
    const SRC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
    const MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x02, 0x03];
    const BCAST: [u8; 6] = [0xff; 6];

    let mut net = Network::new("meters");
    let mut prio = IngressPriority {
        queues: [None; 8],
        include_dei: false,
    };
    prio.queues[5] = Some(6);
    let sw = Bridge {
        l2: Some(L2Forwarding {
            vlans: [(100, domain(10, &["p1", "p2"]))].into(),
            static_groups: vec![StaticGroupEntry {
                fid: 10,
                mac: MCAST,
                ports: vec!["p2".into()],
            }],
            flood_broadcast: vec!["p2".into()],
            ingress_priority: [("p1".into(), prio)].into(),
            ingress_meters: [(
                "p1".into(),
                vec![
                    IngressMeter {
                        traffic: MeterTraffic::KnownMulticast,
                        rate_numerator_bps: 100_000, // 100 kb/s
                        rate_denominator: 1,
                        burst_bytes: 200,
                    },
                    IngressMeter {
                        traffic: MeterTraffic::Broadcast,
                        rate_numerator_bps: 100_000,
                        rate_denominator: 1,
                        burst_bytes: 200,
                    },
                ],
            )]
            .into(),
            ..L2Forwarding::default()
        }),
        ..Bridge::with_ports(2)
    };
    net.add_node("sw", sw);
    for (name, port) in [("tx", "p1"), ("rx", "p2")] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.vlans = vec![100];
        net.add_node(name, ecu);
        net.connect(name, (name, "eth"), ("sw", port));
    }
    net.sim.duration_s = ms(50.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;

    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    let mcast_raw = ipv4_udp_frame(MCAST, SRC, Some((5, 100)), 128);
    let bcast_raw = ipv4_udp_frame(BCAST, SRC, Some((5, 100)), 128);
    // Burst 4 multicast + 4 broadcast frames back-to-back (overflows 200 B burst),
    // then send one later after tokens refill.
    for i in 0..4u64 {
        let pm = Arc::new(Packet::from_external(mcast_raw.clone(), DEFAULT_WINDOW));
        let pb = Arc::new(Packet::from_external(bcast_raw.clone(), DEFAULT_WINDOW));
        sim.inject_external(i * 5_000, "tx", "eth", pm, 5).unwrap();
        sim.inject_external(i * 5_000 + 2_000, "tx", "eth", pb, 5)
            .unwrap();
    }
    let pm_late = Arc::new(Packet::from_external(mcast_raw, DEFAULT_WINDOW));
    sim.inject_external(30_000_000, "tx", "eth", pm_late, 5)
        .unwrap();

    let summary = sim.run();
    assert!(summary.external_delivered >= 3);
    assert!(summary.external_dropped >= 4);
    let rate_limited = sim
        .obs
        .events
        .iter()
        .filter(|e| e.note == "ingress rate limited")
        .count();
    assert!(rate_limited >= 4, "expected ingress rate-limit drops");

    // Ingress priority mapped PCP 5 -> queue 6 on sw.p2.
    let sw_p2 = summary
        .ports
        .iter()
        .find(|p| p.path.ends_with("sw.egress[p2]"))
        .unwrap();
    let q6 = sw_p2
        .queues
        .iter()
        .find(|q| q.path.ends_with("queues[6]"))
        .unwrap_or_else(|| panic!("expected queue 6 in {:?}", sw_p2.queues));
    assert!(
        q6.frames >= 3,
        "expected PCP 5 frames on queue 6, got {q6:?}"
    );
}

#[test]
fn classify_and_l2_validation_rejects_invalid_configs() {
    let base_net = |sw: Bridge| {
        let mut net = Network::new("bad");
        net.add_node("sw", sw);
        net.add_node("a", EcuPart::default());
        net.add_node("b", EcuPart::default());
        net.connect("l1", ("a", "eth"), ("sw", "p1"));
        net.connect("l2", ("b", "eth"), ("sw", "p2"));
        net
    };
    let good_l2 = || L2Forwarding {
        vlans: [(100, domain(10, &["p1", "p2"]))].into(),
        ..L2Forwarding::default()
    };

    // 1. Invalid TCAM rules
    let bad_tcam_cases: Vec<(&str, Bridge)> = vec![
        (
            "bad_ingress_port",
            Bridge {
                tcam: vec![TcamRule {
                    name: "r".into(),
                    ingress_ports: vec!["nope".into()],
                    match_envelope: false,
                    normalize_untagged: false,
                    counter: None,
                    ingress_vlan: None,
                    offset: 0,
                    value: vec![1],
                    mask: vec![1],
                    action: TcamAction::Count,
                    ..sysml_net::net::TcamRule::default()
                }],
                ..Bridge::with_ports(2)
            },
        ),
        (
            "bad_push_service_vid0",
            Bridge {
                l2: Some(good_l2()),
                tcam: vec![TcamRule {
                    name: "r".into(),
                    ingress_ports: vec![],
                    match_envelope: false,
                    normalize_untagged: false,
                    counter: None,
                    ingress_vlan: None,
                    offset: 0,
                    value: vec![1],
                    mask: vec![1],
                    action: TcamAction::ForwardVector {
                        mode: PortVectorMode::Replace,
                        allow_ingress: false,
                        outputs: vec![TcamEgress {
                            port: "p2".into(),
                            queue: None,
                            tag: VlanEdit::PushService { vid: Some(0) },
                        }],
                        queue: None,
                        mirror: None,
                    },
                    ..sysml_net::net::TcamRule::default()
                }],
                ..Bridge::with_ports(2)
            },
        ),
        (
            "bad_ingress_vlan_on_drop",
            Bridge {
                l2: Some(good_l2()),
                tcam: vec![TcamRule {
                    name: "r".into(),
                    ingress_ports: vec![],
                    match_envelope: false,
                    normalize_untagged: false,
                    counter: None,
                    ingress_vlan: Some(100),
                    offset: 0,
                    value: vec![1],
                    mask: vec![1],
                    action: TcamAction::Drop,
                    ..sysml_net::net::TcamRule::default()
                }],
                ..Bridge::with_ports(2)
            },
        ),
        (
            "bad_envelope_and_normalize",
            Bridge {
                tcam: vec![TcamRule {
                    name: "r".into(),
                    ingress_ports: vec![],
                    match_envelope: true,
                    normalize_untagged: true,
                    counter: None,
                    ingress_vlan: None,
                    offset: 0,
                    value: vec![1],
                    mask: vec![1],
                    action: TcamAction::Count,
                    ..sysml_net::net::TcamRule::default()
                }],
                ..Bridge::with_ports(2)
            },
        ),
    ];
    for (name, sw) in bad_tcam_cases {
        let err = NetSim::new(base_net(sw).to_spec().unwrap()).err();
        assert!(err.is_some(), "{name}: expected validation error");
    }

    // 2. Invalid L2Forwarding configs
    let bad_l2_cases: Vec<(&str, L2Forwarding)> = vec![
        ("empty_vlans", L2Forwarding::default()),
        (
            "zero_learning",
            L2Forwarding {
                learning: Some(MacLearning {
                    capacity: 0,
                    age_ns: 0,
                    prevent_moves: false,
                }),
                ..good_l2()
            },
        ),
        (
            "unknown_egress_tag_vlan",
            L2Forwarding {
                egress_tags: [(999, BTreeMap::from([("p2".into(), VlanTagMode::Tagged)]))].into(),
                ..good_l2()
            },
        ),
        (
            "invalid_vid_4095",
            L2Forwarding {
                vlans: [(4095, domain(1, &["p1", "p2"]))].into(),
                ..L2Forwarding::default()
            },
        ),
        (
            "egress_tag_non_member",
            L2Forwarding {
                vlans: [(100, domain(10, &["p1"]))].into(),
                egress_tags: [(100, BTreeMap::from([("p2".into(), VlanTagMode::Tagged)]))].into(),
                ..L2Forwarding::default()
            },
        ),
        (
            "invalid_ingress_queue",
            L2Forwarding {
                ingress_priority: [(
                    "p1".into(),
                    IngressPriority {
                        queues: [Some(8), None, None, None, None, None, None, None],
                        include_dei: false,
                    },
                )]
                .into(),
                ..good_l2()
            },
        ),
        (
            "invalid_ingress_meter",
            L2Forwarding {
                ingress_meters: [(
                    "p1".into(),
                    vec![IngressMeter {
                        traffic: MeterTraffic::Broadcast,
                        rate_numerator_bps: 0,
                        rate_denominator: 1,
                        burst_bytes: 100,
                    }],
                )]
                .into(),
                ..good_l2()
            },
        ),
        (
            "invalid_static_unicast_mcast_mac",
            L2Forwarding {
                static_entries: vec![StaticMacEntry {
                    fid: 10,
                    mac: [0x01, 0, 0, 0, 0, 1],
                    port: "p2".into(),
                }],
                ..good_l2()
            },
        ),
        (
            "duplicate_static_unicast",
            L2Forwarding {
                static_entries: vec![
                    StaticMacEntry {
                        fid: 10,
                        mac: [0x02, 0, 0, 0, 0, 1],
                        port: "p1".into(),
                    },
                    StaticMacEntry {
                        fid: 10,
                        mac: [0x02, 0, 0, 0, 0, 1],
                        port: "p2".into(),
                    },
                ],
                ..good_l2()
            },
        ),
        (
            "invalid_static_group_unicast_mac",
            L2Forwarding {
                static_groups: vec![StaticGroupEntry {
                    fid: 10,
                    mac: [0x02, 0, 0, 0, 0, 1],
                    ports: vec!["p2".into()],
                }],
                ..good_l2()
            },
        ),
        (
            "duplicate_static_group",
            L2Forwarding {
                static_groups: vec![
                    StaticGroupEntry {
                        fid: 10,
                        mac: [0x01, 0, 0x5e, 0, 0, 1],
                        ports: vec!["p2".into()],
                    },
                    StaticGroupEntry {
                        fid: 10,
                        mac: [0x01, 0, 0x5e, 0, 0, 1],
                        ports: vec!["p1".into()],
                    },
                ],
                ..good_l2()
            },
        ),
    ];
    for (name, l2) in bad_l2_cases {
        let sw = Bridge {
            l2: Some(l2),
            ..Bridge::with_ports(2)
        };
        let err = NetSim::new(base_net(sw).to_spec().unwrap()).err();
        assert!(err.is_some(), "{name}: expected L2 validation error");
    }
}

#[test]
fn live_sim_check_network_multicast_load_and_stop() {
    let mut net = Network::new("live_mc");
    net.add_node("sw", Bridge::with_ports(3));
    for (name, port) in [("cam", "p1"), ("d1", "p2"), ("d2", "p3")] {
        net.add_node(name, EcuPart::default());
        net.connect(name, (name, "eth"), ("sw", port));
    }
    for (name, dst) in [("m1", "d1"), ("m2", "d2")] {
        let s = net.stream(name, "cam", dst);
        s.group = Some("video".into());
        s.bytes_per_frame = Some(Bytes(1000.0));
        s.release = Some(Release {
            period_s: Some(ms(10.0)),
            ..Release::default()
        });
    }
    net.sim.duration_s = ms(500.0);
    net.sim.warmup_s = Seconds(0.0);

    let mut live = LiveSim::new(net).unwrap();
    let (_findings, bounds) = live.check_network();
    assert!(bounds.is_some());

    let sources = live.multicast_sources();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].1, "cam");
    assert!((sources[0].2 - 800_000.0).abs() < 1.0);
    let cam_idx = sources[0].0;

    assert!(live.set_multicast_load(0.5).is_err());
    assert!(live.set_multicast_load(64.0).is_err());
    let non_src = live.sim().spec.node_index("d1").unwrap();
    assert!(live.set_multicast_source_load(Some(non_src), 2.0).is_err());

    live.run_until(0.05).unwrap();
    live.set_multicast_load(2.0).unwrap();
    live.set_multicast_source_load(Some(cam_idx), 4.0).unwrap();
    assert!(live.changes.iter().any(|(_, c)| c.contains("load = 2×")));
    assert!(live.changes.iter().any(|(_, c)| c.contains("load = 4×")));
    live.run_until(0.10).unwrap();
    let summary = live.stop().unwrap();
    assert!(summary.duration_s <= 0.11);
}

#[test]
fn pcapng_writer_flush_and_port_name_limit() {
    let mut writer = PcapNgWriter::new(Vec::<u8>::new()).unwrap();
    let pkt = PacketBytes::new(vec![0u8; 60], 60, PacketProvenance::Synthetic).unwrap();
    let too_long = CaptureRecord {
        time: SimTimeNs(10),
        port: "p".repeat(70_000),
        direction: Direction::Egress,
        packet: pkt.clone(),
    };
    let err = writer.record(&too_long).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

    let ok_rec = CaptureRecord {
        time: SimTimeNs(100),
        port: "net.sw.p1".into(),
        direction: Direction::Egress,
        packet: pkt,
    };
    writer.record(&ok_rec).unwrap();
    CaptureSink::flush(&mut writer).unwrap();
    let bytes = writer.finish().unwrap();
    assert!(!bytes.is_empty());
}

#[test]
fn import_validation_errors_and_full_surface_codegen() {
    // 1. Rich network exercising codegen branches (IPv4/IPv6, Allow, ClockServo, FrameSizeLimits,
    //    gptp_vlan, L2Forwarding, TCAM variants, cell_size_b/max_frames, ImportedPart clone).
    let mut net = Network::new("rich_cg");
    let mut sw = Bridge {
        egress: Egress {
            shaper: ShaperKind::CreditBased,
            queue_capacity_b: Some(kib(32.0)),
            cell_size_b: Some(256),
            max_frames: Some(32),
            preemption_enabled: true,
            ..Egress::default()
        },
        l2: Some(L2Forwarding {
            vlans: [(100, domain(10, &["p1", "p2"]))].into(),
            pvids: [("p1".into(), 100)].into(),
            egress_tags: [(100, BTreeMap::from([("p2".into(), VlanTagMode::Tagged)]))].into(),
            ingress_priority: [(
                "p1".into(),
                IngressPriority {
                    queues: [None, None, None, None, None, Some(6), None, None],
                    include_dei: true,
                },
            )]
            .into(),
            ingress_meters: [(
                "p1".into(),
                vec![IngressMeter {
                    traffic: MeterTraffic::KnownMulticast,
                    rate_numerator_bps: 1_000_000,
                    rate_denominator: 1,
                    burst_bytes: 2048,
                }],
            )]
            .into(),
            mirror_envelopes: [(
                "p2".into(),
                MirrorEnvelope {
                    prefix: [0x88, 0xb5, 1, 2, 3, 4],
                },
            )]
            .into(),
            static_entries: vec![StaticMacEntry {
                fid: 10,
                mac: [0x02, 0, 0, 0, 0, 2],
                port: "p2".into(),
            }],
            static_groups: vec![StaticGroupEntry {
                fid: 10,
                mac: [0x01, 0, 0x5e, 1, 2, 3],
                ports: vec!["p2".into()],
            }],
            flood_unknown_unicast: vec!["p2".into()],
            flood_unknown_multicast: vec!["p2".into()],
            flood_broadcast: vec!["p2".into()],
            learning: Some(MacLearning {
                capacity: 64,
                age_ns: 1_000_000_000,
                prevent_moves: true,
            }),
        }),
        tcam: vec![
            TcamRule {
                name: "setq".into(),
                ingress_ports: vec!["p1".into()],
                match_envelope: false,
                normalize_untagged: true,
                counter: Some(1),
                ingress_vlan: Some(100),
                offset: 16,
                value: vec![0x08, 0x00],
                mask: vec![0xff, 0xff],
                action: TcamAction::SetQueue(4),
                ..sysml_net::net::TcamRule::default()
            },
            TcamRule {
                name: "fv".into(),
                ingress_ports: vec![],
                match_envelope: false,
                normalize_untagged: false,
                counter: None,
                ingress_vlan: None,
                offset: 0,
                value: vec![0x01],
                mask: vec![0x01],
                action: TcamAction::ForwardVector {
                    mode: PortVectorMode::Add,
                    allow_ingress: true,
                    outputs: vec![TcamEgress {
                        port: "p2".into(),
                        queue: Some(5),
                        tag: VlanEdit::PushService { vid: Some(300) },
                    }],
                    queue: Some(3),
                    mirror: Some(TcamEgress {
                        port: "p2".into(),
                        queue: None,
                        tag: VlanEdit::Remove,
                    }),
                },
                ..sysml_net::net::TcamRule::default()
            },
        ],
        ..Bridge::with_ports(2)
    };
    sw.clock.servo = ClockServo {
        kp: 0.5,
        ki: 0.05,
        ..ClockServo::default()
    };
    sw.ports[0].frame_size_limits = Some(FrameSizeLimits {
        rx_untagged: 1518,
        rx_tagged: 1522,
        tx: 1522,
    });
    sw.ports[0].gptp_vlan = Some(100);
    sw.ports[0].allow.push(Allow {
        check: "mac_clash".into(),
        reason: "intentional".into(),
    });
    sw.allow.push(Allow {
        check: "l2_loop".into(),
        reason: "intentional".into(),
    });
    net.add_node("sw", sw);

    let mut a = EndStation {
        eth: EthPort {
            ip: Some(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3))),
            prefix_len: Some(24),
            vlans: vec![100],
            ..EthPort::named("eth")
        },
        ..EndStation::default()
    };
    a.clock.drift_ppm = Some(0.0);
    let b = EndStation {
        eth: EthPort {
            ip: Some(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))),
            prefix_len: Some(64),
            vlans: vec![100],
            ..EthPort::named("eth")
        },
        ..EndStation::default()
    };
    net.add_node("a", a);
    net.add_node("b", b);
    net.connect("l1", ("a", "eth"), ("sw", "p1"));
    net.connect("l2", ("b", "eth"), ("sw", "p2"));
    let st = net.stream("s1", "a", "b");
    st.bytes_per_frame = Some(Bytes(256.0));
    st.packetization = Some(Packetization {
        pcp: 5,
        ..Packetization::default()
    });
    st.release = Some(Release {
        period_s: Some(ms(10.0)),
        ..Release::default()
    });

    let spec = net.to_spec().unwrap();
    let imported = Network::from_spec(&spec).unwrap();
    let cloned = imported.clone();
    assert_eq!(cloned.to_spec().unwrap(), spec);
    let src = rust_source(&imported, "rich_cg", "coverage_hardening").unwrap();
    assert!(src.contains("Ipv4Addr::new(10, 1, 2, 3)"));
    assert!(src.contains("Ipv6Addr::new("));
    assert!(src.contains("FrameSizeLimits"));
    assert!(src.contains("ClockServo"));
    assert!(src.contains("MirrorEnvelope"));
    assert!(src.contains("IngressMeter"));
    assert!(src.contains("PushService"));

    // 2. Negative Network::from_spec validation cases.
    let mut bad = spec.clone();
    bad.code_defaults.push("foo".into());
    assert!(Network::from_spec(&bad).is_err());

    let mut bad = spec.clone();
    bad.nodes.swap(0, 1); // out of alphabetical order
    assert!(Network::from_spec(&bad).is_err());

    let mut bad = spec.clone();
    let sw_i = bad.node_index("sw").unwrap();
    bad.nodes[sw_i].ports.swap(0, 1); // ports out of order
    assert!(Network::from_spec(&bad).is_err());

    let mut bad = spec.clone();
    bad.nodes[sw_i].gptp_relay = true;
    assert!(Network::from_spec(&bad).is_err());

    let mut bad = spec.clone();
    bad.nodes[sw_i].kind = NodeKind::EndStation; // bridge part on non-bridge
    assert!(Network::from_spec(&bad).is_err());

    let mut bad = spec.clone();
    let a_i = bad.node_index("a").unwrap();
    bad.nodes[a_i].avg_data_rate_bps = Some(mbps(1.0)); // sensor-only field on EndStation
    assert!(Network::from_spec(&bad).is_err());

    let mut bad = spec.clone();
    bad.nodes[a_i].ports.clear(); // end station with 0 ports
    assert!(Network::from_spec(&bad).is_err());

    let mut bad = spec.clone();
    bad.nodes[a_i].ports[0].vlans = vec![0]; // invalid VLAN 0
    assert!(Network::from_spec(&bad).is_err());

    let mut bad = spec.clone();
    bad.nodes[a_i].egress_shaper = Some(sysml_net::spec::ShaperSpec {
        rate_bps: BitsPerSecond(0.0),
        burst_b: Bytes(100.0),
    }); // non-positive NIC shaper
    assert!(Network::from_spec(&bad).is_err());

    let mut bad: NetSpec = spec;
    bad.nodes[sw_i].ports[0].cell_size_b = Some(128); // non-uniform cell_size_b
    assert!(Network::from_spec(&bad).is_err());
}

#[test]
fn payload_slice_and_pool_grow() {
    use sysml_net::net::packet::{BufferPool, PayloadBuf, PayloadSlice};

    // BufferPool::acquire grows a recycled smaller buffer; PayloadBuf::is_empty & PartialEq.
    let pool = BufferPool::new(4);
    let small = pool.acquire(32);
    let empty_buf = pool.wrap(small);
    assert!(empty_buf.is_empty());
    assert_eq!(*empty_buf, *PayloadBuf::new(Vec::new()));
    drop(empty_buf);
    let grown = pool.acquire(2048);
    assert!(grown.capacity() >= 2048);

    // PayloadSlice::range, PartialEq, and invalid range errors.
    let backing = PayloadBuf::new((0u8..200).collect());
    assert!(PayloadSlice::new(Arc::clone(&backing), 10..250).is_err());
    let s1 = PayloadSlice::new(Arc::clone(&backing), 20..120).unwrap();
    let s2 = PayloadSlice::new(Arc::clone(&backing), 20..120).unwrap();
    assert_eq!(s1, s2);
    assert_eq!(s1.range(), 20..120);

    // The same bytes in another buffer are equal, and not the same place.
    let copy = PayloadBuf::new((0u8..200).collect());
    let same = PayloadSlice::new(Arc::clone(&copy), 20..120).unwrap();
    assert!(s1 == same && !s1.ptr_eq(&same) && s1.ptr_eq(&s2));
    assert!(s1 != PayloadSlice::new(Arc::clone(&copy), 21..121).unwrap());
    assert!(*copy == *backing && *copy != *PayloadBuf::new(vec![0; 200]));
    assert!(!copy.is_empty() && !s1.is_empty());
    assert!(PayloadSlice::new(copy, 7..7).unwrap().is_empty());

    // A pool keeps as many buffers as it was told to.
    let pool = BufferPool::new(1);
    let two = [pool.wrap(vec![1]), pool.wrap(vec![2])];
    drop(two);
    let stats = pool.stats();
    assert_eq!((stats.retained, stats.recycled), (1, 1));
}

#[test]
fn timing_tree_validation_errors() {
    use sysml_net::net::GptpSyncLink;

    let base = || {
        let mut net = Network::new("tt_err");
        let mut gm = EcuPart::default();
        gm.ecu.station.grandmaster_capable = true;
        net.add_node("gm", gm);
        net.add_node("sw", Bridge::with_ports(2));
        net.add_node("s", EcuPart::default());
        net.connect("l1", ("gm", "eth"), ("sw", "p1"));
        net.connect("l2", ("sw", "p2"), ("s", "eth"));
        net.to_spec().unwrap()
    };

    // 1. Explicit timing tree requires static two-step gPTP (bmca_enabled=true rejected).
    let mut spec = base();
    spec.gptp.profile.bmca_enabled = true;
    spec.gptp.sync_links.push(GptpSyncLink {
        link: "l1".into(),
        master: "gm".into(),
        master_log_pdelay: None,
        slave_log_pdelay: None,
    });
    assert!(NetSim::new(spec).is_err());

    // 2. Explicit timing tree requires a grandmaster.
    let mut spec = base();
    spec.gptp.grandmaster = None;
    spec.gptp.sync_links.push(GptpSyncLink {
        link: "l1".into(),
        master: "gm".into(),
        master_log_pdelay: None,
        slave_log_pdelay: None,
    });
    assert!(NetSim::new(spec).is_err());

    // 3. Master is not an endpoint of the named link.
    let mut spec = base();
    spec.gptp.sync_links.push(GptpSyncLink {
        link: "l1".into(),
        master: "s".into(),
        master_log_pdelay: None,
        slave_log_pdelay: None,
    });
    assert!(NetSim::new(spec).is_err());

    // 4. Invalid Pdelay log interval (> 30).
    let mut spec = base();
    spec.gptp.sync_links.push(GptpSyncLink {
        link: "l1".into(),
        master: "gm".into(),
        master_log_pdelay: Some(31),
        slave_log_pdelay: None,
    });
    assert!(NetSim::new(spec).is_err());
}

#[test]
fn columnar_run_format_and_parquet_gate() {
    use std::str::FromStr;
    use sysml_net::columnar::RunFormat;

    assert_eq!(RunFormat::from_str("arrows").unwrap(), RunFormat::Arrows);
    assert_eq!(RunFormat::from_str("arrow").unwrap(), RunFormat::Arrows);
    assert_eq!(RunFormat::from_str("ipc").unwrap(), RunFormat::Arrows);
    assert_eq!(RunFormat::from_str("parquet").unwrap(), RunFormat::Parquet);
    assert!(RunFormat::from_str("csv").is_err());
    assert_eq!(RunFormat::Parquet.ext(), "parquet");
    assert_eq!(RunFormat::Arrows.ext(), "arrows");
    let _best = RunFormat::best();

    #[cfg(not(feature = "parquet"))]
    {
        let mut net = Network::new("pq_err");
        net.add_node("a", EcuPart::default());
        net.add_node("b", EcuPart::default());
        net.connect("l", ("a", "eth"), ("b", "eth"));
        net.sim.duration_s = ms(10.0);
        let dir = std::env::temp_dir().join(format!("sysml_net_pq_{}", std::process::id()));
        let res =
            sysml_net::sim::simulate_to(net.to_spec().unwrap(), Some((&dir, RunFormat::Parquet)));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(res.is_err());
    }
}

#[test]
fn watch_diff_and_allowed_status() {
    use sysml_net::net::{Requirement, RequirementKind};
    use sysml_net::watch;

    // Model with an intentional MAC clash allowed via Allow -> exercises "allowed" finding_line.
    let mut net = Network::new("watch_cov");
    let mut a = EcuPart::default();
    a.ecu.station.grandmaster_capable = true;
    a.ecu.station.eth.mac = Some([0x02, 0, 0, 0, 0, 0xaa]);
    a.ecu.station.eth.allow.push(Allow {
        check: "mac_clash".into(),
        reason: "intentional".into(),
    });
    let mut b = EcuPart::default();
    b.ecu.station.eth.mac = Some([0x02, 0, 0, 0, 0, 0xaa]);
    b.ecu.station.eth.allow.push(Allow {
        check: "mac_clash".into(),
        reason: "intentional".into(),
    });
    net.add_node("a", a);
    net.add_node("b", b);
    net.connect("l", ("a", "eth"), ("b", "eth"));
    let st = net.stream("s", "a", "b");
    st.bytes_per_frame = Some(Bytes(256.0));
    st.deadline_s = Some(ms(10.0));
    st.release = Some(Release {
        period_s: Some(ms(10.0)),
        ..Release::default()
    });
    net.requirements.push(Requirement {
        id: "R1".into(),
        by: "s".into(),
        kind: RequirementKind::StreamDeadline {
            max_loss_ratio: 0.0,
        },
        evidence: None,
    });

    let r_ok = watch::report(&net, 0.05);
    assert!(
        r_ok.findings.iter().any(|f| f.starts_with("allowed [")),
        "expected allowed finding, got {:?}",
        r_ok.findings
    );

    // Build an error report (broken link target -> NetSim/to_spec error) and diff error -> ok.
    let mut broken = net.clone();
    broken.sim.duration_s = Seconds(-1.0);
    let mut r_err = watch::report(&broken, 0.05);
    if r_err.error.is_none() {
        r_err.error = Some("synthetic error".into());
        r_err.run = None;
    }
    let d_fix = watch::diff(&r_err, &r_ok, 20);
    assert!(d_fix.iter().any(|l| l.contains("error")));
    assert!(d_fix.iter().any(|l| l.contains("+ short run")));

    // Requirement pass -> fail diff transition.
    let mut r_fail = r_ok.clone();
    if let Some(run) = r_fail.run.as_mut() {
        run.status = sysml_ir::Verdict::Fail;
        if let Some(v) = run.requirements.first_mut() {
            v.status = sysml_ir::Verdict::Fail;
        }
    }
    let d_reg = watch::diff(&r_ok, &r_fail, 20);
    assert!(d_reg.iter().any(|l| l.contains("run: pass -> fail")));
    assert!(d_reg.iter().any(|l| l.contains("~ requirement")));
}

#[test]
fn a_watch_run_takes_the_time_that_was_asked_for() {
    let mut net = Network::new("n");
    net.sim.duration_s = Seconds(0.2);
    use sysml_net::watch;
    let seconds = |asked| watch::report(&net, asked).run.unwrap().duration_s;
    assert_eq!(seconds(0.05), 0.05);
    assert_eq!(
        seconds(watch::DEFAULT_SHORT_S),
        0.2,
        "ends with the model's own time"
    );
    assert_eq!(seconds(1.5), 1.5, "a longer run was asked for");
}

#[test]
fn the_head_of_a_watch_report_counts_every_warning() {
    use sysml_net::watch;
    let report = watch::WatchReport {
        system: "lab".into(),
        warnings: vec!["from the model".into()],
        findings: vec![
            "warning [a] x".into(),
            "info [b] y".into(),
            "allowed [c] z".into(),
        ],
        ..Default::default()
    };
    let lines = watch::summary(&report);
    assert_eq!(
        lines[0],
        "lab: 0 error(s), 2 warning(s), 1 note(s), 0 draft(s)"
    );
    assert_eq!(
        lines[1..],
        ["warning [a] x", "info [b] y", "warning: from the model"]
    );
}
