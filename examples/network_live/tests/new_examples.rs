//! Integration tests for `harmonic_burst_lab` and `multi_ecu_adas_logger`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use network_live::models::{harmonic_burst_lab, multi_ecu_adas_logger};
use sysml_net::capture::{CaptureRecord, CaptureSink, Direction, PcapNgWriter};
use sysml_net::check::check_all;
use sysml_net::net::{EndStation, Network};
use sysml_net::sim::{
    simulate, simulate_with_capture, CaptureRequest, ClockSummary, LiveSim, RunSummary,
    StreamSummary,
};
use sysml_net::spec::NetSpec;
use sysml_net::view::LiveView;

#[derive(Clone, Default)]
struct Collect(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Collect {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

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

fn port_peak_queue_bytes(summary: &RunSummary, suffix: &str) -> f64 {
    summary
        .ports
        .iter()
        .find(|p| p.path.ends_with(suffix))
        .unwrap_or_else(|| panic!("missing port ending with `{suffix}`"))
        .queues
        .iter()
        .map(|q| q.max_occupancy_b)
        .fold(0.0, f64::max)
}

#[test]
fn harmonic_burst_lab_checks_burst_comparison_pcapng_and_round_trip() {
    let run_mode = |mut net: Network, label: &str| -> (NetSpec, RunSummary) {
        net.checked = true; // Variants of a model with the line.
        let spec = net.to_spec().unwrap();
        assert!(
            spec.warnings.is_empty(),
            "[{label}] unexpected lowering warnings: {:?}",
            spec.warnings
        );
        let (findings, report) = check_all(&spec);
        let errors: Vec<_> = findings.iter().filter(|f| f.is_error()).collect();
        assert!(
            errors.is_empty(),
            "[{label}] unexpected net_check errors: {errors:?}"
        );
        assert!(report.is_some(), "[{label}] expected burst_bounds report");

        let (summary, _) = simulate(spec.clone()).unwrap();
        assert!(
            summary.warnings.is_empty(),
            "[{label}] unexpected sim warnings: {:?}",
            summary.warnings
        );
        assert!(
            summary.status.is_pass(),
            "[{label}] expected requirements to pass: {:?}",
            summary.requirements
        );
        assert_eq!(summary.storage_drops, 0, "[{label}] storage_drops");
        for ch in &summary.mipi_channels {
            assert_eq!(ch.fifo_drops, 0, "[{label}] mipi drop on {}", ch.name);
        }
        for p in &summary.pipelines {
            assert_eq!(p.overrun_drops, 0, "[{label}] pipeline drop on {}", p.name);
        }
        for st in &summary.streams {
            assert_eq!(st.frames_lost, 0, "[{label}] lost on {}", st.name);
            assert_eq!(st.deadline_misses, 0, "[{label}] missed on {}", st.name);
            assert_eq!(
                st.frames_delivered, st.frames_released,
                "[{label}] conservation on {}",
                st.name
            );
        }
        (spec, summary)
    };

    let (aligned_spec, aligned) = run_mode(harmonic_burst_lab::model(), "synced+aligned");
    let (_, staggered) = run_mode(
        harmonic_burst_lab::model_with_sync(true, true),
        "synced+staggered",
    );
    let (_, free_running) = run_mode(
        harmonic_burst_lab::model_with_sync(false, false),
        "free-running",
    );

    // Synced modes lock every node in veh_domain < 1 us.
    for node in [
        "ecu_vision",
        "ecu_fusion",
        "ecu_planner",
        "logger_pc",
        "mcu_ctrl",
    ] {
        let c = aligned
            .clocks
            .iter()
            .find(|c| c.node == node)
            .unwrap_or_else(|| panic!("missing clock for `{node}`"));
        assert_eq!(c.servo_state, "locked", "{c:?}");
        assert!(c.max_abs_offset_after_settle_s < 1e-6, "{c:?}");
    }

    // Compare peak switch egress queue depth toward logger_pc (`sw_core.egress[p4]`).
    let q_aligned = port_peak_queue_bytes(&aligned, "sw_core.egress[p4]");
    let q_staggered = port_peak_queue_bytes(&staggered, "sw_core.egress[p4]");
    let q_free = port_peak_queue_bytes(&free_running, "sw_core.egress[p4]");
    println!(
        "harmonic_burst_lab peak sw_core.egress[p4] queue depth: \
         synced+aligned={q_aligned:.0} B, synced+staggered={q_staggered:.0} B, free-running={q_free:.0} B"
    );
    assert!(
        q_aligned > q_staggered * 2.0 && q_aligned > q_free * 1.5,
        "expected synced+aligned peak queue ({q_aligned}) > synced+staggered ({q_staggered}) and free-running ({q_free})"
    );

    // Capture to PCAPNG and verify monotonic timestamps + valid Ethernet/VLAN/IPv4 headers.
    let cap = Collect::default();
    let req = CaptureRequest {
        ports: vec!["harmonic_burst_lab.sw_core.p4".into()],
        sink: Box::new(cap.clone()),
    };
    let (_, _, cap_res) = simulate_with_capture(aligned_spec.clone(), None, Some(req)).unwrap();
    let cap_res = cap_res.unwrap();
    let records = cap.0.lock().unwrap().clone();
    assert!(!records.is_empty());
    assert_eq!(cap_res.records as usize, records.len());

    let mut writer = PcapNgWriter::new(Vec::new()).unwrap();
    for rec in &records {
        writer.record(rec).unwrap();
    }
    let pcap_bytes = writer.finish().unwrap();
    assert!(pcap_bytes.len() > 64);
    assert_eq!(
        u32::from_le_bytes(pcap_bytes[0..4].try_into().unwrap()),
        0x0a0d0d0a,
        "expected PCAPNG SHB magic"
    );

    let mut last_ts: HashMap<(String, bool), u64> = HashMap::new();
    let mut saw_vlan_100 = false;
    let mut saw_vlan_300 = false;
    let mut saw_ipv4 = false;
    for (idx, r) in records.iter().enumerate() {
        let key = (r.port.clone(), r.direction == Direction::Egress);
        if let Some(&prev) = last_ts.get(&key) {
            assert!(
                r.time.0 >= prev,
                "non-monotonic timestamp at record #{idx}: {} < {prev}",
                r.time.0
            );
        }
        last_ts.insert(key, r.time.0);

        let b = r.packet.bytes();
        assert!(b.len() >= 60, "short Ethernet frame at #{idx}: {}", b.len());
        let tpid = u16::from_be_bytes([b[12], b[13]]);
        let (ethertype, l3_off) = if tpid == 0x8100 {
            let tci = u16::from_be_bytes([b[14], b[15]]);
            let vid = tci & 0x0fff;
            assert!(
                matches!(vid, 100 | 200 | 300),
                "unexpected VLAN ID {vid} at #{idx}"
            );
            if vid == 100 {
                saw_vlan_100 = true;
            } else if vid == 300 {
                saw_vlan_300 = true;
            }
            (u16::from_be_bytes([b[16], b[17]]), 18usize)
        } else {
            (tpid, 14usize)
        };
        if ethertype == 0x0800 {
            saw_ipv4 = true;
            assert!(b.len() >= l3_off + 20, "truncated IPv4 header at #{idx}");
            assert_eq!(b[l3_off] >> 4, 4, "invalid IPv4 version at #{idx}");
            let ihl = ((b[l3_off] & 0x0f) as usize) * 4;
            assert!(ihl >= 20, "invalid IPv4 IHL {ihl} at #{idx}");
            let total_len = u16::from_be_bytes([b[l3_off + 2], b[l3_off + 3]]) as usize;
            assert!(
                total_len >= ihl && l3_off + total_len <= b.len(),
                "invalid IPv4 total_len {total_len} at #{idx}"
            );
        }
    }
    assert!(saw_vlan_100 && saw_vlan_300 && saw_ipv4);

    // from_spec / to_spec & JSON round-trip.
    let json = serde_json::to_string(&aligned_spec).unwrap();
    let from_json: NetSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(from_json, aligned_spec);
    let round_tripped = Network::from_spec(&from_json).unwrap();
    assert_eq!(round_tripped.to_spec().unwrap(), aligned_spec);
}

#[test]
fn multi_ecu_adas_logger_checks_dual_domains_mipi_pipelines_round_trip_and_live() {
    let net = multi_ecu_adas_logger::checked_network();
    let spec = net.to_spec().unwrap();
    assert!(
        spec.warnings.is_empty(),
        "unexpected lowering warnings: {:?}",
        spec.warnings
    );

    // 1. net_check 0 errors.
    let (findings, report) = check_all(&spec);
    let errors: Vec<_> = findings.iter().filter(|f| f.is_error()).collect();
    assert!(errors.is_empty(), "unexpected net_check errors: {errors:?}");
    assert!(report.is_some(), "expected burst_bounds report");

    // 2. Full simulation.
    let (summary, obs) = simulate(spec.clone()).unwrap();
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
    assert_eq!(summary.storage_drops, 0);

    // 3. Both gPTP domains lock (< 1 us), including logger_pc's eth0 (veh_domain) and eth2 (aux_domain).
    for (node, domain, expected_clock) in [
        ("sw_front", "veh_domain", None),
        ("sw_rear", "veh_domain", None),
        ("ecu_front", "veh_domain", None),
        ("ecu_rear", "veh_domain", None),
        ("mcu_chassis", "veh_domain", None),
        ("logger_pc", "veh_domain", None),
        ("sw_rear", "aux_domain", None),
        ("logger_pc", "aux_domain", Some("clock_aux")),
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

    // 4. logger_pc records accurate cross_domain offset across eth0 (veh_domain) and eth2 (aux_domain).
    let logger_cross = summary
        .cross_domain
        .iter()
        .find(|c| c.node == "logger_pc")
        .expect("missing cross_domain on logger_pc");
    assert_eq!(logger_cross.from, "veh_domain");
    assert_eq!(logger_cross.to, "aux_domain");
    assert!(logger_cross.samples > 100, "{logger_cross:?}");
    assert!(
        logger_cross.max_abs_error_after_settle_s < 1e-6,
        "{logger_cross:?}"
    );
    let cross_obs_id = obs
        .id("multi_ecu_adas_logger.logger_pc.crossOffset[aux_domain]")
        .unwrap();
    assert!(obs.get(cross_obs_id).abs() < 1e-6);

    // 5. All 4 MIPI channels + 3 periodic ECU pipelines run with 0 drops.
    assert_eq!(summary.mipi_channels.len(), 4);
    for ch in &summary.mipi_channels {
        assert_eq!(ch.fifo_drops, 0, "{ch:?}");
        assert!(ch.frames_received > 0, "{ch:?}");
    }
    assert_eq!(summary.pipelines.len(), 3);
    for p in &summary.pipelines {
        assert_eq!(p.overrun_drops, 0, "{p:?}");
        assert!(p.emitted > 0, "{p:?}");
        assert_eq!(p.emitted, p.triggered, "{p:?}");
    }

    // 6. All multicast and unicast streams deliver with 0 loss.
    let expected_streams = [
        ("front_log_eth0", Some("front_log")),
        ("front_log_eth1", Some("front_log")),
        ("rear_log_eth0", Some("rear_log")),
        ("rear_log_eth1", Some("rear_log")),
        ("fusion_log_eth0", Some("fusion_log")),
        ("fusion_log_eth1", Some("fusion_log")),
        ("perc_front", None),
        ("perc_rear", None),
        ("ctrl_chassis", None),
        ("health_central", None),
        ("health_chassis", None),
        ("diag_aux", None),
    ];
    assert_eq!(summary.streams.len(), expected_streams.len());
    for (name, mcast_group) in expected_streams {
        let s = find_stream(&summary.streams, name);
        assert_eq!(s.multicast_group.as_deref(), mcast_group, "{s:?}");
        assert_eq!(s.frames_lost, 0, "{s:?}");
        assert_eq!(s.deadline_misses, 0, "{s:?}");
        assert_eq!(s.in_flight_at_end, 0, "{s:?}");
        assert!(s.frames_delivered > 0, "{s:?}");
        assert_eq!(s.frames_delivered, s.frames_released, "{s:?}");
    }

    println!(
        "multi_ecu_adas_logger: cross_domain(max={:.3e}s, samples={}), streams={}, storage_drops={}",
        logger_cross.max_abs_error_after_settle_s,
        logger_cross.samples,
        summary.streams.len(),
        summary.storage_drops
    );

    // 7. from_spec / to_spec round-trip.
    let json = serde_json::to_string(&spec).unwrap();
    let from_json: NetSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(from_json, spec);
    let round_tripped = Network::from_spec(&from_json).unwrap();
    assert_eq!(round_tripped.to_spec().unwrap(), spec);

    // 8. LiveSim + LiveView steps cleanly.
    let mut live = LiveSim::new(multi_ecu_adas_logger::model()).unwrap();
    let mut view = LiveView::new(&live, 50);
    let mut total_rows = 0usize;
    while !view.done() {
        let rows = view.advance(&mut live, 10).unwrap();
        total_rows += rows.len();
    }
    assert_eq!(total_rows, 50);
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
}
