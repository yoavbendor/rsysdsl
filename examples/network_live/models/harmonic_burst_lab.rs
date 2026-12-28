//! 6-FPS Harmonic System Burst Lab (`9, 10, 18, 20, 30, 36 fps`).
//!
//! Demonstrates correlated bursts when MIPI CSI-2 cameras and periodic ECU pipelines
//! synchronize their frame schedules to a common gPTP / external sync clock (`t = 1.0 s`, `2.0 s`),
//! and lets tests compare `synced + aligned` vs `synced + staggered` vs `free-running`:
//! - 4 MIPI CSI-2 cameras: `cam_30` @ 30 fps & `cam_36` @ 36 fps -> `ecu_vision`;
//!   `cam_18` @ 18 fps & `cam_20` @ 20 fps -> `ecu_fusion`.
//! - 3 ECUs running periodic pipelines across all 6 FPS (`30, 36` on `ecu_vision`;
//!   `18, 20` on `ecu_fusion`; `9, 10` on `ecu_planner` collecting perception streams).
//! - Core `TimeAware` L2 switch (`sw_core`) with VLAN 100 (multicast logging),
//!   VLAN 200 (unicast inter-ECU perception & control), VLAN 300 (unicast health).
//! - `logger_pc` receiving VLAN 100 multicast logging + VLAN 300 health with a realistic
//!   `HostStack` RX sink budget, and `mcu_ctrl` receiving VLAN 200 unicast control.

use std::collections::BTreeMap;

use sysml_net::net::{
    gbps, kib, mbps, mib, ms, ns, us, Bridge, BridgeKind, Bytes, Criticality, Dist, DistKind, Ecu,
    EndStation, EthPort, FrameSync, GptpDomain, GptpProfile, GptpSyncLink, Hertz, HostStack,
    L2Forwarding, Mcu, MipiChannelSpec, Network, Packetization, PipelineInput, PipelineSpec,
    PipelineTrigger, PtpClock, Release, RequirementKind, Seconds, StaticGroupEntry, StaticMacEntry,
    TimeSource, TraceLevel, TxPattern, UnknownMulticast, VlanDomain,
};

const VIS_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x51, 0x00, 0x01];
const FUS_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x52, 0x00, 0x01];
const PLAN_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x53, 0x00, 0x01];
const LOG_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x54, 0x00, 0x01];
const MCU_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x55, 0x00, 0x01];

const LOG_VIS_30_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x01, 0x1e];
const LOG_VIS_36_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x01, 0x24];
const LOG_FUS_18_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x01, 0x12];
const LOG_FUS_20_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x01, 0x14];
const LOG_PLAN_9_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x01, 0x09];
const LOG_PLAN_10_MCAST: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x01, 0x0a];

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

/// Clock-synced, zero-phase configuration showcasing the `t = 1.0 s` / `2.0 s` 6-FPS harmonic burst.
pub fn model() -> Network {
    model_with_sync(true, false)
}

/// Build the 6-FPS Harmonic System Burst Lab in any sync/stagger mode:
/// - `synced = true, staggered = false`: gPTP `DomainClock` synced, `phase_s = 0.0` (aligned burst)
/// - `synced = true, staggered = true`: gPTP `DomainClock` synced with staggered phases
/// - `synced = false`: `FrameSync::FreeRunning` with realistic crystal offsets & drift
pub fn model_with_sync(synced: bool, staggered: bool) -> Network {
    let mut net = Network::new("harmonic_burst_lab");

    let frame_sync = if synced {
        FrameSync::DomainClock {
            domain: Some("veh_domain".into()),
        }
    } else {
        FrameSync::FreeRunning
    };

    // 1. Vision ECU (30 & 36 fps MIPI cameras + periodic pipelines)
    let ecu_vision = Ecu {
        cores: Some(4),
        station: EndStation {
            eth: eth_port("eth", VIS_MAC, vec![100, 200, 300]),
            clock: PtpClock {
                drift_ppm: Some(-25.0),
                start_offset_s: Some(ms(4.0)),
                domains: vec!["veh_domain".into()],
                ..PtpClock::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("ecu_vision", ecu_vision);

    // 2. Fusion ECU (18 & 20 fps MIPI cameras + periodic pipelines)
    let ecu_fusion = Ecu {
        cores: Some(4),
        station: EndStation {
            eth: eth_port("eth", FUS_MAC, vec![100, 200, 300]),
            clock: PtpClock {
                drift_ppm: Some(30.0),
                start_offset_s: Some(ms(-7.0)),
                domains: vec!["veh_domain".into()],
                ..PtpClock::default()
            },
            ..EndStation::default()
        },
    };
    net.add_node("ecu_fusion", ecu_fusion);

    // 3. Planner ECU (9 & 10 fps periodic pipelines collecting Ethernet perception streams)
    let ecu_planner = Ecu {
        cores: Some(4),
        station: EndStation {
            eth: eth_port("eth", PLAN_MAC, vec![100, 200, 300]),
            clock: PtpClock {
                drift_ppm: Some(15.0),
                start_offset_s: Some(ms(11.0)),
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
    net.add_node("ecu_planner", ecu_planner);

    // 4. Logger PC receiving VLAN 100 multicast logging + VLAN 300 health
    let logger_pc = EndStation {
        eth: eth_port("eth", LOG_MAC, vec![100, 300]),
        time_domain: Some("veh_domain".into()),
        clock: PtpClock {
            drift_ppm: Some(8.0),
            start_offset_s: Some(us(-40.0)),
            domains: vec!["veh_domain".into()],
            ..PtpClock::default()
        },
        stack: HostStack {
            rx_sink_rate_bps: Some(mbps(250.0)),
            rx_sink_buffer_b: Some(kib(512.0)),
            ..HostStack::default()
        },
        ..EndStation::default()
    };
    net.add_node("logger_pc", logger_pc);

    // 5. Control MCU receiving VLAN 200 unicast control
    let mcu_ctrl = Mcu {
        cores: Some(2),
        station: EndStation {
            eth: eth_port("eth", MCU_MAC, vec![200, 300]),
            clock: PtpClock {
                drift_ppm: Some(-18.0),
                start_offset_s: Some(us(60.0)),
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
    net.add_node("mcu_ctrl", mcu_ctrl);

    // 6. Core TimeAware L2 Switch (veh_domain Grandmaster with External TimeSource)
    let mut sw_core = Bridge::with_ports(5);
    sw_core.kind = BridgeKind::TimeAware;
    sw_core.grandmaster_capable = true;
    sw_core.unknown_multicast = UnknownMulticast::Drop;
    sw_core.fabric_latency = fixed_dist(1.5e-6);
    sw_core.egress.queue_capacity_b = Some(kib(512.0));
    sw_core.clock = PtpClock {
        drift_ppm: Some(0.0),
        start_offset_s: Some(Seconds(0.0)),
        domains: vec!["veh_domain".into()],
        ..PtpClock::default()
    };
    for (i, vlans) in [
        (0, vec![100, 200, 300]), // p1 -> ecu_vision.eth
        (1, vec![100, 200, 300]), // p2 -> ecu_fusion.eth
        (2, vec![100, 200, 300]), // p3 -> ecu_planner.eth
        (3, vec![100, 300]),      // p4 -> logger_pc.eth
        (4, vec![200, 300]),      // p5 -> mcu_ctrl.eth
    ] {
        sw_core.ports[i].vlans = vlans;
        sw_core.ports[i].link_speed_bps = gbps(1.0);
    }
    sw_core.l2 = Some(L2Forwarding {
        vlans: BTreeMap::from([
            (100, vlan_domain(100, &["p1", "p2", "p3", "p4"])),
            (200, vlan_domain(200, &["p1", "p2", "p3", "p5"])),
            (300, vlan_domain(300, &["p1", "p2", "p3", "p4", "p5"])),
        ]),
        static_entries: vec![
            StaticMacEntry {
                fid: 200,
                mac: PLAN_MAC,
                port: "p3".into(),
            },
            StaticMacEntry {
                fid: 200,
                mac: MCU_MAC,
                port: "p5".into(),
            },
            StaticMacEntry {
                fid: 300,
                mac: LOG_MAC,
                port: "p4".into(),
            },
        ],
        static_groups: [
            LOG_VIS_30_MCAST,
            LOG_VIS_36_MCAST,
            LOG_FUS_18_MCAST,
            LOG_FUS_20_MCAST,
            LOG_PLAN_9_MCAST,
            LOG_PLAN_10_MCAST,
        ]
        .into_iter()
        .map(|mac| StaticGroupEntry {
            fid: 100,
            mac,
            ports: vec!["p4".into()],
        })
        .collect(),
        ..L2Forwarding::default()
    });
    net.add_node("sw_core", sw_core);

    // Physical links
    net.connect("l_vis_sw", ("ecu_vision", "eth"), ("sw_core", "p1"))
        .propagation_delay_s = ns(30.0);
    net.connect("l_fus_sw", ("ecu_fusion", "eth"), ("sw_core", "p2"))
        .propagation_delay_s = ns(30.0);
    net.connect("l_plan_sw", ("ecu_planner", "eth"), ("sw_core", "p3"))
        .propagation_delay_s = ns(30.0);
    net.connect("l_sw_log", ("sw_core", "p4"), ("logger_pc", "eth"))
        .propagation_delay_s = ns(40.0);
    net.connect("l_sw_mcu", ("sw_core", "p5"), ("mcu_ctrl", "eth"))
        .propagation_delay_s = ns(35.0);

    // Phase schedules (6 FPS: 30, 36, 18, 20, 9, 10)
    let phases_s = if staggered {
        [0.0, 0.004, 0.009, 0.014, 0.019, 0.024]
    } else {
        [0.0; 6]
    };

    // 4 MIPI CSI-2 cameras
    let mipi_specs = [
        (
            "cam_30",
            "sensor_30",
            "ecu_vision",
            "csi0",
            30.0,
            phases_s[0],
            -20.0,
        ),
        (
            "cam_36",
            "sensor_36",
            "ecu_vision",
            "csi1",
            36.0,
            phases_s[1],
            25.0,
        ),
        (
            "cam_18",
            "sensor_18",
            "ecu_fusion",
            "csi0",
            18.0,
            phases_s[2],
            -35.0,
        ),
        (
            "cam_20",
            "sensor_20",
            "ecu_fusion",
            "csi1",
            20.0,
            phases_s[3],
            40.0,
        ),
    ];
    for (ch_name, cam_name, ecu_name, csi_port, fps, phase_s, free_ppm) in mipi_specs {
        net.mipi_channel(MipiChannelSpec {
            name: ch_name.into(),
            camera: cam_name.into(),
            ecu: ecu_name.into(),
            port: csi_port.into(),
            virtual_channel: 0,
            lanes: 4,
            lane_rate_bps: gbps(1.5),
            frame_rate_hz: Hertz(fps),
            phase_s: Seconds(phase_s),
            active_fraction: 0.5,
            bytes_per_frame: Bytes(2_073_600.0),
            rx_fifo_bytes: Some(mib(4.0)),
            sync: frame_sync.clone(),
            drift_ppm: (!synced).then_some(free_ppm),
        });
    }

    // 6 VLAN 100 multicast logging streams -> logger_pc.eth
    let log_streams = [
        (
            "log_vis_30",
            "ecu_vision.eth",
            30.0,
            phases_s[0],
            LOG_VIS_30_MCAST,
        ),
        (
            "log_vis_36",
            "ecu_vision.eth",
            36.0,
            phases_s[1],
            LOG_VIS_36_MCAST,
        ),
        (
            "log_fus_18",
            "ecu_fusion.eth",
            18.0,
            phases_s[2],
            LOG_FUS_18_MCAST,
        ),
        (
            "log_fus_20",
            "ecu_fusion.eth",
            20.0,
            phases_s[3],
            LOG_FUS_20_MCAST,
        ),
        (
            "log_plan_9",
            "ecu_planner.eth",
            9.0,
            phases_s[4],
            LOG_PLAN_9_MCAST,
        ),
        (
            "log_plan_10",
            "ecu_planner.eth",
            10.0,
            phases_s[5],
            LOG_PLAN_10_MCAST,
        ),
    ];
    for (name, talker, fps, phase_s, mac) in log_streams {
        let s = net.stream(name, talker, "logger_pc.eth");
        s.criticality = Criticality::Sensing;
        s.group = Some(name.into());
        s.group_mac = Some(mac);
        s.bytes_per_frame = Some(Bytes(32_000.0));
        s.deadline_s = Some(ms(5.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0 / fps)),
            phase_s: Seconds(phase_s),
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
            name,
            RequirementKind::StreamDeadline {
                max_loss_ratio: 0.0,
            },
        );
    }

    // 4 VLAN 200 unicast inter-ECU perception streams -> ecu_planner.eth
    let perc_streams = [
        ("perc_vis_30", "ecu_vision.eth", 30.0, phases_s[0]),
        ("perc_vis_36", "ecu_vision.eth", 36.0, phases_s[1]),
        ("perc_fus_18", "ecu_fusion.eth", 18.0, phases_s[2]),
        ("perc_fus_20", "ecu_fusion.eth", 20.0, phases_s[3]),
    ];
    for (name, talker, fps, phase_s) in perc_streams {
        let s = net.stream(name, talker, "ecu_planner.eth");
        s.criticality = Criticality::Sensing;
        s.bytes_per_frame = Some(kib(2.0));
        s.deadline_s = Some(ms(3.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0 / fps)),
            phase_s: Seconds(phase_s),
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

    // 2 VLAN 200 unicast control streams -> mcu_ctrl.eth
    for (name, fps, phase_s) in [
        ("ctrl_plan_9", 9.0, phases_s[4]),
        ("ctrl_plan_10", 10.0, phases_s[5]),
    ] {
        let s = net.stream(name, "ecu_planner.eth", "mcu_ctrl.eth");
        s.criticality = Criticality::Control;
        s.bytes_per_frame = Some(Bytes(512.0));
        s.deadline_s = Some(ms(2.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0 / fps)),
            phase_s: Seconds(phase_s),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(200),
            pcp: 6,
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

    // 4 VLAN 300 periodic health streams -> logger_pc.eth
    for (name, talker, phase_s) in [
        ("health_vis", "ecu_vision.eth", 0.005),
        ("health_fus", "ecu_fusion.eth", 0.015),
        ("health_plan", "ecu_planner.eth", 0.025),
        ("health_mcu", "mcu_ctrl.eth", 0.035),
    ] {
        let h = net.stream(name, talker, "logger_pc.eth");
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
            vid: Some(300),
            pcp: 1,
            ..Packetization::default()
        });
    }

    // 6 Periodic ECU pipelines across all 6 FPS
    for (name, ecu, fps, phase_s, cam, log_s, perc_s) in [
        (
            "pipe_vis_30",
            "ecu_vision",
            30.0,
            phases_s[0],
            "cam_30",
            "log_vis_30",
            "perc_vis_30",
        ),
        (
            "pipe_vis_36",
            "ecu_vision",
            36.0,
            phases_s[1],
            "cam_36",
            "log_vis_36",
            "perc_vis_36",
        ),
        (
            "pipe_fus_18",
            "ecu_fusion",
            18.0,
            phases_s[2],
            "cam_18",
            "log_fus_18",
            "perc_fus_18",
        ),
        (
            "pipe_fus_20",
            "ecu_fusion",
            20.0,
            phases_s[3],
            "cam_20",
            "log_fus_20",
            "perc_fus_20",
        ),
    ] {
        net.pipeline(PipelineSpec {
            name: name.into(),
            ecu: ecu.into(),
            trigger: PipelineTrigger::Periodic {
                fps: Hertz(fps),
                phase_s: Seconds(phase_s),
                sync: frame_sync.clone(),
                inputs: vec![PipelineInput::MipiChannel {
                    channel: cam.into(),
                }],
                require_fresh_input: false,
            },
            processing_delay: fixed_dist(1e-3),
            decimation: 1,
            max_in_flight: Some(2),
            emits: vec![log_s.into(), perc_s.into()],
        });
    }

    for (name, fps, phase_s, inputs, log_s, ctrl_s) in [
        (
            "pipe_plan_9",
            9.0,
            phases_s[4],
            vec!["perc_vis_30", "perc_fus_18"],
            "log_plan_9",
            "ctrl_plan_9",
        ),
        (
            "pipe_plan_10",
            10.0,
            phases_s[5],
            vec!["perc_vis_36", "perc_fus_20"],
            "log_plan_10",
            "ctrl_plan_10",
        ),
    ] {
        net.pipeline(PipelineSpec {
            name: name.into(),
            ecu: "ecu_planner".into(),
            trigger: PipelineTrigger::Periodic {
                fps: Hertz(fps),
                phase_s: Seconds(phase_s),
                sync: frame_sync.clone(),
                inputs: inputs
                    .into_iter()
                    .map(|s| PipelineInput::EthStream { stream: s.into() })
                    .collect(),
                require_fresh_input: false,
            },
            processing_delay: fixed_dist(1e-3),
            decimation: 1,
            max_in_flight: Some(2),
            emits: vec![log_s.into(), ctrl_s.into()],
        });
    }

    // gPTP domain
    net.gptp = GptpDomain {
        name: "veh_domain".into(),
        grandmaster: Some("sw_core".into()),
        time_source: TimeSource::External,
        profile: GptpProfile {
            domain_number: 0,
            log_sync_interval: -4,
            ..GptpProfile::automotive()
        },
        sync_links: vec![
            sync_link("l_vis_sw", "sw_core"),
            sync_link("l_fus_sw", "sw_core"),
            sync_link("l_plan_sw", "sw_core"),
            sync_link("l_sw_log", "sw_core"),
            sync_link("l_sw_mcu", "sw_core"),
        ],
        ..GptpDomain::default()
    };

    if synced {
        net.satisfy(
            "SyncVehDomain",
            "veh_domain",
            RequirementKind::SyncAccuracy {
                max_offset_s: us(1.0),
                settle_time_s: ms(500.0),
            },
        );
    }

    net.sim.duration_s = Seconds(2.51);
    net.sim.warmup_s = ms(500.0);
    net.sim.trace_level = TraceLevel::Events;
    net
}

sysml_net::sysml_checks!(model);
