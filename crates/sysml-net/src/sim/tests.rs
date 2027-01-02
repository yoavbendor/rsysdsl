use super::*;
use crate::net::{ms, ns, Bytes};

#[test]
fn fragmentation_matches_plan_golden_numbers() {
    // Class A: 1472 B over IPv4 -> one 1522 B frame (1542 B on the wire, 4.8 % overhead).
    assert_eq!(
        fragment_sizes(1472, IpVersion::Ipv4, 1500, true),
        vec![1522]
    );
    // Class D: 64000 B over IPv4 -> 44 fragments.
    assert_eq!(fragment_sizes(64000, IpVersion::Ipv4, 1500, true).len(), 44);
    // Class B: 8192 B over IPv6 -> 6 fragments with the fragment header.
    let b = fragment_sizes(8192, IpVersion::Ipv6, 1500, true);
    assert_eq!(b.len(), 6);
    assert!(b.iter().all(|x| *x <= 1522));
    // Total IP payload is preserved.
    let ip: u32 = fragment_sizes(64000, IpVersion::Ipv4, 1500, false)
        .iter()
        .map(|f| f - 18 - 20)
        .sum();
    assert_eq!(ip, 64008);
}

/// One ingress capture: both clocks carry the same capture error, so their difference is
/// exactly the difference of their quantized readings (no independent jitter).
#[test]
fn one_capture_has_one_jitter_on_both_clocks() {
    let jitter = Dist {
        kind: crate::spec::DistKind::Normal,
        mean: Seconds(0.0),
        spread: ns(4.0),
        bound: Seconds(0.0),
    };
    let mk = |off: f64, drift: f64, adj: f64| Clock {
        base_t: 0,
        base_l: off,
        drift_ppm: drift,
        adj_ppm: adj,
        res_ns: 8.0,
        jitter,
    };
    let osc = mk(123_456.0, 30.0, 0.0);
    let clock = mk(-777.0, 30.0, -29.5);
    let mut rng = Rng::for_path(7, "test");
    let mut spread = 0.0f64;
    for k in 0..1000u64 {
        let t = 1_000_000 + k * 125_013;
        let (o, c) = capture(&osc, &clock, t, &mut rng);
        let exact = clock.stamp(t, 0.0) - osc.stamp(t, 0.0);
        assert!(
            ((c - o) - exact).abs() < 1e-6,
            "t={t}: {} vs {exact}",
            c - o
        );
        spread = spread.max((o - osc.stamp(t, 0.0)).abs());
    }
    assert!(spread > 1.0, "the jitter was not applied ({spread} ns)");
}

#[test]
fn clock_true_at_inverts_read() {
    let c = Clock {
        base_t: 1000,
        base_l: 5.0e5,
        drift_ppm: 30.0,
        adj_ppm: -10.0,
        res_ns: 8.0,
        jitter: Dist::default(),
    };
    let t = c.true_at(1.0e9);
    assert!(c.read(t) >= 1.0e9 && c.read(t - 1) < 1.0e9);
}

fn make_ipv4_udp_frame(dst: [u8; 6], src: [u8; 6], vid: Option<u16>, total_len: usize) -> Vec<u8> {
    let eth_len = if vid.is_some() { 18 } else { 14 };
    assert!(total_len >= eth_len + 28);
    let ip_len = total_len - eth_len;
    let udp_len = ip_len - 20;
    let mut buf = vec![0u8; total_len];
    buf[0..6].copy_from_slice(&dst);
    buf[6..12].copy_from_slice(&src);
    if let Some(vid) = vid {
        buf[12..14].copy_from_slice(&[0x81, 0x00]);
        buf[14..16].copy_from_slice(&((5u16 << 13) | vid).to_be_bytes());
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

#[test]
fn lost_frames_drain_from_stream_tracking() {
    use crate::net::{reference::EcuPart, Bridge, Egress, Network, Release};
    let mut net = Network::new("lossy");
    net.add_node(
        "sw",
        Bridge {
            egress: Egress {
                queue_capacity_b: Some(Bytes(1600.0)),
                ..Egress::default()
            },
            ..Bridge::with_ports(3)
        },
    );
    for (name, port, speed) in [("t1", "p1", 1e9), ("t2", "p2", 1e9), ("rx", "p3", 10e6)] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.link_speed_bps = BitsPerSecond(speed);
        net.add_node(name, ecu);
        net.connect(name, (name, "eth"), ("sw", port));
    }
    for (name, from) in [("s1", "t1"), ("s2", "t2")] {
        let st = net.stream(name, from, "rx");
        st.bytes_per_frame = Some(Bytes(4.0 * 1400.0));
        st.packetization = Some(crate::net::Packetization {
            udp_payload_b: Bytes(1400.0),
            ..crate::net::Packetization::default()
        });
        st.release = Some(Release {
            period_s: Some(ms(5.0)),
            phase_s: Seconds(0.0),
            pattern: crate::spec::TxPattern::SingleBurst,
            ..Release::default()
        });
    }
    net.sim.duration_s = ms(50.0);
    net.sim.warmup_s = Seconds(0.0);
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    let summary = sim.run();
    assert!(
        summary.streams.iter().any(|s| s.frames_lost > 0),
        "expected queue overflow losses"
    );
    for s in &sim.streams {
        assert!(
            s.frames.len() <= 2,
            "{}: lost frames leaked in StreamRt::frames ({} retained)",
            s.name,
            s.frames.len()
        );
    }
    // Verify retained frames strictly reflect in-flight frames, not lost ones.
    let total_lost: u64 = summary.streams.iter().map(|s| s.frames_lost).sum();
    let total_tracked: usize = sim.streams.iter().map(|s| s.frames.len()).sum();
    assert!(
        total_lost >= 4,
        "expected several lost frames, got {total_lost}"
    );
    assert!(
        (total_tracked as u64) < total_lost,
        "tracked={total_tracked} should be far below lost={total_lost}"
    );
}

#[test]
fn the_places_of_gptp_values_are_used_again() {
    use crate::net::{reference::EcuPart, Bridge, Network};
    let mut net = Network::new("ptp_recycle");
    let mut gm = EcuPart::default();
    gm.ecu.station.grandmaster_capable = true;
    gm.ecu.station.clock.drift_ppm = Some(0.0);
    let mut sw = Bridge::with_ports(2);
    sw.clock.drift_ppm = Some(5.0);
    let mut slave = EcuPart::default();
    slave.ecu.station.clock.drift_ppm = Some(-5.0);
    net.add_node("gm", gm);
    net.add_node("sw", sw);
    net.add_node("slave", slave);
    net.connect("l1", ("gm", "eth"), ("sw", "p1"));
    net.connect("l2", ("sw", "p2"), ("slave", "eth"));
    net.sim.duration_s = Seconds(10.0);
    net.sim.warmup_s = Seconds(1.0);
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    let summary = sim.run();
    let slave_clk = summary.clocks.iter().find(|c| c.node == "slave").unwrap();
    assert_eq!(
        slave_clk.servo_state, "locked",
        "expected gPTP lock: {slave_clk:?}"
    );
    let (places, free) = sim.gptp.in_flight.places();
    assert!(places <= 64, "grew without a bound: {places}");
    assert!(
        !free.is_empty(),
        "the values of an arrived message are given back"
    );
}

#[test]
fn trim_preview_samples_caps_both_latency_vectors() {
    use crate::net::{reference::EcuPart, Network};
    let mut net = Network::new("trim");
    net.add_node("a", EcuPart::default());
    net.add_node("b", EcuPart::default());
    net.connect("l", ("a", "eth"), ("b", "eth"));
    let s = net.stream("s", "a", "b");
    s.bytes_per_frame = Some(Bytes(128.0));
    s.release = Some(crate::net::Release {
        period_s: Some(ms(10.0)),
        ..crate::net::Release::default()
    });
    let mut live = LiveSim::new(net).unwrap();
    let s = &mut live.sim_mut().streams[0];
    s.latencies_ns = (0u64..6000).collect();
    s.e2e_latencies_ns = (10_000u64..16_000).collect();
    live.trim_preview_samples();
    let s = &live.sim().streams[0];
    assert_eq!(s.latencies_ns.len(), 4096);
    assert_eq!(s.e2e_latencies_ns.len(), 4096);
    assert_eq!(s.latencies_ns.first().copied(), Some(1904));
    assert_eq!(s.e2e_latencies_ns.first().copied(), Some(11_904));
}

/// Copies to a port whose cable is off, and to one that sends: no place stays taken.
#[test]
fn a_copy_that_finds_no_link_gives_its_share_of_the_buffer_back() {
    use crate::net::{reference::EcuPart, Bridge, Network};
    use crate::spec::{L2Forwarding, VlanDomain};
    for off in [&["r1", "r2"][..], &["r1"], &["r2"]] {
        let mut net = Network::new("slots");
        let ports: Vec<String> = (1..=3).map(|i| format!("p{i}")).collect();
        let vlan = VlanDomain {
            fid: 1,
            ports: ports.clone(),
        };
        let l2 = L2Forwarding {
            vlans: [(1, vlan)].into(),
            pvids: ports.iter().map(|p| (p.clone(), 1)).collect(),
            flood_broadcast: ports,
            ..L2Forwarding::default()
        };
        let sw = Bridge {
            l2: Some(l2),
            ..Bridge::with_ports(3)
        };
        net.add_node("sw", sw);
        for (name, port) in [("tx", "p1"), ("r1", "p2"), ("r2", "p3")] {
            net.add_node(name, EcuPart::default());
            net.connect(name, (name, "eth"), ("sw", port));
        }
        for cable in off {
            net.link_mut(cable).unwrap().disconnected_at_s = Some(Seconds(1e-6));
        }
        net.sim.duration_s = ms(10.0);
        net.sim.warmup_s = Seconds(0.0);
        let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
        let raw = make_ipv4_udp_frame([0xff; 6], [2, 0, 0, 0, 0, 1], None, 1000);
        for i in 1..=20 {
            let pkt = Arc::new(Packet::from_external(raw.clone(), 128));
            sim.inject_external(i * 100_000, "tx", "eth", pkt, 0)
                .unwrap();
        }
        assert_eq!(sim.run().external_delivered, 20 * (2 - off.len() as u64));
        let sw = &sim.nodes[sim.spec.node_index("sw").unwrap()];
        assert_eq!(sw.shared_used, 0, "{off:?}");
        assert_eq!(sw.shared_slots.len(), 1, "{off:?}");
        assert_eq!(sw.free_shared_slots, [0], "{off:?}");
    }
}

#[test]
fn shared_slots_are_recycled_and_mirror_envelope_is_zero_copy() {
    use crate::net::packet::{BufferPool, DEFAULT_WINDOW};
    use crate::net::{reference::EcuPart, Bridge, Network};
    use crate::spec::{
        L2Forwarding, PortVectorMode, TcamAction, TcamEgress, TcamRule, VlanDomain, VlanEdit,
    };
    let mut net = Network::new("slots");
    let l2 = L2Forwarding {
        vlans: [(
            100,
            VlanDomain {
                fid: 10,
                ports: ["p1", "p2", "p3", "p4"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
            },
        )]
        .into(),
        ..L2Forwarding::default()
    };
    let sw = Bridge {
        l2: Some(l2),
        tcam: vec![TcamRule {
            name: "fanout".into(),
            ingress_ports: vec!["p1".into()],
            match_envelope: false,
            normalize_untagged: false,
            counter: None,
            ingress_vlan: None,
            offset: 12,
            value: vec![0x81, 0x00],
            mask: vec![0xff, 0xff],
            action: TcamAction::ForwardVector {
                mode: PortVectorMode::Replace,
                allow_ingress: false,
                outputs: ["p2", "p3", "p4"]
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
            ..TcamRule::default()
        }],
        ..Bridge::with_ports(4)
    };
    net.add_node("sw", sw);
    for (name, port) in [("tx", "p1"), ("r1", "p2"), ("r2", "p3"), ("r3", "p4")] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.vlans = vec![100];
        net.add_node(name, ecu);
        net.connect(name, (name, "eth"), ("sw", port));
    }
    net.sim.duration_s = ms(10.0);
    net.sim.warmup_s = Seconds(0.0);
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    let pool = BufferPool::new(64);
    let raw = make_ipv4_udp_frame(
        [0x01, 0, 0x5e, 1, 2, 3],
        [0x02, 0, 0, 0, 0, 1],
        Some(100),
        1540,
    );
    for i in 0..50u64 {
        let mut b = pool.acquire(raw.len());
        b.extend_from_slice(&raw);
        let shared = pool.wrap(b);
        let pkt = Arc::new(Packet::from_shared(shared, 0..raw.len(), DEFAULT_WINDOW).unwrap());
        sim.inject_external(i * 100_000, "tx", "eth", pkt, 5)
            .unwrap();
    }
    let summary = sim.run();
    assert_eq!(summary.external_delivered, 150);
    assert_eq!(summary.external_dropped, 0);
    let sw_idx = sim.spec.node_index("sw").unwrap();
    let sw_rt = &sim.nodes[sw_idx];
    assert_eq!(sw_rt.shared_used, 0);
    assert!(
        sw_rt.shared_slots.len() <= 4,
        "shared_slots grew unexpectedly: {}",
        sw_rt.shared_slots.len()
    );
    assert!(
        !sw_rt.free_shared_slots.is_empty(),
        "expected shared_slots free list to recycle slots"
    );

    // Verify wrap_mirror_envelope, unwrap_mirror_envelope, and with_service_tag keep the shared payload pointer.
    let mut b = pool.acquire(raw.len());
    b.extend_from_slice(&raw);
    let shared = pool.wrap(b);
    let mut pkt = Packet::from_shared(Arc::clone(&shared), 0..raw.len(), DEFAULT_WINDOW).unwrap();
    let prefix = [0x88, 0xb5, 0xaa, 0xbb, 0xcc, 0xdd];
    assert!(pkt.wrap_mirror_envelope(prefix));
    assert!(Arc::ptr_eq(pkt.payload_buf().unwrap(), &shared));
    assert_eq!(pkt.wire_len(), raw.len() + 4); // 4 B tag replaced by 8 B envelope
    let key = pkt.unwrap_mirror_envelope(prefix).unwrap();
    assert_eq!(key.len(), DEFAULT_WINDOW + 4);
    assert!(Arc::ptr_eq(pkt.payload_buf().unwrap(), &shared));
    assert_eq!(pkt.wire_len(), raw.len());
    assert_eq!(pkt.bytes(), raw);

    let untagged = make_ipv4_udp_frame([0x01, 0, 0x5e, 1, 2, 3], [0x02, 0, 0, 0, 0, 1], None, 1540);
    let mut ub = pool.acquire(untagged.len());
    ub.extend_from_slice(&untagged);
    let ushared = pool.wrap(ub);
    let upkt =
        Packet::from_shared(Arc::clone(&ushared), 0..untagged.len(), DEFAULT_WINDOW).unwrap();
    let qinq = upkt.with_service_tag(300).unwrap();
    assert_eq!(qinq.ethertype(), 0x88a8);
    assert_eq!(qinq.wire_len(), untagged.len() + 4);
    assert!(Arc::ptr_eq(qinq.payload_buf().unwrap(), &ushared));
}

#[test]
fn a_datagram_is_cut_only_when_the_packet_is_above_the_mtu() {
    // IP header + UDP header + payload = 1500.
    for (ip, fits) in [(IpVersion::Ipv4, 1472), (IpVersion::Ipv6, 1452)] {
        assert_eq!(fragment_sizes(fits, ip, 1500, false), vec![1518]);
        assert_eq!(fragment_sizes(fits + 1, ip, 1500, false).len(), 2);
    }
}

#[test]
fn datagrams_are_spread_over_the_active_part_of_the_period() {
    let mut t = crate::net::reference::baseline8()
        .to_spec()
        .unwrap()
        .streams[0]
        .traffic
        .clone();
    (t.period_s, t.active_fraction) = (ms(10.0), 0.5);
    (t.bytes_per_frame, t.udp_payload_b) = (Bytes(2500.0), Bytes(1000.0));
    let groups = |t: &TrafficSpec| setup::release_groups(t);

    t.pattern = TxPattern::SingleBurst;
    assert_eq!(groups(&t), [(0.0, vec![1000, 1000, 500])]);
    t.pattern = TxPattern::Paced;
    let third = 5e6 / 3.0;
    let paced = [
        (0.0, vec![1000]),
        (third, vec![1000]),
        (2.0 * third, vec![500]),
    ];
    assert_eq!(groups(&t), paced);

    // 2500 = 834 + 833 + 833: the first line has the byte that is left over.
    (t.pattern, t.lines_per_frame) = (TxPattern::PerLineBurst, 3);
    let lines = [
        (0.0, vec![834]),
        (third, vec![833]),
        (2.0 * third, vec![833]),
    ];
    assert_eq!(groups(&t), lines);
    // More lines than bytes: the others have nothing to send, and take no time to find out.
    (t.bytes_per_frame, t.lines_per_frame) = (Bytes(2.0), u32::MAX);
    let g = groups(&t);
    assert_eq!(g.len(), 2);
    assert!(g[1].0 < 0.01 && g[1].1 == [1]);
}
