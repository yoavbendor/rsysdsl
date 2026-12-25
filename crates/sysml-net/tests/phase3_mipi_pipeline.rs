//! Phase 3 tests: MIPI CSI-2 camera channels, reactive ECU processing pipelines,
//! and end-station RX/storage sink leaky-bucket budget.

use std::collections::BTreeMap;

use sysml_net::net::codegen::rust_source;
use sysml_net::net::import::{ImportedDevice, ImportedPart};
use sysml_net::net::*;
use sysml_net::sim::{simulate, NetSim, RunSummary, StreamSummary};
use sysml_net::spec::{NetSpec, TraceLevel};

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

fn stream_summary<'a>(s: &'a RunSummary, name: &str) -> &'a StreamSummary {
    s.streams
        .iter()
        .find(|x| x.name == name)
        .unwrap_or_else(|| panic!("missing stream `{name}`"))
}

fn fixed_dist(s: f64) -> Dist {
    Dist {
        kind: DistKind::Fixed,
        mean: Seconds(s),
        spread: Seconds(0.0),
        bound: Seconds(0.0),
    }
}

// -------------------------------------------------------------------------------------------------
// 1. 4x MIPI CSI-2 cameras -> Perception ECU -> Multicast Log + Unicast Control + Periodic Health
// -------------------------------------------------------------------------------------------------

fn build_four_cam_network(aligned_phases: bool) -> Network {
    const PERC_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x31, 0x00, 0x01];
    const MCU_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x32, 0x00, 0x01];
    const LOG0_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x33, 0x00, 0x01];
    const LOG1_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x33, 0x00, 0x02];

    let mut net = Network::new("fourCam");

    let mut perc = Ecu {
        cores: Some(4),
        ..Ecu::default()
    };
    perc.station.eth = port_with_vlans("eth", PERC_MAC, vec![100, 200, 300]);
    perc.station.clock.drift_ppm = Some(0.0);
    perc.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("perception", perc);

    let mut mcu = Mcu {
        cores: Some(2),
        ..Mcu::default()
    };
    mcu.station.eth = port_with_vlans("eth", MCU_MAC, vec![200]);
    mcu.station.clock.drift_ppm = Some(0.0);
    mcu.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("planning_mcu", mcu);

    let mut logger = EndStation {
        eth: port_with_vlans("eth0", LOG0_MAC, vec![100, 300]),
        other_ports: vec![port_with_vlans("eth1", LOG1_MAC, vec![100])],
        ..EndStation::default()
    };
    logger.clock.drift_ppm = Some(0.0);
    logger.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("logger", logger);

    let mut sw = Bridge::with_ports(4);
    sw.clock.drift_ppm = Some(0.0);
    sw.clock.start_offset_s = Some(Seconds(0.0));
    sw.fabric_latency = fixed_dist(1e-6);

    let mut static_groups = Vec::new();
    for i in 0..4u8 {
        static_groups.push(StaticGroupEntry {
            fid: 100,
            mac: [0x01, 0x00, 0x5e, 0x01, 0x00, 0x10 + i],
            ports: vec!["p3".into(), "p4".into()],
        });
    }
    sw.l2 = Some(L2Forwarding {
        vlans: BTreeMap::from([
            (100, domain(100, &["p1", "p3", "p4"])),
            (200, domain(200, &["p1", "p2"])),
            (300, domain(300, &["p1", "p3"])),
        ]),
        pvids: BTreeMap::from([
            ("p1".into(), 100),
            ("p2".into(), 200),
            ("p3".into(), 100),
            ("p4".into(), 100),
        ]),
        static_entries: vec![
            StaticMacEntry {
                fid: 200,
                mac: MCU_MAC,
                port: "p2".into(),
            },
            StaticMacEntry {
                fid: 300,
                mac: LOG0_MAC,
                port: "p3".into(),
            },
        ],
        static_groups,
        ..L2Forwarding::default()
    });
    net.add_node("sw", sw);

    net.connect("l_perc", ("perception", "eth"), ("sw", "p1"));
    net.connect("l_mcu", ("sw", "p2"), ("planning_mcu", "eth"));
    net.connect("l_log0", ("sw", "p3"), ("logger", "eth0"));
    net.connect("l_log1", ("sw", "p4"), ("logger", "eth1"));

    for i in 0..4u8 {
        let cam_name = format!("cam{i}");
        let phase_s = if aligned_phases {
            0.0
        } else {
            i as f64 / (4.0 * 30.0)
        };
        net.mipi_channel(MipiChannelSpec {
            name: cam_name.clone(),
            camera: format!("sensor{i}"),
            ecu: "perception".into(),
            port: "csi0".into(),
            virtual_channel: i,
            lanes: 4,
            lane_rate_bps: gbps(1.5),
            frame_rate_hz: Hertz(30.0),
            phase_s: Seconds(phase_s),
            active_fraction: 0.8,
            bytes_per_frame: Bytes(2_073_600.0),
            rx_fifo_bytes: None,
            sync: FrameSync::FreeRunning,
            drift_ppm: None,
        });

        let grp = format!("log_grp_{i}");
        let grp_mac = [0x01, 0x00, 0x5e, 0x01, 0x00, 0x10 + i];
        let log0_name = format!("log{i}_p0");
        let log1_name = format!("log{i}_p1");
        for (sname, listener) in [(&log0_name, "logger.eth0"), (&log1_name, "logger.eth1")] {
            let s = net.stream(sname, "perception.eth", listener);
            s.criticality = Criticality::Sensing;
            s.group = Some(grp.clone());
            s.group_mac = Some(grp_mac);
            s.bytes_per_frame = Some(Bytes(64_000.0));
            s.release = Some(Release {
                period_s: Some(Seconds(1.0 / 30.0)),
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

        let ctrl_name = format!("ctrl{i}");
        let s = net.stream(&ctrl_name, "perception.eth", "planning_mcu.eth");
        s.criticality = Criticality::Control;
        s.bytes_per_frame = Some(Bytes(512.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0 / 30.0)),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(200),
            pcp: 6,
            ..Packetization::default()
        });

        net.pipeline(PipelineSpec {
            name: format!("pipe_{cam_name}"),
            ecu: "perception".into(),
            trigger: PipelineTrigger::MipiChannel { channel: cam_name },
            processing_delay: fixed_dist(2e-3),
            decimation: 1,
            max_in_flight: None,
            emits: vec![log0_name, ctrl_name],
        });
    }

    // Periodic open-loop health stream (not emitted by any pipeline).
    let health = net.stream("health", "perception.eth", "logger.eth0");
    health.criticality = Criticality::Management;
    health.bytes_per_frame = Some(Bytes(256.0));
    health.release = Some(Release {
        period_s: Some(ms(50.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    health.packetization = Some(Packetization {
        vlan_tagged: true,
        vid: Some(300),
        pcp: 1,
        ..Packetization::default()
    });

    net.gptp.grandmaster = Some("perception".into());
    net.sim.duration_s = ms(500.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Summary;
    net
}

#[test]
fn four_mipi_cameras_staggered_vs_aligned_and_periodic_health() {
    let staggered = simulate(build_four_cam_network(false).to_spec().unwrap())
        .unwrap()
        .0;
    let aligned = simulate(build_four_cam_network(true).to_spec().unwrap())
        .unwrap()
        .0;

    assert_eq!(staggered.mipi_channels.len(), 4);
    assert_eq!(staggered.pipelines.len(), 4);
    assert_eq!(staggered.storage_drops, 0);

    for i in 0..4 {
        let mc = &staggered.mipi_channels[i];
        assert_eq!(mc.fifo_drops, 0);
        assert!(mc.frames_received >= 14, "{mc:?}");
        assert!((mc.mean_transfer_s - 0.8 / 30.0).abs() < 1e-6, "{mc:?}");

        let p = &staggered.pipelines[i];
        assert_eq!(p.overrun_drops, 0);
        assert_eq!(p.triggered, mc.frames_received);
        assert_eq!(p.emitted, p.triggered);
        assert!((p.mean_processing_s - 2e-3).abs() < 1e-9, "{p:?}");

        let ctrl = stream_summary(&staggered, &format!("ctrl{i}"));
        assert_eq!(ctrl.frames_lost, 0);
        assert_eq!(ctrl.frames_released, p.emitted);
        assert_eq!(ctrl.frames_delivered, p.emitted);
        let e2e_mean = ctrl.e2e_mean_s.expect("ctrl e2e_mean_s");
        let e2e_max = ctrl.e2e_max_s.expect("ctrl e2e_max_s");
        assert!(e2e_mean > 0.8 / 30.0 + 2e-3, "e2e_mean={e2e_mean}");
        assert!(e2e_max >= e2e_mean);

        for log_port in [format!("log{i}_p0"), format!("log{i}_p1")] {
            let log_s = stream_summary(&staggered, &log_port);
            assert_eq!(log_s.frames_lost, 0);
            assert_eq!(log_s.frames_released, p.emitted);
            assert_eq!(log_s.frames_delivered, p.emitted);
            assert!(log_s.e2e_mean_s.is_some());
            assert!(log_s.e2e_max_s.is_some());
        }
    }

    // Periodic health stream runs open-loop and has no pipeline origin e2e latency.
    let health = stream_summary(&staggered, "health");
    assert_eq!(health.frames_lost, 0);
    assert_eq!(health.frames_delivered, 10);
    assert_eq!(health.e2e_mean_s, None);
    assert_eq!(health.e2e_max_s, None);

    // Aligned camera phases create simultaneous egress bursts on perception.eth -> higher backlog & latency.
    let stag_q_peak = staggered
        .ports
        .iter()
        .find(|p| p.path.ends_with("perception.egress[eth]"))
        .unwrap()
        .queues
        .iter()
        .map(|q| q.max_occupancy_b)
        .fold(0.0, f64::max);
    let align_q_peak = aligned
        .ports
        .iter()
        .find(|p| p.path.ends_with("perception.egress[eth]"))
        .unwrap()
        .queues
        .iter()
        .map(|q| q.max_occupancy_b)
        .fold(0.0, f64::max);
    assert!(
        align_q_peak > stag_q_peak * 2.0,
        "expected aligned burst backlog ({align_q_peak}) > 2x staggered ({stag_q_peak})"
    );

    let stag_log_lat = stream_summary(&staggered, "log3_p0").latency_max_s.unwrap();
    let align_log_lat = stream_summary(&aligned, "log3_p0").latency_max_s.unwrap();
    assert!(
        align_log_lat > stag_log_lat * 2.0,
        "expected aligned log latency ({align_log_lat}) > 2x staggered ({stag_log_lat})"
    );
}

// -------------------------------------------------------------------------------------------------
// 2. Chained ECU-to-ECU reactive pipeline (MIPI -> ECU1 -> Eth1 -> ECU2 -> Eth2)
// -------------------------------------------------------------------------------------------------

#[test]
fn chained_ecu_to_ecu_reactive_pipeline_tracks_full_e2e_latency() {
    let mut net = Network::new("chain");

    let mut perc = Ecu::default();
    perc.station.eth.link_speed_bps = gbps(1.0);
    perc.station.clock.drift_ppm = Some(0.0);
    perc.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("perception", perc);

    let mut plan = Ecu::default();
    plan.station.eth.link_speed_bps = gbps(1.0);
    plan.station.stack.rx_processing = fixed_dist(1e-3);
    plan.station.clock.drift_ppm = Some(0.0);
    plan.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("planning", plan);

    let mut mcu = Mcu::default();
    mcu.station.eth.link_speed_bps = gbps(1.0);
    mcu.station.stack.rx_processing = fixed_dist(5e-4);
    mcu.station.clock.drift_ppm = Some(0.0);
    mcu.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("mcu", mcu);

    let mut logger = EndStation::default();
    logger.eth.link_speed_bps = gbps(1.0);
    logger.clock.drift_ppm = Some(0.0);
    logger.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("logger", logger);

    let mut sw = Bridge::with_ports(4);
    sw.fabric_latency = fixed_dist(2e-6);
    sw.clock.drift_ppm = Some(0.0);
    sw.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("sw", sw);

    net.connect("l_perc", ("perception", "eth"), ("sw", "p1"));
    net.connect("l_plan", ("sw", "p2"), ("planning", "eth"));
    net.connect("l_mcu", ("sw", "p3"), ("mcu", "eth"));
    net.connect("l_log", ("sw", "p4"), ("logger", "eth"));

    let mipi_transfer_s = 0.5 / 20.0; // 25 ms
    let ecu1_proc_s = 5e-3; // 5 ms
    let ecu2_proc_s = 3e-3; // 3 ms

    net.mipi_channel(MipiChannelSpec {
        name: "front_cam".into(),
        camera: "cam0".into(),
        ecu: "perception".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(20.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.5,
        bytes_per_frame: Bytes(100_000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });

    let eth1 = net.stream("eth1_objects", "perception", "planning");
    eth1.criticality = Criticality::Sensing;
    eth1.bytes_per_frame = Some(Bytes(1200.0));
    eth1.release = Some(Release {
        period_s: Some(ms(50.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    eth1.packetization = Some(Packetization {
        pcp: 5,
        ..Packetization::default()
    });

    let ctrl = net.stream("eth2_ctrl", "planning", "mcu");
    ctrl.criticality = Criticality::Control;
    ctrl.bytes_per_frame = Some(Bytes(256.0));
    ctrl.release = Some(Release {
        period_s: Some(ms(50.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    ctrl.packetization = Some(Packetization {
        pcp: 6,
        ..Packetization::default()
    });

    let log = net.stream("eth2_log", "planning", "logger");
    log.criticality = Criticality::BestEffort;
    log.group = Some("plan_log".into());
    log.bytes_per_frame = Some(kib(1.0));
    log.release = Some(Release {
        period_s: Some(ms(50.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    log.packetization = Some(Packetization {
        pcp: 2,
        ..Packetization::default()
    });

    net.pipeline(PipelineSpec {
        name: "perc_pipe".into(),
        ecu: "perception".into(),
        trigger: PipelineTrigger::MipiChannel {
            channel: "front_cam".into(),
        },
        processing_delay: fixed_dist(ecu1_proc_s),
        decimation: 1,
        max_in_flight: None,
        emits: vec!["eth1_objects".into()],
    });

    net.pipeline(PipelineSpec {
        name: "plan_pipe".into(),
        ecu: "planning".into(),
        trigger: PipelineTrigger::EthStream {
            stream: "eth1_objects".into(),
        },
        processing_delay: fixed_dist(ecu2_proc_s),
        decimation: 1,
        max_in_flight: None,
        emits: vec!["eth2_ctrl".into(), "eth2_log".into()],
    });

    net.gptp.grandmaster = Some("perception".into());
    net.sim.duration_s = ms(500.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Summary;

    let (summary, _) = simulate(net.to_spec().unwrap()).unwrap();
    let s1 = stream_summary(&summary, "eth1_objects");
    let s2_ctrl = stream_summary(&summary, "eth2_ctrl");
    let s2_log = stream_summary(&summary, "eth2_log");

    assert_eq!(s1.frames_delivered, 10);
    assert_eq!(s2_ctrl.frames_delivered, 10);
    assert_eq!(s2_log.frames_delivered, 10);

    let e2e1 = s1.e2e_max_s.unwrap();
    let eth1_lat = s1.latency_max_s.unwrap();
    // Eth1 e2e = MIPI transfer (25ms) + ECU1 processing (5ms) + Eth1 wire/fabric/rx_proc
    assert!(
        (e2e1 - (mipi_transfer_s + ecu1_proc_s + eth1_lat)).abs() < 1e-6,
        "e2e1={e2e1}, expected ~{}",
        mipi_transfer_s + ecu1_proc_s + eth1_lat
    );

    let e2e2 = s2_ctrl.e2e_max_s.unwrap();
    let eth2_lat = s2_ctrl.latency_max_s.unwrap();
    // Eth2 e2e = Eth1 e2e + ECU2 processing (3ms) + Eth2 wire/fabric/rx_proc
    let expected_e2e2 = e2e1 + ecu2_proc_s + eth2_lat;
    assert!(
        (e2e2 - expected_e2e2).abs() < 1e-6,
        "e2e2={e2e2}, expected {expected_e2e2}"
    );
    assert!(e2e2 > mipi_transfer_s + ecu1_proc_s + ecu2_proc_s + 1.5e-3);
    assert!(s2_log.e2e_max_s.unwrap() > mipi_transfer_s + ecu1_proc_s + ecu2_proc_s);
}

// -------------------------------------------------------------------------------------------------
// 3. Backpressure & saturation (FIFO drops, pipeline overrun, storage sink drops) + round-trip
// -------------------------------------------------------------------------------------------------

#[test]
fn mipi_fifo_drops_and_multi_vc_contention() {
    let mut net = Network::new("fifo");
    let mut ecu = Ecu::default();
    ecu.station.clock.drift_ppm = Some(0.0);
    net.add_node("ecu", ecu);
    net.add_node("sink", EndStation::default());
    net.connect("l", ("ecu", "eth"), ("sink", "eth"));

    // Channel 0 fits in 100 KB FIFO; Channel 1 overlaps on the same (ecu, csi0) and overflows.
    net.mipi_channel(MipiChannelSpec {
        name: "vc0".into(),
        camera: "cam0".into(),
        ecu: "ecu".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(20.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.5, // 25 ms transfer
        bytes_per_frame: Bytes(60_000.0),
        rx_fifo_bytes: Some(Bytes(100_000.0)),
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });
    net.mipi_channel(MipiChannelSpec {
        name: "vc1".into(),
        camera: "cam1".into(),
        ecu: "ecu".into(),
        port: "csi0".into(),
        virtual_channel: 1,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(20.0),
        phase_s: ms(5.0), // starts 5 ms into vc0's 25 ms transfer
        active_fraction: 0.5,
        bytes_per_frame: Bytes(60_000.0),
        rx_fifo_bytes: Some(Bytes(100_000.0)),
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });
    // Channel 2 exceeds rx_fifo_bytes by itself on csi1.
    net.mipi_channel(MipiChannelSpec {
        name: "oversize".into(),
        camera: "cam2".into(),
        ecu: "ecu".into(),
        port: "csi1".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(20.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.5,
        bytes_per_frame: Bytes(100_000.0),
        rx_fifo_bytes: Some(Bytes(50_000.0)),
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });

    net.sim.duration_s = ms(250.0);
    net.sim.trace_level = TraceLevel::Summary;

    let (summary, _) = simulate(net.to_spec().unwrap()).unwrap();
    let vc0 = &summary.mipi_channels[0];
    let vc1 = &summary.mipi_channels[1];
    let over = &summary.mipi_channels[2];

    assert_eq!(vc0.fifo_drops, 0);
    assert!(vc0.frames_received >= 4);
    assert!(
        vc1.fifo_drops > 0,
        "expected concurrent VC FIFO drops: {vc1:?}"
    );
    assert_eq!(vc1.frames_received, 0);
    assert_eq!(over.fifo_drops, over.frames_sent);
    assert_eq!(over.frames_received, 0);
}

#[test]
fn pipeline_overrun_drops_and_decimation() {
    let mut net = Network::new("overrun");
    net.add_node("ecu", Ecu::default());
    net.add_node("dst", EndStation::default());
    net.connect("l", ("ecu", "eth"), ("dst", "eth"));

    net.mipi_channel(MipiChannelSpec {
        name: "fast_cam".into(),
        camera: "cam".into(),
        ecu: "ecu".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(100.0), // every 10 ms
        phase_s: Seconds(0.0),
        active_fraction: 0.1, // 1 ms transfer
        bytes_per_frame: Bytes(10_000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });

    let s = net.stream("out", "ecu", "dst");
    s.bytes_per_frame = Some(Bytes(256.0));
    s.release = Some(Release {
        period_s: Some(ms(10.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });

    let sd = net.stream("out_dec", "ecu", "dst");
    sd.bytes_per_frame = Some(Bytes(256.0));
    sd.release = Some(Release {
        period_s: Some(ms(10.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });

    net.pipeline(PipelineSpec {
        name: "capped".into(),
        ecu: "ecu".into(),
        trigger: PipelineTrigger::MipiChannel {
            channel: "fast_cam".into(),
        },
        processing_delay: fixed_dist(0.025), // 25 ms > 10 ms period
        decimation: 1,
        max_in_flight: Some(1),
        emits: vec!["out".into()],
    });

    net.pipeline(PipelineSpec {
        name: "decimated".into(),
        ecu: "ecu".into(),
        trigger: PipelineTrigger::MipiChannel {
            channel: "fast_cam".into(),
        },
        processing_delay: fixed_dist(0.001),
        decimation: 2,
        max_in_flight: None,
        emits: vec!["out_dec".into()],
    });

    net.sim.duration_s = ms(200.0);
    net.sim.trace_level = TraceLevel::Summary;

    let (summary, _) = simulate(net.to_spec().unwrap()).unwrap();
    let capped = &summary.pipelines[0];
    assert_eq!(capped.triggered, 20);
    assert!(
        capped.overrun_drops >= 10,
        "expected overrun drops: {capped:?}"
    );
    assert!(capped.emitted < capped.triggered);
    assert_eq!(
        stream_summary(&summary, "out").frames_released,
        capped.emitted
    );

    let dec = &summary.pipelines[1];
    assert_eq!(dec.triggered, 20);
    assert_eq!(dec.overrun_drops, 0);
    assert_eq!(dec.emitted, 10);
    assert_eq!(stream_summary(&summary, "out_dec").frames_released, 10);
}

#[test]
fn logger_pc_rx_sink_budget_causes_storage_drops() {
    let mut net = Network::new("storage");
    let mut ecu = Ecu::default();
    ecu.station.eth.link_speed_bps = gbps(1.0);
    net.add_node("ecu", ecu);

    let mut logger = EndStation::default();
    logger.eth.link_speed_bps = gbps(1.0);
    logger.stack.rx_sink_rate_bps = Some(mbps(10.0)); // 10 Mbps disk write budget
    logger.stack.rx_sink_buffer_b = Some(Bytes(16_000.0)); // 16 KB buffer
    net.add_node("logger", logger);

    net.connect("l", ("ecu", "eth"), ("logger", "eth"));

    let s = net.stream("heavy_log", "ecu", "logger");
    s.bytes_per_frame = Some(Bytes(32_000.0)); // 32 KB every 1 ms = 256 Mbps >> 10 Mbps sink
    s.release = Some(Release {
        period_s: Some(ms(1.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });

    net.sim.duration_s = ms(50.0);
    net.sim.trace_level = TraceLevel::Summary;

    let (summary, obs) = simulate(net.to_spec().unwrap()).unwrap();
    let ls = stream_summary(&summary, "heavy_log");
    assert!(
        summary.storage_drops > 0,
        "expected storage_drops > 0: {summary:?}"
    );
    assert!(
        ls.frames_lost > 0,
        "expected stream frames_lost > 0: {ls:?}"
    );
    assert_eq!(
        ls.frames_delivered + ls.frames_lost + ls.in_flight_at_end,
        ls.frames_released
    );
    let obs_id = obs.id("storage.logger.stack.storageDrops").unwrap();
    assert_eq!(obs.get(obs_id) as u64, summary.storage_drops);
}

#[test]
fn phase3_from_spec_to_spec_json_and_codegen_round_trip() {
    let mut net = Network::new("p3_rt");

    let ecu = Ecu {
        cores: Some(2),
        ..Ecu::default()
    };
    net.add_node(
        "ecu",
        ImportedPart {
            type_name: "ControlEcu".into(),
            device: ImportedDevice::Ecu(ecu),
        },
    );

    let mut logger = EndStation::default();
    logger.stack.rx_sink_rate_bps = Some(mbps(150.0));
    logger.stack.rx_sink_buffer_b = Some(kib(512.0));
    net.add_node(
        "logger",
        ImportedPart {
            type_name: "EndStation".into(),
            device: ImportedDevice::Station(logger),
        },
    );

    net.connect("link0", ("ecu", "eth"), ("logger", "eth"));

    let s = net.stream("log_stream", "ecu", "logger");
    s.bytes_per_frame = Some(kib(4.0));
    s.release = Some(Release {
        period_s: Some(ms(20.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });

    net.mipi_channel(MipiChannelSpec {
        name: "cam0".into(),
        camera: "front".into(),
        ecu: "ecu".into(),
        port: "csi0".into(),
        virtual_channel: 2,
        lanes: 4,
        lane_rate_bps: gbps(1.5),
        frame_rate_hz: Hertz(30.0),
        phase_s: ms(4.0),
        active_fraction: 0.8,
        bytes_per_frame: Bytes(1_000_000.0),
        rx_fifo_bytes: Some(Bytes(2_000_000.0)),
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });

    net.pipeline(PipelineSpec {
        name: "pipe0".into(),
        ecu: "ecu".into(),
        trigger: PipelineTrigger::MipiChannel {
            channel: "cam0".into(),
        },
        processing_delay: fixed_dist(0.003),
        decimation: 2,
        max_in_flight: Some(2),
        emits: vec!["log_stream".into()],
    });

    let spec = net.to_spec().unwrap();
    let json = serde_json::to_string_pretty(&spec).unwrap();
    let from_json: NetSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(from_json, spec);

    let imported = Network::from_spec(&from_json).unwrap();
    let back = imported.to_spec().unwrap();
    assert_eq!(back, spec);

    let code = rust_source(&imported, "p3_rt", "phase3.sysml").unwrap();
    assert!(code.contains("net.mipi_channel(MipiChannelSpec"), "{code}");
    assert!(code.contains("net.pipeline(PipelineSpec"), "{code}");
    assert!(
        code.contains("rx_sink_rate_bps: Some(mbps(150.0))"),
        "{code}"
    );
    assert!(
        code.contains("rx_sink_buffer_b: Some(Bytes(524288.0))"),
        "{code}"
    );
}

#[test]
fn net_sim_validates_mipi_and_pipeline_specs() {
    let base = || {
        let mut net = Network::new("val");
        net.add_node("ecu", Ecu::default());
        net.add_node("dst", EndStation::default());
        net.connect("l", ("ecu", "eth"), ("dst", "eth"));
        let s = net.stream("s1", "ecu", "dst");
        s.bytes_per_frame = Some(Bytes(256.0));
        s.release = Some(Release {
            period_s: Some(ms(10.0)),
            ..Release::default()
        });
        net
    };

    // Invalid virtual_channel (> 15)
    let mut n = base();
    n.mipi_channel(MipiChannelSpec {
        name: "c".into(),
        camera: "cam".into(),
        ecu: "ecu".into(),
        port: "csi0".into(),
        virtual_channel: 16,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(30.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.8,
        bytes_per_frame: Bytes(1000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });
    assert!(NetSim::new(n.to_spec().unwrap()).is_err());

    // Missing ECU
    let mut n = base();
    n.mipi_channel(MipiChannelSpec {
        name: "c".into(),
        camera: "cam".into(),
        ecu: "missing".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(30.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.8,
        bytes_per_frame: Bytes(1000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });
    assert!(NetSim::new(n.to_spec().unwrap()).is_err());

    // Pipeline emits stream with wrong talker
    let mut n = base();
    n.pipeline(PipelineSpec {
        name: "p".into(),
        ecu: "dst".into(),
        trigger: PipelineTrigger::EthStream {
            stream: "s1".into(),
        },
        processing_delay: fixed_dist(0.001),
        decimation: 1,
        max_in_flight: None,
        emits: vec!["s1".into()], // talker is ecu, not dst
    });
    assert!(NetSim::new(n.to_spec().unwrap()).is_err());

    // Pipeline decimation == 0
    let mut n = base();
    n.pipeline(PipelineSpec {
        name: "p".into(),
        ecu: "ecu".into(),
        trigger: PipelineTrigger::EthStream {
            stream: "s1".into(),
        }, // listener is dst, not ecu; also decimation == 0
        processing_delay: fixed_dist(0.001),
        decimation: 0,
        max_in_flight: None,
        emits: vec!["s1".into()],
    });
    assert!(NetSim::new(n.to_spec().unwrap()).is_err());
}
