//! Tests for `sysml-paint`:
//! - Safe CSS graphical style sheet parser (valid rules + XSS/unsafe rejection)
//! - Auto-generated scenes for `.msysml` models
//! - Bit-exact differential parity between native V8 WebAssembly and the embedded zero-eval VM fallback

use std::process::Command;
use sysml_micro::MicroSession;
use sysml_paint::{
    generate_default_css, paint_model_html, parse_paint_css, scene_from_micro, CondOp, PaintCond,
};

const THERMAL_MSYSML: &str = r#"
pkg ThermalPaint {
  item CmdSignal {}
  item Start {}
  item Fault {}
  item Cool {}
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
fn a_scene_paints_all_four_facets_and_validate_css() {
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
}

#[test]
fn embedded_zero_eval_vm_matches_native_v8_bit_exact() {
    let mut session = MicroSession::new();
    let rep = session.apply_patch(THERMAL_MSYSML, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);
    let mhtml = paint_model_html(&session, "Thermal Paint", None).expect("model html");

    let dir = tempfile::tempdir().unwrap();
    let mp = dir.path().join("micro.html");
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
  // Exercises rk4_step and state transitions.
  const mHtml = fs.readFileSync(process.argv[1], 'utf8');
  const vmFn = extractVm(mHtml);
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
  console.log('VM_PARITY_BIT_EXACT_OK', mBytes.length);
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
    let dir = tempfile::tempdir().unwrap();
    let mp = dir.path().join("math_vm_test.html");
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
