//! The speed guard (DESIGN 2026-12-18 §8): events per second of Baseline8, 10 s simulated, in
//! release. Run with `cargo test --release -p sysml-net --test sim_speed -- --ignored --nocapture`.
//! It prints the rate; the README records the numbers before and after a change.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::{gbps, ms, Seconds};
use sysml_net::sim::NetSim;
use sysml_net::spec::TraceLevel;

#[test]
#[ignore]
fn baseline8_events_per_second() {
    let mut spec =
        elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default()).unwrap();
    spec.sim.trace_level = TraceLevel::Summary;
    spec.sim.duration_s = Seconds(10.0);
    let mut best = f64::MAX;
    let mut events = 0;
    for _ in 0..3 {
        let mut sim = NetSim::new(spec.clone()).unwrap();
        let t = std::time::Instant::now();
        let s = sim.run();
        best = best.min(t.elapsed().as_secs_f64());
        events = s.events;
    }
    println!(
        "baseline8 10 s: {events} events in {best:.3} s (best of 3) = {:.2} M events/s",
        events as f64 / best / 1e6
    );
}

#[test]
#[ignore]
fn external_multicast_1540b_zero_copy_events_per_second() {
    use std::sync::Arc;
    use sysml_net::net::packet::{BufferPool, Packet, DEFAULT_WINDOW};
    use sysml_net::net::reference::EcuPart;
    use sysml_net::net::{
        Bridge, L2Forwarding, Network, PortVectorMode, TcamAction, TcamEgress, TcamRule,
        VlanDomain, VlanEdit,
    };

    let mut net = Network::new("bench_mcast");
    let sw = Bridge {
        l2: Some(L2Forwarding {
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
            ..L2Forwarding::default()
        }),
        tcam: vec![TcamRule {
            name: "fan3".into(),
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
            ..sysml_net::net::TcamRule::default()
        }],
        ..Bridge::with_ports(4)
    };
    net.add_node("sw", sw);
    for (name, port, vlans) in [
        ("tx", "p1", vec![100]),
        ("r1", "p2", vec![100]),
        ("r2", "p3", vec![]),
        ("r3", "p4", vec![200]),
    ] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.vlans = vlans;
        ecu.ecu.station.eth.link_speed_bps = gbps(10.0);
        net.add_node(name, ecu);
        net.connect(name, (name, "eth"), ("sw", port));
    }
    net.sim.duration_s = ms(250.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Summary;
    let spec = net.to_spec().unwrap();

    let mut frame = vec![0u8; 1540];
    frame[0..6].copy_from_slice(&[0x01, 0x00, 0x5e, 1, 2, 3]);
    frame[6..12].copy_from_slice(&[0x02, 0, 0, 0, 0, 1]);
    frame[12..16].copy_from_slice(&[0x81, 0x00, 0xa0, 100]);
    frame[16..18].copy_from_slice(&[0x08, 0x00]);

    const FRAMES: u64 = 10_000;
    let mut best = f64::MAX;
    let mut events = 0;
    let pool = BufferPool::new(256);
    for _ in 0..3 {
        let mut sim = NetSim::new(spec.clone()).unwrap();
        for i in 0..FRAMES {
            let mut b = pool.acquire(1540);
            b.extend_from_slice(&frame);
            let shared = pool.wrap(b);
            let pkt = Arc::new(Packet::from_shared(shared, 0..1540, DEFAULT_WINDOW).unwrap());
            sim.inject_external(i * 20_000, "tx", "eth", pkt, 5)
                .unwrap();
        }
        let t = std::time::Instant::now();
        let s = sim.run();
        best = best.min(t.elapsed().as_secs_f64());
        events = s.events;
        assert_eq!(s.external_delivered, FRAMES * 3);
    }
    let stats = pool.stats();
    println!(
        "external 1540B 1->3 multicast+VLAN ({FRAMES} frames): {events} events in {best:.3} s (best of 3) = {:.2} M events/s ({:.0} deliveries/s, pool alloc={} recycled={})",
        events as f64 / best / 1e6,
        (FRAMES * 3) as f64 / best,
        stats.allocated,
        stats.recycled,
    );
}
