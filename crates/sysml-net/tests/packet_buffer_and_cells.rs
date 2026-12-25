//! Zero-copy shared packet buffers, 256 B cell quantization, descriptor ring caps, single-copy
//! multicast switch SRAM with TxDone release, memory-leak guards, and gPTP TCAM visibility.

use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::codegen::rust_source;
use sysml_net::net::packet::{BufferPool, BufferPoolStats, Packet, DEFAULT_WINDOW};
use sysml_net::net::reference::{baseline8, EcuPart};
use sysml_net::net::{
    gbps, kib, mbps, ms, BitsPerSecond, Bridge, Bytes, Egress, L2Forwarding, Network,
    PortVectorMode, Release, Seconds, TcamAction, TcamEgress, TcamRule, VlanDomain, VlanEdit,
    VlanTagMode,
};
use sysml_net::sim::{ExternalDelivery, LiveSim, NetSim};
use sysml_net::spec::{NetSpec, TraceLevel};
use sysml_net::wire;

fn ipv4_udp_frame(
    dst: [u8; 6],
    src: [u8; 6],
    vlan: Option<(u8, u16)>,
    total_len: usize,
) -> Vec<u8> {
    let eth_len = if vlan.is_some() { 18 } else { 14 };
    assert!(total_len >= eth_len + 28);
    let ip_len = total_len - eth_len;
    let udp_len = ip_len - 20;
    let mut buf = vec![0u8; total_len];
    buf[0..6].copy_from_slice(&dst);
    buf[6..12].copy_from_slice(&src);
    if let Some((pcp, vid)) = vlan {
        buf[12..14].copy_from_slice(&[0x81, 0x00]);
        buf[14..16].copy_from_slice(&((u16::from(pcp) << 13) | vid).to_be_bytes());
        buf[16..18].copy_from_slice(&[0x08, 0x00]);
    } else {
        buf[12..14].copy_from_slice(&[0x08, 0x00]);
    }
    let ip = &mut buf[eth_len..eth_len + 20];
    ip[0] = 0x45;
    ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
    ip[8] = 64;
    ip[9] = 17;
    ip[12..16].copy_from_slice(&[10, 0, 0, 1]);
    ip[16..20].copy_from_slice(&[239, 1, 2, 3]);
    let csum = wire::checksum(ip, 0);
    ip[10..12].copy_from_slice(&csum.to_be_bytes());
    let udp = &mut buf[eth_len + 20..eth_len + 28];
    udp[0..2].copy_from_slice(&1234u16.to_be_bytes());
    udp[2..4].copy_from_slice(&5000u16.to_be_bytes());
    udp[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    for (i, b) in buf[eth_len + 28..].iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(37).wrapping_add(11);
    }
    buf
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(r.clone());
        Ok(())
    }
}

#[test]
fn zero_copy_shared_payload_and_headroom_edits() {
    let pool = BufferPool::new(4);
    let expected = ipv4_udp_frame(
        [0x01, 0x00, 0x5e, 0x01, 0x02, 0x03],
        [0x02, 0x00, 0x00, 0x00, 0x00, 0x01],
        None,
        1540,
    );
    let mut backing = pool.acquire(1540);
    backing.extend_from_slice(&expected);
    let shared = pool.wrap(backing);
    assert_eq!(
        pool.stats(),
        BufferPoolStats {
            allocated: 1,
            recycled: 0,
            retained: 0,
        }
    );

    assert!(Packet::from_shared(
        Arc::clone(&shared),
        std::ops::Range { start: 10, end: 5 },
        DEFAULT_WINDOW
    )
    .is_err());
    assert!(Packet::from_shared(Arc::clone(&shared), 0..1541, DEFAULT_WINDOW).is_err());

    let pkt = Packet::from_shared(Arc::clone(&shared), 0..1540, DEFAULT_WINDOW).unwrap();
    assert_eq!(pkt.wire_len(), 1540);
    assert!(Arc::ptr_eq(pkt.payload_buf().unwrap(), &shared));
    assert_eq!(pkt.bytes(), expected);

    // Block ranges (256 B) and read_range reconstruct the full frame without full allocation.
    let ranges = pkt.block_ranges(256);
    assert_eq!(ranges.len(), 7);
    assert_eq!(ranges.first(), Some(&(0..256)));
    assert_eq!(ranges.last(), Some(&(1536..1540)));
    let mut rebuilt = Vec::with_capacity(1540);
    for r in ranges {
        let mut chunk = vec![0u8; r.len()];
        assert!(pkt.read_range(r, &mut chunk));
        rebuilt.extend_from_slice(&chunk);
    }
    assert_eq!(rebuilt, expected);
    let mut bad = [0u8; 4];
    assert!(!pkt.read_range(1538..1542, &mut bad));
    assert!(!pkt.read_range(0..8, &mut bad));

    // Five clones with independent header edits share the exact same PayloadBuf.
    let mut p_insert = pkt.clone();
    assert!(p_insert.insert_vlan(100, 5));
    assert_eq!(p_insert.vlan(), Some((5, 100)));
    assert_eq!(p_insert.wire_len(), 1544);
    assert!(Arc::ptr_eq(p_insert.payload_buf().unwrap(), &shared));

    let mut p_pcp = p_insert.clone();
    assert!(p_pcp.set_pcp(3));
    assert_eq!(p_pcp.vlan(), Some((3, 100)));
    assert!(Arc::ptr_eq(p_pcp.payload_buf().unwrap(), &shared));

    let mut p_vid = p_insert.clone();
    assert!(p_vid.set_vlan_id(200));
    assert_eq!(p_vid.vlan(), Some((5, 200)));
    assert!(Arc::ptr_eq(p_vid.payload_buf().unwrap(), &shared));

    let mut p_remove = p_insert.clone();
    assert!(p_remove.remove_vlan());
    assert_eq!(p_remove.vlan(), None);
    assert_eq!(p_remove.wire_len(), 1540);
    assert_eq!(p_remove.bytes(), expected);
    assert!(Arc::ptr_eq(p_remove.payload_buf().unwrap(), &shared));

    let p_qinq = pkt.clone();
    // 802.1ad service tag push via TCAM/L2 path uses `with_service_tag` (pub(crate));
    // verify TTL decrement keeps the shared buffer and fixes the IPv4 header checksum.
    let mut p_ttl = p_qinq;
    assert_eq!(p_ttl.decrement_ttl(), Some(63));
    assert_eq!(p_ttl.ip_ttl(), Some(63));
    let ttl_bytes = p_ttl.bytes();
    assert_eq!(wire::checksum(&ttl_bytes[14..34], 0), 0);
    assert!(Arc::ptr_eq(p_ttl.payload_buf().unwrap(), &shared));

    // Verify 60 B minimum is preserved when stripping a VLAN tag from a 64 B frame.
    let short_tagged = ipv4_udp_frame(
        [0x02, 0, 0, 0, 0, 2],
        [0x02, 0, 0, 0, 0, 1],
        Some((4, 100)),
        64,
    );
    let mut p_short = Packet::from_external(short_tagged, DEFAULT_WINDOW);
    assert!(p_short.remove_vlan());
    assert_eq!(p_short.wire_len(), 60);
    assert_eq!(p_short.bytes().len(), 60);
    assert!(p_short.bytes()[12..14] == [0x08, 0x00]);

    drop((p_insert, p_pcp, p_vid, p_remove, p_ttl, pkt, shared));
    assert_eq!(
        pool.stats(),
        BufferPoolStats {
            allocated: 1,
            recycled: 1,
            retained: 1,
        }
    );
}

#[test]
fn external_full_size_multicast_injection_and_pool_recycle() {
    let mut net = Network::new("ext_mcast");
    let l2 = L2Forwarding {
        vlans: [
            (
                100,
                VlanDomain {
                    fid: 10,
                    ports: ["p1", "p2", "p3", "p4"]
                        .into_iter()
                        .map(String::from)
                        .collect(),
                },
            ),
            (
                200,
                VlanDomain {
                    fid: 10,
                    ports: ["p1", "p4"].into_iter().map(String::from).collect(),
                },
            ),
        ]
        .into(),
        egress_tags: [(
            100,
            [
                ("p2".into(), VlanTagMode::Tagged),
                ("p3".into(), VlanTagMode::Untagged),
            ]
            .into(),
        )]
        .into(),
        ..L2Forwarding::default()
    };
    let sw = Bridge {
        l2: Some(l2),
        tcam: vec![TcamRule {
            name: "mcast_fanout".into(),
            ingress_ports: vec!["p1".into()],
            match_envelope: false,
            normalize_untagged: false,
            counter: None,
            ingress_vlan: None,
            offset: 0,
            value: vec![0x01, 0x00, 0x5e],
            mask: vec![0xff, 0xff, 0xff],
            action: TcamAction::ForwardVector {
                mode: PortVectorMode::Replace,
                allow_ingress: false,
                outputs: vec![
                    TcamEgress {
                        port: "p2".into(),
                        queue: None,
                        tag: VlanEdit::Tag,
                    },
                    TcamEgress {
                        port: "p3".into(),
                        queue: None,
                        tag: VlanEdit::Remove,
                    },
                    TcamEgress {
                        port: "p4".into(),
                        queue: None,
                        tag: VlanEdit::Replace(200),
                    },
                ],
                queue: None,
                mirror: None,
            },
        }],
        ..Bridge::with_ports(4)
    };
    net.add_node("sw", sw);
    for (name, port, vlans) in [
        ("tx", "p1", vec![100]),
        ("rx_tagged", "p2", vec![100]),
        ("rx_untagged", "p3", vec![]),
        ("rx_vid200", "p4", vec![200]),
    ] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.vlans = vlans;
        net.add_node(name, ecu);
        net.connect(name, (name, "eth"), ("sw", port));
    }
    net.sim.duration_s = ms(20.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;

    let pool = BufferPool::new(128);
    let mut injected_bufs = Vec::new();
    let expected_payload = ipv4_udp_frame(
        [0x01, 0x00, 0x5e, 0x01, 0x02, 0x03],
        [0x02, 0x00, 0x00, 0x00, 0x00, 0x01],
        Some((5, 100)),
        1540,
    );
    let mut live = LiveSim::new(net).unwrap();
    let cap = Capture::default();
    live.capture_ports(
        &[
            "ext_mcast.sw.p2".into(),
            "ext_mcast.sw.p3".into(),
            "ext_mcast.sw.p4".into(),
        ],
        Box::new(cap.clone()),
    );
    for i in 0..50u64 {
        let mut buf = pool.acquire(1540);
        buf.extend_from_slice(&expected_payload);
        let shared = pool.wrap(buf);
        let pkt =
            Arc::new(Packet::from_shared(Arc::clone(&shared), 0..1540, DEFAULT_WINDOW).unwrap());
        let id = live
            .inject_external(i * 100_000, "tx", "eth", pkt, 5)
            .unwrap();
        assert_eq!(id, i + 1);
        injected_bufs.push(shared);
    }

    let expected_ptrs = injected_bufs.clone();
    let delivered = Arc::new(Mutex::new(Vec::<ExternalDelivery>::new()));
    let delivered_cb = Arc::clone(&delivered);
    live.set_external_rx_handler(Box::new(move |d| {
        let orig = &expected_ptrs[(d.id - 1) as usize];
        assert!(
            Arc::ptr_eq(d.packet.payload_buf().unwrap(), orig),
            "delivery {} for {} copied the shared payload buffer",
            d.id,
            d.node
        );
        delivered_cb.lock().unwrap().push(d);
    }));

    let summary = live.finish().unwrap();
    live.finish_capture().unwrap();
    assert_eq!(summary.external_delivered, 150);
    assert_eq!(summary.external_dropped, 0);

    let recs = cap.0.lock().unwrap();
    let egress: Vec<_> = recs
        .iter()
        .filter(|r| r.direction == Direction::Egress)
        .collect();
    let p2: Vec<_> = egress.iter().filter(|r| r.port.ends_with(".p2")).collect();
    let p3: Vec<_> = egress.iter().filter(|r| r.port.ends_with(".p3")).collect();
    let p4: Vec<_> = egress.iter().filter(|r| r.port.ends_with(".p4")).collect();
    assert_eq!(p2.len(), 50);
    assert_eq!(p3.len(), 50);
    assert_eq!(p4.len(), 50);
    assert_eq!(p2[0].packet.bytes().len(), 1540);
    assert_eq!(&p2[0].packet.bytes()[12..16], &[0x81, 0x00, 0xa0, 100]);
    assert_eq!(&p2[0].packet.bytes()[18..], &expected_payload[18..]);
    assert_eq!(p3[0].packet.bytes().len(), 1536);
    assert_eq!(&p3[0].packet.bytes()[12..14], &[0x08, 0x00]);
    assert_eq!(&p3[0].packet.bytes()[14..], &expected_payload[18..]);
    assert_eq!(p4[0].packet.bytes().len(), 1540);
    assert_eq!(&p4[0].packet.bytes()[12..16], &[0x81, 0x00, 0xa0, 200]);
    assert_eq!(&p4[0].packet.bytes()[18..], &expected_payload[18..]);

    drop(recs);
    drop(cap);
    drop(delivered);
    drop(live);
    drop(injected_bufs);
    let stats = pool.stats();
    assert_eq!(stats.allocated, 50);
    assert_eq!(stats.recycled, stats.allocated);
}

fn cell_test_network(
    cell_size_b: Option<u32>,
    max_frames: Option<u32>,
    queue_capacity_b: Option<f64>,
    payload_bytes: usize,
    frames_per_burst: u32,
) -> NetSpec {
    let mut net = Network::new("cells");
    net.add_node(
        "sw",
        Bridge {
            egress: Egress {
                queue_capacity_b: queue_capacity_b.map(Bytes),
                cell_size_b,
                max_frames,
                ..Egress::default()
            },
            ..Bridge::with_ports(4)
        },
    );
    for (name, port, speed) in [
        ("t1", "p1", 1e9),
        ("t2", "p2", 1e9),
        ("t3", "p3", 1e9),
        ("rx", "p4", 10e6),
    ] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.link_speed_bps = BitsPerSecond(speed);
        ecu.ecu.station.clock.start_offset_s = Some(Seconds(0.0));
        ecu.ecu.station.clock.drift_ppm = Some(0.0);
        net.add_node(name, ecu);
        net.connect(name, (name, "eth"), ("sw", port));
    }
    for (name, from) in [("s1", "t1"), ("s2", "t2"), ("s3", "t3")] {
        let st = net.stream(name, from, "rx");
        st.bytes_per_frame = Some(Bytes((frames_per_burst as usize * payload_bytes) as f64));
        st.packetization = Some(sysml_net::net::Packetization {
            udp_payload_b: Bytes(payload_bytes as f64),
            ..sysml_net::net::Packetization::default()
        });
        st.release = Some(Release {
            period_s: Some(ms(50.0)),
            phase_s: Seconds(0.0),
            pattern: sysml_net::spec::TxPattern::SingleBurst,
            ..Release::default()
        });
    }
    net.sim.duration_s = ms(40.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net.to_spec().unwrap()
}

#[test]
fn cell_size_256_and_descriptor_ring_cap() {
    // Small frames: 46 B UDP payload -> 92 B wire + 4 B FCS = 96 B frame (or ~64 B min).
    // With 3 talkers sending 2 frames simultaneously onto a 10 Mb/s egress:
    //   - Byte-exact: queue holds 5 * 96 = 480 B <= 512 B (0 drops).
    //   - 256 B cells: each frame costs 256 B, so 512 B holds only 2 queued frames (drops occur).
    let exact = cell_test_network(None, None, Some(512.0), 46, 2);
    let cells = cell_test_network(Some(256), None, Some(512.0), 46, 2);
    let (sum_exact, _) = sysml_net::sim::simulate(exact).unwrap();
    let (sum_cells, _) = sysml_net::sim::simulate(cells).unwrap();
    let lost_exact: u64 = sum_exact.streams.iter().map(|s| s.frames_lost).sum();
    let lost_cells: u64 = sum_cells.streams.iter().map(|s| s.frames_lost).sum();
    assert_eq!(
        lost_exact, 0,
        "byte-exact 512 B queue should fit small burst"
    );
    assert!(lost_cells > 0, "256 B cells must overflow 512 B queue");

    // Large 1,540 B frames (1,544 B with FCS):
    //   - Byte-exact: 3,088 B fits 2 queued frames in 3,200 B.
    //   - 256 B cells: 1,544 B charges 1,792 B, so 3,200 B fits only 1 queued frame.
    let mut net = Network::new("large_cells");
    net.add_node(
        "sw",
        Bridge {
            egress: Egress {
                queue_capacity_b: Some(Bytes(3_200.0)),
                cell_size_b: None,
                ..Egress::default()
            },
            ..Bridge::with_ports(2)
        },
    );
    let mut tx = EcuPart::default();
    tx.ecu.station.eth.link_speed_bps = gbps(1.0);
    let mut rx = EcuPart::default();
    rx.ecu.station.eth.link_speed_bps = mbps(10.0);
    net.add_node("tx", tx);
    net.add_node("rx", rx);
    net.connect("l1", ("tx", "eth"), ("sw", "p1"));
    net.connect("l2", ("sw", "p2"), ("rx", "eth"));
    net.sim.duration_s = ms(20.0);
    net.sim.warmup_s = Seconds(0.0);

    let run_large = |cell_size_b: Option<u32>| {
        let mut n = net.clone();
        if let sysml_net::net::DeviceMut::Bridge(b) = n.node_mut("sw").unwrap().device_mut() {
            b.egress.cell_size_b = cell_size_b;
        }
        let mut sim = NetSim::new(n.to_spec().unwrap()).unwrap();
        let raw = ipv4_udp_frame([0x02, 0, 0, 0, 0, 2], [0x02, 0, 0, 0, 0, 1], None, 1540);
        // Back-to-back at 1 Gb/s while egress is 10 Mb/s: frame 0 starts TX, frames 1 & 2 queue.
        for i in 0..3u64 {
            let pkt = Arc::new(Packet::from_external(raw.clone(), DEFAULT_WINDOW));
            sim.inject_external(i * 15_000, "sw", "p2", pkt, 5).unwrap();
        }
        sim.run()
    };
    let s_exact = run_large(None);
    let s_cells = run_large(Some(256));
    assert_eq!(s_exact.external_dropped, 0, "exact 3200 B fits 2 * 1544 B");
    assert_eq!(
        s_cells.external_dropped, 1,
        "256 B cells fit only 1 * 1792 B in 3200 B"
    );

    // max_frames = Some(2) caps queue depth at 2 frames even with huge byte capacity.
    let capped = cell_test_network(None, Some(2), Some(1_000_000.0), 46, 2);
    let (sum_cap, _) = sysml_net::sim::simulate(capped).unwrap();
    assert!(
        sum_cap.streams.iter().any(|s| s.frames_lost > 0),
        "max_frames=2 must drop burst exceeding 2 queued frames"
    );

    // cell_size_b = Some(0) is rejected.
    let invalid = cell_test_network(Some(0), None, Some(4096.0), 46, 1);
    let err = NetSim::new(invalid)
        .err()
        .expect("cell_size_b=0 must error");
    assert!(err.contains("cell size"), "unexpected error: {err}");

    // Round-trip: from_spec / to_spec / JSON serde / codegen preserve cell_size_b and max_frames.
    let spec = cell_test_network(Some(256), Some(4), Some(8192.0), 128, 1);
    let json = serde_json::to_string(&spec).unwrap();
    let decoded: NetSpec = serde_json::from_str(&json).unwrap();
    let sw_i = decoded.node_index("sw").unwrap();
    assert_eq!(decoded.nodes[sw_i].ports[0].cell_size_b, Some(256));
    assert_eq!(decoded.nodes[sw_i].ports[0].max_frames, Some(4));
    let model = Network::from_spec(&decoded).unwrap();
    let back = model.to_spec().unwrap();
    let back_sw_i = back.node_index("sw").unwrap();
    assert_eq!(back.nodes[back_sw_i].ports[0].cell_size_b, Some(256));
    assert_eq!(back.nodes[back_sw_i].ports[0].max_frames, Some(4));
    let src = rust_source(&model, "test", "packet_buffer_and_cells").unwrap();
    assert!(src.contains("cell_size_b: Some(256)"), "{src}");
    assert!(src.contains("max_frames: Some(4)"), "{src}");
}

#[test]
fn single_copy_multicast_shared_buffer_and_tx_done_release() {
    let run_case = |cell_size_b: Option<u32>, inject_second_before_tx_done: bool| {
        let mut net = Network::new("sram");
        let l2 = L2Forwarding {
            vlans: [(
                100,
                VlanDomain {
                    fid: 10,
                    ports: ["p1", "p2", "p3", "p4", "p5"]
                        .into_iter()
                        .map(String::from)
                        .collect(),
                },
            )]
            .into(),
            ..L2Forwarding::default()
        };
        let sw = Bridge {
            shared_buffer_b: Some(kib(2.0)),
            egress: Egress {
                cell_size_b,
                queue_capacity_b: None,
                ..Egress::default()
            },
            l2: Some(l2),
            tcam: vec![TcamRule {
                name: "fan4".into(),
                ingress_ports: vec!["p1".into()],
                match_envelope: false,
                normalize_untagged: false,
                counter: None,
                ingress_vlan: None,
                offset: 0,
                value: vec![0x01, 0x00, 0x5e],
                mask: vec![0xff, 0xff, 0xff],
                action: TcamAction::ForwardVector {
                    mode: PortVectorMode::Replace,
                    allow_ingress: false,
                    outputs: ["p2", "p3", "p4", "p5"]
                        .into_iter()
                        .map(|p| TcamEgress {
                            port: p.into(),
                            queue: None,
                            tag: VlanEdit::Tag,
                        })
                        .collect(),
                    queue: None,
                    mirror: None,
                },
            }],
            ..Bridge::with_ports(5)
        };
        net.add_node("sw", sw);
        for (name, port, speed) in [
            ("tx", "p1", 1e9),
            ("r1", "p2", 100e6),
            ("r2", "p3", 100e6),
            ("r3", "p4", 100e6),
            ("r4", "p5", 100e6),
        ] {
            let mut ecu = EcuPart::default();
            ecu.ecu.station.eth.vlans = vec![100];
            ecu.ecu.station.eth.link_speed_bps = BitsPerSecond(speed);
            net.add_node(name, ecu);
            net.connect(name, (name, "eth"), ("sw", port));
        }
        net.sim.duration_s = ms(5.0);
        net.sim.warmup_s = Seconds(0.0);
        net.sim.trace_level = TraceLevel::Full;

        let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
        let raw = ipv4_udp_frame(
            [0x01, 0x00, 0x5e, 0x01, 0x02, 0x03],
            [0x02, 0x00, 0x00, 0x00, 0x00, 0x01],
            Some((5, 100)),
            1540,
        );
        let p1 = Arc::new(Packet::from_external(raw.clone(), DEFAULT_WINDOW));
        sim.inject_external(0, "tx", "eth", p1, 5).unwrap();
        if inject_second_before_tx_done {
            // 1544 B on 100 Mb/s takes ~125 us to serialize; 20 us arrives well before TxDone.
            let p2 = Arc::new(Packet::from_external(raw, DEFAULT_WINDOW));
            sim.inject_external(20_000, "tx", "eth", p2, 5).unwrap();
        }
        let summary = sim.run();
        let hist = sim
            .obs
            .history("sram.sw.sharedBufferUsed")
            .unwrap()
            .to_vec();
        let shared_full_drops = sim
            .obs
            .events
            .iter()
            .filter(|e| e.note == "shared buffer full")
            .count();
        (summary, hist, shared_full_drops)
    };

    // Single 1,540 B wire frame (1,544 B with FCS) fanned out 1-to-4 fits in 2,048 B SRAM once.
    let (sum_exact, hist_exact, drops_exact) = run_case(None, false);
    assert_eq!(sum_exact.external_delivered, 4);
    assert_eq!(sum_exact.external_dropped, 0);
    assert_eq!(drops_exact, 0);
    let peak_exact = hist_exact.iter().map(|(_, v)| *v).fold(0.0f64, f64::max);
    assert_eq!(peak_exact, 1544.0);
    assert_eq!(hist_exact.last().unwrap().1, 0.0);
    // Must remain charged for the full ~125 us serialization until Ev::TxDone.
    let nonzero_span_ns =
        hist_exact.last().unwrap().0 - hist_exact.iter().find(|(_, v)| *v > 0.0).unwrap().0;
    assert!(
        nonzero_span_ns >= 120_000,
        "sharedBufferUsed released before TxDone (held {nonzero_span_ns} ns)"
    );

    // With 256 B cells, 1,544 B charges 7 * 256 = 1,792 B (still fits once in 2,048 B).
    let (sum_cells, hist_cells, drops_cells) = run_case(Some(256), false);
    assert_eq!(sum_cells.external_delivered, 4);
    assert_eq!(drops_cells, 0);
    let peak_cells = hist_cells.iter().map(|(_, v)| *v).fold(0.0f64, f64::max);
    assert_eq!(peak_cells, 1792.0);
    assert_eq!(hist_cells.last().unwrap().1, 0.0);

    // Concurrent 2nd frame before TxDone overflows 2,048 B SRAM and recovers to 0.0.
    let (sum_ovf, hist_ovf, drops_ovf) = run_case(None, true);
    assert_eq!(sum_ovf.external_delivered, 4);
    assert_eq!(sum_ovf.external_dropped, 4);
    assert!(drops_ovf > 0, "expected SharedBufferFull drop events");
    assert_eq!(hist_ovf.last().unwrap().1, 0.0);
}

#[test]
fn no_memory_leaks_under_loss_and_rolling_and_gptp_tcam() {
    // 1. Public API loss drain check.
    let spec = cell_test_network(None, Some(1), Some(4096.0), 1200, 3);
    let (sum, _) = sysml_net::sim::simulate(spec).unwrap();
    assert!(sum.streams.iter().any(|s| s.frames_lost > 0));
    assert!(sum.streams.iter().all(|s| s.in_flight_at_end <= 3));

    // 2. Rolling LiveSim trim check via public API.
    let mut net = baseline8();
    net.sim.duration_s = Seconds(2.0);
    let mut live = LiveSim::new(net).unwrap();
    live.run_until(1.0).unwrap();
    live.trim_preview_samples();
    let sum_live = live.finish().unwrap();
    assert!(
        sum_live
            .clocks
            .iter()
            .filter(|c| c.gptp_member && !c.is_grandmaster)
            .all(|c| c.servo_state == "locked"),
        "expected all gPTP slaves locked: {:?}",
        sum_live.clocks
    );

    // 3. TCAM rule matching EtherType 0x88f7 counts and drops gPTP frames.
    let mut net_drop = baseline8();
    net_drop.sim.duration_s = ms(500.0);
    net_drop.sim.warmup_s = Seconds(0.0);
    if let sysml_net::net::DeviceMut::Bridge(b) = net_drop.node_mut("sw1").unwrap().device_mut() {
        b.tcam.push(TcamRule {
            name: "drop_ptp".into(),
            ingress_ports: Vec::new(),
            match_envelope: false,
            normalize_untagged: false,
            counter: None,
            ingress_vlan: None,
            offset: 12,
            value: vec![0x88, 0xf7],
            mask: vec![0xff, 0xff],
            action: TcamAction::Drop,
        });
    }
    let mut sim_drop = NetSim::new(net_drop.to_spec().unwrap()).unwrap();
    sim_drop.run();
    let hits: f64 = sim_drop
        .obs
        .paths()
        .iter()
        .filter(|p| p.contains(".tcam[drop_ptp]"))
        .map(|p| sim_drop.obs.get(sim_drop.obs.id(p).unwrap()))
        .sum();
    assert!(
        hits > 0.0,
        "expected TCAM 0x88f7 rule to match gPTP packets"
    );

    // 4. Both tcam_only and L2Forwarding (with no PVIDs) bridges still lock IEEE 802.1AS gPTP
    //    when no TCAM rule matches 0x88f7 (L2Runtime forbids setting both on one bridge).
    for (case, sw) in [
        (
            "tcam_only",
            Bridge {
                tcam_only: true,
                ..Bridge::with_ports(2)
            },
        ),
        (
            "l2_no_pvids",
            Bridge {
                l2: Some(L2Forwarding {
                    vlans: [(
                        100,
                        VlanDomain {
                            fid: 1,
                            ports: ["p1", "p2"].into_iter().map(String::from).collect(),
                        },
                    )]
                    .into(),
                    ..L2Forwarding::default()
                }),
                ..Bridge::with_ports(2)
            },
        ),
    ] {
        let mut net_pass = Network::new("ptp_bypass");
        let mut gm = EcuPart::default();
        gm.ecu.station.grandmaster_capable = true;
        gm.ecu.station.clock.drift_ppm = Some(0.0);
        let mut slave = EcuPart::default();
        slave.ecu.station.clock.drift_ppm = Some(5.0);
        net_pass.add_node("gm", gm);
        net_pass.add_node("sw", sw);
        net_pass.add_node("slave", slave);
        net_pass.connect("l1", ("gm", "eth"), ("sw", "p1"));
        net_pass.connect("l2", ("sw", "p2"), ("slave", "eth"));
        net_pass.sim.duration_s = Seconds(2.0);
        net_pass.sim.warmup_s = ms(500.0);
        let (sum_pass, _) = sysml_net::sim::simulate(net_pass.to_spec().unwrap()).unwrap();
        let slave_clk = sum_pass.clocks.iter().find(|c| c.node == "slave").unwrap();
        assert_eq!(
            slave_clk.servo_state, "locked",
            "{case}: IEEE 802.1AS link-local gPTP must bypass admission/forwarding: {slave_clk:?}"
        );
    }
}
