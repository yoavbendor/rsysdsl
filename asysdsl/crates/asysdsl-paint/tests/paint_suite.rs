//! Tests for `asysdsl-paint`:
//! - Safe CSS graphical style sheet parser (valid rules + XSS/unsafe rejection)
//! - Auto-generated scenes for both `.msysml` models and `.net` networks
//! - Bit-exact differential parity between native V8 WebAssembly and the embedded zero-eval VM fallback

use asysdsl_net::parse_network;
use asysdsl_paint::{
    generate_default_css, paint_model_html, paint_net_html, parse_paint_css, scene_from_micro,
    scene_from_net, CondOp, PaintCond,
};
use std::process::Command;
use sysml_micro::MicroSession;

const THERMAL_MSYSML: &str = r#"
pkg ThermalPaint {
  item CmdSignal {}
  port CmdPort {
    out sig : CmdSignal
  }
  part Heater {
    attr temp = 300.0 [K]
    attr power = 120.0 [W]
    attr ambient = 295.0 [K]
    port cmd_in : ~CmdPort
  }
  part Controller {
    attr setpoint = 340.0 [K]
    attr enabled = 1.0 [1]
    port cmd_out : CmdPort
  }
  part System {
    part heater : Heater
    part ctrl : Controller
    connect ctrl.cmd_out -> heater.cmd_in
  }
  calc heat_rate(temp: K, power: W, ambient: K) -> K/s (rate_of: Heater::temp) {
    (power * 0.05 [K/(W*s)]) - ((temp - ambient) * 0.1 [1/s])
  }
  req SafeTemp "T-01" on Heater {
    attr limit = 380.0 [K]
    attr actual [K] @evidence
    require actual <= limit
  }
  state HeaterMode on Heater {
    initial Off
    mode Off
    mode Heating
    mode Overtemp
    on Start from Off -> Heating
    on Fault from Heating -> Overtemp
    on Cool from Overtemp -> Off
  }
}
"#;

const ADAS_NET: &str = r#"
net ADASNet {
  duration 1.0 [s]
  seed 7
  gptp grandmaster ecu1 sync_interval 125 [ms] kp 0.7 ki 0.4
  sensor cam1 [eth: 100 Mbps, vlan 10] {
    drift_ppm 12.0
    start_offset 20 [us]
  }
  bridge sw1 [p1, p2: 1 Gbps, vlan 10] {
    shared_buffer 64000
    queue_capacity 32000
  }
  ecu ecu1 [eth: 1 Gbps, vlan 10]
  link c1: cam1.eth <-> sw1.p1 delay 50 [ns]
  link c2: sw1.p2 <-> ecu1.eth delay 50 [ns]
  stream video: cam1.eth -> ecu1.eth vlan 10 pcp 5 {
    bytes 9000
    period 33.333 [ms]
    pattern paced
    deadline 5 [ms]
  }
  req sync_ok: sync_accuracy max_offset 1 [us] settle 500 [ms]
  req vid_ok: stream_deadline video max_loss 0.0
}
"#;

#[test]
fn css_parser_accepts_safe_rules_and_rejects_unsafe_values() {
    let valid = r#"
      /* Base heater card */
      part Heater {
        --accent: #f97316;
        --glow: url(#heatGrad);
      }
      part Heater[state="Overtemp"] {
        border-color: #ef4444;
        animation: pulse 1.2s infinite;
      }
      part Heater[data.temp > 350.5] {
        --glow: rgba(239, 68, 68, 0.4);
      }
    "#;
    let rules = parse_paint_css(valid).expect("valid CSS parses");
    assert_eq!(rules.len(), 3);
    assert_eq!(rules[0].part, "Heater");
    assert!(rules[0].cond.is_none());
    assert_eq!(
        rules[1].cond,
        Some(PaintCond::State {
            mode: "Overtemp".into()
        })
    );
    assert_eq!(
        rules[2].cond,
        Some(PaintCond::Data {
            attr: "temp".into(),
            op: CondOp::Gt,
            value: 350.5
        })
    );

    for bad in [
        "part X { background: url(https://evil.example/a.png); }",
        "part X { background: javascript:alert(1); }",
        "part X { color: expression(alert(1)); }",
        "part X { content: \"<script>alert(1)</script>\"; }",
        "part X { foo: @import url(x); }",
    ] {
        assert!(
            parse_paint_css(bad).is_err(),
            "unsafe CSS must be rejected: {bad}"
        );
    }
}

#[test]
fn micro_and_net_scenes_paint_all_four_facets_and_validate_css() {
    let mut session = MicroSession::new();
    let rep = session.apply_patch(THERMAL_MSYSML, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);

    let scene = scene_from_micro(&session, "Thermal Paint Demo").expect("micro scene");
    let heater = scene
        .parts
        .iter()
        .find(|p| p.id == "Heater")
        .expect("Heater part");
    assert!(!heater.attrs.is_empty(), "data facet present");
    assert!(heater.state.is_some(), "state facet present");
    assert!(!heater.actions.is_empty(), "action facet present");
    assert!(heater.display.meter_attr.is_some(), "display facet present");

    let def_css = generate_default_css(&scene);
    assert!(def_css.contains("part Heater[state=\"Overtemp\"]"));
    assert!(parse_paint_css(&def_css).is_ok());

    let custom =
        r#"part Heater[data.temp > 340] { --accent: #ef4444; animation: pulse 1s infinite; }"#;
    let html = paint_model_html(&session, "Thermal Paint Demo", Some(custom)).expect("html");
    assert!(html.contains("instantiateWasmVm"));
    assert!(html.contains("Thermal Paint Demo"));
    assert!(paint_model_html(
        &session,
        "Bad",
        Some("part Heater { background: url(https://bad.example/x); }")
    )
    .is_err());

    let spec = parse_network(ADAS_NET).expect("parse ADAS");
    let nscene = scene_from_net(&spec, "ADAS Paint").expect("net scene");
    assert!(nscene.parts.iter().any(|p| p.id == "cam1"));
    assert!(nscene.parts.iter().any(|p| p.id == "video"));
    assert!(!nscene.wires.is_empty());
    let nhtml = paint_net_html(&spec, "ADAS Paint", None).expect("net html");
    assert!(nhtml.contains("step_sync") && nhtml.contains("inject_burst"));
}

#[test]
fn embedded_zero_eval_vm_matches_native_v8_bit_exact_on_net_and_micro() {
    let spec = parse_network(ADAS_NET).expect("parse ADAS");
    let nhtml = paint_net_html(&spec, "ADAS Paint", None).expect("net html");

    let mut session = MicroSession::new();
    let rep = session.apply_patch(THERMAL_MSYSML, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);
    let mhtml = paint_model_html(&session, "Thermal Paint", None).expect("model html");

    let dir = tempfile::tempdir().unwrap();
    let np = dir.path().join("net.html");
    let mp = dir.path().join("micro.html");
    std::fs::write(&np, &nhtml).unwrap();
    std::fs::write(&mp, &mhtml).unwrap();

    let js = r#"
const fs = require('fs');
const assert = require('assert');
function extractPayload(html) {
  const m = html.match(/const PAYLOAD = (.*?);\nconst SCENE = PAYLOAD\.scene;/s);
  assert.ok(m, 'PAYLOAD found');
  return JSON.parse(m[1]);
}
function extractVm(html) {
  const s = html.indexOf('function instantiateWasmVm(bytes)');
  const e = html.indexOf('\nfunction iconSvg', s);
  assert.ok(s > 0 && e > s, 'VM source found');
  return eval('(' + html.slice(s, e) + ')'); // only for test harness comparison
}
function decodeB64(b64) {
  return Uint8Array.from(Buffer.from(b64, 'base64'));
}
(async () => {
  // 1) Network WASM parity (exercises 0x99 f64.abs, 0xA4 f64.min, 0xA5 f64.max)
  const nHtml = fs.readFileSync(process.argv[1], 'utf8');
  const nScene = extractPayload(nHtml).scene;
  const nBytes = decodeB64(nScene.wasm_base64);
  const vmFn = extractVm(nHtml);
  const natN = (await WebAssembly.instantiate(nBytes)).instance.exports;
  const vmN = vmFn(nBytes).instance.exports;
  natN.init(); vmN.init();
  for (let i = 0; i < 10; i++) { natN.step_sync(); vmN.step_sync(); }
  natN.inject_burst(0); vmN.inject_burst(0);
  const nf = new Float64Array(natN.memory.buffer);
  const vf = new Float64Array(vmN.memory.buffer);
  for (let i = 0; i < 64; i++) assert.strictEqual(nf[i], vf[i], `net f64[${i}] mismatch`);
  assert.strictEqual(natN.run_verdict(), vmN.run_verdict());
  assert.strictEqual(natN.run_verdict(), 1);

  // 2) Micro thermal WASM parity (exercises rk4_step + state transitions)
  const mHtml = fs.readFileSync(process.argv[2], 'utf8');
  const mScene = extractPayload(mHtml).scene;
  const mBytes = decodeB64(mScene.wasm_base64);
  const natM = (await WebAssembly.instantiate(mBytes)).instance.exports;
  const vmM = vmFn(mBytes).instance.exports;
  natM.init_defaults(); vmM.init_defaults();
  for (let i = 0; i < 20; i++) { natM.rk4_step(0.05); vmM.rk4_step(0.05); }
  const mf = new Float64Array(natM.memory.buffer);
  const mvf = new Float64Array(vmM.memory.buffer);
  for (let i = 0; i < 16; i++) assert.strictEqual(mf[i], mvf[i], `micro f64[${i}] mismatch`);
  assert.strictEqual(natM.step_state_HeaterMode(1), vmM.step_state_HeaterMode(1));
  console.log('VM_PARITY_BIT_EXACT_OK', nBytes.length, mBytes.length);
})().catch(e => { console.error(e); process.exit(1); });
"#;
    let node_bin = if Command::new("node").arg("--version").output().is_ok() {
        "node"
    } else {
        "/opt/nvm/current/bin/node"
    };
    let out = Command::new(node_bin)
        .arg("-e")
        .arg(js)
        .arg(&np)
        .arg(&mp)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn zero_eval_vm_matches_v8_on_pure_wasm_math() {
    let mut session = MicroSession::new();
    let rep = session.apply_patch(
        r#"
pkg MathPaint {
    part P { attr x: Real = 1.0 [1]; }
    calc c_sqrt(x: 1) -> 1 { sqrt(x) }
    calc c_round(x: 1) -> 1 { round(x) }
    calc c_exp(x: 1) -> 1 { exp(x) }
    calc c_ln(x: 1) -> 1 { ln(x) }
    calc c_pow(a: 1, b: 1) -> 1 { pow(a, b) }
    calc c_sin(x: 1) -> 1 { sin(x) }
    calc c_cos(x: 1) -> 1 { cos(x) }
    calc c_tan(x: 1) -> 1 { tan(x) }
    calc c_atan2(y: 1, x: 1) -> 1 { atan2(y, x) }
    calc c_clamp(x: 1, lo: 1, hi: 1) -> 1 { clamp(x, lo, hi) }
}
"#,
        false,
    );
    assert!(rep.ok, "{:#?}", rep.diagnostics);
    let html = paint_model_html(&session, "Math VM Parity", None).expect("html");
    let mp = std::env::temp_dir().join("asysdsl_paint_math_vm_test.html");
    std::fs::write(&mp, &html).unwrap();

    let js = r#"
const fs = require('fs'), assert = require('assert');
const html = fs.readFileSync(process.argv[1], 'utf8');
const m = html.match(/const PAYLOAD = (.*?);\nconst SCENE = PAYLOAD\.scene;/s);
const bytes = Uint8Array.from(Buffer.from(JSON.parse(m[1]).scene.wasm_base64, 'base64'));
const s = html.indexOf('function instantiateWasmVm(bytes)');
const e = html.indexOf('\nfunction iconSvg', s);
const vmFn = new Function(html.slice(s, e) + '; return instantiateWasmVm;')();
(async () => {
  const nat = (await WebAssembly.instantiate(bytes)).instance.exports;
  const vm = vmFn(bytes).instance.exports;
  const cases = [
    ['calc_c_sqrt', [17.25]],
    ['calc_c_round', [-2.5]],
    ['calc_c_round', [3.5]],
    ['calc_c_exp', [4.2]],
    ['calc_c_exp', [-7.5]],
    ['calc_c_ln', [12345.678]],
    ['calc_c_pow', [2.5, 3.25]],
    ['calc_c_pow', [-3.0, 3.0]],
    ['calc_c_sin', [12.34]],
    ['calc_c_cos', [-9.87]],
    ['calc_c_tan', [0.75]],
    ['calc_c_atan2', [-2.0, -3.0]],
    ['calc_c_clamp', [12.0, -1.0, 5.0]],
  ];
  for (const [fn, args] of cases) {
    const a = nat[fn](...args), b = vm[fn](...args);
    assert.strictEqual(a, b, `${fn}(${args}) V8=${a} vs VM=${b}`);
  }
  console.log('MATH_VM_V8_BIT_EXACT_OK', cases.length, bytes.length);
})().catch(err => { console.error(err); process.exit(1); });
"#;
    let node_bin = if Command::new("node").arg("--version").output().is_ok() {
        "node"
    } else {
        "/opt/nvm/current/bin/node"
    };
    let out = Command::new(node_bin)
        .arg("-e")
        .arg(js)
        .arg(&mp)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn golden_baseline8_network_self_paints_and_runs_in_zero_eval_vm() {
    let spec_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../golden/network/spec.json");
    let text = std::fs::read_to_string(&spec_path).expect("read golden/network/spec.json");
    let spec = asysdsl_net::load_sysml_net_spec_json(&text).expect("load Baseline8");
    let scene = scene_from_net(&spec, "Baseline8 Self-Painting").expect("scene_from_net");
    assert_eq!(
        scene.parts.len(),
        22,
        "all 13 Baseline8 nodes + 9 streams painted"
    );
    let css = generate_default_css(&scene);
    assert!(
        parse_paint_css(&css).is_ok(),
        "generated Baseline8 CSS must validate"
    );
    let html = paint_net_html(&spec, "Baseline8 Self-Painting", None).expect("paint_net_html");
    assert!(html.contains("Baseline8 Self-Painting"));
    assert!(html.contains("instantiateWasmVm"));
}
