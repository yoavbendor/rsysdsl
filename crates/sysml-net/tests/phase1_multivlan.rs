//! Phase 1 foundation tests: multi-VLAN ECU streams, end-station RX port/VLAN admission,
//! multi-port multicast listeners, dual-port Logger PC gPTP clocks + live drift editing + view
//! folding, and TCAM Forward VLAN insertion on untagged frames.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::codegen::rust_source;
use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::sim::{simulate_with_capture, CaptureRequest, LiveSim, NetSim, RunSummary};
use sysml_net::spec::{NetSpec, TraceLevel};
use sysml_net::view;
use sysml_net::wire;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

fn port_with_vlans(name: &str, mac: [u8; 6], vlans: Vec<u16>) -> EthPort {
    EthPort {
        name: name.into(),
        mac: Some(mac),
        vlans,
        ..EthPort::default()
    }
}

fn domain(fid: u16, ports: &[&str]) -> VlanDomain {
    VlanDomain {
        fid,
        ports: ports.iter().map(|&p| p.into()).collect(),
    }
}

fn vid_of(bytes: &[u8]) -> Option<u16> {
    if bytes.get(12..14) == Some(&[0x81, 0x00]) {
        Some(u16::from_be_bytes([bytes[14], bytes[15]]) & 0x0fff)
    } else {
        None
    }
}

fn pcp_of(bytes: &[u8]) -> Option<u8> {
    if bytes.get(12..14) == Some(&[0x81, 0x00]) {
        Some(bytes[14] >> 5)
    } else {
        None
    }
}

fn last_obs(obs: &sysml_net::observe::Observer, suffix: &str) -> f64 {
    let id = obs
        .paths()
        .iter()
        .position(|p| p.ends_with(suffix))
        .unwrap_or_else(|| panic!("missing observer state `{suffix}`"));
    obs.get(id as u32)
}

fn stream_summary<'a>(s: &'a RunSummary, name: &str) -> &'a sysml_net::sim::StreamSummary {
    s.streams
        .iter()
        .find(|x| x.name == name)
        .unwrap_or_else(|| panic!("missing stream `{name}`"))
}

// -------------------------------------------------------------------------------------------------
// 1. Multi-VLAN ECU port emitting multicast + unicast streams through L2Forwarding + round-trip
// -------------------------------------------------------------------------------------------------

#[test]
fn multi_vlan_ecu_streams_through_l2_switch_and_round_trip() {
    const ECU_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x11, 0x00, 0x01];
    const LOG0_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x12, 0x00, 0x01];
    const LOG1_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x12, 0x00, 0x02];
    const PEER_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x13, 0x00, 0x01];
    const LOG_MCAST_MAC: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x00, 0x64];

    let mut net = Network::new("multivlan");

    let mut ecu = EcuPart::default();
    ecu.ecu.station.eth = port_with_vlans("eth", ECU_MAC, vec![100, 200, 300]);
    ecu.ecu.station.clock.drift_ppm = Some(0.0);
    ecu.ecu.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("ecu", ecu);

    let mut logger = EndStation {
        eth: port_with_vlans("eth0", LOG0_MAC, vec![100, 300]),
        other_ports: vec![port_with_vlans("eth1", LOG1_MAC, vec![100])],
        ..EndStation::default()
    };
    logger.clock.drift_ppm = Some(0.0);
    logger.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("logger", logger);

    let mut peer = EcuPart::default();
    peer.ecu.station.eth = port_with_vlans("eth", PEER_MAC, vec![200]);
    peer.ecu.station.clock.drift_ppm = Some(0.0);
    peer.ecu.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("peer", peer);

    let mut sw = Bridge::with_ports(4);
    for (i, vlans) in [
        (0, vec![100, 200, 300]),
        (1, vec![100, 300]),
        (2, vec![100]),
        (3, vec![200]),
    ] {
        sw.ports[i].vlans = vlans;
    }
    sw.l2 = Some(L2Forwarding {
        vlans: BTreeMap::from([
            (100, domain(100, &["p1", "p2", "p3"])),
            (200, domain(200, &["p1", "p4"])),
            (300, domain(300, &["p1", "p2"])),
        ]),
        static_entries: vec![
            StaticMacEntry {
                fid: 200,
                mac: PEER_MAC,
                port: "p4".into(),
            },
            StaticMacEntry {
                fid: 300,
                mac: LOG0_MAC,
                port: "p2".into(),
            },
        ],
        static_groups: vec![StaticGroupEntry {
            fid: 100,
            mac: LOG_MCAST_MAC,
            ports: vec!["p2".into(), "p3".into()],
        }],
        ..L2Forwarding::default()
    });
    net.add_node("sw", sw);

    net.connect("l_ecu", ("ecu", "eth"), ("sw", "p1"));
    net.connect("l_log0", ("logger", "eth0"), ("sw", "p2"));
    net.connect("l_log1", ("logger", "eth1"), ("sw", "p3"));
    net.connect("l_peer", ("peer", "eth"), ("sw", "p4"));

    // Multicast logging on VLAN 100 targeting both eth0 and eth1 of the same Logger PC.
    for (name, dst, phase) in [
        ("log_eth0", "logger.eth0", 0.001),
        ("log_eth1", "logger.eth1", 0.001),
    ] {
        let s = net.stream(name, "ecu", dst);
        s.group = Some("telemetry".into());
        s.group_mac = Some(LOG_MCAST_MAC);
        s.criticality = Criticality::Sensing;
        s.bytes_per_frame = Some(Bytes(256.0));
        s.release = Some(Release {
            period_s: Some(ms(10.0)),
            phase_s: Seconds(phase),
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vid: Some(100),
            pcp: 2,
            ..Packetization::default()
        });
    }

    // Unicast control on VLAN 200 to peer ECU.
    let ctrl = net.stream("ctrl", "ecu", "peer");
    ctrl.criticality = Criticality::Control;
    ctrl.bytes_per_frame = Some(Bytes(128.0));
    ctrl.release = Some(Release {
        period_s: Some(ms(10.0)),
        phase_s: ms(2.0),
        ..Release::default()
    });
    ctrl.packetization = Some(Packetization {
        vid: Some(200),
        pcp: 6,
        ..Packetization::default()
    });

    // Unicast health on VLAN 300 to logger.eth0 (note: vlan_tagged=false + vid=Some(300) still tags!).
    let health = net.stream("health", "ecu", "logger.eth0");
    health.criticality = Criticality::Management;
    health.bytes_per_frame = Some(Bytes(96.0));
    health.release = Some(Release {
        period_s: Some(ms(10.0)),
        phase_s: ms(3.0),
        ..Release::default()
    });
    health.packetization = Some(Packetization {
        vlan_tagged: false,
        vid: Some(300),
        pcp: 1,
        ..Packetization::default()
    });

    net.sim.duration_s = ms(50.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Events;

    let spec = net.to_spec().unwrap();
    assert!(spec.findings.is_empty(), "{:?}", spec.findings);
    // Round-trip: NetSpec <-> JSON and NetSpec <-> Network -> codegen
    let json = serde_json::to_string(&spec).unwrap();
    assert_eq!(serde_json::from_str::<NetSpec>(&json).unwrap(), spec);
    let imported = Network::from_spec(&spec).unwrap();
    assert_eq!(imported.to_spec().unwrap(), spec);
    let code = rust_source(&imported, "multivlan", "test").unwrap();
    assert!(code.contains("vid: Some(100)"), "{code}");
    assert!(code.contains("vid: Some(200)"), "{code}");
    assert!(code.contains("vid: Some(300)"), "{code}");

    let sink = Capture::default();
    let req = CaptureRequest {
        ports: vec!["*.sw.*".into()],
        sink: Box::new(sink.clone()),
    };
    let (summary, obs, _) = simulate_with_capture(spec, None, Some(req)).unwrap();

    assert!(
        !summary
            .warnings
            .iter()
            .any(|w| w.contains("multicast") || w.contains("already listens")),
        "{:?}",
        summary.warnings
    );

    for name in ["log_eth0", "log_eth1", "ctrl", "health"] {
        let st = stream_summary(&summary, name);
        assert!(st.frames_released >= 4, "{name}: {st:?}");
        assert_eq!(st.frames_delivered, st.frames_released, "{name}: {st:?}");
        assert_eq!(st.frames_lost, 0, "{name}: {st:?}");
    }
    assert_eq!(
        stream_summary(&summary, "log_eth0")
            .multicast_group
            .as_deref(),
        Some("telemetry")
    );
    assert_eq!(
        stream_summary(&summary, "log_eth1")
            .multicast_group
            .as_deref(),
        Some("telemetry")
    );
    assert_eq!(last_obs(&obs, ".logger.stack.unwantedFrames"), 0.0);
    assert_eq!(last_obs(&obs, ".peer.stack.unwantedFrames"), 0.0);

    // Check switch wire captures:
    // - p1 ingress sees 1 multicast copy (not 2) per release on VLAN 100, plus ctrl (200) and health (300)
    // - p2 egress sees VLAN 100 (mcast) and VLAN 300 (health)
    // - p3 egress sees VLAN 100 (mcast)
    // - p4 egress sees VLAN 200 (ctrl)
    let recs = sink.0.lock().unwrap();
    let sw_port = |port: &str, dir: Direction| -> Vec<(Option<u16>, Option<u8>, [u8; 6])> {
        recs.iter()
            .filter(|r| r.port == port && r.direction == dir)
            .map(|r| {
                let b = r.packet.bytes();
                let mut dst = [0u8; 6];
                dst.copy_from_slice(&b[..6]);
                (vid_of(b), pcp_of(b), dst)
            })
            .filter(|(_, _, dst)| *dst != wire::GPTP_MAC)
            .collect()
    };

    let p1_in = sw_port("multivlan.sw.p1", Direction::Ingress);
    let mcast_count = p1_in
        .iter()
        .filter(|(v, _, d)| *v == Some(100) && *d == LOG_MCAST_MAC)
        .count();
    assert_eq!(
        mcast_count as u64,
        stream_summary(&summary, "log_eth0").frames_released
    );

    let p2_out = sw_port("multivlan.sw.p2", Direction::Egress);
    assert!(p2_out
        .iter()
        .any(|(v, p, d)| *v == Some(100) && *p == Some(2) && *d == LOG_MCAST_MAC));
    assert!(p2_out
        .iter()
        .any(|(v, p, d)| *v == Some(300) && *p == Some(1) && *d == LOG0_MAC));
    assert!(!p2_out.iter().any(|(v, _, _)| *v == Some(200)));

    let p3_out = sw_port("multivlan.sw.p3", Direction::Egress);
    assert_eq!(
        p3_out
            .iter()
            .filter(|(v, _, d)| *v == Some(100) && *d == LOG_MCAST_MAC)
            .count(),
        mcast_count
    );
    assert!(p3_out.iter().all(|(v, _, _)| *v == Some(100)));

    let p4_out = sw_port("multivlan.sw.p4", Direction::Egress);
    assert!(p4_out
        .iter()
        .any(|(v, p, d)| *v == Some(200) && *p == Some(6) && *d == PEER_MAC));
    assert!(p4_out.iter().all(|(v, _, _)| *v == Some(200)));
}

// -------------------------------------------------------------------------------------------------
// 2. End-station RX port & VLAN admission
// -------------------------------------------------------------------------------------------------

#[test]
fn end_station_rx_enforces_listener_port_and_vlan_admission() {
    const SRC_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x10, 0x00, 0x01];
    const LOG0_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x11, 0x00, 0x01];
    const LOG1_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x11, 0x00, 0x02];
    const MCAST_MAC: [u8; 6] = [0x01, 0x00, 0x5e, 0x02, 0x00, 0x01];

    enum Case {
        MatchPortAndVlan,
        WrongListenerPort,
        UnconfiguredUnicastVlan,
        UnconfiguredMulticastVlan,
    }

    for (case, expect_delivered, expect_lost, expect_unwanted) in [
        (Case::MatchPortAndVlan, 1u64, 0u64, false),
        (Case::WrongListenerPort, 0, 1, true),
        (Case::UnconfiguredUnicastVlan, 0, 1, true),
        (Case::UnconfiguredMulticastVlan, 0, 1, true),
    ] {
        let mut net = Network::new("rx_admit");

        let mut src = EcuPart::default();
        src.ecu.station.eth = port_with_vlans("eth", SRC_MAC, vec![100, 999]);
        src.ecu.station.clock.drift_ppm = Some(0.0);
        src.ecu.station.clock.start_offset_s = Some(Seconds(0.0));
        net.add_node("src", src);

        let mut logger = EndStation {
            eth: port_with_vlans("eth0", LOG0_MAC, vec![100]),
            other_ports: vec![port_with_vlans("eth1", LOG1_MAC, vec![100])],
            ..EndStation::default()
        };
        logger.clock.drift_ppm = Some(0.0);
        logger.clock.start_offset_s = Some(Seconds(0.0));
        net.add_node("logger", logger);

        let mut sw = Bridge::with_ports(3);
        for p in &mut sw.ports {
            p.vlans = vec![100, 999];
        }
        sw.l2 = Some(L2Forwarding {
            vlans: BTreeMap::from([
                (100, domain(100, &["p1", "p2", "p3"])),
                (999, domain(999, &["p1", "p2", "p3"])),
            ]),
            static_entries: vec![
                StaticMacEntry {
                    fid: 100,
                    // For WrongListenerPort, steer dst MAC on VLAN 100 to p3 (eth1) instead of p2 (eth0).
                    mac: LOG0_MAC,
                    port: match case {
                        Case::WrongListenerPort => "p3".into(),
                        _ => "p2".into(),
                    },
                },
                StaticMacEntry {
                    fid: 999,
                    mac: LOG0_MAC,
                    port: "p2".into(),
                },
            ],
            static_groups: vec![StaticGroupEntry {
                fid: 999,
                mac: MCAST_MAC,
                ports: vec!["p2".into()],
            }],
            ..L2Forwarding::default()
        });
        net.add_node("sw", sw);

        net.connect("l_src", ("src", "eth"), ("sw", "p1"));
        net.connect("l_p2", ("logger", "eth0"), ("sw", "p2"));
        net.connect("l_p3", ("logger", "eth1"), ("sw", "p3"));

        let s = net.stream("s", "src", "logger.eth0");
        s.bytes_per_frame = Some(Bytes(128.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0)),
            phase_s: ms(1.0),
            ..Release::default()
        });
        let vid = match case {
            Case::UnconfiguredUnicastVlan | Case::UnconfiguredMulticastVlan => 999,
            _ => 100,
        };
        s.packetization = Some(Packetization {
            vid: Some(vid),
            pcp: 3,
            ..Packetization::default()
        });
        if matches!(case, Case::UnconfiguredMulticastVlan) {
            s.group = Some("g999".into());
            s.group_mac = Some(MCAST_MAC);
        }

        net.sim.duration_s = ms(20.0);
        net.sim.warmup_s = Seconds(0.0);
        net.sim.trace_level = TraceLevel::Events;

        let (summary, obs) = NetSim::new(net.to_spec().unwrap()).unwrap().run_and_obs();
        let st = &summary.streams[0];
        assert_eq!(st.frames_delivered, expect_delivered, "{st:?}");
        assert_eq!(st.frames_lost, expect_lost, "{st:?}");
        let unwanted = last_obs(&obs, ".logger.stack.unwantedFrames");
        if expect_unwanted {
            assert!(
                unwanted >= 1.0,
                "expected unwantedFrames >= 1, got {unwanted}"
            );
        } else {
            assert_eq!(unwanted, 0.0);
        }
    }
}

trait RunAndObs {
    fn run_and_obs(self) -> (RunSummary, sysml_net::observe::Observer);
}

impl RunAndObs for NetSim {
    fn run_and_obs(mut self) -> (RunSummary, sysml_net::observe::Observer) {
        let s = self.run();
        (s, self.obs)
    }
}

// -------------------------------------------------------------------------------------------------
// 3. 2-port Logger PC with 2 port-bound gPTP clocks, cross-domain, LiveSim drift edit/clear & view
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct LoggerLaw {
    station: EndStation,
    set_second_clock_to: Option<f64>,
}

impl Dynamics for LoggerLaw {
    fn step(&mut self, i: &LawInputs) {
        if i.t_s >= 0.995 {
            if let Some(d) = self.set_second_clock_to {
                self.station.other_clocks[0].clock.drift_ppm = Some(d);
            }
        }
    }
}
sysml_net::net_node!(LoggerLaw, station: Station, dynamics);

fn dual_domain_logger_net() -> Network {
    let mut net = Network::new("dual_logger");

    let mut gm0 = EcuPart::default();
    gm0.ecu.station.grandmaster_capable = true;
    gm0.ecu.station.clock.drift_ppm = Some(15.0);
    net.add_node("gm0", gm0);

    let mut gm1 = EcuPart::default();
    gm1.ecu.station.grandmaster_capable = true;
    gm1.ecu.station.clock.drift_ppm = Some(-25.0);
    net.add_node("gm1", gm1);

    let mut logger = EndStation {
        eth: EthPort::named("eth0"),
        other_ports: vec![EthPort::named("eth1"), EthPort::named("eth_spare")],
        ..EndStation::default()
    };
    logger.clock.nominal_drift_ppm = 5.0;
    logger.clock.drift_ppm = Some(10.0);
    logger.other_clocks = vec![PortClock {
        name: "clock1".into(),
        port: "eth1".into(),
        clock: PtpClock {
            nominal_drift_ppm: 5.0,
            drift_ppm: Some(-40.0),
            ..PtpClock::default()
        },
    }];
    net.add_node("logger", logger);

    net.add_node("sw0", Bridge::with_ports(2));
    net.add_node("sw1", Bridge::with_ports(2));

    net.connect("l_gm0", ("gm0", "eth"), ("sw0", "p1"));
    net.connect("l_log0", ("logger", "eth0"), ("sw0", "p2"));
    net.connect("l_gm1", ("gm1", "eth"), ("sw1", "p1"));
    net.connect("l_log1", ("logger", "eth1"), ("sw1", "p2"));

    net.gptp = GptpDomain {
        name: "dom0".into(),
        grandmaster: Some("gm0".into()),
        ..GptpDomain::default()
    };
    net.other_domains.push(GptpDomain {
        name: "dom1".into(),
        grandmaster: Some("gm1".into()),
        profile: GptpProfile {
            log_sync_interval: -5,
            ..GptpProfile::automotive().in_domain(1)
        },
        ..GptpDomain::default()
    });

    net.sim = SimulationConfig {
        duration_s: Seconds(6.0),
        warmup_s: Seconds(1.5),
        trace_level: TraceLevel::Events,
        ..SimulationConfig::default()
    };
    net
}

#[test]
fn logger_two_port_clocks_cross_domain_live_edit_and_view_fold() {
    let mut live = LiveSim::new(dual_domain_logger_net()).unwrap();
    live.run_until(2.0).unwrap();

    // Both clocks locked to their respective domains; check cross-domain offset state.
    {
        let st = live.model().part::<EndStation>("logger").unwrap();
        assert_eq!(st.clock.live.servo_state, "locked");
        assert_eq!(st.other_clocks[0].clock.live.servo_state, "locked");
        assert!(
            st.clock.live.true_offset_s.abs() < 1e-6,
            "{:?}",
            st.clock.live
        );
        assert!(
            st.other_clocks[0].clock.live.true_offset_s.abs() < 1e-6,
            "{:?}",
            st.other_clocks[0].clock.live
        );
        // clock1 (-40 ppm) vs gm1 (-25 ppm) => ~ +15 ppm adjustment.
        assert!(
            (st.other_clocks[0].clock.live.freq_adj_ppm - 15.0).abs() < 0.5,
            "{:?}",
            st.other_clocks[0].clock.live
        );
        assert!(live
            .sim()
            .obs
            .id("dual_logger.logger.crossOffset[dom1]")
            .is_some());
    }

    // Edit other_clocks[0].clock.drift_ppm AND unconnected port eth_spare link_speed_bps.
    let changed = live
        .edit(|net| {
            let st = net.part_mut::<EndStation>("logger").unwrap();
            st.other_clocks[0].clock.drift_ppm = Some(60.0);
            st.other_ports[1].link_speed_bps = gbps(2.5);
            Ok(())
        })
        .unwrap();
    assert!(
        changed
            .iter()
            .any(|c| c == "dual_logger.logger.clock1.driftPpm = 60"),
        "{changed:?}"
    );
    assert!(
        changed.iter().any(|c| c.contains("eth_spare.linkSpeed")),
        "{changed:?}"
    );

    live.run_until(4.0).unwrap();
    {
        let st = live.model().part::<EndStation>("logger").unwrap();
        assert_eq!(st.other_clocks[0].clock.live.servo_state, "locked");
        // clock1 (+60 ppm) vs gm1 (-25 ppm) => ~ -85 ppm adjustment.
        assert!(
            (st.other_clocks[0].clock.live.freq_adj_ppm - (-85.0)).abs() < 0.5,
            "{:?}",
            st.other_clocks[0].clock.live
        );
    }

    // Clear drift_ppm back to None: restores initial sampled drift (in [-5, 5] ppm), NOT 60 ppm!
    let cleared = live
        .edit(|net| {
            let st = net.part_mut::<EndStation>("logger").unwrap();
            st.other_clocks[0].clock.drift_ppm = None;
            Ok(())
        })
        .unwrap();
    assert!(
        cleared
            .iter()
            .any(|c| c.starts_with("dual_logger.logger.clock1.driftPpm = none (")),
        "{cleared:?}"
    );
    assert_eq!(
        live.sim().spec.nodes[live.sim().spec.node_index("logger").unwrap()].other_clocks[0]
            .clock
            .drift_ppm,
        None
    );

    let summary = live.finish().unwrap();
    let spare_summary = summary
        .ports
        .iter()
        .find(|p| p.path == "dual_logger.logger.egress[eth_spare]")
        .unwrap();
    assert_eq!(spare_summary.speed_bps, 2.5e9);
    let c1 = summary
        .clocks
        .iter()
        .find(|c| c.node == "logger" && c.clock.as_deref() == Some("clock1"))
        .unwrap();
    assert!(
        (-5.0..=5.0).contains(&c1.drift_ppm),
        "expected restored sampled drift in [-5, 5] ppm, got {}",
        c1.drift_ppm
    );
    assert_ne!(c1.drift_ppm, 60.0);
    assert_eq!(c1.servo_state, "locked");
    let [cross] = summary.cross_domain.as_slice() else {
        panic!(
            "expected one cross_domain entry: {:?}",
            summary.cross_domain
        );
    };
    assert_eq!(cross.node, "logger");
    // The 100 ppm drift jump at t=2s introduces a ~3.1 us transient over one Sync interval before re-locking;
    // by the end of the run it has converged back well within 1 us.
    assert!(
        cross.samples > 1000
            && cross.last_error_s.abs() < 1e-6
            && cross.max_abs_error_after_settle_s < 5e-6,
        "{cross:?}"
    );

    // Verify view::from_run (fold_bundle) includes other_clocks with its offset & servo data.
    let (_, sim, _) = live.into_parts();
    let bundle = view::from_run(&sim.spec, &summary, &sim.obs, 60).unwrap();
    let logger_ix = bundle
        .nodes
        .iter()
        .position(|n| n.name == "logger")
        .unwrap();
    let vc0 = bundle
        .clocks
        .iter()
        .find(|c| c.node == logger_ix && c.clock.is_none())
        .unwrap();
    let vc1 = bundle
        .clocks
        .iter()
        .find(|c| c.node == logger_ix && c.clock.as_deref() == Some("clock1"))
        .unwrap();
    let locked_ix = bundle
        .servo_states
        .iter()
        .position(|s| s == "locked")
        .unwrap() as u8;
    assert_eq!(vc0.servo.last().copied(), Some(locked_ix));
    assert_eq!(vc1.servo.last().copied(), Some(locked_ix));
    assert!(vc1.offset_max_s.iter().any(|&v| v > 0.0) || vc1.offset_min_s.iter().any(|&v| v < 0.0));
    let html = view::html(&bundle);
    assert!(html.contains("\"clock1\""));

    // Also verify LawNode::diff picks up other_clocks[0].clock.drift_ppm changes.
    let mut law_net = dual_domain_logger_net();
    law_net.sim.duration_s = Seconds(2.5);
    let st = law_net.part::<EndStation>("logger").unwrap().clone();
    let entry = law_net
        .nodes
        .iter_mut()
        .find(|n| n.name == "logger")
        .unwrap();
    entry.part = Box::new(LoggerLaw {
        station: st,
        set_second_clock_to: Some(22.0),
    });
    let mut law_live = LiveSim::new(law_net).unwrap();
    let law_sum = law_live.finish().unwrap();
    let law_c1 = law_sum
        .clocks
        .iter()
        .find(|c| c.node == "logger" && c.clock.as_deref() == Some("clock1"))
        .unwrap();
    assert_eq!(law_c1.drift_ppm, 22.0);
    assert!(law_live
        .changes
        .iter()
        .any(|(_, c)| c == "dual_logger.logger.clock1.driftPpm = 22"));
}

// -------------------------------------------------------------------------------------------------
// 4. TcamAction::Forward { vlan: Some(vid), .. } on an untagged frame
// -------------------------------------------------------------------------------------------------

#[test]
fn tcam_forward_vlan_inserts_tag_on_untagged_frame() {
    const SRC_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x20, 0x00, 0x01];
    const DST_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x20, 0x00, 0x02];

    for with_l2 in [false, true] {
        let mut net = Network::new("tcam_untagged");

        let mut src = EcuPart::default();
        src.ecu.station.eth = port_with_vlans("eth", SRC_MAC, vec![1]);
        src.ecu.station.clock.drift_ppm = Some(0.0);
        src.ecu.station.clock.start_offset_s = Some(Seconds(0.0));
        net.add_node("src", src);

        let mut dst = EcuPart::default();
        dst.ecu.station.eth = port_with_vlans("eth", DST_MAC, vec![250]);
        dst.ecu.station.clock.drift_ppm = Some(0.0);
        dst.ecu.station.clock.start_offset_s = Some(Seconds(0.0));
        net.add_node("dst", dst);

        let mut sw = Bridge::with_ports(2);
        sw.ports[0].vlans = vec![1, 250];
        sw.ports[1].vlans = vec![250];
        if with_l2 {
            sw.l2 = Some(L2Forwarding {
                vlans: BTreeMap::from([(1, domain(1, &["p1"])), (250, domain(250, &["p1", "p2"]))]),
                pvids: BTreeMap::from([("p1".into(), 1)]),
                ..L2Forwarding::default()
            });
        }
        // Match untagged IPv4 EtherType 0x0800 at offset 12..14.
        sw.tcam.push(TcamRule {
            name: "tag_and_fwd".into(),
            ingress_ports: vec!["p1".into()],
            match_envelope: false,
            normalize_untagged: false,
            counter: None,
            ingress_vlan: None,
            offset: 12,
            value: vec![0x08, 0x00],
            mask: vec![0xff, 0xff],
            action: TcamAction::Forward {
                port: "p2".into(),
                queue: Some(4),
                vlan: Some(250),
            },
            ..sysml_net::net::TcamRule::default()
        });
        net.add_node("sw", sw);

        net.connect("l1", ("src", "eth"), ("sw", "p1"));
        net.connect("l2", ("sw", "p2"), ("dst", "eth"));

        let s = net.stream("u", "src", "dst");
        s.bytes_per_frame = Some(Bytes(100.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0)),
            phase_s: ms(1.0),
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vlan_tagged: false,
            vid: None,
            pcp: 3,
            ..Packetization::default()
        });

        net.sim.duration_s = ms(20.0);
        net.sim.warmup_s = Seconds(0.0);
        net.sim.trace_level = TraceLevel::Full;

        let sink = Capture::default();
        let req = CaptureRequest {
            ports: vec!["*.sw.*".into()],
            sink: Box::new(sink.clone()),
        };
        let (summary, _, _) =
            simulate_with_capture(net.to_spec().unwrap(), None, Some(req)).unwrap();

        let st = &summary.streams[0];
        assert_eq!(st.frames_delivered, 1, "with_l2={with_l2}: {st:?}");
        assert_eq!(st.frames_lost, 0, "with_l2={with_l2}: {st:?}");

        let recs = sink.0.lock().unwrap();
        let ingress = recs
            .iter()
            .find(|r| r.port == "tcam_untagged.sw.p1" && r.direction == Direction::Ingress)
            .unwrap();
        let egress = recs
            .iter()
            .find(|r| r.port == "tcam_untagged.sw.p2" && r.direction == Direction::Egress)
            .unwrap();
        let in_b = ingress.packet.bytes();
        let out_b = egress.packet.bytes();
        assert_eq!(vid_of(in_b), None);
        assert_eq!(vid_of(out_b), Some(250));
        assert_eq!(pcp_of(out_b), Some(3));
        assert_eq!(&out_b[16..18], &[0x08, 0x00]);
        assert_eq!(out_b.len(), in_b.len() + 4);
        assert_eq!(wire::checksum(&out_b[18..38], 0), 0);
    }
}
