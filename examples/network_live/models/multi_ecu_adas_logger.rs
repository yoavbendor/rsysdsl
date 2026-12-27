//! 2-Switch, 3-ECU, 2-MCU, 3-Port Dual-Clock Logger PC ADAS Architecture.
//!
//! - `sw_front` & `sw_rear`: `TimeAware` L2 bridges connected by a 2.5 Gbps trunk carrying
//!   VLANs 100 (multicast logging), 200 (unicast perception/control), 300 (health), and 400 (aux diag).
//! - `ecu_front`: 2 MIPI CSI-2 cameras @ 30 fps (`DomainClock` synced) + `Periodic` 30 fps ISP
//!   pipeline emitting VLAN 100 multicast logging (`front_log`) + VLAN 200 perception (`perc_front`).
//! - `ecu_rear`: 2 MIPI CSI-2 cameras @ 20 fps (`DomainClock` synced) + `Periodic` 20 fps ISP
//!   pipeline emitting VLAN 100 multicast logging (`rear_log`) + VLAN 200 perception (`perc_rear`).
//! - `ecu_central`: Domain A (`veh_domain`) Grandmaster + `Periodic` 18 fps fusion pipeline
//!   collecting `perc_front` and `perc_rear` -> VLAN 200 control (`ctrl_chassis`) + VLAN 100
//!   multicast fused logging (`fusion_log`) + VLAN 300 periodic health (`health_central`).
//! - `mcu_chassis`: gPTP slave in `veh_domain`, receives VLAN 200 control, emits 10 fps VLAN 300
//!   health (`health_chassis`) to `logger_pc.eth0`.
//! - `mcu_time_aux`: gPTP Grandmaster for Domain B (`aux_domain`, `TimeSource::External`), emits
//!   9 fps VLAN 400 diagnostics (`diag_aux`) to `logger_pc.eth2`.
//! - `logger_pc`: 3 Ethernet ports (`eth0` VLAN `[100, 300]` locked to `veh_domain`, `eth1` VLAN
//!   `[100]` redundant multicast port, `eth2` VLAN `[400]` with `PortClock` `clock_aux` locked to
//!   `aux_domain`, plus NVMe `HostStack` RX sink budget).

use std::collections::BTreeMap;

use sysml_net::net::{
    gbps, kib, mbps, mib, ms, ns, us, BitsPerSecond, Bridge, BridgeKind, Bytes, Criticality, Dist,
    DistKind, Ecu, EndStation, EthPort, FrameSync, GptpDomain, GptpProfile, GptpSyncLink, Hertz,
    HostStack, L2Forwarding, Mcu, MipiChannelSpec, Network, Packetization, PipelineInput,
    PipelineSpec, PipelineTrigger, PortClock, PtpClock, Release, RequirementKind, Seconds,
    StaticGroupEntry, StaticMacEntry, TimeSource, TraceLevel, TxPattern, UnknownMulticast,
    VlanDomain,
};

const FRONT_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x61, 0x00, 0x01];
const REAR_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x62, 0x00, 0x01];
const CENTRAL_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x63, 0x00, 0x01];
const CHASSIS_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x64, 0x00, 0x01];
const AUX_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x65, 0x00, 0x01];
const LOG0_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x60, 0x00, 0x01];
const LOG1_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x60, 0x00, 0x02];
const LOG2_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x60, 0x00, 0x03];

const FRONT_LOG_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x02, 0x00, 0x01];
const REAR_LOG_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x02, 0x00, 0x02];
const FUSION_LOG_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x02, 0x00, 0x03];

fn eth_port(name: &str, mac: [u8; 6], vlans: Vec<u16>, speed_bps: f64) -> EthPort {
    EthPort {
        name: name.into(),
        mac: Some(mac),
        vlans,
        link_speed_bps: BitsPerSecond(speed_bps),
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
    let mut net = Network::new("multi_ecu_adas_logger");

    // 1. Front Perception ECU: 2 MIPI CSI-2 cameras @ 30 fps
    let ecu_front = Ecu {
        cores: Some(4),
        station: EndStation {
            eth: eth_port("eth", FRONT_MAC, vec![100, 200, 300], 1e9),
            clock: PtpClock {
                drift_ppm: Some(-18.0),
                start_offset_s: Some(us(60.0)),
                domains: vec!["veh_domain".into()],
                ..PtpClock::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("ecu_front", ecu_front);

    // 2. Rear Perception ECU: 2 MIPI CSI-2 cameras @ 20 fps
    let ecu_rear = Ecu {
        cores: Some(4),
        station: EndStation {
            eth: eth_port("eth", REAR_MAC, vec![100, 200, 300], 1e9),
            clock: PtpClock {
                drift_ppm: Some(22.0),
                start_offset_s: Some(us(-75.0)),
                domains: vec!["veh_domain".into()],
                ..PtpClock::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("ecu_rear", ecu_rear);

    // 3. Central Fusion ECU: Domain A (veh_domain) Grandmaster, 18 fps fusion pipeline
    let ecu_central = Ecu {
        cores: Some(8),
        station: EndStation {
            grandmaster_capable: true,
            eth: eth_port("eth", CENTRAL_MAC, vec![100, 200, 300], 1e9),
            clock: PtpClock {
                drift_ppm: Some(10.0),
                start_offset_s: Some(Seconds(0.0)),
                domains: vec!["veh_domain".into()],
                ..PtpClock::default()
            },
            stack: HostStack {
                rx_processing: fixed_dist(1.5e-4),
                ..HostStack::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("ecu_central", ecu_central);

    // 4. Chassis Actuator MCU: gPTP slave in veh_domain
    let mcu_chassis = Mcu {
        cores: Some(2),
        station: EndStation {
            eth: eth_port("eth", CHASSIS_MAC, vec![200, 300], 1e9),
            clock: PtpClock {
                drift_ppm: Some(-24.0),
                start_offset_s: Some(us(90.0)),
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
    net.add_node("mcu_chassis", mcu_chassis);

    // 5. Aux Timing MCU: Domain B (aux_domain) Grandmaster with External reference
    let mcu_time_aux = Mcu {
        cores: Some(2),
        station: EndStation {
            grandmaster_capable: true,
            eth: eth_port("eth", AUX_MAC, vec![400], 1e9),
            clock: PtpClock {
                drift_ppm: Some(-15.0),
                start_offset_s: Some(ms(2.0)),
                domains: vec!["aux_domain".into()],
                ..PtpClock::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("mcu_time_aux", mcu_time_aux);

    // 6. 3-Port Dual-Clock Logger PC with NVMe HostStack RX sink budget
    let logger_pc = EndStation {
        eth: eth_port("eth0", LOG0_MAC, vec![100, 300], 1e9),
        other_ports: vec![
            eth_port("eth1", LOG1_MAC, vec![100], 1e9),
            eth_port("eth2", LOG2_MAC, vec![400], 1e9),
        ],
        time_domain: Some("veh_domain".into()),
        clock: PtpClock {
            drift_ppm: Some(12.0),
            start_offset_s: Some(us(-50.0)),
            domains: vec!["veh_domain".into()],
            ..PtpClock::default()
        },
        other_clocks: vec![PortClock {
            name: "clock_aux".into(),
            port: "eth2".into(),
            clock: PtpClock {
                drift_ppm: Some(-28.0),
                start_offset_s: Some(us(-120.0)),
                domains: vec!["aux_domain".into()],
                ..PtpClock::default()
            },
        }],
        stack: HostStack {
            rx_sink_rate_bps: Some(mbps(500.0)),
            rx_sink_buffer_b: Some(kib(512.0)),
            ..HostStack::default()
        },
        ..EndStation::default()
    };
    net.add_node("logger_pc", logger_pc);

    // 7. Front Zone Switch (`sw_front`): TimeAware L2 bridge with 2.5 Gbps trunk on p4
    let mut sw_front = Bridge::with_ports(4);
    sw_front.kind = BridgeKind::TimeAware;
    sw_front.unknown_multicast = UnknownMulticast::Drop;
    sw_front.fabric_latency = fixed_dist(1.5e-6);
    sw_front.egress.queue_capacity_b = Some(kib(512.0));
    sw_front.clock = PtpClock {
        drift_ppm: Some(-8.0),
        start_offset_s: Some(us(30.0)),
        domains: vec!["veh_domain".into()],
        ..PtpClock::default()
    };
    for (i, vlans, speed) in [
        (0, vec![100, 200, 300], 1e9),        // p1 -> ecu_front.eth
        (1, vec![100, 200, 300], 1e9),        // p2 -> ecu_central.eth
        (2, vec![200, 300], 1e9),             // p3 -> mcu_chassis.eth
        (3, vec![100, 200, 300, 400], 2.5e9), // p4 -> trunk to sw_rear.p4
    ] {
        sw_front.ports[i].vlans = vlans;
        sw_front.ports[i].link_speed_bps = BitsPerSecond(speed);
    }
    sw_front.l2 = Some(L2Forwarding {
        vlans: BTreeMap::from([
            (100, vlan_domain(100, &["p1", "p2", "p4"])),
            (200, vlan_domain(200, &["p1", "p2", "p3", "p4"])),
            (300, vlan_domain(300, &["p2", "p3", "p4"])),
            (400, vlan_domain(400, &["p4"])),
        ]),
        static_entries: vec![
            StaticMacEntry {
                fid: 200,
                mac: CENTRAL_MAC,
                port: "p2".into(),
            },
            StaticMacEntry {
                fid: 200,
                mac: CHASSIS_MAC,
                port: "p3".into(),
            },
            StaticMacEntry {
                fid: 300,
                mac: LOG0_MAC,
                port: "p4".into(),
            },
        ],
        static_groups: vec![
            StaticGroupEntry {
                fid: 100,
                mac: FRONT_LOG_MCAST,
                ports: vec!["p4".into()],
            },
            StaticGroupEntry {
                fid: 100,
                mac: FUSION_LOG_MCAST,
                ports: vec!["p4".into()],
            },
        ],
        ..L2Forwarding::default()
    });
    net.add_node("sw_front", sw_front);

    // 8. Rear Zone Switch (`sw_rear`): TimeAware L2 bridge with 2.5 Gbps trunk on p4
    let mut sw_rear = Bridge::with_ports(6);
    sw_rear.kind = BridgeKind::TimeAware;
    sw_rear.unknown_multicast = UnknownMulticast::Drop;
    sw_rear.fabric_latency = fixed_dist(1.5e-6);
    sw_rear.egress.queue_capacity_b = Some(kib(512.0));
    sw_rear.clock = PtpClock {
        drift_ppm: Some(14.0),
        start_offset_s: Some(us(-40.0)),
        domains: vec!["veh_domain".into(), "aux_domain".into()],
        ..PtpClock::default()
    };
    for (i, vlans, speed) in [
        (0, vec![100, 200, 300], 1e9),        // p1 -> ecu_rear.eth
        (1, vec![400], 1e9),                  // p2 -> mcu_time_aux.eth
        (2, vec![100, 300], 1e9),             // p3 -> logger_pc.eth0
        (3, vec![100, 200, 300, 400], 2.5e9), // p4 -> trunk from sw_front.p4
        (4, vec![100], 1e9),                  // p5 -> logger_pc.eth1 (redundant mcast)
        (5, vec![400], 1e9),                  // p6 -> logger_pc.eth2 (aux_domain diag)
    ] {
        sw_rear.ports[i].vlans = vlans;
        sw_rear.ports[i].link_speed_bps = BitsPerSecond(speed);
    }
    sw_rear.l2 = Some(L2Forwarding {
        vlans: BTreeMap::from([
            (100, vlan_domain(100, &["p1", "p3", "p4", "p5"])),
            (200, vlan_domain(200, &["p1", "p4"])),
            (300, vlan_domain(300, &["p3", "p4"])),
            (400, vlan_domain(400, &["p2", "p4", "p6"])),
        ]),
        static_entries: vec![
            StaticMacEntry {
                fid: 200,
                mac: CENTRAL_MAC,
                port: "p4".into(),
            },
            StaticMacEntry {
                fid: 300,
                mac: LOG0_MAC,
                port: "p3".into(),
            },
            StaticMacEntry {
                fid: 400,
                mac: LOG2_MAC,
                port: "p6".into(),
            },
        ],
        static_groups: vec![
            StaticGroupEntry {
                fid: 100,
                mac: FRONT_LOG_MCAST,
                ports: vec!["p3".into(), "p5".into()],
            },
            StaticGroupEntry {
                fid: 100,
                mac: REAR_LOG_MCAST,
                ports: vec!["p3".into(), "p5".into()],
            },
            StaticGroupEntry {
                fid: 100,
                mac: FUSION_LOG_MCAST,
                ports: vec!["p3".into(), "p5".into()],
            },
        ],
        ..L2Forwarding::default()
    });
    net.add_node("sw_rear", sw_rear);

    // Physical links
    net.connect("l_front_swf", ("ecu_front", "eth"), ("sw_front", "p1"))
        .propagation_delay_s = ns(25.0);
    net.connect("l_central_swf", ("ecu_central", "eth"), ("sw_front", "p2"))
        .propagation_delay_s = ns(20.0);
    net.connect("l_chassis_swf", ("mcu_chassis", "eth"), ("sw_front", "p3"))
        .propagation_delay_s = ns(30.0);
    net.connect("l_trunk", ("sw_front", "p4"), ("sw_rear", "p4"))
        .propagation_delay_s = ns(50.0);
    net.connect("l_rear_swr", ("ecu_rear", "eth"), ("sw_rear", "p1"))
        .propagation_delay_s = ns(25.0);
    net.connect("l_aux_swr", ("mcu_time_aux", "eth"), ("sw_rear", "p2"))
        .propagation_delay_s = ns(25.0);
    net.connect("l_swr_log0", ("sw_rear", "p3"), ("logger_pc", "eth0"))
        .propagation_delay_s = ns(35.0);
    net.connect("l_swr_log1", ("sw_rear", "p5"), ("logger_pc", "eth1"))
        .propagation_delay_s = ns(35.0);
    net.connect("l_swr_log2", ("sw_rear", "p6"), ("logger_pc", "eth2"))
        .propagation_delay_s = ns(35.0);

    // 4 MIPI CSI-2 cameras (2 @ 30 fps on ecu_front, 2 @ 20 fps on ecu_rear), DomainClock synced
    for (ch_name, cam_name, ecu_name, port, fps) in [
        ("cam_front_left", "sensor_fl", "ecu_front", "csi0", 30.0),
        ("cam_front_right", "sensor_fr", "ecu_front", "csi1", 30.0),
        ("cam_rear_left", "sensor_rl", "ecu_rear", "csi0", 20.0),
        ("cam_rear_right", "sensor_rr", "ecu_rear", "csi1", 20.0),
    ] {
        net.mipi_channel(MipiChannelSpec {
            name: ch_name.into(),
            camera: cam_name.into(),
            ecu: ecu_name.into(),
            port: port.into(),
            virtual_channel: 0,
            lanes: 4,
            lane_rate_bps: gbps(1.5),
            frame_rate_hz: Hertz(fps),
            phase_s: Seconds(0.0),
            active_fraction: 0.5,
            bytes_per_frame: Bytes(2_073_600.0),
            rx_fifo_bytes: Some(mib(4.0)),
            sync: FrameSync::DomainClock {
                domain: Some("veh_domain".into()),
            },
            drift_ppm: None,
        });
    }

    // VLAN 100 multicast logging streams (replicated to logger_pc.eth0 & redundant logger_pc.eth1)
    for (base, talker, mac, fps, bytes) in [
        (
            "front_log",
            "ecu_front.eth",
            FRONT_LOG_MCAST,
            30.0,
            16_384.0,
        ),
        ("rear_log", "ecu_rear.eth", REAR_LOG_MCAST, 20.0, 16_384.0),
        (
            "fusion_log",
            "ecu_central.eth",
            FUSION_LOG_MCAST,
            18.0,
            4_096.0,
        ),
    ] {
        for (suffix, listener) in [("eth0", "logger_pc.eth0"), ("eth1", "logger_pc.eth1")] {
            let name = format!("{base}_{suffix}");
            let s = net.stream(&name, talker, listener);
            s.criticality = Criticality::Sensing;
            s.group = Some(base.into());
            s.group_mac = Some(mac);
            s.bytes_per_frame = Some(Bytes(bytes));
            s.deadline_s = Some(ms(5.0));
            s.release = Some(Release {
                period_s: Some(Seconds(1.0 / fps)),
                pattern: TxPattern::SingleBurst,
                ..Release::default()
            });
            s.packetization = Some(Packetization {
                vlan_tagged: true,
                vid: Some(100),
                pcp: 2,
                ..Packetization::default()
            });
            net.satisfy(
                &format!("{name}Delivered"),
                &name,
                RequirementKind::StreamDeadline {
                    max_loss_ratio: 0.0,
                },
            );
        }
    }

    // VLAN 200 unicast perception -> ecu_central
    for (name, talker, fps) in [
        ("perc_front", "ecu_front.eth", 30.0),
        ("perc_rear", "ecu_rear.eth", 20.0),
    ] {
        let s = net.stream(name, talker, "ecu_central.eth");
        s.criticality = Criticality::Sensing;
        s.bytes_per_frame = Some(kib(2.0));
        s.deadline_s = Some(ms(3.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0 / fps)),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(200),
            pcp: 5,
            ..Packetization::default()
        });
        net.satisfy(
            &format!("{name}Delivered"),
            name,
            RequirementKind::StreamDeadline {
                max_loss_ratio: 0.0,
            },
        );
    }

    // VLAN 200 unicast control -> mcu_chassis
    let ctrl_chassis = net.stream("ctrl_chassis", "ecu_central.eth", "mcu_chassis.eth");
    ctrl_chassis.criticality = Criticality::Control;
    ctrl_chassis.bytes_per_frame = Some(Bytes(512.0));
    ctrl_chassis.deadline_s = Some(ms(2.0));
    ctrl_chassis.release = Some(Release {
        period_s: Some(Seconds(1.0 / 18.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    ctrl_chassis.packetization = Some(Packetization {
        vlan_tagged: true,
        vid: Some(200),
        pcp: 6,
        ..Packetization::default()
    });
    net.satisfy(
        "ctrl_chassisDelivered",
        "ctrl_chassis",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 0.0,
        },
    );

    // VLAN 300 periodic health -> logger_pc.eth0
    for (name, talker, period_s, phase_s) in [
        ("health_central", "ecu_central.eth", 0.1, 0.01),
        ("health_chassis", "mcu_chassis.eth", 0.1, 0.02),
    ] {
        let h = net.stream(name, talker, "logger_pc.eth0");
        h.criticality = Criticality::Management;
        h.bytes_per_frame = Some(Bytes(256.0));
        h.deadline_s = Some(ms(10.0));
        h.release = Some(Release {
            period_s: Some(Seconds(period_s)),
            phase_s: Seconds(phase_s),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        h.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(300),
            pcp: 1,
            ..Packetization::default()
        });
        net.satisfy(
            &format!("{name}Delivered"),
            name,
            RequirementKind::StreamDeadline {
                max_loss_ratio: 0.0,
            },
        );
    }

    // VLAN 400 aux_domain diagnostics (9 fps) -> logger_pc.eth2
    let diag_aux = net.stream("diag_aux", "mcu_time_aux.eth", "logger_pc.eth2");
    diag_aux.criticality = Criticality::Management;
    diag_aux.bytes_per_frame = Some(Bytes(512.0));
    diag_aux.deadline_s = Some(ms(10.0));
    diag_aux.release = Some(Release {
        period_s: Some(Seconds(1.0 / 9.0)),
        phase_s: Seconds(0.0),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    diag_aux.packetization = Some(Packetization {
        vlan_tagged: true,
        vid: Some(400),
        pcp: 3,
        ..Packetization::default()
    });
    net.satisfy(
        "diag_auxDelivered",
        "diag_aux",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 0.0,
        },
    );

    // 3 Periodic ECU pipelines
    net.pipeline(PipelineSpec {
        name: "pipe_front_isp".into(),
        ecu: "ecu_front".into(),
        trigger: PipelineTrigger::Periodic {
            fps: Hertz(30.0),
            phase_s: Seconds(0.0),
            sync: FrameSync::DomainClock {
                domain: Some("veh_domain".into()),
            },
            inputs: vec![
                PipelineInput::MipiChannel {
                    channel: "cam_front_left".into(),
                },
                PipelineInput::MipiChannel {
                    channel: "cam_front_right".into(),
                },
            ],
            require_fresh_input: false,
        },
        processing_delay: fixed_dist(2e-3),
        decimation: 1,
        max_in_flight: Some(2),
        emits: vec!["front_log_eth0".into(), "perc_front".into()],
    });

    net.pipeline(PipelineSpec {
        name: "pipe_rear_isp".into(),
        ecu: "ecu_rear".into(),
        trigger: PipelineTrigger::Periodic {
            fps: Hertz(20.0),
            phase_s: Seconds(0.0),
            sync: FrameSync::DomainClock {
                domain: Some("veh_domain".into()),
            },
            inputs: vec![
                PipelineInput::MipiChannel {
                    channel: "cam_rear_left".into(),
                },
                PipelineInput::MipiChannel {
                    channel: "cam_rear_right".into(),
                },
            ],
            require_fresh_input: false,
        },
        processing_delay: fixed_dist(2e-3),
        decimation: 1,
        max_in_flight: Some(2),
        emits: vec!["rear_log_eth0".into(), "perc_rear".into()],
    });

    net.pipeline(PipelineSpec {
        name: "pipe_central_fusion".into(),
        ecu: "ecu_central".into(),
        trigger: PipelineTrigger::Periodic {
            fps: Hertz(18.0),
            phase_s: Seconds(0.0),
            sync: FrameSync::DomainClock {
                domain: Some("veh_domain".into()),
            },
            inputs: vec![
                PipelineInput::EthStream {
                    stream: "perc_front".into(),
                },
                PipelineInput::EthStream {
                    stream: "perc_rear".into(),
                },
            ],
            require_fresh_input: false,
        },
        processing_delay: fixed_dist(1.5e-3),
        decimation: 1,
        max_in_flight: Some(2),
        emits: vec!["ctrl_chassis".into(), "fusion_log_eth0".into()],
    });

    // Dual-domain gPTP configuration
    net.gptp = GptpDomain {
        name: "veh_domain".into(),
        grandmaster: Some("ecu_central".into()),
        time_source: TimeSource::External,
        profile: GptpProfile {
            domain_number: 0,
            log_sync_interval: -4,
            ..GptpProfile::automotive()
        },
        sync_links: vec![
            sync_link("l_central_swf", "ecu_central"),
            sync_link("l_front_swf", "sw_front"),
            sync_link("l_chassis_swf", "sw_front"),
            sync_link("l_trunk", "sw_front"),
            sync_link("l_rear_swr", "sw_rear"),
            sync_link("l_swr_log0", "sw_rear"),
        ],
        ..GptpDomain::default()
    };

    net.other_domains.push(GptpDomain {
        name: "aux_domain".into(),
        grandmaster: Some("mcu_time_aux".into()),
        time_source: TimeSource::External,
        profile: GptpProfile {
            domain_number: 1,
            log_sync_interval: -4,
            ..GptpProfile::automotive().in_domain(1)
        },
        sync_links: vec![
            sync_link("l_aux_swr", "mcu_time_aux"),
            sync_link("l_swr_log2", "sw_rear"),
        ],
        ..GptpDomain::default()
    });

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

    net.sim.duration_s = Seconds(3.015);
    net.sim.warmup_s = ms(500.0);
    net.sim.trace_level = TraceLevel::Events;
    net
}

sysml_net::sysml_checks!(model);
