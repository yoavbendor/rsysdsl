//! Phase 4 integration tests for the `ecu_logger_mipi` reference model:
//! 1. Nominal simulation: zero `net_check` errors, dual-domain gPTP lock with boundary-clock
//!    relay and cross-domain offset on `logger_pc`, 4 MIPI CSI-2 cameras + chained reactive
//!    pipelines with zero FIFO/overrun/storage drops, zero packet loss, and chained E2E latency.
//! 2. LiveSim + LiveView stepping and RX sink saturation stress test (`storage_drops > 0`).
//! 3. `NetSpec` JSON, `Network::from_spec(&spec).to_spec()`, and Rust codegen round-trip.

use network_live::models::ecu_logger_mipi;
use sysml_net::check::check_all;
use sysml_net::net::codegen::rust_source;
use sysml_net::net::{mbps, EndStation, Network};
use sysml_net::sim::{simulate, ClockSummary, LiveSim, StreamSummary};
use sysml_net::spec::NetSpec;
use sysml_net::view::LiveView;

fn find_clock<'a>(clocks: &'a [ClockSummary], node: &str, domain: &str) -> &'a ClockSummary {
    clocks
        .iter()
        .find(|c| c.node == node && c.domain.as_deref() == Some(domain))
        .unwrap_or_else(|| panic!("missing clock for `{node}` in domain `{domain}`"))
}

fn find_stream<'a>(streams: &'a [StreamSummary], name: &str) -> &'a StreamSummary {
    streams
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("missing stream `{name}`"))
}

#[test]
fn nominal_simulation_passes_checks_sync_pipelines_and_e2e_latency() {
    let net = ecu_logger_mipi::checked_network();
    let spec = net.to_spec().unwrap();
    assert!(
        spec.warnings.is_empty(),
        "unexpected lowering warnings: {:?}",
        spec.warnings
    );

    // 1. net_check must report 0 error findings.
    let (findings, report) = check_all(&spec);
    let errors: Vec<_> = findings.iter().filter(|f| f.is_error()).collect();
    assert!(errors.is_empty(), "unexpected net_check errors: {errors:?}");
    assert!(report.is_some(), "expected burst_bounds report");

    // 2. Run nominal simulation.
    let (summary, obs) = simulate(spec).unwrap();
    assert!(
        summary.warnings.is_empty(),
        "unexpected sim warnings: {:?}",
        summary.warnings
    );
    assert!(
        summary.status.is_pass(),
        "expected all requirements to pass: {:?}",
        summary.requirements
    );

    // 3. Both gPTP domains lock across all members, including relay -> mcu_actuator and
    //    logger_pc's two port-bound clocks.
    for (node, domain, expected_clock) in [
        ("sw_core", "veh_domain", None),
        ("ecu_perception", "veh_domain", None),
        ("mcu_actuator", "veh_domain", None),
        ("logger_pc", "veh_domain", None),
        ("sw_core", "aux_domain", None),
        ("logger_pc", "aux_domain", Some("clock_b")),
    ] {
        let c = find_clock(&summary.clocks, node, domain);
        assert!(c.gptp_member, "{node}/{domain} not a member: {c:?}");
        assert!(!c.is_grandmaster, "{node}/{domain} should be slave: {c:?}");
        assert_eq!(c.clock.as_deref(), expected_clock, "{node}/{domain}: {c:?}");
        assert_eq!(c.servo_state, "locked", "{node}/{domain}: {c:?}");
        assert!(
            c.max_abs_offset_after_settle_s < 1e-6,
            "{node}/{domain} offset too large: {c:?}"
        );
    }

    // 4. Cross-domain offset recorded on logger_pc.
    let logger_cross = summary
        .cross_domain
        .iter()
        .find(|c| c.node == "logger_pc")
        .expect("missing cross_domain entry on logger_pc");
    assert_eq!(logger_cross.from, "veh_domain");
    assert_eq!(logger_cross.to, "aux_domain");
    assert!(logger_cross.samples > 100, "{logger_cross:?}");
    assert!(
        logger_cross.max_abs_error_after_settle_s < 1e-6,
        "{logger_cross:?}"
    );

    // 5. All 4 MIPI channels + both reactive ECU pipeline stages run with 0 drops.
    assert_eq!(summary.mipi_channels.len(), 4);
    let mut total_mipi_rx = 0u64;
    for ch in &summary.mipi_channels {
        assert_eq!(ch.fifo_drops, 0, "{ch:?}");
        assert!(ch.frames_received >= 89, "{ch:?}");
        total_mipi_rx += ch.frames_received;
    }

    assert_eq!(summary.pipelines.len(), 5);
    let perc_pipes: Vec<_> = summary
        .pipelines
        .iter()
        .filter(|p| p.ecu == "ecu_perception")
        .collect();
    assert_eq!(perc_pipes.len(), 4);
    let mut total_perc_emitted = 0u64;
    for p in perc_pipes {
        assert_eq!(p.overrun_drops, 0, "{p:?}");
        assert_eq!(p.emitted, p.triggered, "{p:?}");
        total_perc_emitted += p.emitted;
    }
    assert_eq!(total_perc_emitted, total_mipi_rx);

    let fusion_pipe = summary
        .pipelines
        .iter()
        .find(|p| p.name == "pipe_fusion")
        .expect("missing pipe_fusion");
    assert_eq!(fusion_pipe.ecu, "ecu_fusion");
    assert_eq!(fusion_pipe.overrun_drops, 0, "{fusion_pipe:?}");
    assert_eq!(fusion_pipe.triggered, total_perc_emitted, "{fusion_pipe:?}");
    assert_eq!(
        fusion_pipe.emitted, fusion_pipe.triggered,
        "{fusion_pipe:?}"
    );

    assert_eq!(summary.storage_drops, 0);
    let unwanted_id = obs
        .id("ecu_logger_mipi.logger_pc.stack.unwantedFrames")
        .unwrap();
    assert_eq!(obs.get(unwanted_id), 0.0);

    // 6. All multicast and unicast streams deliver with 0 loss and 0 deadline misses.
    let expected_streams = [
        ("cam_log_eth0", Some("cam_log"), total_perc_emitted),
        ("cam_log_eth1", Some("cam_log"), total_perc_emitted),
        ("perc_objects", None, total_perc_emitted),
        ("ctrl_cmd", None, fusion_pipe.emitted),
        ("fusion_log", Some("fusion_log"), fusion_pipe.emitted),
        ("health_perc", None, 60),
        ("health_fusion", None, 60),
        ("health_actuator", None, 60),
        ("health_aux", None, 60),
    ];
    assert_eq!(summary.streams.len(), expected_streams.len());
    for (name, mcast_group, min_count) in expected_streams {
        let s = find_stream(&summary.streams, name);
        assert_eq!(s.multicast_group.as_deref(), mcast_group, "{s:?}");
        assert_eq!(s.frames_lost, 0, "{s:?}");
        assert_eq!(s.deadline_misses, 0, "{s:?}");
        assert_eq!(s.in_flight_at_end, 0, "{s:?}");
        assert_eq!(s.frames_delivered, s.frames_released, "{s:?}");
        assert!(s.frames_delivered >= min_count, "{name}: {s:?}");
    }

    // 7. Chained E2E latency on ctrl_cmd reflects MIPI + ECU1 + Eth1 + ECU2 + Eth2.
    let mipi_transfer_s = 0.8 / 30.0; // 26.667 ms
    let ecu1_proc_s = 2e-3;
    let ecu2_proc_s = 1.5e-3;
    let perc_s = find_stream(&summary.streams, "perc_objects");
    let ctrl_s = find_stream(&summary.streams, "ctrl_cmd");
    let e2e_ctrl_max = ctrl_s.e2e_max_s.expect("ctrl_cmd e2e_max_s");
    let eth1_lat_min = perc_s.latency_min_s.expect("perc_objects latency_min_s");
    let eth2_lat_min = ctrl_s.latency_min_s.expect("ctrl_cmd latency_min_s");
    let min_chain_s = mipi_transfer_s + ecu1_proc_s + eth1_lat_min + ecu2_proc_s + eth2_lat_min;
    assert!(
        e2e_ctrl_max >= min_chain_s,
        "ctrl_cmd e2e_max_s ({e2e_ctrl_max}) < MIPI+ECU1+Eth1+ECU2+Eth2 ({min_chain_s})"
    );
    assert!(
        (e2e_ctrl_max - min_chain_s).abs() < 2e-4,
        "unexpectedly large queueing delta: e2e_ctrl_max={e2e_ctrl_max}, min_chain_s={min_chain_s}"
    );

    println!(
        "nominal: storage_drops={}, cross_domain(max={:.3e}s, samples={}), ctrl_cmd(lat_max={:.3e}s, e2e_max={:.6}s)",
        summary.storage_drops,
        logger_cross.max_abs_error_after_settle_s,
        logger_cross.samples,
        ctrl_s.latency_max_s.unwrap(),
        e2e_ctrl_max,
    );
    for c in &summary.clocks {
        if !c.is_grandmaster && c.gptp_member {
            println!(
                "  clock {} ({:?}, {:?}): state={}, max_off={:.3e}s, syncs={}",
                c.node,
                c.domain,
                c.clock,
                c.servo_state,
                c.max_abs_offset_after_settle_s,
                c.syncs_received
            );
        }
    }
}

#[test]
fn live_sim_steps_cleanly_and_sink_saturation_causes_storage_drops() {
    // 1. LiveSim + LiveView stepping over nominal ecu_logger_mipi.
    let mut live = LiveSim::new(ecu_logger_mipi::model()).unwrap();
    let mut view = LiveView::new(&live, 60);
    let mut total_rows = 0usize;
    while !view.done() {
        let rows = view.advance(&mut live, 10).unwrap();
        total_rows += rows.len();
    }
    assert_eq!(total_rows, 60);

    {
        let logger = live.model().part::<EndStation>("logger_pc").unwrap();
        assert_eq!(logger.clock.live.servo_state, "locked");
        assert_eq!(logger.other_clocks[0].clock.live.servo_state, "locked");
    }
    let live_summary = live.finish().unwrap();
    assert!(
        live_summary.status.is_pass(),
        "{:?}",
        live_summary.requirements
    );
    assert_eq!(live_summary.storage_drops, 0);

    // 2. Stress test: throttle logger_pc's RX sink rate to trigger storage_drops > 0.
    let mut stressed = ecu_logger_mipi::model();
    {
        let logger = stressed.part_mut::<EndStation>("logger_pc").unwrap();
        logger.stack.rx_sink_rate_bps = Some(mbps(10.0)); // 10 Mbps << ~33 Mbps aggregate logging RX
    }
    let (stress_summary, stress_obs) = simulate(stressed.to_spec().unwrap()).unwrap();
    assert!(
        stress_summary.storage_drops > 0,
        "expected storage_drops > 0 under throttled RX sink: {stress_summary:?}"
    );
    let drops_id = stress_obs
        .id("ecu_logger_mipi.logger_pc.stack.storageDrops")
        .unwrap();
    assert_eq!(
        stress_obs.get(drops_id) as u64,
        stress_summary.storage_drops
    );
    let lost_log_frames: u64 = ["cam_log_eth0", "cam_log_eth1", "fusion_log"]
        .into_iter()
        .map(|name| find_stream(&stress_summary.streams, name).frames_lost)
        .sum();
    assert!(
        lost_log_frames > 0,
        "expected logger stream frame losses under RX sink saturation"
    );
    println!(
        "stress(rx_sink_rate=10Mbps): storage_drops={}, lost_log_frames={}",
        stress_summary.storage_drops, lost_log_frames
    );
}

#[test]
fn round_trip_from_spec_to_spec_json_and_codegen() {
    let spec = ecu_logger_mipi::model().to_spec().unwrap();

    let json = serde_json::to_string_pretty(&spec).unwrap();
    let from_json: NetSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(from_json, spec);

    let imported = Network::from_spec(&from_json).unwrap();
    assert_eq!(imported.to_spec().unwrap(), spec);

    let code = rust_source(&imported, "ecu_logger_mipi", "phase4").unwrap();
    assert!(
        code.contains("pub fn ecu_logger_mipi() -> Network"),
        "{code}"
    );
    assert!(code.contains("gptp_relay: true"), "{code}");
    assert!(code.contains("net.mipi_channel(MipiChannelSpec"), "{code}");
    assert!(code.contains("net.pipeline(PipelineSpec"), "{code}");
    assert!(
        code.contains("rx_sink_rate_bps: Some(mbps(250.0))"),
        "{code}"
    );
}
