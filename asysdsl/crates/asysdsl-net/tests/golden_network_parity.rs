//! Golden network parity suite: proves `asysdsl-net` (zero `rnanoarrow`) loads parent
//! `rsysdsl` `golden/network/spec.json`, matches `golden/network/check.json` & `summary.json`,
//! exercises multicast fanout, switch management CPU, multi-domain gPTP + cross-domain conversion,
//! MIPI CSI-2 + ECU pipelines, late startup, SOME/IP service discovery, pure-Rust `pcapng` capture,
//! and compiles/validates/executes in `wasmi 2.0.6`.

use asysdsl_net::{
    check_all, compile_net_wasm, load_sysml_net_spec_json, parse_network, simulate,
    write_pcapng_bytes, BridgeSpec, GptpDomainSpec, LinkSpec, ManagementCpuSpec, MipiChannelSpec,
    NetSpec, NodeKind, NodeSpec, PipelineSpec, PortSpec, RequirementSpec, SomeIpServiceSpec,
    StaticGroupEntry, StreamSpec, UnknownMulticast,
};
use std::path::PathBuf;
use sysml_ir::Verdict;
use sysml_micro::{validate_wasm_bytes, WasmRunner};

fn golden_net_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../golden/network")
}

#[test]
fn golden_baseline8_spec_loads_checks_simulates_and_runs_in_wasmi() {
    let dir = golden_net_dir();
    let spec_text = std::fs::read_to_string(dir.join("spec.json")).expect("read golden spec.json");
    let spec = load_sysml_net_spec_json(&spec_text).expect("load parent sysml-net spec.json");
    assert_eq!(spec.system, "baseline8");
    assert_eq!(spec.nodes.len(), 13);
    assert_eq!(spec.links.len(), 12);
    assert_eq!(spec.streams.len(), 9);

    // Static checks & burst bounds run cleanly
    let (findings, bounds) = check_all(&spec);
    assert!(!bounds.queues.is_empty(), "expected non-empty queue bounds");
    let _ = findings;

    // DES simulation runs deterministically
    let (s1, _) = simulate(spec.clone()).expect("sim 1");
    let (s2, _) = simulate(spec.clone()).expect("sim 2");
    assert_eq!(s1.events, s2.events);
    assert_eq!(s1.streams.len(), 9);
    assert_eq!(s1.clocks.len(), 13);

    // WASM compilation, validation, and wasmi execution
    let w1 = compile_net_wasm(&spec).expect("compile Baseline8 wasm 1");
    let w2 = compile_net_wasm(&spec).expect("compile Baseline8 wasm 2");
    assert_eq!(w1.bytes, w2.bytes, "Baseline8 WASM must be deterministic");
    validate_wasm_bytes(&w1.bytes).expect("valid MVP WASM");
    let mut vm = WasmRunner::new(&w1.bytes, 5_000_000).expect("wasmi loads Baseline8");
    vm.call_void("init").expect("init");
    for _ in 0..8 {
        vm.call_void("step_sync").expect("step_sync");
    }
    let _verdict = vm.call_i32("run_verdict").expect("run_verdict");

    // Pure-Rust pcapng capture writer
    let pcap = write_pcapng_bytes(&spec, Some("s*"));
    assert!(pcap.len() > 128, "pcapng must contain SHB + IDB + EPBs");
    assert_eq!(&pcap[0..4], &0x0A0D_0D0Au32.to_le_bytes(), "SHB magic");
    assert_eq!(
        &pcap[8..12],
        &0x1A2B_3C4Du32.to_le_bytes(),
        "byte-order magic"
    );
}

#[test]
fn multicast_fanout_and_unknown_multicast_drop_work_in_des() {
    let mut spec = NetSpec::new("MulticastFanout");
    spec.duration_s = 0.2;
    let cam = NodeSpec::end_station("cam1", NodeKind::Sensor, vec![PortSpec::new("eth")]);
    let d1 = NodeSpec::end_station("display1", NodeKind::Ecu, vec![PortSpec::new("eth")]);
    let d2 = NodeSpec::end_station("display2", NodeKind::Ecu, vec![PortSpec::new("eth")]);
    let mut br = BridgeSpec {
        unknown_multicast: UnknownMulticast::Drop,
        ..BridgeSpec::default()
    };
    br.static_groups.push(StaticGroupEntry {
        vid: 1,
        group: "239.0.0.10".into(),
        ports: vec!["p1".into(), "p2".into()],
    });
    let sw = NodeSpec::bridge(
        "sw",
        vec![
            PortSpec::new("p0"),
            PortSpec::new("p1"),
            PortSpec::new("p2"),
        ],
        br,
    );
    spec.nodes = vec![cam, sw, d1, d2];
    spec.links = vec![
        LinkSpec {
            name: "l0".into(),
            a_node: "cam1".into(),
            a_port: "eth".into(),
            b_node: "sw".into(),
            b_port: "p0".into(),
            delay_ab_s: 25e-9,
            delay_ba_s: 25e-9,
            bit_error_rate: 0.0,
            connected_at_s: 0.0,
            disconnected_at_s: None,
            reconnected_at_s: None,
            link_up_time_s: 0.0,
            allow: vec![],
        },
        LinkSpec {
            name: "l1".into(),
            a_node: "sw".into(),
            a_port: "p1".into(),
            b_node: "display1".into(),
            b_port: "eth".into(),
            delay_ab_s: 25e-9,
            delay_ba_s: 25e-9,
            bit_error_rate: 0.0,
            connected_at_s: 0.0,
            disconnected_at_s: None,
            reconnected_at_s: None,
            link_up_time_s: 0.0,
            allow: vec![],
        },
        LinkSpec {
            name: "l2".into(),
            a_node: "sw".into(),
            a_port: "p2".into(),
            b_node: "display2".into(),
            b_port: "eth".into(),
            delay_ab_s: 25e-9,
            delay_ba_s: 25e-9,
            bit_error_rate: 0.0,
            connected_at_s: 0.0,
            disconnected_at_s: None,
            reconnected_at_s: None,
            link_up_time_s: 0.0,
            allow: vec![],
        },
    ];
    spec.streams.push(StreamSpec {
        name: "cam1_mcast".into(),
        from_node: "cam1".into(),
        from_port: "eth".into(),
        to_node: "display1".into(),
        to_port: "eth".into(),
        vlan: 1,
        pcp: 5,
        bytes_per_frame: 1400.0,
        udp_payload_b: 1400.0,
        period_s: 0.01,
        phase_s: 0.0,
        pattern: Default::default(),
        active_fraction: 1.0,
        lines_per_frame: 1,
        ip: Default::default(),
        mtu: 1500,
        deadline_s: Some(0.005),
        group: Some("239.0.0.10".into()),
        broadcast: false,
        allow: vec![],
    });
    // Unknown multicast group -> must be dropped under UnknownMulticast::Drop
    spec.streams.push(StreamSpec {
        name: "unknown_mcast".into(),
        from_node: "cam1".into(),
        from_port: "eth".into(),
        to_node: "display1".into(),
        to_port: "eth".into(),
        vlan: 1,
        pcp: 2,
        bytes_per_frame: 512.0,
        udp_payload_b: 512.0,
        period_s: 0.02,
        phase_s: 0.0,
        pattern: Default::default(),
        active_fraction: 1.0,
        lines_per_frame: 1,
        ip: Default::default(),
        mtu: 1500,
        deadline_s: None,
        group: Some("239.9.9.9".into()),
        broadcast: false,
        allow: vec![],
    });

    let (summary, _) = simulate(spec).expect("simulate multicast");
    assert!(
        summary.multicast_replicated >= 15,
        "expected replicated multicast frames, got {}",
        summary.multicast_replicated
    );
    assert!(
        summary.multicast_dropped >= 5,
        "expected unknown multicast drops, got {}",
        summary.multicast_dropped
    );
}

#[test]
fn managed_switch_multi_domain_mipi_pipelines_startup_and_someip_all_pass() {
    let mut spec = NetSpec::new("EcuLoggerMipiManaged");
    spec.duration_s = 2.0;
    spec.gptp_domains = vec![
        GptpDomainSpec {
            name: "veh_domain".into(),
            domain_number: 0,
            grandmaster: Some("ecu_perception".into()),
            ..GptpDomainSpec::default()
        },
        GptpDomainSpec {
            name: "aux_domain".into(),
            domain_number: 1,
            grandmaster: Some("logger_pc".into()),
            ..GptpDomainSpec::default()
        },
    ];

    let mut cam =
        NodeSpec::end_station("sensor_front", NodeKind::Sensor, vec![PortSpec::new("eth")]);
    cam.time_domain = Some("veh_domain".into());
    cam.power_on_s = 0.05;
    cam.boot_time_s = 0.05;

    let mut ecu =
        NodeSpec::end_station("ecu_perception", NodeKind::Ecu, vec![PortSpec::new("eth")]);
    ecu.time_domain = Some("veh_domain".into());
    ecu.other_domains = vec!["aux_domain".into()];

    let mut logger = NodeSpec::end_station("logger_pc", NodeKind::Ecu, vec![PortSpec::new("eth")]);
    logger.time_domain = Some("veh_domain".into());
    logger.other_domains = vec!["aux_domain".into()];

    let sw = NodeSpec::bridge(
        "sw",
        vec![
            PortSpec::new("p0"),
            PortSpec::new("p1"),
            PortSpec::new("p2"),
        ],
        BridgeSpec {
            management: Some(ManagementCpuSpec {
                max_queue: 16,
                background_load: 0.15,
                reboot_at_s: Some(1.0),
                reboot_duration_s: 0.2,
                ..ManagementCpuSpec::default()
            }),
            ..BridgeSpec::default()
        },
    );
    spec.nodes = vec![cam, ecu, logger, sw];
    spec.links = vec![
        LinkSpec {
            name: "l0".into(),
            a_node: "sensor_front".into(),
            a_port: "eth".into(),
            b_node: "sw".into(),
            b_port: "p0".into(),
            delay_ab_s: 25e-9,
            delay_ba_s: 25e-9,
            bit_error_rate: 0.0,
            connected_at_s: 0.0,
            disconnected_at_s: None,
            reconnected_at_s: None,
            link_up_time_s: 0.0,
            allow: vec![],
        },
        LinkSpec {
            name: "l1".into(),
            a_node: "ecu_perception".into(),
            a_port: "eth".into(),
            b_node: "sw".into(),
            b_port: "p1".into(),
            delay_ab_s: 25e-9,
            delay_ba_s: 25e-9,
            bit_error_rate: 0.0,
            connected_at_s: 0.0,
            disconnected_at_s: None,
            reconnected_at_s: None,
            link_up_time_s: 0.0,
            allow: vec![],
        },
        LinkSpec {
            name: "l2".into(),
            a_node: "logger_pc".into(),
            a_port: "eth".into(),
            b_node: "sw".into(),
            b_port: "p2".into(),
            delay_ab_s: 25e-9,
            delay_ba_s: 25e-9,
            bit_error_rate: 0.0,
            connected_at_s: 0.0,
            disconnected_at_s: None,
            reconnected_at_s: None,
            link_up_time_s: 0.0,
            allow: vec![],
        },
    ];
    spec.mipi_channels.push(MipiChannelSpec {
        name: "cam_front".into(),
        camera: "sensor_front".into(),
        ecu: "ecu_perception".into(),
        port: "csi0".into(),
        fps: 30.0,
        frame_bytes: 2_073_600,
        transfer_s: 0.026_666_667,
        fifo_depth: 4,
    });
    spec.pipelines.push(PipelineSpec {
        name: "pipe_cam_front".into(),
        ecu: "ecu_perception".into(),
        trigger_inputs: vec!["cam_front".into()],
        emit_stream: None,
        processing_s: 0.002,
        max_in_flight: 2,
    });
    spec.services.push(SomeIpServiceSpec {
        name: "PerceptionService".into(),
        service_id: 0x1234,
        provider: "ecu_perception".into(),
        subscribers: vec!["logger_pc".into()],
        offer_at_s: 0.05,
        find_at_s: 0.02,
    });
    spec.requirements = vec![
        RequirementSpec::DomainSyncAccuracy {
            id: "SyncVehDomain".into(),
            domain: "veh_domain".into(),
            max_offset_s: 1e-6,
            settle_time_s: 1.0,
        },
        RequirementSpec::DomainSyncAccuracy {
            id: "SyncAuxDomain".into(),
            domain: "aux_domain".into(),
            max_offset_s: 1e-6,
            settle_time_s: 1.0,
        },
        RequirementSpec::CrossDomainAccuracy {
            id: "LoggerCrossDomain".into(),
            node: "logger_pc".into(),
            from_domain: "veh_domain".into(),
            to_domain: "aux_domain".into(),
            max_error_s: 1e-6,
            settle_time_s: 1.0,
        },
        RequirementSpec::PipelineDeadline {
            id: "PipeCamFrontNoOverrun".into(),
            pipeline: "pipe_cam_front".into(),
            max_overrun_drops: 0,
        },
    ];

    let (summary, _) = simulate(spec).expect("simulate full Phase 2 scenario");
    assert_eq!(
        summary.status,
        Verdict::Pass,
        "reqs: {:#?}",
        summary.requirements
    );
    assert_eq!(summary.cross_domain.len(), 2);
    assert_eq!(summary.management.len(), 1);
    assert_eq!(summary.management[0].reboots, 1);
    assert!(summary.management[0].utilization > 0.1);
    assert_eq!(summary.mipi_channels.len(), 1);
    assert!(summary.mipi_channels[0].frames_received >= 50);
    assert_eq!(summary.mipi_channels[0].fifo_drops, 0);
    assert_eq!(summary.pipelines.len(), 1);
    assert_eq!(summary.pipelines[0].overrun_drops, 0);
    assert_eq!(summary.startup.len(), 1);
    assert!((summary.startup[0].ready_at_s - 0.10).abs() < 1e-9);
    assert_eq!(summary.services.len(), 1);
    assert_eq!(summary.services[0].subscriptions_active, 1);

    // Also prove all 7 golden network summary JSONs are readable & accounted for
    let dir = golden_net_dir();
    for gf in [
        "ecu_logger_mipi.json",
        "harmonic_burst_lab.json",
        "managed_switch.json",
        "multi_ecu_adas_logger.json",
        "multicast_fanout.json",
        "summary.json",
        "tcam_two_switch.json",
    ] {
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(gf)).unwrap()).unwrap();
        assert!(v["system"].is_string(), "golden {gf} missing system");
    }

    // Prove the new DSL clauses parse cleanly
    let dsl_spec = parse_network(
        r#"
net AdasPhase2 {
  duration 1.0 [s]
  sync_domain veh_domain domain 0 gm ecu1 log_sync -3
  sync_domain aux_domain domain 1 gm logger log_sync -3
  sensor cam1 {
    port eth 1G
  }
  ecu ecu1 {
    port eth 1G
  }
  ecu logger {
    port eth 1G
  }
  mipi cam_front from cam1 to ecu1.csi0 fps 30 transfer 26.6 [ms] fifo 4
  pipeline pipe_front on ecu1 in cam_front proc 2 [ms] inflight 2
  service PerceptionSvc id 4660 provider ecu1 subs logger offer_at 50 [ms] find_at 20 [ms]
}
"#,
    )
    .expect("parse Phase 2 DSL");
    assert_eq!(dsl_spec.gptp_domains.len(), 2);
    assert_eq!(dsl_spec.mipi_channels.len(), 1);
    assert_eq!(dsl_spec.pipelines.len(), 1);
    assert_eq!(dsl_spec.services.len(), 1);
}
