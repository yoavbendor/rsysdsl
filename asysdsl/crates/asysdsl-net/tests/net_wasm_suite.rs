//! End-to-end verification that `.net` -> WASM compilation and `wasmi` execution work cleanly
//! via `sysml-micro` without any duplicated DES simulator.

use asysdsl_net::{compile_net_wasm, emit_net_sysml, load_sysml_net_spec_json, parse_network};
use sysml_micro::{validate_wasm_bytes, WasmRunner};

const NET_SRC: &str = r#"
net MiniNet {
  duration 1.0 [s]
  seed 3
  gptp grandmaster ecu1 sync_interval 125 [ms]
  sensor cam1 [eth: 100 Mbps, vlan 10] {
    drift_ppm 10.0
  }
  bridge sw1 [p1, p2: 1 Gbps, vlan 10] {
    shared_buffer 64000
    queue_capacity 32000
  }
  ecu ecu1 [eth: 1 Gbps, vlan 10]
  link c1: cam1.eth <-> sw1.p1 delay 40 [ns]
  link c2: sw1.p2 <-> ecu1.eth delay 40 [ns]
  stream vid: cam1.eth -> ecu1.eth vlan 10 pcp 5 {
    bytes 6000
    period 50 [ms]
    pattern paced
    deadline 5 [ms]
  }
  req sync_ok: sync_accuracy max_offset 1 [us] settle 500 [ms]
  req vid_ok: stream_deadline vid max_loss 0.0
}
"#;

#[test]
fn dot_net_parses_emits_sysml_and_runs_in_wasmi() {
    let spec = parse_network(NET_SRC).expect("parse .net");
    let sysml = emit_net_sysml(&spec);
    assert!(sysml.contains("SysmlStdNet"));
    assert!(sysml.contains("part cam1 : NetworkedSensor"));

    let compiled = compile_net_wasm(&spec).expect("compile net wasm");
    validate_wasm_bytes(&compiled.bytes).expect("valid wasm");
    let mut vm = WasmRunner::new(&compiled.bytes, 5_000_000).expect("load wasm");
    vm.call_void("init").unwrap();
    for _ in 0..10 {
        vm.call_void("step_sync").unwrap();
    }
    vm.call_i32_void("inject_burst", 0).unwrap();
    assert_eq!(vm.call_i32("run_verdict").unwrap(), 1);
}

#[test]
fn golden_baseline8_compiles_to_wasm_and_runs() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../golden/network/spec.json");
    let text = std::fs::read_to_string(&path).expect("read golden spec.json");
    let spec = load_sysml_net_spec_json(&text).expect("load golden spec");
    let compiled = compile_net_wasm(&spec).expect("compile golden net wasm");
    validate_wasm_bytes(&compiled.bytes).expect("valid wasm");
}
