//! Executes a `.msysml`-compiled raw WebAssembly 1.0 module inside Node.js V8.
//! Verifies init_defaults, calc_* accuracy, guarded state transitions + action mutations,
//! and 5,000-step RK4 ODE integration with live requirement monitoring.

use std::process::Command;

use sysml_micro::MicroSession;

const THERMAL_WASM_MODEL: &str = r#"
pkg ThermalWasm {
  item StartCmd {}
  item DoorEvent {}

  part Heater {
    attr temp = 300.0 [K]
    attr power = 500.0 [W]
    attr cap = 100.0 [J/K]
    attr hv_on = 0.0 [1]
    attr door_closed = 1.0 [1]
    attr door_open = 0.0 [1]
  }

  req MaxTemp "T-01" on Heater {
    attr limit = 330.0 [K]
    attr actual = 300.0 [K]
    require actual <= limit
  }

  calc warming(temp: K, power: W, cap: J/K) -> K/s (rate_of: Heater::temp) {
    (power - (temp - 293.15) * 20.0 [W/K]) / cap
  }

  calc double_power(power: W) -> W {
    power * 2.0
  }

  action TurnOn(h: &mut Heater) {
    h.hv_on = 1.0
  }
  action TurnOff(h: &mut Heater) {
    h.hv_on = 0.0
  }

  state Mode on Heater {
    initial Standby
    mode Standby entry: TurnOff
    mode Heating entry: TurnOn
    mode Cutoff entry: TurnOff
    on StartCmd from Standby -> Heating when door_closed > 0.5
    on DoorEvent from Heating -> Cutoff when door_open > 0.5
    on DoorEvent from Cutoff -> Standby when door_closed > 0.5
  }

  part Sys {
    part heater : Heater
    satisfy MaxTemp id: "T-01" by heater (bind actual = heater.temp)
  }
}
"#;

#[test]
fn compiled_wasm_runs_calcs_states_actions_and_rk4_in_v8() {
    let mut session = MicroSession::new();
    let report = session.apply_patch(THERMAL_WASM_MODEL, false);
    assert!(report.ok, "unexpected errors: {:#?}", report.diagnostics);

    let compiled = session.emit_wasm();
    assert_eq!(&compiled.bytes[..4], b"\0asm");
    assert_eq!(&compiled.bytes[4..8], &[1, 0, 0, 0]);

    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("model.wasm");
    let layout_path = dir.path().join("layout.json");
    std::fs::write(&wasm_path, &compiled.bytes).expect("write wasm");
    std::fs::write(
        &layout_path,
        serde_json::to_string(&compiled.layout).unwrap(),
    )
    .expect("write layout");

    let js = r#"
const fs = require('fs');
const assert = require('assert');
(async () => {
  const bytes = fs.readFileSync(process.argv[1]);
  const layout = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
  const { instance } = await WebAssembly.instantiate(bytes);
  const ex = instance.exports;
  const f64 = new Float64Array(ex.memory.buffer);
  const i32 = new Int32Array(ex.memory.buffer);

  ex.init_defaults();
  const tempOff = layout.attrs['Heater::temp'] / 8;
  const powerOff = layout.attrs['Heater::power'] / 8;
  const hvOff = layout.attrs['Heater::hv_on'] / 8;
  const closedOff = layout.attrs['Heater::door_closed'] / 8;
  const openOff = layout.attrs['Heater::door_open'] / 8;
  const stateOff = layout.states['Mode'] / 4;

  // 1. Defaults & calc accuracy
  assert.strictEqual(f64[tempOff], 300.0);
  assert.strictEqual(i32[stateOff], layout.state_modes.Mode.Standby);
  assert.ok(Math.abs(ex.calc_double_power(450.0) - 900.0) < 1e-9);
  assert.ok(Math.abs(ex.calc_warming(300.0, 500.0, 100.0) - 3.63) < 1e-9);

  // 2. Guarded state transitions + action mutations
  f64[closedOff] = 0.0;
  assert.strictEqual(ex.step_state_Mode(layout.events.StartCmd), layout.state_modes.Mode.Standby);
  assert.strictEqual(f64[hvOff], 0.0);

  f64[closedOff] = 1.0;
  assert.strictEqual(ex.step_state_Mode(layout.events.StartCmd), layout.state_modes.Mode.Heating);
  assert.strictEqual(f64[hvOff], 1.0);

  f64[openOff] = 1.0;
  assert.strictEqual(ex.step_state_Mode(layout.events.DoorEvent), layout.state_modes.Mode.Cutoff);
  assert.strictEqual(f64[hvOff], 0.0);

  // 3. 5000-step RK4 ODE integration (steady state = 293.15 + 500/20 = 318.15 K <= 330 K -> PASS)
  ex.init_defaults();
  const passOk = ex.run_steps(5000, 0.01);
  assert.strictEqual(passOk, 1, 'safe thermal trajectory should pass all 5000 steps');
  assert.ok(Math.abs(f64[tempOff] - 318.15) < 1e-3, 'expected ~318.15 K, got ' + f64[tempOff]);

  // 4. Fault trajectory (power = 900 W -> steady state 338.15 K > 330 K -> FAIL)
  ex.init_defaults();
  f64[powerOff] = 900.0;
  const faultOk = ex.run_steps(5000, 0.01);
  assert.strictEqual(faultOk, 0, 'overheating trajectory must violate MaxTemp');
  assert.ok(f64[tempOff] > 330.0);
  console.log('WASM_EXEC_OK bytes=' + bytes.length + ' temp_safe=' + f64[tempOff].toFixed(2));
})().catch(e => { console.error(e); process.exit(1); });
"#;

    let out = Command::new("/opt/nvm/current/bin/node")
        .arg("-e")
        .arg(js)
        .arg(&wasm_path)
        .arg(&layout_path)
        .output()
        .expect("run node");
    assert!(
        out.status.success(),
        "node failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("WASM_EXEC_OK"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn coupled_harmonic_oscillator_proves_simultaneous_rk4() {
    let src = r#"
pkg Osc {
  part State {
    attr x = 1.0 [m]
    attr v = 0.0 [m/s]
  }
  calc dx(x: m, v: m/s) -> m/s (rate_of: State::x) {
    v
  }
  calc dv(v: m/s, x: m) -> m/s^2 (rate_of: State::v) {
    -x * 1.0 [1/s^2]
  }
}
"#;
    let mut session = MicroSession::new();
    let rep = session.apply_patch(src, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);
    let compiled = session.emit_wasm();
    sysml_micro::validate_wasm_bytes(&compiled.bytes).expect("valid wasm");

    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("osc.wasm");
    let layout_path = dir.path().join("osc.json");
    std::fs::write(&wasm_path, &compiled.bytes).unwrap();
    std::fs::write(
        &layout_path,
        serde_json::to_string(&compiled.layout).unwrap(),
    )
    .unwrap();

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
  ex.init_defaults();
  const xOff = layout.attrs['State::x'] / 8;
  const vOff = layout.attrs['State::v'] / 8;
  const dt = (2 * Math.PI) / 1000;
  for (let i = 0; i < 1000; i++) ex.rk4_step(dt);
  assert.ok(Math.abs(f64[xOff] - 1.0) < 1e-7, 'x(2pi)=' + f64[xOff]);
  assert.ok(Math.abs(f64[vOff]) < 1e-7, 'v(2pi)=' + f64[vOff]);
  console.log('COUPLED_RK4_OK x=' + f64[xOff] + ' v=' + f64[vOff]);
})().catch(e => { console.error(e); process.exit(1); });
"#;
    let out = Command::new("/opt/nvm/current/bin/node")
        .arg("-e")
        .arg(js)
        .arg(&wasm_path)
        .arg(&layout_path)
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
fn multi_instance_slots_do_not_alias_and_calc_locals_work() {
    let src = r#"
pkg Dual {
  part Heater {
    attr temp = 300.0 [K]
  }
  req LeftMaxTemp "L-01" on Heater {
    attr limit = 330.0 [K]
    attr actual [K] @evidence
    require actual <= limit
  }
  req RightMaxTemp "R-01" on Heater {
    attr limit = 330.0 [K]
    attr actual [K] @evidence
    require actual <= limit
  }
  calc with_local(a: 1, b: 1) -> 1 {
    let sum = a + b
    let sq = sum * sum
    sq - a
  }
  part DualHeater {
    part left : Heater
    part right : Heater
    satisfy LeftMaxTemp id: "L-01" by left (bind actual = left.temp)
    satisfy RightMaxTemp id: "R-01" by right (bind actual = right.temp)
  }
}
"#;
    let mut session = MicroSession::new();
    let rep = session.apply_patch(src, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);
    let compiled = session.emit_wasm();
    sysml_micro::validate_wasm_bytes(&compiled.bytes).expect("valid wasm");
    assert!(compiled
        .layout
        .instances
        .contains_key("DualHeater::left::temp"));
    assert!(compiled
        .layout
        .instances
        .contains_key("DualHeater::right::temp"));
    assert_ne!(
        compiled.layout.instances["DualHeater::left::temp"],
        compiled.layout.instances["DualHeater::right::temp"]
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("dual.wasm");
    let layout_path = dir.path().join("dual.json");
    std::fs::write(&wasm_path, &compiled.bytes).unwrap();
    std::fs::write(
        &layout_path,
        serde_json::to_string(&compiled.layout).unwrap(),
    )
    .unwrap();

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
  ex.init_defaults();
  assert.strictEqual(ex.calc_with_local(2, 3), 23); // (2+3)^2 - 2
  assert.strictEqual(ex.req_LeftMaxTemp(), 1);
  assert.strictEqual(ex.req_RightMaxTemp(), 1);
  f64[layout.instances['DualHeater::left::temp'] / 8] = 350.0;
  assert.strictEqual(ex.req_LeftMaxTemp(), 0, 'left should fail');
  assert.strictEqual(ex.req_RightMaxTemp(), 1, 'right must remain independent');
  console.log('MULTI_INST_OK');
})().catch(e => { console.error(e); process.exit(1); });
"#;
    let out = Command::new("/opt/nvm/current/bin/node")
        .arg("-e")
        .arg(js)
        .arg(&wasm_path)
        .arg(&layout_path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
