//! Phase 5 tests: multi-FPS harmonic ECU bursts, clock-synced vs staggered vs free-running
//! drift, periodic ECU pipelines with mixed MIPI/Eth inputs & freshness gating, and validation /
//! round-trip coverage for `FrameSync`, `PipelineInput`, and `PipelineTrigger::Periodic`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use sysml_net::capture::{CaptureRecord, CaptureSink};
use sysml_net::net::codegen::rust_source;
use sysml_net::net::import::{ImportedDevice, ImportedPart};
use sysml_net::net::*;
use sysml_net::sim::{
    simulate, simulate_with_capture, CaptureRequest, ClockSummary, NetSim, PipelineSummary,
    RunSummary, StreamSummary,
};
use sysml_net::spec::{NetSpec, TraceLevel};

fn fixed_dist(s: f64) -> Dist {
    Dist {
        kind: DistKind::Fixed,
        mean: Seconds(s),
        spread: Seconds(0.0),
        bound: Seconds(0.0),
    }
}

fn port_with_vlans(name: &str, mac: [u8; 6], vlans: Vec<u16>) -> EthPort {
    EthPort {
        name: name.into(),
        mac: Some(mac),
        vlans,
        link_speed_bps: gbps(1.0),
        ..EthPort::default()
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

fn stream_summary<'a>(s: &'a RunSummary, name: &str) -> &'a StreamSummary {
    s.streams
        .iter()
        .find(|x| x.name == name)
        .unwrap_or_else(|| panic!("missing stream `{name}`"))
}

fn pipeline_summary<'a>(s: &'a RunSummary, name: &str) -> &'a PipelineSummary {
    s.pipelines
        .iter()
        .find(|x| x.name == name)
        .unwrap_or_else(|| panic!("missing pipeline `{name}`"))
}

fn clock_summary<'a>(s: &'a RunSummary, node: &str) -> &'a ClockSummary {
    s.clocks
        .iter()
        .find(|c| c.node == node)
        .unwrap_or_else(|| panic!("missing clock for `{node}`"))
}

fn switch_egress_peak_bytes(s: &RunSummary, suffix: &str) -> f64 {
    s.ports
        .iter()
        .find(|p| p.path.ends_with(suffix))
        .unwrap_or_else(|| panic!("missing port ending in `{suffix}`"))
        .queues
        .iter()
        .map(|q| q.max_occupancy_b)
        .fold(0.0, f64::max)
}

fn peak_stream_latency_s(s: &RunSummary) -> f64 {
    s.streams
        .iter()
        .filter_map(|st| st.latency_max_s)
        .fold(0.0, f64::max)
}

// -------------------------------------------------------------------------------------------------
// 1. Harmonic 6-ECU FPS system: aligned clock-synced vs staggered vs free-running
// -------------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum SixFpsMode {
    ExternalAligned,
    DomainClockAligned,
    ExternalStaggered,
    FreeRunningDrifting,
}

fn build_six_fps_network(mode: SixFpsMode) -> Network {
    const FPS: [f64; 6] = [9.0, 10.0, 18.0, 20.0, 30.0, 36.0];
    const STAGGERED_PHASES_S: [f64; 6] = [0.0, 0.004, 0.009, 0.014, 0.019, 0.024];
    const FREE_DRIFT_PPM: [f64; 6] = [-45.0, -25.0, -10.0, 15.0, 30.0, 50.0];
    const FREE_OFFSETS_S: [f64; 6] = [0.0, 0.004, 0.009, 0.014, 0.019, 0.024];

    let mut net = Network::new("sixFps");

    let mut logger = EndStation::default();
    let log_mac = [0x02, 0x00, 0x00, 0x50, 0x00, 0x01];
    logger.eth = port_with_vlans("eth", log_mac, vec![100]);
    logger.grandmaster_capable = true;
    logger.clock.drift_ppm = Some(0.0);
    logger.clock.start_offset_s = Some(Seconds(0.0));
    logger.clock.domains = vec!["veh_domain".into()];
    net.add_node("logger", logger);

    let mut sw = Bridge::with_ports(7);
    sw.kind = BridgeKind::TimeAware;
    sw.fabric_latency = fixed_dist(1e-6);
    sw.clock.drift_ppm = Some(0.0);
    sw.clock.start_offset_s = Some(Seconds(0.0));
    sw.clock.domains = vec!["veh_domain".into()];
    for p in &mut sw.ports {
        p.vlans = vec![100];
        p.link_speed_bps = gbps(1.0);
    }
    sw.l2 = Some(L2Forwarding {
        vlans: BTreeMap::from([(
            100,
            VlanDomain {
                fid: 100,
                ports: (1..=7).map(|i| format!("p{i}")).collect(),
            },
        )]),
        static_entries: vec![StaticMacEntry {
            fid: 100,
            mac: log_mac,
            port: "p7".into(),
        }],
        ..L2Forwarding::default()
    });
    net.add_node("sw", sw);

    net.connect("l_log", ("logger", "eth"), ("sw", "p7"));

    let mut sync_links = vec![sync_link("l_log", "logger")];

    for (i, &fps) in FPS.iter().enumerate() {
        let ecu_name = format!("ecu{i}");
        let mut ecu = Ecu::default();
        ecu.station.eth = port_with_vlans(
            "eth",
            [0x02, 0x00, 0x00, 0x51, 0x00, i as u8 + 1],
            vec![100],
        );
        ecu.station.clock.domains = vec!["veh_domain".into()];
        match mode {
            SixFpsMode::FreeRunningDrifting => {
                ecu.station.clock.drift_ppm = Some(FREE_DRIFT_PPM[i]);
                ecu.station.clock.start_offset_s = Some(Seconds(FREE_OFFSETS_S[i]));
            }
            SixFpsMode::DomainClockAligned => {
                ecu.station.clock.drift_ppm = Some(FREE_DRIFT_PPM[i]);
                ecu.station.clock.start_offset_s = Some(Seconds(50e-6 * (i as f64 + 1.0)));
            }
            SixFpsMode::ExternalAligned | SixFpsMode::ExternalStaggered => {
                ecu.station.clock.drift_ppm = Some(0.0);
                ecu.station.clock.start_offset_s = Some(Seconds(0.0));
            }
        }
        net.add_node(&ecu_name, ecu);

        let link_name = format!("l_ecu{i}");
        let sw_port = format!("p{}", i + 1);
        net.connect(&link_name, (&ecu_name, "eth"), ("sw", &sw_port));
        sync_links.push(sync_link(&link_name, "sw"));

        let stream_name = format!("burst{i}");
        let s = net.stream(&stream_name, &ecu_name, "logger");
        s.criticality = Criticality::Sensing;
        s.bytes_per_frame = Some(Bytes(32_000.0));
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

        let (phase_s, sync) = match mode {
            SixFpsMode::ExternalAligned => (
                0.0,
                FrameSync::ExternalSync {
                    domain: Some("veh_domain".into()),
                },
            ),
            SixFpsMode::DomainClockAligned => (
                0.0,
                FrameSync::DomainClock {
                    domain: Some("veh_domain".into()),
                },
            ),
            SixFpsMode::ExternalStaggered => (
                STAGGERED_PHASES_S[i],
                FrameSync::ExternalSync {
                    domain: Some("veh_domain".into()),
                },
            ),
            SixFpsMode::FreeRunningDrifting => (0.0, FrameSync::FreeRunning),
        };

        net.pipeline(PipelineSpec {
            name: format!("pipe{i}"),
            ecu: ecu_name,
            trigger: PipelineTrigger::Periodic {
                fps: Hertz(fps),
                phase_s: Seconds(phase_s),
                sync,
                inputs: Vec::new(),
                require_fresh_input: false,
            },
            processing_delay: fixed_dist(0.0),
            decimation: 1,
            max_in_flight: None,
            emits: vec![stream_name],
        });
    }

    net.gptp = GptpDomain {
        name: "veh_domain".into(),
        grandmaster: Some("logger".into()),
        profile: GptpProfile {
            log_sync_interval: -4,
            ..GptpProfile::automotive()
        },
        sync_links,
        ..GptpDomain::default()
    };
    if matches!(
        mode,
        SixFpsMode::DomainClockAligned | SixFpsMode::ExternalAligned
    ) {
        net.satisfy(
            "SyncVeh",
            "veh_domain",
            RequirementKind::SyncAccuracy {
                max_offset_s: us(1.0),
                settle_time_s: ms(500.0),
            },
        );
    }
    net.sim.duration_s = Seconds(2.51);
    net.sim.warmup_s = ms(500.0);
    net.sim.trace_level = TraceLevel::Summary;
    net
}

#[test]
fn harmonic_six_fps_system_burst_synced_vs_staggered_vs_free_running() {
    let run = |mode| -> RunSummary {
        let spec = build_six_fps_network(mode).to_spec().unwrap();
        assert!(
            spec.warnings.is_empty(),
            "unexpected spec warnings: {:?}",
            spec.warnings
        );
        let (summary, _) = simulate(spec).unwrap();
        assert!(
            summary.warnings.is_empty(),
            "unexpected sim warnings: {:?}",
            summary.warnings
        );
        for st in &summary.streams {
            assert_eq!(st.frames_lost, 0, "lost frames on {}", st.name);
            assert_eq!(st.frames_delivered, st.frames_released, "{st:?}");
        }
        summary
    };

    let ext_aligned = run(SixFpsMode::ExternalAligned);
    let dom_aligned = run(SixFpsMode::DomainClockAligned);
    let staggered = run(SixFpsMode::ExternalStaggered);
    let free_running = run(SixFpsMode::FreeRunningDrifting);

    for i in 0..6 {
        let c = clock_summary(&dom_aligned, &format!("ecu{i}"));
        assert_eq!(c.servo_state, "locked", "{c:?}");
        assert!(c.max_abs_offset_after_settle_s < 1e-6, "{c:?}");
    }

    let ext_q = switch_egress_peak_bytes(&ext_aligned, "sw.egress[p7]");
    let dom_q = switch_egress_peak_bytes(&dom_aligned, "sw.egress[p7]");
    let stag_q = switch_egress_peak_bytes(&staggered, "sw.egress[p7]");
    let free_q = switch_egress_peak_bytes(&free_running, "sw.egress[p7]");

    let ext_lat = peak_stream_latency_s(&ext_aligned);
    let dom_lat = peak_stream_latency_s(&dom_aligned);
    let stag_lat = peak_stream_latency_s(&staggered);
    let free_lat = peak_stream_latency_s(&free_running);

    println!(
        "harmonic 6-ECU burst metrics (sw.egress[p7]):\n  \
         ExternalSync(phase=0): peak_q={ext_q:.0} B, peak_lat={ext_lat:.6} s\n  \
         DomainClock(phase=0):  peak_q={dom_q:.0} B, peak_lat={dom_lat:.6} s\n  \
         ExternalSync(stagger): peak_q={stag_q:.0} B, peak_lat={stag_lat:.6} s\n  \
         FreeRunning(drift):    peak_q={free_q:.0} B, peak_lat={free_lat:.6} s"
    );

    assert!(
        ext_q > stag_q * 2.0 && ext_q > free_q * 2.0,
        "expected ExternalSync aligned peak_q ({ext_q}) > 2x staggered ({stag_q}) and free-running ({free_q})"
    );
    assert!(
        dom_q > stag_q * 2.0 && dom_q > free_q * 2.0,
        "expected DomainClock aligned peak_q ({dom_q}) > 2x staggered ({stag_q}) and free-running ({free_q})"
    );
    assert!(
        ext_lat > stag_lat && ext_lat > free_lat,
        "expected ExternalSync aligned peak_lat ({ext_lat}) > staggered ({stag_lat}) and free-running ({free_lat})"
    );
    assert!(
        dom_lat > stag_lat && dom_lat > free_lat,
        "expected DomainClock aligned peak_lat ({dom_lat}) > staggered ({stag_lat}) and free-running ({free_lat})"
    );
}

// -------------------------------------------------------------------------------------------------
// 2. Periodic ECU collecting 10 fps MIPI camera + 10 fps peer EthStream (freshness & E2E)
// -------------------------------------------------------------------------------------------------

fn build_periodic_collector_network(require_fresh_input: bool) -> Network {
    let mut net = Network::new("collector");

    let mut peer = Ecu::default();
    peer.station.eth.link_speed_bps = gbps(1.0);
    peer.station.clock.drift_ppm = Some(0.0);
    peer.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("peer", peer);

    let mut fusion = Ecu::default();
    fusion.station.eth.link_speed_bps = gbps(1.0);
    fusion.station.clock.drift_ppm = Some(0.0);
    fusion.station.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("fusion", fusion);

    let mut logger = EndStation::default();
    logger.eth.link_speed_bps = gbps(1.0);
    logger.clock.drift_ppm = Some(0.0);
    logger.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("logger", logger);

    let mut sw = Bridge::with_ports(3);
    sw.fabric_latency = fixed_dist(1e-6);
    sw.clock.drift_ppm = Some(0.0);
    sw.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("sw", sw);

    net.connect("l_peer", ("peer", "eth"), ("sw", "p1"));
    net.connect("l_fusion", ("sw", "p2"), ("fusion", "eth"));
    net.connect("l_logger", ("sw", "p3"), ("logger", "eth"));

    // 10 fps MIPI camera -> 20 ms transfer (completes at 0.020, 0.120, ..., 0.920 s).
    net.mipi_channel(MipiChannelSpec {
        name: "cam0".into(),
        camera: "front_cam".into(),
        ecu: "fusion".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(10.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.2,
        bytes_per_frame: Bytes(100_000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });

    // 10 fps peer Ethernet stream -> released at 0.005, 0.105, ..., 0.905 s.
    let peer_s = net.stream("peer_eth", "peer", "fusion");
    peer_s.criticality = Criticality::Sensing;
    peer_s.bytes_per_frame = Some(Bytes(512.0));
    peer_s.release = Some(Release {
        period_s: Some(ms(100.0)),
        phase_s: ms(5.0),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });

    let out = net.stream("fused_out", "fusion", "logger");
    out.criticality = Criticality::Sensing;
    out.bytes_per_frame = Some(kib(1.0));
    out.release = Some(Release {
        period_s: Some(ms(50.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });

    // 20 fps periodic ECU ticks at 0.00, 0.05, 0.10, ..., 0.95 s (20 ticks over 0.99 s):
    // - even ticks (0.00, 0.10, ..., 0.90): stale (inputs not yet arrived for that 10 fps cycle)
    // - odd ticks  (0.05, 0.15, ..., 0.95): fresh (both MIPI and EthStream arrived since last tick)
    net.pipeline(PipelineSpec {
        name: "pipe_fusion".into(),
        ecu: "fusion".into(),
        trigger: PipelineTrigger::Periodic {
            fps: Hertz(20.0),
            phase_s: Seconds(0.0),
            sync: FrameSync::ExternalSync { domain: None },
            inputs: vec![
                PipelineInput::MipiChannel {
                    channel: "cam0".into(),
                },
                PipelineInput::EthStream {
                    stream: "peer_eth".into(),
                },
            ],
            require_fresh_input,
        },
        processing_delay: fixed_dist(2e-3),
        decimation: 1,
        max_in_flight: None,
        emits: vec!["fused_out".into()],
    });

    net.sim.duration_s = ms(990.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Summary;
    net
}

#[test]
fn periodic_ecu_collects_mipi_and_eth_inputs_stale_and_e2e() {
    let mipi_transfer_s = 0.2 / 10.0; // 20 ms
    let wait_for_tick_s = 0.030; // 50 ms tick - 20 ms transfer end
    let proc_delay_s = 2e-3;

    // 1. require_fresh_input: false -> emits on all 20 ticks (~20 fps), counting stale_ticks > 0.
    let (sum_unconstrained, obs_unconstrained) =
        simulate(build_periodic_collector_network(false).to_spec().unwrap()).unwrap();
    let p_unc = pipeline_summary(&sum_unconstrained, "pipe_fusion");
    let st_unc = stream_summary(&sum_unconstrained, "fused_out");

    assert_eq!(p_unc.triggered, 20);
    assert_eq!(p_unc.emitted, 20);
    assert_eq!(p_unc.stale_ticks, 10);
    assert_eq!(st_unc.frames_delivered, 20);
    assert_eq!(st_unc.frames_lost, 0);
    let stale_id = obs_unconstrained
        .id("collector.pipelines[pipe_fusion].staleTicks")
        .unwrap();
    assert_eq!(obs_unconstrained.get(stale_id) as u64, p_unc.stale_ticks);

    let unc_e2e = st_unc.e2e_max_s.expect("unconstrained e2e_max_s");
    let unc_eth_lat = st_unc.latency_max_s.expect("unconstrained latency_max_s");
    assert!(
        unc_e2e > mipi_transfer_s + wait_for_tick_s + proc_delay_s + unc_eth_lat,
        "expected unconstrained e2e ({unc_e2e}) to exceed fresh-cycle bound due to stale tick age"
    );

    // 2. require_fresh_input: true -> skips the 10 stale ticks (emitted == 10 < 20).
    let (sum_fresh, obs_fresh) =
        simulate(build_periodic_collector_network(true).to_spec().unwrap()).unwrap();
    let p_fresh = pipeline_summary(&sum_fresh, "pipe_fusion");
    let st_fresh = stream_summary(&sum_fresh, "fused_out");

    assert_eq!(p_fresh.stale_ticks, 10);
    assert_eq!(p_fresh.emitted, 10);
    assert!(
        p_fresh.emitted < p_unc.emitted,
        "expected require_fresh_input=true emitted ({}) < unconstrained ({})",
        p_fresh.emitted,
        p_unc.emitted
    );
    assert_eq!(p_fresh.emitted + p_fresh.stale_ticks, 20);
    assert_eq!(st_fresh.frames_delivered, 10);
    assert_eq!(st_fresh.frames_lost, 0);
    let stale_id = obs_fresh
        .id("collector.pipelines[pipe_fusion].staleTicks")
        .unwrap();
    assert_eq!(obs_fresh.get(stale_id) as u64, p_fresh.stale_ticks);

    // Verify E2E latency reflects MIPI transfer + waiting for ECU tick + processing_delay + Ethernet latency.
    let fresh_e2e = st_fresh.e2e_max_s.expect("fresh e2e_max_s");
    let fresh_eth_lat = st_fresh.latency_max_s.expect("fresh latency_max_s");
    let expected_e2e = mipi_transfer_s + wait_for_tick_s + proc_delay_s + fresh_eth_lat;
    assert!(
        (fresh_e2e - expected_e2e).abs() < 1e-6,
        "fresh e2e_max_s={fresh_e2e}, expected {expected_e2e} \
         (mipi={mipi_transfer_s}, wait={wait_for_tick_s}, proc={proc_delay_s}, eth={fresh_eth_lat})"
    );
}

// -------------------------------------------------------------------------------------------------
// 3. MIPI camera DomainClock sync vs FreeRunning drift over 2 s (capture timestamps & frame count)
// -------------------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Collect(Rc<RefCell<Vec<CaptureRecord>>>);

impl CaptureSink for Collect {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.borrow_mut().push(r.clone());
        Ok(())
    }
}

#[test]
fn mipi_camera_domain_clock_sync_vs_free_running_drift() {
    let mut net = Network::new("camSync");

    let mut gm = Ecu::default();
    gm.station.grandmaster_capable = true;
    gm.station.eth = port_with_vlans("eth", [0x02, 0x00, 0x00, 0x60, 0x00, 0x01], vec![100]);
    gm.station.clock.drift_ppm = Some(0.0);
    gm.station.clock.start_offset_s = Some(Seconds(0.0));
    gm.station.clock.domains = vec!["veh_domain".into()];
    net.add_node("gm", gm);

    let mut ecu = Ecu::default();
    ecu.station.eth = port_with_vlans("eth", [0x02, 0x00, 0x00, 0x61, 0x00, 0x01], vec![100]);
    ecu.station.clock.drift_ppm = Some(40.0);
    ecu.station.clock.start_offset_s = Some(us(-120.0));
    ecu.station.clock.domains = vec!["veh_domain".into()];
    net.add_node("ecu", ecu);

    let mut logger = EndStation::default();
    let log_mac = [0x02, 0x00, 0x00, 0x62, 0x00, 0x01];
    logger.eth = port_with_vlans("eth", log_mac, vec![100]);
    logger.clock.drift_ppm = Some(0.0);
    logger.clock.start_offset_s = Some(Seconds(0.0));
    net.add_node("logger", logger);

    let mut sw = Bridge::with_ports(3);
    sw.kind = BridgeKind::TimeAware;
    sw.fabric_latency = fixed_dist(1e-6);
    sw.clock.drift_ppm = Some(0.0);
    sw.clock.start_offset_s = Some(Seconds(0.0));
    sw.clock.domains = vec!["veh_domain".into()];
    for p in &mut sw.ports {
        p.vlans = vec![100];
        p.link_speed_bps = gbps(1.0);
    }
    sw.l2 = Some(L2Forwarding {
        vlans: BTreeMap::from([(
            100,
            VlanDomain {
                fid: 100,
                ports: vec!["p1".into(), "p2".into(), "p3".into()],
            },
        )]),
        static_entries: vec![StaticMacEntry {
            fid: 100,
            mac: log_mac,
            port: "p3".into(),
        }],
        ..L2Forwarding::default()
    });
    net.add_node("sw", sw);

    net.connect("l_gm", ("gm", "eth"), ("sw", "p1"));
    net.connect("l_ecu", ("sw", "p2"), ("ecu", "eth"));
    net.connect("l_log", ("sw", "p3"), ("logger", "eth"));

    // 50 Hz (20 ms period), 0.2 ms MIPI transfer.
    net.mipi_channel(MipiChannelSpec {
        name: "cam_synced".into(),
        camera: "sensor_synced".into(),
        ecu: "ecu".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(50.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.01,
        bytes_per_frame: Bytes(20_000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::DomainClock {
            domain: Some("veh_domain".into()),
        },
        drift_ppm: None,
    });
    net.mipi_channel(MipiChannelSpec {
        name: "cam_free".into(),
        camera: "sensor_free".into(),
        ecu: "ecu".into(),
        port: "csi1".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.0),
        frame_rate_hz: Hertz(50.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.01,
        bytes_per_frame: Bytes(20_000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: Some(500.0),
    });

    for (sname, bytes) in [("out_synced", 200.0), ("out_free", 400.0)] {
        let s = net.stream(sname, "ecu", "logger");
        s.criticality = Criticality::Sensing;
        s.bytes_per_frame = Some(Bytes(bytes));
        s.release = Some(Release {
            period_s: Some(ms(20.0)),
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

    net.pipeline(PipelineSpec {
        name: "pipe_synced".into(),
        ecu: "ecu".into(),
        trigger: PipelineTrigger::MipiChannel {
            channel: "cam_synced".into(),
        },
        processing_delay: fixed_dist(0.0),
        decimation: 1,
        max_in_flight: None,
        emits: vec!["out_synced".into()],
    });
    net.pipeline(PipelineSpec {
        name: "pipe_free".into(),
        ecu: "ecu".into(),
        trigger: PipelineTrigger::MipiChannel {
            channel: "cam_free".into(),
        },
        processing_delay: fixed_dist(0.0),
        decimation: 1,
        max_in_flight: None,
        emits: vec!["out_free".into()],
    });

    net.gptp = GptpDomain {
        name: "veh_domain".into(),
        grandmaster: Some("gm".into()),
        profile: GptpProfile {
            log_sync_interval: -4,
            ..GptpProfile::automotive()
        },
        sync_links: vec![sync_link("l_gm", "gm"), sync_link("l_ecu", "sw")],
        ..GptpDomain::default()
    };
    net.satisfy(
        "SyncVeh",
        "veh_domain",
        RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: ms(500.0),
        },
    );
    // Just shy of 2.0 s: cam_free (500 ppm fast) starts and delivers k=100 at ~1.9992 s,
    // while cam_synced (locked to GM) stops at k=99 (t=1.980 s).
    net.sim.duration_s = Seconds(1.9995);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Summary;

    let sink = Collect::default();
    let req = CaptureRequest {
        ports: vec!["*.logger.eth".into()],
        sink: Box::new(sink.clone()),
    };
    let (summary, _, cap) = simulate_with_capture(net.to_spec().unwrap(), None, Some(req)).unwrap();
    assert!(cap.is_some());

    let ecu_clk = clock_summary(&summary, "ecu");
    assert_eq!(ecu_clk.servo_state, "locked", "{ecu_clk:?}");
    assert!(ecu_clk.max_abs_offset_after_settle_s < 1e-6, "{ecu_clk:?}");

    let m_synced = summary
        .mipi_channels
        .iter()
        .find(|m| m.name == "cam_synced")
        .unwrap();
    let m_free = summary
        .mipi_channels
        .iter()
        .find(|m| m.name == "cam_free")
        .unwrap();
    assert_eq!(m_synced.frames_received, 100);
    assert_eq!(m_free.frames_received, 101);

    let recs = sink.0.borrow();
    let mut synced_ts = Vec::new();
    let mut free_ts = Vec::new();
    for r in recs.iter() {
        let b = r.packet.bytes();
        // Filter VLAN-tagged IPv4 data frames (exclude untagged gPTP).
        let ethertype = u16::from_be_bytes([b[12], b[13]]);
        if ethertype != 0x8100 {
            continue;
        }
        if b.len() < 350 {
            synced_ts.push(r.time.0);
        } else {
            free_ts.push(r.time.0);
        }
    }
    assert_eq!(synced_ts.len(), 100);
    assert_eq!(free_ts.len(), 101);

    // After gPTP locks (k = 25..100, t = 0.50..1.98 s), cam_synced keeps locked 20 ms phase (< 2 us drift).
    let expected_span_ns = 74 * 20_000_000i64;
    let synced_span_err_ns = (synced_ts[99] as i64 - synced_ts[25] as i64 - expected_span_ns).abs();
    assert!(
        synced_span_err_ns < 2_000,
        "DomainClock camera phase drifted unexpectedly: err={synced_span_err_ns} ns"
    );

    // cam_free (+500 ppm) leads cam_synced by ~990 us at frame k = 99 (t ~= 1.98 s).
    let lead_ns = synced_ts[99] as i64 - free_ts[99] as i64;
    assert!(
        (950_000..=1_050_000).contains(&lead_ns),
        "expected FreeRunning (+500 ppm) to lead DomainClock by ~990 us at t=1.98 s, got {lead_ns} ns"
    );
}

// -------------------------------------------------------------------------------------------------
// 4. Phase 5 validation and round-trip (from_spec -> to_spec, JSON, rust_source codegen)
// -------------------------------------------------------------------------------------------------

#[test]
fn phase5_validation_and_round_trip() {
    let base = || {
        let mut net = Network::new("p5_val");
        net.add_node("ecu", Ecu::default());
        net.add_node("other", Ecu::default());
        net.add_node("dst", EndStation::default());
        net.connect("l0", ("ecu", "eth"), ("dst", "eth"));
        net.connect("l1", ("other", "eth"), ("dst", "eth"));
        let s = net.stream("out", "ecu", "dst");
        s.bytes_per_frame = Some(Bytes(256.0));
        s.release = Some(Release {
            period_s: Some(ms(50.0)),
            ..Release::default()
        });
        let s_other = net.stream("other_to_dst", "other", "dst");
        s_other.bytes_per_frame = Some(Bytes(256.0));
        s_other.release = Some(Release {
            period_s: Some(ms(50.0)),
            ..Release::default()
        });
        net.mipi_channel(MipiChannelSpec {
            name: "other_cam".into(),
            camera: "c_other".into(),
            ecu: "other".into(),
            port: "csi0".into(),
            virtual_channel: 0,
            lanes: 4,
            lane_rate_bps: gbps(1.0),
            frame_rate_hz: Hertz(20.0),
            phase_s: Seconds(0.0),
            active_fraction: 0.5,
            bytes_per_frame: Bytes(10_000.0),
            rx_fifo_bytes: None,
            sync: FrameSync::FreeRunning,
            drift_ppm: None,
        });
        net
    };

    // Reject fps <= 0 (0.0 and negative)
    for bad_fps in [0.0, -10.0] {
        let mut n = base();
        n.pipeline(PipelineSpec {
            name: "p_bad_fps".into(),
            ecu: "ecu".into(),
            trigger: PipelineTrigger::Periodic {
                fps: Hertz(bad_fps),
                phase_s: Seconds(0.0),
                sync: FrameSync::FreeRunning,
                inputs: Vec::new(),
                require_fresh_input: false,
            },
            processing_delay: fixed_dist(0.0),
            decimation: 1,
            max_in_flight: None,
            emits: vec!["out".into()],
        });
        assert!(
            NetSim::new(n.to_spec().unwrap()).is_err(),
            "expected error for fps={bad_fps}"
        );
    }

    // Reject negative Periodic phase_s
    {
        let mut n = base();
        n.pipeline(PipelineSpec {
            name: "p_bad_phase".into(),
            ecu: "ecu".into(),
            trigger: PipelineTrigger::Periodic {
                fps: Hertz(20.0),
                phase_s: ms(-1.0),
                sync: FrameSync::FreeRunning,
                inputs: Vec::new(),
                require_fresh_input: false,
            },
            processing_delay: fixed_dist(0.0),
            decimation: 1,
            max_in_flight: None,
            emits: vec!["out".into()],
        });
        assert!(NetSim::new(n.to_spec().unwrap()).is_err());
    }

    // Reject unknown sync domain on MipiChannelSpec and PipelineTrigger::Periodic
    {
        let mut n = base();
        n.mipi_channel(MipiChannelSpec {
            name: "bad_sync_cam".into(),
            camera: "cam".into(),
            ecu: "ecu".into(),
            port: "csi0".into(),
            virtual_channel: 0,
            lanes: 4,
            lane_rate_bps: gbps(1.0),
            frame_rate_hz: Hertz(20.0),
            phase_s: Seconds(0.0),
            active_fraction: 0.5,
            bytes_per_frame: Bytes(10_000.0),
            rx_fifo_bytes: None,
            sync: FrameSync::DomainClock {
                domain: Some("no_such_domain".into()),
            },
            drift_ppm: None,
        });
        assert!(NetSim::new(n.to_spec().unwrap()).is_err());
    }
    {
        let mut n = base();
        n.pipeline(PipelineSpec {
            name: "p_bad_domain".into(),
            ecu: "ecu".into(),
            trigger: PipelineTrigger::Periodic {
                fps: Hertz(20.0),
                phase_s: Seconds(0.0),
                sync: FrameSync::ExternalSync {
                    domain: Some("no_such_domain".into()),
                },
                inputs: Vec::new(),
                require_fresh_input: false,
            },
            processing_delay: fixed_dist(0.0),
            decimation: 1,
            max_in_flight: None,
            emits: vec!["out".into()],
        });
        assert!(NetSim::new(n.to_spec().unwrap()).is_err());
    }

    // Reject wrong-ECU PipelineInput::MipiChannel and PipelineInput::EthStream
    {
        let mut n = base();
        n.pipeline(PipelineSpec {
            name: "p_wrong_mipi_input".into(),
            ecu: "ecu".into(),
            trigger: PipelineTrigger::Periodic {
                fps: Hertz(20.0),
                phase_s: Seconds(0.0),
                sync: FrameSync::FreeRunning,
                inputs: vec![PipelineInput::MipiChannel {
                    channel: "other_cam".into(), // terminates at `other`, not `ecu`
                }],
                require_fresh_input: false,
            },
            processing_delay: fixed_dist(0.0),
            decimation: 1,
            max_in_flight: None,
            emits: vec!["out".into()],
        });
        assert!(NetSim::new(n.to_spec().unwrap()).is_err());
    }
    {
        let mut n = base();
        n.pipeline(PipelineSpec {
            name: "p_wrong_eth_input".into(),
            ecu: "ecu".into(),
            trigger: PipelineTrigger::Periodic {
                fps: Hertz(20.0),
                phase_s: Seconds(0.0),
                sync: FrameSync::FreeRunning,
                inputs: vec![PipelineInput::EthStream {
                    stream: "other_to_dst".into(), // listener is `dst`, not `ecu`
                }],
                require_fresh_input: false,
            },
            processing_delay: fixed_dist(0.0),
            decimation: 1,
            max_in_flight: None,
            emits: vec!["out".into()],
        });
        assert!(NetSim::new(n.to_spec().unwrap()).is_err());
    }

    // Round-trip: Network::from_spec(&spec).to_spec() == spec, JSON, and rust_source codegen
    let mut net = Network::new("p5_rt");
    net.add_node(
        "peer",
        ImportedPart {
            type_name: "Ecu".into(),
            device: ImportedDevice::Ecu(Ecu::default()),
        },
    );
    net.add_node(
        "ecu",
        ImportedPart {
            type_name: "ControlEcu".into(),
            device: ImportedDevice::Ecu(Ecu::default()),
        },
    );
    net.add_node(
        "logger",
        ImportedPart {
            type_name: "EndStation".into(),
            device: ImportedDevice::Station(EndStation::default()),
        },
    );
    net.connect("l_peer", ("peer", "eth"), ("ecu", "eth"));
    net.connect("l_log", ("ecu", "eth"), ("logger", "eth"));

    let s_in = net.stream("peer_in", "peer", "ecu");
    s_in.bytes_per_frame = Some(Bytes(512.0));
    s_in.release = Some(Release {
        period_s: Some(ms(100.0)),
        ..Release::default()
    });
    let s_out = net.stream("log_out", "ecu", "logger");
    s_out.bytes_per_frame = Some(kib(1.0));
    s_out.release = Some(Release {
        period_s: Some(ms(50.0)),
        ..Release::default()
    });

    net.mipi_channel(MipiChannelSpec {
        name: "cam_synced".into(),
        camera: "front".into(),
        ecu: "ecu".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.5),
        frame_rate_hz: Hertz(20.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.4,
        bytes_per_frame: Bytes(500_000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::DomainClock {
            domain: Some("veh".into()),
        },
        drift_ppm: None,
    });
    net.mipi_channel(MipiChannelSpec {
        name: "cam_free".into(),
        camera: "rear".into(),
        ecu: "ecu".into(),
        port: "csi1".into(),
        virtual_channel: 1,
        lanes: 4,
        lane_rate_bps: gbps(1.5),
        frame_rate_hz: Hertz(15.0),
        phase_s: ms(2.0),
        active_fraction: 0.5,
        bytes_per_frame: Bytes(400_000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: Some(150.0),
    });

    net.pipeline(PipelineSpec {
        name: "pipe_periodic".into(),
        ecu: "ecu".into(),
        trigger: PipelineTrigger::Periodic {
            fps: Hertz(20.0),
            phase_s: ms(10.0),
            sync: FrameSync::ExternalSync {
                domain: Some("veh".into()),
            },
            inputs: vec![
                PipelineInput::MipiChannel {
                    channel: "cam_synced".into(),
                },
                PipelineInput::EthStream {
                    stream: "peer_in".into(),
                },
            ],
            require_fresh_input: true,
        },
        processing_delay: fixed_dist(0.002),
        decimation: 1,
        max_in_flight: Some(2),
        emits: vec!["log_out".into()],
    });

    net.gptp.name = "veh".into();
    net.gptp.grandmaster = Some("peer".into());

    let spec = net.to_spec().unwrap();
    let json = serde_json::to_string_pretty(&spec).unwrap();
    let from_json: NetSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(from_json, spec);

    let imported = Network::from_spec(&from_json).unwrap();
    assert_eq!(imported.to_spec().unwrap(), spec);

    let code = rust_source(&imported, "p5_rt", "phase5.sysml").unwrap();
    assert!(code.contains("FrameSync::DomainClock"), "{code}");
    assert!(code.contains("FrameSync::ExternalSync"), "{code}");
    assert!(code.contains("drift_ppm: Some(150.0)"), "{code}");
    assert!(code.contains("PipelineTrigger::Periodic"), "{code}");
    assert!(code.contains("PipelineInput::MipiChannel"), "{code}");
    assert!(code.contains("PipelineInput::EthStream"), "{code}");
    assert!(code.contains("require_fresh_input: true"), "{code}");
}
