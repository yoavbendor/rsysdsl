//! Phase 2 tests: `Mcu` node type, `gptp_relay` boundary-clock / master-relay on end stations,
//! directed `domains::reach()` over `sync_links`, and per-domain Pdelay NRR windows.

use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::codegen::rust_source;
use sysml_net::net::*;
use sysml_net::sim::{simulate_with_capture, CaptureRequest, ClockSummary, LiveSim, NetSim};
use sysml_net::spec::{NetSpec, NodeKind};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

fn clock<'a>(clocks: &'a [ClockSummary], node: &str, domain: Option<&str>) -> &'a ClockSummary {
    clocks
        .iter()
        .find(|c| c.node == node && c.domain.as_deref() == domain)
        .unwrap_or_else(|| panic!("no clock for `{node}` in domain `{domain:?}`"))
}

fn relay_topology(gptp_relay: bool, explicit_tree: bool) -> Network {
    let mut net = Network::new("relayNet");

    let mut ecu_gm = Ecu::default();
    ecu_gm.station.grandmaster_capable = true;
    ecu_gm.station.clock.drift_ppm = Some(15.0);
    ecu_gm.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("ecu_gm", ecu_gm);

    let mut sw = Bridge::with_ports(2);
    sw.clock.drift_ppm = Some(-10.0);
    sw.clock.start_offset_s = Some(us(40.0));
    net.add_node("sw", sw);

    let mut ecu_relay = Ecu {
        cores: Some(2),
        ..Ecu::default()
    };
    ecu_relay.station.gptp_relay = gptp_relay;
    ecu_relay.station.eth = EthPort::named("eth0");
    ecu_relay.station.other_ports = vec![EthPort::named("eth1")];
    ecu_relay.station.clock.drift_ppm = Some(-25.0);
    ecu_relay.station.clock.start_offset_s = Some(us(80.0));
    net.add_node("ecu_relay", ecu_relay);

    let mut mcu = Mcu {
        cores: Some(4),
        ..Mcu::default()
    };
    mcu.station.clock.drift_ppm = Some(30.0);
    mcu.station.clock.start_offset_s = Some(us(-120.0));
    net.add_node("mcu", mcu);

    net.connect("l_gm_sw", ("ecu_gm", "eth"), ("sw", "p1"))
        .propagation_delay_s = ns(50.0);
    net.connect("l_sw_relay", ("sw", "p2"), ("ecu_relay", "eth0"))
        .propagation_delay_s = ns(40.0);
    net.connect("l_relay_mcu", ("ecu_relay", "eth1"), ("mcu", "eth"))
        .propagation_delay_s = ns(30.0);

    // Unswitched data across ecu_relay must NOT be routed; direct hops to/from ecu_relay work.
    for (name, talker, listener) in [
        ("unswitched", "ecu_gm", "mcu"),
        ("to_relay", "ecu_gm", "ecu_relay.eth0"),
        ("from_relay", "ecu_relay.eth1", "mcu"),
    ] {
        let s = net.stream(name, talker, listener);
        s.bytes_per_frame = Some(Bytes(256.0));
        s.release = Some(Release {
            period_s: Some(ms(10.0)),
            ..Release::default()
        });
    }

    net.gptp.grandmaster = Some("ecu_gm".into());
    if explicit_tree {
        net.gptp.sync_links = vec![
            GptpSyncLink {
                link: "l_gm_sw".into(),
                master: "ecu_gm".into(),
                master_log_pdelay: None,
                slave_log_pdelay: None,
            },
            GptpSyncLink {
                link: "l_sw_relay".into(),
                master: "sw".into(),
                master_log_pdelay: None,
                slave_log_pdelay: None,
            },
            GptpSyncLink {
                link: "l_relay_mcu".into(),
                master: "ecu_relay".into(),
                master_log_pdelay: None,
                slave_log_pdelay: None,
            },
        ];
    }

    net.sim.duration_s = Seconds(3.0);
    net.sim.warmup_s = Seconds(1.0);
    net.satisfy(
        "SyncWithin1us",
        "gptp",
        RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: Seconds(1.0),
        },
    );
    net
}

// -------------------------------------------------------------------------------------------------
// 1. GM ECU -> Switch -> Relay ECU (gptp_relay = true) -> Mcu (auto & explicit + round-trip)
// -------------------------------------------------------------------------------------------------

#[test]
fn gm_ecu_switch_relay_ecu_to_mcu_automatic_and_explicit_tree() {
    for explicit in [false, true] {
        let net = relay_topology(true, explicit);
        let spec = net.to_spec().unwrap();

        // Check Mcu + gptp_relay lowering, JSON round-trip, from_spec/to_spec, and codegen.
        let mcu_spec = &spec.nodes[spec.node_index("mcu").unwrap()];
        assert_eq!(mcu_spec.kind, NodeKind::Mcu);
        assert_eq!(mcu_spec.cores, Some(4));
        assert!(!mcu_spec.gptp_relay);

        let relay_spec = &spec.nodes[spec.node_index("ecu_relay").unwrap()];
        assert_eq!(relay_spec.kind, NodeKind::Ecu);
        assert!(relay_spec.gptp_relay);

        assert!(
            spec.findings.iter().all(|f| !f.is_error()),
            "unexpected config errors (explicit={explicit}): {:?}",
            spec.findings
        );

        let json = serde_json::to_string(&spec).unwrap();
        assert_eq!(serde_json::from_str::<NetSpec>(&json).unwrap(), spec);

        let imported = Network::from_spec(&spec).unwrap();
        assert_eq!(imported.to_spec().unwrap(), spec);

        let code = rust_source(&imported, "relay_net", "phase2").unwrap();
        assert!(code.contains("ImportedDevice::Mcu("), "{code}");
        assert!(code.contains("Mcu {"), "{code}");
        assert!(code.contains("cores: Some(4)"), "{code}");
        assert!(code.contains("gptp_relay: true"), "{code}");
        assert!(!code.contains("gptp_relay: false"), "{code}");
        if explicit {
            assert!(code.contains("GptpSyncLink {"), "{code}");
        }

        // Run with capture on ecu_relay.eth1 to verify Sync & Follow_Up relay.
        let cap = Capture::default();
        let req = CaptureRequest {
            ports: vec!["*.ecu_relay.eth1".into()],
            sink: Box::new(cap.clone()),
        };
        let (summary, _, _) = simulate_with_capture(spec, None, Some(req)).unwrap();
        assert!(
            summary.status.is_pass(),
            "explicit={explicit}: reqs={:?}",
            summary.requirements
        );

        // Data stream across the relay ECU must be refused as unswitched ("no route").
        assert!(
            summary
                .warnings
                .iter()
                .any(|w| w.contains("unswitched: no route")),
            "expected no route warning for unswitched stream: {:?}",
            summary.warnings
        );

        for node in ["sw", "ecu_relay", "mcu"] {
            let c = clock(&summary.clocks, node, None);
            assert!(c.gptp_member, "{node} explicit={explicit}: {c:?}");
            assert_eq!(c.servo_state, "locked", "{node} explicit={explicit}: {c:?}");
            assert!(c.syncs_received >= 16, "{node} explicit={explicit}: {c:?}");
            assert!(
                c.max_abs_offset_after_settle_s < 2e-7,
                "{node} explicit={explicit}: {c:?}"
            );
        }

        // Verify Sync (0) and Follow_Up (8) frames exited ecu_relay.eth1 toward mcu.
        let recs = cap.0.lock().unwrap();
        let egress_ptp = |msg_type: u8| {
            recs.iter()
                .filter(|r| {
                    r.direction == Direction::Egress
                        && r.packet.bytes().get(12..14) == Some(&[0x88, 0xf7])
                        && (r.packet.bytes()[14] & 0x0f) == msg_type
                })
                .count()
        };
        assert!(egress_ptp(0) >= 16, "relayed Sync count: {}", egress_ptp(0));
        assert!(
            egress_ptp(8) >= 16,
            "relayed Follow_Up count: {}",
            egress_ptp(8)
        );

        // Verify data traffic is NOT switched through ecu_relay, while direct hops deliver.
        assert!(
            !summary.streams.iter().any(|s| s.name == "unswitched"),
            "unswitched stream must not be simulated: {:?}",
            summary.streams
        );
        for direct in ["to_relay", "from_relay"] {
            let s = summary
                .streams
                .iter()
                .find(|s| s.name == direct)
                .unwrap_or_else(|| panic!("missing direct stream `{direct}`"));
            assert!(s.frames_delivered > 150, "{direct}: {s:?}");
            assert_eq!(s.frames_lost, 0, "{direct}: {s:?}");
        }
    }
}

// -------------------------------------------------------------------------------------------------
// 2. Dual-domain: Dom A (ecu_gm -> sw -> ecu_relay -> mcu_a + logger.eth0)
//                 Dom B (mcu_master -> logger.eth1)
// -------------------------------------------------------------------------------------------------

#[test]
fn dual_domain_with_relay_ecu_and_logger_two_port_clocks() {
    let mut net = Network::new("dualDomain");

    let mut ecu_gm = Ecu::default();
    ecu_gm.station.grandmaster_capable = true;
    ecu_gm.station.clock.drift_ppm = Some(20.0);
    ecu_gm.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("ecu_gm", ecu_gm);

    let mut sw = Bridge::with_ports(3);
    sw.clock.drift_ppm = Some(-5.0);
    net.add_node("sw", sw);

    let mut ecu_relay = Ecu::default();
    ecu_relay.station.gptp_relay = true;
    ecu_relay.station.eth = EthPort::named("eth0");
    ecu_relay.station.other_ports = vec![EthPort::named("eth1")];
    ecu_relay.station.clock.drift_ppm = Some(-22.0);
    net.add_node("ecu_relay", ecu_relay);

    let mut mcu_a = Mcu {
        cores: Some(2),
        ..Mcu::default()
    };
    mcu_a.station.clock.drift_ppm = Some(18.0);
    net.add_node("mcu_a", mcu_a);

    let mut mcu_master = Mcu {
        cores: Some(4),
        ..Mcu::default()
    };
    mcu_master.station.grandmaster_capable = true;
    mcu_master.station.clock.drift_ppm = Some(-35.0);
    mcu_master.station.clock.start_offset_s = Some(ms(5.0));
    net.add_node("mcu_master", mcu_master);

    let mut logger = EndStation {
        eth: EthPort::named("eth0"),
        other_ports: vec![EthPort::named("eth1")],
        time_domain: Some("dom_a".into()),
        ..EndStation::default()
    };
    logger.clock.drift_ppm = Some(10.0);
    logger.other_clocks = vec![PortClock {
        name: "clock1".into(),
        port: "eth1".into(),
        clock: PtpClock {
            drift_ppm: Some(-40.0),
            ..PtpClock::default()
        },
    }];
    net.add_node("logger", logger);

    net.connect("l_gm_sw", ("ecu_gm", "eth"), ("sw", "p1"));
    net.connect("l_sw_relay", ("sw", "p2"), ("ecu_relay", "eth0"));
    net.connect("l_relay_mcua", ("ecu_relay", "eth1"), ("mcu_a", "eth"));
    net.connect("l_sw_log0", ("sw", "p3"), ("logger", "eth0"));
    net.connect("l_mcub_log1", ("mcu_master", "eth"), ("logger", "eth1"));

    net.gptp = GptpDomain {
        name: "dom_a".into(),
        grandmaster: Some("ecu_gm".into()),
        time_source: TimeSource::External,
        ..GptpDomain::default()
    };
    net.other_domains.push(GptpDomain {
        name: "dom_b".into(),
        grandmaster: Some("mcu_master".into()),
        profile: GptpProfile {
            log_sync_interval: -4,
            ..GptpProfile::automotive().in_domain(1)
        },
        ..GptpDomain::default()
    });
    net.sim = SimulationConfig {
        duration_s: Seconds(4.0),
        warmup_s: Seconds(1.5),
        trace_level: TraceLevel::Events,
        ..SimulationConfig::default()
    };
    net.satisfy(
        "SyncA",
        "dom_a",
        RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: Seconds(1.5),
        },
    );
    net.satisfy(
        "SyncB",
        "dom_b",
        RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: Seconds(1.5),
        },
    );

    let spec = net.to_spec().unwrap();
    assert_eq!(Network::from_spec(&spec).unwrap().to_spec().unwrap(), spec);

    let mut live = LiveSim::new(net).unwrap();
    let summary = live.finish().unwrap();
    assert!(summary.status.is_pass(), "reqs={:?}", summary.requirements);

    for (node, dom) in [
        ("sw", "dom_a"),
        ("ecu_relay", "dom_a"),
        ("mcu_a", "dom_a"),
        ("logger", "dom_a"),
        ("logger", "dom_b"),
    ] {
        let c = clock(&summary.clocks, node, Some(dom));
        assert!(c.gptp_member, "{node} {dom}: {c:?}");
        assert_eq!(c.servo_state, "locked", "{node} {dom}: {c:?}");
        assert!(
            c.max_abs_offset_after_settle_s < 1e-6,
            "{node} {dom}: {c:?}"
        );
    }

    let log_a = clock(&summary.clocks, "logger", Some("dom_a"));
    let log_b = clock(&summary.clocks, "logger", Some("dom_b"));
    assert_eq!((log_a.clock.as_deref(), log_a.drift_ppm), (None, 10.0));
    assert_eq!(
        (log_b.clock.as_deref(), log_b.drift_ppm),
        (Some("clock1"), -40.0)
    );

    let [cross] = summary.cross_domain.as_slice() else {
        panic!(
            "expected one cross_domain entry: {:?}",
            summary.cross_domain
        );
    };
    assert_eq!(
        (cross.node.as_str(), cross.from.as_str(), cross.to.as_str()),
        ("logger", "dom_a", "dom_b")
    );
    assert!(cross.samples > 1000, "{cross:?}");
    assert!(cross.max_abs_error_after_settle_s < 1e-6, "{cross:?}");
}

// -------------------------------------------------------------------------------------------------
// 3. Negative tests: non-relay station in sync_links, unreachable island, wrong-clock endpoint
// -------------------------------------------------------------------------------------------------

#[test]
fn negative_sync_links_non_relay_island_and_wrong_clock_fail_cleanly() {
    // 3a. Non-relay EndStation/Ecu (gptp_relay = false) listed as master in sync_links.
    let non_relay = relay_topology(false, true);
    let err = NetSim::new(non_relay.to_spec().unwrap())
        .err()
        .expect("non-relay ECU in sync_links must be rejected");
    assert!(
        err.contains("requires a time-aware bridge or gptp_relay station"),
        "unexpected error: {err}"
    );

    // 3b. Unreachable island in sync_links (e.g. a disconnected relay pair).
    let mut island = relay_topology(true, true);
    let mut isl_a = Ecu::default();
    isl_a.station.gptp_relay = true;
    island.add_node("isl_a", isl_a);
    island.add_node("isl_b", Mcu::default());
    island.connect("l_island", ("isl_a", "eth"), ("isl_b", "eth"));
    island.gptp.sync_links.push(GptpSyncLink {
        link: "l_island".into(),
        master: "isl_a".into(),
        master_log_pdelay: None,
        slave_log_pdelay: None,
    });
    let err = NetSim::new(island.to_spec().unwrap())
        .err()
        .expect("unreachable island in sync_links must be rejected");
    assert!(err.contains("unreachable"), "unexpected error: {err}");

    // 3c. Wrong-clock endpoint on a multi-port GM in sync_links.
    let mut wrong_clk = Network::new("wrongClk");
    let mut gm = Ecu::default();
    gm.station.grandmaster_capable = true;
    gm.station.eth = EthPort::named("eth0");
    gm.station.other_ports = vec![EthPort::named("eth1")];
    gm.station.other_clocks = vec![PortClock {
        name: "clock1".into(),
        port: "eth1".into(),
        clock: PtpClock::default(),
    }];
    wrong_clk.add_node("gm", gm);
    wrong_clk.add_node("mcu", Mcu::default());
    wrong_clk.connect("l_wrong", ("gm", "eth1"), ("mcu", "eth"));
    wrong_clk.gptp.grandmaster = Some("gm.clock".into());
    wrong_clk.gptp.sync_links = vec![GptpSyncLink {
        link: "l_wrong".into(),
        master: "gm".into(),
        master_log_pdelay: None,
        slave_log_pdelay: None,
    }];
    let err = NetSim::new(wrong_clk.to_spec().unwrap())
        .err()
        .expect("sync_link on wrong GM clock port must be rejected as unreachable");
    assert!(err.contains("unreachable"), "unexpected error: {err}");

    // 3d. sync_link targeting a node whose clock.domains excludes that domain.
    let mut excluded_dom = relay_topology(true, true);
    excluded_dom.clock_mut("mcu").unwrap().domains = vec!["other".into()];
    excluded_dom.other_domains.push(GptpDomain {
        name: "other".into(),
        grandmaster: Some("ecu_gm".into()),
        profile: GptpProfile::automotive().in_domain(1),
        ..GptpDomain::default()
    });
    let err = NetSim::new(excluded_dom.to_spec().unwrap())
        .err()
        .expect("node outside domain must be detected as unreachable");
    assert!(err.contains("unreachable"), "unexpected error: {err}");
}

// -------------------------------------------------------------------------------------------------
// 4. Per-domain Pdelay neighbor_rate_ratio_window independence
// -------------------------------------------------------------------------------------------------

#[test]
fn per_domain_pdelay_nrr_window_does_not_leak_from_first_domain() {
    for (w0, w1) in [(2, 10), (10, 2)] {
        let mut net = Network::new("nrrNet");
        let mut gm0 = Ecu::default();
        gm0.station.grandmaster_capable = true;
        gm0.station.clock.drift_ppm = Some(0.0);
        net.add_node("gm0", gm0);

        let mut gm1 = Ecu::default();
        gm1.station.grandmaster_capable = true;
        gm1.station.clock.drift_ppm = Some(5.0);
        net.add_node("gm1", gm1);

        let mut sw = Bridge::with_ports(3);
        sw.clock.drift_ppm = Some(0.0);
        net.add_node("sw", sw);

        let mut mcu = Mcu::default();
        mcu.station.clock.drift_ppm = Some(0.0);
        net.add_node("mcu", mcu);

        net.connect("l0", ("gm0", "eth"), ("sw", "p1"));
        net.connect("l1", ("gm1", "eth"), ("sw", "p2"));
        net.connect("l2", ("sw", "p3"), ("mcu", "eth"));

        net.gptp = GptpDomain {
            name: "d0".into(),
            grandmaster: Some("gm0".into()),
            profile: GptpProfile {
                domain_number: 0,
                neighbor_rate_ratio_window: w0,
                ..GptpProfile::automotive()
            },
            ..GptpDomain::default()
        };
        net.other_domains.push(GptpDomain {
            name: "d1".into(),
            grandmaster: Some("gm1".into()),
            profile: GptpProfile {
                domain_number: 1,
                neighbor_rate_ratio_window: w1,
                ..GptpProfile::automotive()
            },
            ..GptpDomain::default()
        });
        net.sim.duration_s = Seconds(10.0);
        net.sim.warmup_s = Seconds(2.0);

        let mut live = LiveSim::new(net).unwrap();
        live.run_until(7.5).unwrap();
        live.edit(|m| {
            m.clock_mut("sw")?.drift_ppm = Some(100.0);
            Ok(())
        })
        .unwrap();
        let summary = live.finish().unwrap();

        let nrr0 = clock(&summary.clocks, "mcu", Some("d0"))
            .neighbor_rate_ratio
            .unwrap();
        let nrr1 = clock(&summary.clocks, "mcu", Some("d1"))
            .neighbor_rate_ratio
            .unwrap();
        let ppm0 = (nrr0 - 1.0) * 1e6;
        let ppm1 = (nrr1 - 1.0) * 1e6;
        let (short_ppm, long_ppm) = if w0 < w1 { (ppm0, ppm1) } else { (ppm1, ppm0) };
        assert!(
            short_ppm > 90.0 && long_ppm < 40.0,
            "windows ({w0}, {w1}): short={short_ppm} ppm, long={long_ppm} ppm (nrr0={nrr0}, nrr1={nrr1})"
        );
    }
}
