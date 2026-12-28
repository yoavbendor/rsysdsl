//! Comprehensive test suite for `asysdsl-net`:
//! - All 9 checks + `allow` suppression
//! - IPv4/IPv6 fragmentation parity with `sysml-net`
//! - DSL parsing & SysML v2 export
//! - Deterministic integer-ns DES (gPTP PI servo, TSN bursts/drops, TCAM drop, Observer glob query)
//! - Deterministic WebAssembly 1.0 MVP compilation & V8 execution

use asysdsl_net::{
    check_all, compile_net_wasm, emit_net_sysml, fragment_sizes, parse_network, simulate, Allow,
    BridgeSpec, IpVersion, LinkSpec, NodeKind, NodeSpec, PortSpec, RequirementSpec, StreamSpec,
    TcamAction, TcamRule, TxPattern,
};
use std::process::Command;
use sysml_ir::Verdict;
use sysml_micro::validate_wasm_bytes;

const ADAS_DSL: &str = r#"
net ADASNet {
  duration 1.0 [s]
  warmup 0.0 [s]
  seed 7
  trace full
  gptp grandmaster ecu1 sync_interval 125 [ms] kp 0.7 ki 0.4

  sensor cam1 [eth: 100 Mbps, vlan 10] {
    drift_ppm 12.0
    start_offset 20 [us]
  }
  bridge sw1 [p1, p2: 1 Gbps, vlan 10] {
    kind time_aware
    forwarding store_and_forward
    shared_buffer 64000
    queue_capacity 32000
    drift_ppm -8.0
    start_offset 15 [us]
  }
  ecu ecu1 [eth: 1 Gbps, vlan 10]

  link c1: cam1.eth <-> sw1.p1 delay 50 [ns]
  link c2: sw1.p2 <-> ecu1.eth delay 50 [ns]

  stream video: cam1.eth -> ecu1.eth vlan 10 pcp 5 {
    bytes 9000
    period 33.333 [ms]
    phase 0 [ms]
    pattern paced
    deadline 5 [ms]
  }

  req sync_ok: sync_accuracy max_offset 1 [us] settle 500 [ms]
  req vid_ok: stream_deadline video max_loss 0.0
}
"#;

#[test]
fn fragment_sizes_match_sysml_net_ipv4_and_ipv6() {
    // 1472 B UDP payload + 8 B UDP + 20 B IPv4 = 1500 B MTU -> single 1522 B VLAN frame
    assert_eq!(
        fragment_sizes(1472, IpVersion::Ipv4, 1500, true),
        vec![1522]
    );
    // 2000 B UDP payload over IPv4 MTU 1500 -> 1480 B + 528 B payloads
    assert_eq!(
        fragment_sizes(2000, IpVersion::Ipv4, 1500, true),
        vec![1522, 570]
    );
    // 2000 B UDP payload over IPv6 MTU 1500 (frag header 8 B -> 1448 B per fragment)
    assert_eq!(
        fragment_sizes(2000, IpVersion::Ipv6, 1500, true),
        vec![1518, 630]
    );
}

#[test]
fn all_9_checks_fire_and_allow_suppresses_error() {
    let mut spec = parse_network(ADAS_DSL).expect("parse ADAS");
    // 1) shared_port
    spec.links.push(LinkSpec {
        name: "dup_c".into(),
        a_node: "cam1".into(),
        a_port: "eth".into(),
        b_node: "sw1".into(),
        b_port: "p2".into(),
        delay_ab_s: 25e-9,
        delay_ba_s: 25e-9,
        bit_error_rate: 0.0,
        allow: vec![],
    });
    // 2 & 3) mac_clash + ip_clash
    spec.nodes[0].ports[0].mac = Some("02:00:5e:00:00:99".into());
    spec.nodes[2].ports[0].mac = Some("02:00:5e:00:00:99".into());
    spec.nodes[0].ports[0].ip = Some("10.0.0.9".into());
    spec.nodes[2].ports[0].ip = Some("10.0.0.9".into());
    // 4) l2_loop (two bridges connected twice)
    let mut sw2_p1 = PortSpec::new("p1");
    sw2_p1.vlans = vec![10];
    let mut sw2_p2 = PortSpec::new("p2");
    sw2_p2.vlans = vec![10];
    spec.nodes.push(NodeSpec::bridge(
        "sw2",
        vec![sw2_p1, sw2_p2],
        BridgeSpec {
            management_capacity_mps: Some(10.0), // 9) management_overload
            management_bg_load: Some(0.5),
            ..BridgeSpec::default()
        },
    ));
    let mut p3 = PortSpec::new("p3");
    p3.vlans = vec![10];
    spec.nodes[1].ports.push(p3);
    let mut p4 = PortSpec::new("p4");
    p4.vlans = vec![10];
    spec.nodes[1].ports.push(p4);
    spec.links.push(LinkSpec {
        name: "b1".into(),
        a_node: "sw1".into(),
        a_port: "p3".into(),
        b_node: "sw2".into(),
        b_port: "p1".into(),
        delay_ab_s: 20e-9,
        delay_ba_s: 20e-9,
        bit_error_rate: 0.0,
        allow: vec![],
    });
    spec.links.push(LinkSpec {
        name: "b2".into(),
        a_node: "sw1".into(),
        a_port: "p4".into(),
        b_node: "sw2".into(),
        b_port: "p2".into(),
        delay_ab_s: 20e-9,
        delay_ba_s: 20e-9,
        bit_error_rate: 0.0,
        allow: vec![],
    });
    // 5) vlan_mismatch
    spec.streams.push(StreamSpec {
        name: "bad_vlan".into(),
        from_node: "cam1".into(),
        from_port: "eth".into(),
        to_node: "ecu1".into(),
        to_port: "eth".into(),
        vlan: 99,
        pcp: 5,
        bytes_per_frame: 1000.0,
        udp_payload_b: 1000.0,
        period_s: 0.01,
        phase_s: 0.0,
        pattern: TxPattern::Paced,
        active_fraction: 1.0,
        lines_per_frame: 1,
        ip: IpVersion::Ipv4,
        mtu: 1500,
        deadline_s: None,
        group: None,
        broadcast: false,
        allow: vec![],
    });
    // 6) link_overload + 7) coherent_burst_backlog + 8) buffer_overflow_risk
    spec.streams[0].pattern = TxPattern::SingleBurst;
    spec.streams[0].bytes_per_frame = 40_000.0;
    spec.streams.push(StreamSpec {
        name: "heavy".into(),
        from_node: "cam1".into(),
        from_port: "eth".into(),
        to_node: "ecu1".into(),
        to_port: "eth".into(),
        vlan: 10,
        pcp: 5,
        bytes_per_frame: 200_000.0,
        udp_payload_b: 1400.0,
        period_s: 0.01,
        phase_s: 0.0,
        pattern: TxPattern::SingleBurst,
        active_fraction: 1.0,
        lines_per_frame: 1,
        ip: IpVersion::Ipv4,
        mtu: 1500,
        deadline_s: None,
        group: None,
        broadcast: false,
        allow: vec![],
    });

    let (findings, _) = check_all(&spec);
    for check in asysdsl_net::CHECKS {
        assert!(
            findings.iter().any(|f| f.check == check),
            "expected finding `{check}`, got: {:#?}",
            findings
        );
    }

    // Allowing `mac_clash` with a reason suppresses its error flag.
    spec.nodes[0].ports[0].allow.push(Allow {
        check: "mac_clash".into(),
        reason: "intentional fault injection".into(),
    });
    let (findings2, _) = check_all(&spec);
    let mac = findings2
        .iter()
        .find(|f| f.check == "mac_clash")
        .expect("mac_clash still reported");
    assert!(!mac.is_error(), "allowed finding must not be an error");
    assert_eq!(mac.allowed.as_deref(), Some("intentional fault injection"));
}

#[test]
fn des_is_deterministic_locks_gptp_and_enforces_tcam_and_buffers() {
    let spec = parse_network(ADAS_DSL).expect("parse ADAS");
    let (findings, _) = check_all(&spec);
    assert!(
        findings.iter().all(|f| !f.is_error()),
        "clean ADAS model had errors: {findings:#?}"
    );

    let (s1, o1) = simulate(spec.clone()).expect("sim 1");
    let (_s2, o2) = simulate(spec.clone()).expect("sim 2");
    assert_eq!(o1.to_jsonl(), o2.to_jsonl(), "DES must be byte-identical");
    assert_eq!(s1.status, Verdict::Pass, "ADAS run failed: {s1:#?}");

    let cam_clk = s1.clocks.iter().find(|c| c.node == "cam1").unwrap();
    assert_eq!(cam_clk.servo_state, "locked");
    assert!(
        cam_clk.max_abs_offset_after_settle_s < 1e-6,
        "cam1 offset too large: {}",
        cam_clk.max_abs_offset_after_settle_s
    );

    let q_res = o1.query("ADASNet.cam1.clock.servo.servoState", 900_000_000);
    assert_eq!(q_res.len(), 1);
    assert_eq!(q_res[0].1, "locked");

    // SysML v2 export sanity check
    let sysml = emit_net_sysml(&spec);
    assert!(sysml.contains("private import SysmlStdNet::*;"));
    assert!(sysml.contains("satisfy requirement sync_ok : SyncAccuracy"));
    assert!(sysml.contains("satisfy requirement vid_ok : StreamDeadline"));

    // TCAM drop rule must drop all video frames and fail `vid_ok`.
    let mut dropped = spec.clone();
    dropped.nodes[1]
        .bridge
        .as_mut()
        .unwrap()
        .tcam_rules
        .push(TcamRule {
            name: "drop_vid".into(),
            on_ports: vec!["p1".into()],
            vlan: Some(10),
            pcp: Some(5),
            action: TcamAction::Drop,
        });
    let (sd, _) = simulate(dropped).expect("sim drop");
    assert_eq!(sd.status, Verdict::Fail);
    assert!(sd.streams[0].frames_lost > 0);
    assert_eq!(sd.streams[0].frames_delivered, 0);

    // SingleBurst exceeding switch queue capacity causes tail drop.
    let mut burst = spec;
    burst.nodes[0].ports[0].link_speed_bps = 1_000_000_000.0;
    burst.nodes[1].ports[1].link_speed_bps = 100_000_000.0;
    burst.nodes[2].ports[0].link_speed_bps = 100_000_000.0;
    burst.streams[0].pattern = TxPattern::SingleBurst;
    burst.streams[0].bytes_per_frame = 40_000.0;
    burst.nodes[1].ports[1].queue_capacity_b = [Some(4_000.0); 8];
    let (sb, _) = simulate(burst).expect("sim burst");
    assert_eq!(sb.status, Verdict::Fail);
    assert!(sb.streams[0].frames_lost > 0);
}

#[test]
fn network_wasm_is_deterministic_valid_and_runs_in_v8() {
    let mut spec = parse_network(ADAS_DSL).expect("parse ADAS");
    spec.requirements.push(RequirementSpec::StreamDeadline {
        id: "vid_dup".into(),
        stream: "video".into(),
        max_loss_ratio: 0.0,
    });
    let c1 = compile_net_wasm(&spec).expect("compile 1");
    let c2 = compile_net_wasm(&spec).expect("compile 2");
    assert_eq!(c1.bytes, c2.bytes, "WASM bytes must be deterministic");
    validate_wasm_bytes(&c1.bytes).expect("validator accepts net wasm");

    let dir = tempfile::tempdir().unwrap();
    let wp = dir.path().join("net.wasm");
    let lp = dir.path().join("net.layout.json");
    std::fs::write(&wp, &c1.bytes).unwrap();
    std::fs::write(&lp, serde_json::to_string(&c1.layout).unwrap()).unwrap();

    let js = r#"
const fs = require('fs');
const assert = require('assert');
(async () => {
  const bytes = fs.readFileSync(process.argv[1]);
  assert.strictEqual(WebAssembly.validate(bytes), true);
  const layout = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
  const { instance } = await WebAssembly.instantiate(bytes);
  const ex = instance.exports;
  const f64 = new Float64Array(ex.memory.buffer);
  ex.init();
  for (let i = 0; i < 10; i++) ex.step_sync();
  const cam = layout.nodes.find(n => n.name === 'cam1');
  assert.strictEqual(f64[cam.servo_state_off / 8], 2, 'cam1 must reach Locked (2)');
  assert.ok(f64[cam.max_offset_s_off / 8] < 1e-6, 'cam1 max offset < 1 us');
  ex.inject_burst(0);
  assert.strictEqual(ex.req_sync_ok(), 1);
  assert.strictEqual(ex.req_vid_ok(), 1);
  assert.strictEqual(ex.run_verdict(), 1);
  console.log('NET_WASM_OK', bytes.length, f64[cam.max_offset_s_off / 8]);
})().catch(e => { console.error(e); process.exit(1); });
"#;
    let out = Command::new("/opt/nvm/current/bin/node")
        .arg("-e")
        .arg(js)
        .arg(&wp)
        .arg(&lp)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = NodeKind::Sensor;
}
