//! Fast coverage tests for `sysml-micro` `net_dsl`, `net_spec`, and `net_sysml`.

use sysml_micro::net_spec::{
    BridgeKind, ForwardingMode, IpVersion, LoopProtection, TcamAction, TraceLevel, TxPattern,
};
use sysml_micro::{emit_net_sysml, parse_network, NetSpec, NodeKind};

const FULL_NET: &str = r#"
// Full-featured network covering every directive in net_dsl.rs
net FullZonal {
  duration 2.5 [s]
  warmup 250 [ms]
  seed 42
  trace full
  gptp grandmaster central kp 0.7 ki 0.05 sync_interval 125 [ms]
  sync_domain backup domain 1 gm safety log_sync -2

  sensor camFront [eth: 1 Gbps vlan 100 shaper 400 Mbps] {
    drift_ppm 12.5
    start_offset 15 [us]
    queue_capacity 65536
    allow "no_ptp:external camera"
    port eth vlan 100 mac "02:00:00:00:01:01" ip "10.0.1.1"
  }

  ecu central [p0 p1: 1 Gbps vlan 100] {
    shaper 800 Mbps
    port p0 vlan 100 mac "02:00:00:00:02:01" ip "10.0.1.2"
  }

  mcu safety [eth: 100 Mbps vlan 200] {
    drift_ppm -5.0
  }

  actuator brake [eth: 100 Mbps vlan 200]
  station diag [eth: 100 Mbps vlan 300]

  bridge swMain [a b c d: 1 Gbps vlan 100] {
    kind transparent
    forwarding cut_through
    shared_buffer 524288
    loop_protection stp
    management 4000
    allow "shared_buffer_margin:checked by bench"
    rule dropDiag [c] vlan 300 pcp 1 -> drop
    rule redirCam [a] vlan 100 pcp 5 -> redirect b
    rule reqSafety [a] vlan 200 pcp 6 -> requeue 6
  }

  switch swBackup [u v: 1 Gbps] {
    kind time_aware
    forwarding store_and_forward
    loop_protection none
    management
  }

  link l1 camFront.eth <-> swMain.a delay 40 [ns] allow "cable_len:short harness"
  link l2 swMain.b -- central.p0 delay 100 [ns]
  link l3 swMain.c <-> safety.eth delay 50 [ns]
  link l4 swMain.d <-> swBackup.u delay 30 [ns]
  link l5 swBackup.v <-> brake.eth delay 20 [ns]

  stream camVideo camFront.eth -> central.p0 vlan 100 pcp 5 {
    bytes 1400
    udp_payload 1350
    period 10 [ms]
    phase 500 [us]
    deadline 8 [ms]
    active_fraction 0.8
    lines 32
    group "239.1.1.10"
    ip v6
    pattern singleBurst
  }

  stream brakeCmd central.p0 -> brake.eth vlan 200 pcp 6 {
    bytes 256
    period 5 [ms]
    ip v4
    pattern perLineBurst
  }

  stream heartbeat safety.eth -> diag.eth vlan 300 pcp 0 {
    bytes 64
    period 100 [ms]
    broadcast
    pattern paced
  }

  stream quickStream camFront.eth -> safety.eth vlan 100 pcp 3

  mipi frontCsi from camFront to central.csi0 fps 60 transfer 12 [ms] fifo 8
  pipeline detect on central in camVideo,heartbeat emit brakeCmd proc 3 [ms] inflight 4
  service BrakeSvc id 101 provider safety subs central,brake offer_at 10 [ms] find_at 20 [ms]

  req R_SYNC : sync_accuracy max_offset 500 [ns] settle 1 [s]
  req R_DEADLINE stream_deadline camVideo max_loss 0.01
}
"#;

#[test]
fn parses_all_net_dsl_directives_and_roundtrips_json_and_sysml() {
    let spec = parse_network(FULL_NET).expect("FULL_NET should parse");
    assert_eq!(spec.system, "FullZonal");
    assert!((spec.duration_s - 2.5).abs() < 1e-9);
    assert!((spec.warmup_s - 0.25).abs() < 1e-9);
    assert_eq!(spec.seed, 42);
    assert_eq!(spec.trace_level, TraceLevel::Full);
    assert_eq!(spec.gptp.grandmaster.as_deref(), Some("central"));
    assert_eq!(spec.gptp_domains.len(), 1);
    assert_eq!(spec.gptp_domains[0].domain_number, 1);

    assert_eq!(spec.nodes.len(), 7);
    assert_eq!(spec.node_idx("swMain"), Some(5));
    assert_eq!(spec.node_idx("missing"), None);
    let cam = &spec.nodes[0];
    assert_eq!(cam.kind, NodeKind::Sensor);
    assert!(cam.egress_shaper.is_some());
    assert_eq!(cam.ports[0].ip.as_deref(), Some("10.0.1.1"));

    let sw = &spec.nodes[5];
    let b = sw.bridge.as_ref().unwrap();
    assert_eq!(b.kind, BridgeKind::Transparent);
    assert_eq!(b.forwarding, ForwardingMode::CutThrough);
    assert_eq!(b.loop_protection, LoopProtection::Stp);
    assert_eq!(b.management_capacity_mps, Some(4000.0));
    assert_eq!(b.tcam_rules.len(), 3);
    assert!(matches!(b.tcam_rules[0].action, TcamAction::Drop));
    assert!(matches!(
        b.tcam_rules[1].action,
        TcamAction::Redirect { .. }
    ));
    assert!(matches!(
        b.tcam_rules[2].action,
        TcamAction::Requeue { queue: 6 }
    ));

    let sw_b = spec.nodes[6].bridge.as_ref().unwrap();
    assert_eq!(sw_b.management_capacity_mps, Some(2000.0));
    assert_eq!(sw_b.kind, BridgeKind::TimeAware);

    assert_eq!(spec.links.len(), 5);
    assert_eq!(spec.streams.len(), 4);
    assert_eq!(spec.streams[0].ip, IpVersion::Ipv6);
    assert_eq!(spec.streams[0].pattern, TxPattern::SingleBurst);
    assert_eq!(spec.streams[1].pattern, TxPattern::PerLineBurst);
    assert!(spec.streams[2].broadcast);
    assert_eq!(spec.mipi_channels.len(), 1);
    assert_eq!(spec.pipelines.len(), 1);
    assert_eq!(spec.services.len(), 1);
    assert_eq!(spec.requirements.len(), 2);

    // JSON passthrough through parse_network + NetSpec helpers
    let json = spec.to_json().expect("json encode");
    let reparsed = parse_network(&json).expect("json parse_network");
    assert_eq!(reparsed.system, spec.system);
    assert_eq!(reparsed.streams.len(), 4);
    assert!(NetSpec::from_json("{bad").is_err());

    // Emit SysML and verify key declarations are present
    let sysml = emit_net_sysml(&spec);
    assert!(sysml.contains("FullZonalPkg"));
    assert!(sysml.contains("SwitchManagement"));
    assert!(sysml.contains("camVideo"));
    assert!(sysml.contains("R_SYNC"));
}

#[test]
fn trace_levels_and_error_branches_report_clear_messages() {
    let summary =
        parse_network("net S {\n  trace summary\n  station h [eth: 500 Kbps]\n}").unwrap();
    assert_eq!(summary.trace_level, TraceLevel::Summary);
    assert!((summary.nodes[0].ports[0].link_speed_bps - 500_000.0).abs() < 1.0);

    let events = parse_network("net E {\n  trace other\n  ecu x [eth]\n}").unwrap();
    assert_eq!(events.trace_level, TraceLevel::Events);

    let bad_inputs = [
        ("", "empty"),
        ("net", "expected network name"),
        ("net X {\n  bogus 1\n}", "unknown network keyword"),
        ("net X {\n  duration nope\n}", "invalid number"),
        ("net X {\n  sensor\n}", "expected node name"),
        ("net X {\n  sensor s [eth\n}", "missing `]`"),
        (
            "net X {\n  sensor s [eth] {\n    unknown_dir 1\n  }\n}",
            "unknown node directive",
        ),
        (
            "net X {\n  bridge b [a] {\n    rule r [a] -> teleport\n  }\n}",
            "unknown TCAM action",
        ),
        (
            "net X {\n  bridge b [a] {\n    rule r [a] -> redirect\n  }\n}",
            "expected target port",
        ),
        (
            "net X {\n  bridge b [a] {\n    rule r [a] drop\n  }\n}",
            "expected `->",
        ),
        ("net X {\n  link l a.eth b.eth\n}", "expected `<->`"),
        (
            "net X {\n  link l aeth <-> b.eth\n}",
            "expected `node.port`",
        ),
        ("net X {\n  stream s a.eth b.eth\n}", "expected `->`"),
        (
            "net X {\n  stream s a.eth -> b.eth {\n    wat 1\n  }\n}",
            "unknown stream directive",
        ),
        (
            "net X {\n  req R1 unknown_kind\n}",
            "unknown requirement kind",
        ),
        (
            "net X {\n  req R1 stream_deadline\n}",
            "expected stream name",
        ),
        ("net X {\n  sync_domain\n}", "sync_domain needs name"),
        ("net X {\n  mipi\n}", "mipi needs name"),
        ("net X {\n  pipeline\n}", "pipeline needs name"),
        ("net X {\n  service\n}", "service needs name"),
    ];
    for (src, needle) in bad_inputs {
        let err = parse_network(src).expect_err(&format!("expected error for: {src}"));
        assert!(
            err.contains(needle),
            "expected `{needle}` in error `{err}` for `{src}`"
        );
    }
}
