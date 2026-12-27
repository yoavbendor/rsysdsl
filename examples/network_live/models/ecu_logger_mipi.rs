//! Reference automotive network showcasing all Phases 1-3 together:
//! - Multi-VLAN L2/TSN core switch (`sw_core`) with static unicast and multicast forwarding
//!   (VLAN 100 logging, VLAN 200 perception/control/aux, VLAN 300 health)
//! - Dual-domain gPTP: Domain A (`veh_domain`, GM `ecu_fusion`, boundary-clock relay through
//!   `ecu_perception` to `mcu_actuator`) and Domain B (`aux_domain`, GM `mcu_aux_gm` to
//!   `logger_pc.eth1`)
//! - 2-port `logger_pc` (`eth0` on `[100, 300]` with `clock` in `veh_domain`; `eth1` on
//!   `[100, 200]` with `clock_b` in `aux_domain`) and `HostStack` RX sink budget
//! - 4 staggered MIPI CSI-2 cameras (`cam_front`, `cam_rear`, `cam_left`, `cam_right` on
//!   `csi0..csi3`) feeding reactive ECU pipelines (`ecu_perception` -> `ecu_fusion` ->
//!   `mcu_actuator`) with full end-to-end latency tracking.

use std::collections::BTreeMap;

use sysml_net::net::{
    gbps, kib, mbps, mib, ms, ns, us, Bridge, BridgeKind, Bytes, Criticality, Dist, DistKind, Ecu,
    EndStation, EthPort, FrameSync, GptpDomain, GptpProfile, GptpSyncLink, Hertz, HostStack,
    L2Forwarding, Mcu, MipiChannelSpec, Network, Packetization, PipelineSpec, PipelineTrigger,
    PortClock, PtpClock, Release, RequirementKind, Seconds, StaticGroupEntry, StaticMacEntry,
    TimeSource, TraceLevel, TxPattern, UnknownMulticast, VlanDomain,
};

const PERC_ETH0_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x41, 0x00, 0x01];
const PERC_ETH1_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x41, 0x00, 0x02];
const FUSION_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x42, 0x00, 0x01];
const LOG0_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x40, 0x00, 0x01];
const LOG1_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x40, 0x00, 0x02];
const ACT_ETH0_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x43, 0x00, 0x01];
const ACT_ETH1_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x43, 0x00, 0x02];
const AUX_GM_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x44, 0x00, 0x01];

const CAM_LOG_MCAST_MAC: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x00, 0x64];
const FUSION_LOG_MCAST_MAC: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x00, 0x65];

fn eth_port(name: &str, mac: [u8; 6], vlans: Vec<u16>) -> EthPort {
    EthPort {
        name: name.into(),
        mac: Some(mac),
        vlans,
        link_speed_bps: gbps(1.0),
        ..EthPort::default()
    }
}

fn vlan_domain(fid: u16, ports: &[&str]) -> VlanDomain {
    VlanDomain {
        fid,
        ports: ports.iter().map(|&p| p.into()).collect(),
    }
}

fn fixed_dist(mean_s: f64) -> Dist {
    Dist {
        kind: DistKind::Fixed,
        mean: Seconds(mean_s),
        spread: Seconds(0.0),
        bound: Seconds(0.0),
    }
}

fn sync_link(link: &str, master: &str) -> GptpSyncLink {
    GptpSyncLink {
        link: link.into(),
        master: master.into(),
        master_log_pdelay: None,
        slave_log_pdelay: None,
    }
}

pub fn model() -> Network {
    let mut net = Network::new("ecu_logger_mipi");

    // 1. Logger PC: 2 NICs, 2 port-bound gPTP clocks (Domain A on eth0, Domain B on eth1),
    //    and a HostStack RX/storage sink generously sized for nominal zero-drop operation.
    let logger_pc = EndStation {
        eth: eth_port("eth0", LOG0_MAC, vec![100, 300]),
        other_ports: vec![eth_port("eth1", LOG1_MAC, vec![100, 200])],
        time_domain: Some("veh_domain".into()),
        clock: PtpClock {
            drift_ppm: Some(12.0),
            start_offset_s: Some(us(60.0)),
            domains: vec!["veh_domain".into()],
            ..PtpClock::default()
        },
        other_clocks: vec![PortClock {
            name: "clock_b".into(),
            port: "eth1".into(),
            clock: PtpClock {
                drift_ppm: Some(-30.0),
                start_offset_s: Some(us(-90.0)),
                domains: vec!["aux_domain".into()],
                ..PtpClock::default()
            },
        }],
        stack: HostStack {
            rx_sink_rate_bps: Some(mbps(250.0)),
            rx_sink_buffer_b: Some(kib(256.0)),
            ..HostStack::default()
        },
        ..EndStation::default()
    };
    net.add_node("logger_pc", logger_pc);

    // 2. Perception ECU: 4 MIPI CSI-2 cameras, gPTP slave on eth0, boundary-clock relay on eth1.
    let ecu_perception = Ecu {
        cores: Some(4),
        station: EndStation {
            gptp_relay: true,
            eth: eth_port("eth0", PERC_ETH0_MAC, vec![100, 200, 300]),
            other_ports: vec![eth_port("eth1", PERC_ETH1_MAC, vec![1])],
            clock: PtpClock {
                drift_ppm: Some(-18.0),
                start_offset_s: Some(us(50.0)),
                domains: vec!["veh_domain".into()],
                ..PtpClock::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("ecu_perception", ecu_perception);

    // 3. Fusion/Control ECU: Domain A Grandmaster, triggered by perception objects over VLAN 200.
    let ecu_fusion = Ecu {
        cores: Some(4),
        station: EndStation {
            grandmaster_capable: true,
            eth: eth_port("eth", FUSION_MAC, vec![100, 200, 300]),
            clock: PtpClock {
                drift_ppm: Some(15.0),
                start_offset_s: Some(Seconds(0.0)),
                domains: vec!["veh_domain".into()],
                ..PtpClock::default()
            },
            stack: HostStack {
                rx_processing: fixed_dist(2e-4),
                ..HostStack::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("ecu_fusion", ecu_fusion);

    // 4. Actuator MCU: gPTP slave synced via ecu_perception.eth1 on eth0; data traffic on eth1.
    let mcu_actuator = Mcu {
        cores: Some(2),
        station: EndStation {
            eth: eth_port("eth0", ACT_ETH0_MAC, vec![1]),
            other_ports: vec![eth_port("eth1", ACT_ETH1_MAC, vec![200, 300])],
            clock: PtpClock {
                drift_ppm: Some(25.0),
                start_offset_s: Some(us(-80.0)),
                domains: vec!["veh_domain".into()],
                ..PtpClock::default()
            },
            stack: HostStack {
                rx_processing: fixed_dist(1e-4),
                ..HostStack::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("mcu_actuator", mcu_actuator);

    // 5. Aux Master MCU: Domain B Grandmaster, sends periodic status on VLAN 200 to logger_pc.eth1.
    let mcu_aux_gm = Mcu {
        cores: Some(2),
        station: EndStation {
            grandmaster_capable: true,
            eth: eth_port("eth", AUX_GM_MAC, vec![200]),
            clock: PtpClock {
                drift_ppm: Some(-20.0),
                start_offset_s: Some(ms(2.0)),
                domains: vec!["aux_domain".into()],
                ..PtpClock::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("mcu_aux_gm", mcu_aux_gm);

    // 6. Core L2/TSN Switch: TimeAware bridge with VLANs 100, 200, 300.
    let mut sw_core = Bridge::with_ports(6);
    sw_core.kind = BridgeKind::TimeAware;
    sw_core.unknown_multicast = UnknownMulticast::Drop;
    sw_core.fabric_latency = fixed_dist(1.5e-6);
    sw_core.clock = PtpClock {
        drift_ppm: Some(-8.0),
        start_offset_s: Some(us(20.0)),
        ..PtpClock::default()
    };
    for (i, vlans) in [
        (0, vec![100, 200, 300]), // p1 -> ecu_perception.eth0
        (1, vec![100, 200, 300]), // p2 -> ecu_fusion.eth
        (2, vec![100, 300]),      // p3 -> logger_pc.eth0
        (3, vec![100, 200]),      // p4 -> logger_pc.eth1
        (4, vec![200, 300]),      // p5 -> mcu_actuator.eth1
        (5, vec![200]),           // p6 -> mcu_aux_gm.eth
    ] {
        sw_core.ports[i].vlans = vlans;
        sw_core.ports[i].link_speed_bps = gbps(1.0);
    }
    sw_core.l2 = Some(L2Forwarding {
        vlans: BTreeMap::from([
            (100, vlan_domain(100, &["p1", "p2", "p3", "p4"])),
            (200, vlan_domain(200, &["p1", "p2", "p4", "p5", "p6"])),
            (300, vlan_domain(300, &["p1", "p2", "p3", "p5"])),
        ]),
        static_entries: vec![
            StaticMacEntry {
                fid: 200,
                mac: FUSION_MAC,
                port: "p2".into(),
            },
            StaticMacEntry {
                fid: 200,
                mac: ACT_ETH1_MAC,
                port: "p5".into(),
            },
            StaticMacEntry {
                fid: 200,
                mac: LOG1_MAC,
                port: "p4".into(),
            },
            StaticMacEntry {
                fid: 300,
                mac: LOG0_MAC,
                port: "p3".into(),
            },
        ],
        static_groups: vec![
            StaticGroupEntry {
                fid: 100,
                mac: CAM_LOG_MCAST_MAC,
                ports: vec!["p3".into(), "p4".into()],
            },
            StaticGroupEntry {
                fid: 100,
                mac: FUSION_LOG_MCAST_MAC,
                ports: vec!["p3".into()],
            },
        ],
        ..L2Forwarding::default()
    });
    net.add_node("sw_core", sw_core);

    // Physical links
    net.connect("l_perc_sw", ("ecu_perception", "eth0"), ("sw_core", "p1"))
        .propagation_delay_s = ns(30.0);
    net.connect("l_fusion_sw", ("ecu_fusion", "eth"), ("sw_core", "p2"))
        .propagation_delay_s = ns(30.0);
    net.connect("l_sw_log0", ("sw_core", "p3"), ("logger_pc", "eth0"))
        .propagation_delay_s = ns(40.0);
    net.connect("l_sw_log1", ("sw_core", "p4"), ("logger_pc", "eth1"))
        .propagation_delay_s = ns(40.0);
    net.connect("l_sw_act", ("sw_core", "p5"), ("mcu_actuator", "eth1"))
        .propagation_delay_s = ns(35.0);
    net.connect("l_aux_sw", ("mcu_aux_gm", "eth"), ("sw_core", "p6"))
        .propagation_delay_s = ns(35.0);
    net.connect(
        "l_perc_act_gptp",
        ("ecu_perception", "eth1"),
        ("mcu_actuator", "eth0"),
    )
    .propagation_delay_s = ns(25.0);

    // 4 staggered MIPI CSI-2 cameras -> ecu_perception (csi0..csi3)
    let cameras = [
        ("cam_front", "sensor_front", "csi0", 0.0),
        ("cam_rear", "sensor_rear", "csi1", 1.0 / 120.0),
        ("cam_left", "sensor_left", "csi2", 2.0 / 120.0),
        ("cam_right", "sensor_right", "csi3", 3.0 / 120.0),
    ];
    for (ch_name, cam_name, csi_port, phase_s) in cameras {
        net.mipi_channel(MipiChannelSpec {
            name: ch_name.into(),
            camera: cam_name.into(),
            ecu: "ecu_perception".into(),
            port: csi_port.into(),
            virtual_channel: 0,
            lanes: 4,
            lane_rate_bps: gbps(1.5),
            frame_rate_hz: Hertz(30.0),
            phase_s: Seconds(phase_s),
            active_fraction: 0.8,
            bytes_per_frame: Bytes(2_073_600.0),
            rx_fifo_bytes: Some(mib(4.0)),
            sync: FrameSync::FreeRunning,
            drift_ppm: None,
        });
    }

    // Streams from ecu_perception (triggered by the 4 MIPI pipelines)
    for (name, listener) in [
        ("cam_log_eth0", "logger_pc.eth0"),
        ("cam_log_eth1", "logger_pc.eth1"),
    ] {
        let s = net.stream(name, "ecu_perception.eth0", listener);
        s.criticality = Criticality::Sensing;
        s.group = Some("cam_log".into());
        s.group_mac = Some(CAM_LOG_MCAST_MAC);
        s.bytes_per_frame = Some(kib(16.0));
        s.deadline_s = Some(ms(5.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0 / 120.0)),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(100),
            pcp: 2,
            ..Packetization::default()
        });
    }

    let perc_objects = net.stream("perc_objects", "ecu_perception.eth0", "ecu_fusion.eth");
    perc_objects.criticality = Criticality::Sensing;
    perc_objects.bytes_per_frame = Some(kib(2.0));
    perc_objects.deadline_s = Some(ms(2.0));
    perc_objects.release = Some(Release {
        period_s: Some(Seconds(1.0 / 120.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    perc_objects.packetization = Some(Packetization {
        vlan_tagged: true,
        vid: Some(200),
        pcp: 5,
        ..Packetization::default()
    });

    // Streams from ecu_fusion (triggered by EthStream `perc_objects`)
    let ctrl_cmd = net.stream("ctrl_cmd", "ecu_fusion.eth", "mcu_actuator.eth1");
    ctrl_cmd.criticality = Criticality::Control;
    ctrl_cmd.bytes_per_frame = Some(Bytes(512.0));
    ctrl_cmd.deadline_s = Some(ms(1.0));
    ctrl_cmd.release = Some(Release {
        period_s: Some(Seconds(1.0 / 120.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    ctrl_cmd.packetization = Some(Packetization {
        vlan_tagged: true,
        vid: Some(200),
        pcp: 6,
        ..Packetization::default()
    });

    let fusion_log = net.stream("fusion_log", "ecu_fusion.eth", "logger_pc.eth0");
    fusion_log.criticality = Criticality::Sensing;
    fusion_log.group = Some("fusion_log".into());
    fusion_log.group_mac = Some(FUSION_LOG_MCAST_MAC);
    fusion_log.bytes_per_frame = Some(kib(2.0));
    fusion_log.deadline_s = Some(ms(5.0));
    fusion_log.release = Some(Release {
        period_s: Some(Seconds(1.0 / 120.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    fusion_log.packetization = Some(Packetization {
        vlan_tagged: true,
        vid: Some(100),
        pcp: 2,
        ..Packetization::default()
    });

    // Periodic unicast health/status streams
    for (name, talker, listener, vid, phase_s) in [
        (
            "health_perc",
            "ecu_perception.eth0",
            "logger_pc.eth0",
            300,
            0.005,
        ),
        (
            "health_fusion",
            "ecu_fusion.eth",
            "logger_pc.eth0",
            300,
            0.015,
        ),
        (
            "health_actuator",
            "mcu_actuator.eth1",
            "logger_pc.eth0",
            300,
            0.025,
        ),
        ("health_aux", "mcu_aux_gm.eth", "logger_pc.eth1", 200, 0.035),
    ] {
        let h = net.stream(name, talker, listener);
        h.criticality = Criticality::Management;
        h.bytes_per_frame = Some(Bytes(256.0));
        h.deadline_s = Some(ms(10.0));
        h.release = Some(Release {
            period_s: Some(ms(50.0)),
            phase_s: Seconds(phase_s),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        h.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(vid),
            pcp: 1,
            ..Packetization::default()
        });
    }

    // Reactive ECU pipelines
    for (ch_name, _, _, _) in cameras {
        net.pipeline(PipelineSpec {
            name: format!("pipe_{ch_name}"),
            ecu: "ecu_perception".into(),
            trigger: PipelineTrigger::MipiChannel {
                channel: ch_name.into(),
            },
            processing_delay: fixed_dist(2e-3),
            decimation: 1,
            max_in_flight: Some(2),
            emits: vec!["cam_log_eth0".into(), "perc_objects".into()],
        });
    }

    net.pipeline(PipelineSpec {
        name: "pipe_fusion".into(),
        ecu: "ecu_fusion".into(),
        trigger: PipelineTrigger::EthStream {
            stream: "perc_objects".into(),
        },
        processing_delay: fixed_dist(1.5e-3),
        decimation: 1,
        max_in_flight: Some(2),
        emits: vec!["ctrl_cmd".into(), "fusion_log".into()],
    });

    // Dual-domain gPTP configuration
    net.gptp = GptpDomain {
        name: "veh_domain".into(),
        grandmaster: Some("ecu_fusion".into()),
        time_source: TimeSource::External,
        profile: GptpProfile {
            domain_number: 0,
            log_sync_interval: -4,
            ..GptpProfile::automotive()
        },
        sync_links: vec![
            sync_link("l_fusion_sw", "ecu_fusion"),
            sync_link("l_perc_sw", "sw_core"),
            sync_link("l_sw_log0", "sw_core"),
            sync_link("l_perc_act_gptp", "ecu_perception"),
        ],
        ..GptpDomain::default()
    };

    net.other_domains.push(GptpDomain {
        name: "aux_domain".into(),
        grandmaster: Some("mcu_aux_gm".into()),
        profile: GptpProfile {
            domain_number: 1,
            log_sync_interval: -4,
            ..GptpProfile::automotive().in_domain(1)
        },
        sync_links: vec![
            sync_link("l_aux_sw", "mcu_aux_gm"),
            sync_link("l_sw_log1", "sw_core"),
        ],
        ..GptpDomain::default()
    });

    // Requirements
    net.satisfy(
        "SyncVehDomain",
        "veh_domain",
        RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: Seconds(1.5),
        },
    );
    net.satisfy(
        "SyncAuxDomain",
        "aux_domain",
        RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: Seconds(1.5),
        },
    );
    net.satisfy(
        "CamLogEth0Deadline",
        "cam_log_eth0",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 0.0,
        },
    );
    net.satisfy(
        "CamLogEth1Deadline",
        "cam_log_eth1",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 0.0,
        },
    );
    net.satisfy(
        "FusionLogDeadline",
        "fusion_log",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 0.0,
        },
    );
    net.satisfy(
        "CtrlCmdDeadline",
        "ctrl_cmd",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 0.0,
        },
    );

    net.sim.duration_s = Seconds(3.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Events;
    net
}

sysml_net::sysml_checks!(model);
