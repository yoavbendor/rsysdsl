//! End-to-end twin-model parity tests comparing a `.msysml` model and its real
//! Rust-DSL-emitted SysML v2 twin across:
//! 1. Shared IR structure & `sysml_analyze::check_ir_behavior`
//! 2. Deterministic WASM simulation (`wasmi`) across 6 scenarios (incl. transient breaches)
//! 3. `PaintScene` card/state/wire/requirement parity (incl. multi-instance binding)
//! 4. Embedded zero-eval VM vs native V8 WebAssembly parity inside generated `paint` HTML

use std::collections::BTreeSet;
use std::process::Command;

use sysml_analyze::check_ir_behavior;
use sysml_ir::{Model, PackageMember};
use sysml_micro::{
    compile_ir_to_wasm, validate_wasm_bytes, CompiledWasm, MicroSession, WasmRunner,
};
use sysml_paint::{
    paint_ir_html, paint_model_html, scene_from_micro, scene_from_model, PaintScene,
};

const THERMAL_LOOP_MSYSML: &str = r#"
/// Source: SPEC.md
pkg ThermalLoopPkg {
  item CmdStart {
    attr target_temp = 330.0 [K]
    attr flow_ratio = 1.0 [1]
  }
  item CmdStop {}
  port CommandPort { out start : CmdStart; out stop : CmdStop }
  interface CommandLink { end source : CommandPort; end sink : ~CommandPort }
  part Controller { port cmd : CommandPort }
  part Pump {
    port cmd : ~CommandPort
    attr rated_power = 120.0 [W] @role(power)
    attr power = 0.0 [W]
    attr max_run_time = 20.0 [s]
    attr mass = TBD("pump vendor datasheet pending") [kg]
    exhibit PumpMode
  }
  part Tank {
    attr temp = 310.0 [K]
    attr ambient = 295.0 [K]
    attr heat_in = 800.0 [W]
    attr cooling_coeff = 20.0 [W/K]
    attr capacity = 500.0 [J/K]
  }
  part ThermalLoop {
    attr bus_voltage = 24.0 [V]
    attr acoustic_limit = TBD("enclosure noise spec not finalized") [1]
    part controller : Controller
    part left : Pump
    part right : Pump
    part tank : Tank
    connect controller.cmd -> left.cmd via CommandLink
    connect controller.cmd -> right.cmd via CommandLink
    satisfy PowerBudget id: "PWR-001" (bind total = budget(power))
    satisfy TempSafety id: "TMP-001" by tank (bind actual = tank.temp)
  }
  action StartPump(p: &mut Pump) { p.power = p.rated_power }
  action StopPump(p: &mut Pump) { p.power = 0.0 }
  state PumpMode on Pump {
    initial Idle
    mode Idle entry: StopPump
    mode Running entry: StartPump
    on CmdStart from Idle -> Running when event.flow_ratio > 0.2
    on CmdStop from Running -> Idle
    after max_run_time from Running -> Idle
  }
  calc thermal_law(temp: K, ambient: K, heat_in: W, cooling_coeff: W/K, capacity: J/K) -> K/s (rate_of: Tank::temp) {
    let heat = cooling_coeff * (temp - ambient);
    (heat_in - heat) / capacity
  }
  req PowerBudget "PWR-001" @rationale("Source: SPEC.md") {
    attr total = 0.0 [W]
    attr limit = 300.0 [W]
    require total <= limit
  }
  req TempSafety "TMP-001" @rationale("Source: SPEC.md") {
    attr actual = 0.0 [K]
    attr limit = 350.0 [K]
    require actual <= limit
  }
}
"#;

const THERMAL_LOOP_RUST_SYSML: &str = r#"
package ThermalLoopPkg {
    private import ModelingMetadata::*;
    private import ScalarValues::*;
    private import SI::*;

    item def CmdStart {
        attribute targetTemp : Real default 330.0 [K];
        attribute flowRatio : Real default 1.0;
    }
    item def CmdStop {}
    port def CommandPort {
        out item start : CmdStart;
        out item stop : CmdStop;
    }
    interface def CommandLink {
        end source : CommandPort;
        end sink : ~CommandPort;
    }
    part def Controller {
        port cmd : CommandPort;
    }
    action def StopPump {
        inout p : Pump;
        assign p.power := 0.0 [W];
    }
    action def StartPump {
        inout p : Pump;
        assign p.power := p.ratedPower;
    }
    part def Pump {
        attribute ratedPower : Real default 120.0 [W] {
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        attribute power : Real default 0.0 [W];
        attribute maxRunTime : Real default 20.0 [s];
        attribute mass : Real {
            @TbdMetadata::TBD { category = "value"; reason = "pump vendor datasheet pending"; resolveBy = "detailed"; }
            @SysmlStdUnits::Unit { symbol = "kg"; }
        }
        port cmd : ~CommandPort;
        exhibit state mode : PumpMode;
    }
    state def PumpMode {
        ref part target : Pump;
        entry;
        then idle;
        state idle {
            entry action stopPump : StopPump { inout p = target; }
        }
        state running {
            entry action startPump : StartPump { inout p = target; }
        }
        transition first idle accept payload : CmdStart if payload.flowRatio > 0.2 then running;
        transition first running accept CmdStop then idle;
        transition first running accept after target.maxRunTime [s] then idle;
    }
    part def Tank {
        attribute temp : Real default 310.0 [K];
        attribute ambient : Real default 295.0 [K];
        attribute heatIn : Real default 800.0 [W];
        attribute coolingCoeff : Real default 20.0 [W/K];
        attribute capacity : Real default 500.0 [J/K];
    }
    calc def tankThermalLaw {
        @LawMetadata::RateOf { feature = "Tank::temp"; }
        in t : Tank;
        return result : Real = (t.heatIn - t.coolingCoeff * (t.temp - t.ambient)) / t.capacity;
    }
    requirement def <'PWR-001'> PowerBudget {
        attribute total : Real { @SysmlStdUnits::Unit { symbol = "W"; } }
        attribute limit : Real default 300.0 [W];
        require constraint { total <= limit }
    }
    requirement def <'TMP-001'> TempSafety {
        attribute actual : Real { @SysmlStdUnits::Unit { symbol = "K"; } }
        attribute limit : Real default 350.0 [K];
        require constraint { actual <= limit }
    }
    part def ThermalLoop {
        attribute busVoltage : Real default 24.0 [V];
        attribute acousticLimit : Real {
            @TbdMetadata::TBD { category = "value"; reason = "enclosure noise spec not finalized"; resolveBy = "detailed"; }
        }
        part controller : Controller;
        part left : Pump;
        part right : Pump;
        part tank : Tank;
        interface cmdLeft : CommandLink connect controller.cmd to left.cmd;
        interface cmdRight : CommandLink connect controller.cmd to right.cmd;
        satisfy requirement : PowerBudget {
            attribute :>> total { @SysmlStdBudget::BudgetTotal { role = "power"; } }
        }
        satisfy requirement : TempSafety {
            attribute :>> actual = ThermalLoop::tank.temp;
        }
    }
}
library package TbdMetadata {
    private import ScalarValues::*;
    metadata def TBD {
        attribute category : String;
        attribute reason : String;
        attribute owner : String;
        attribute resolveBy : String;
    }
}
library package LawMetadata {
    private import ScalarValues::*;
    metadata def RateOf {
        attribute feature : String;
    }
}
"#;

fn load_twins() -> (MicroSession, Model) {
    let mut session = MicroSession::new();
    let rep = session.apply_patch(THERMAL_LOOP_MSYSML, false);
    assert!(rep.ok, ".msysml failed: {:#?}", rep.diagnostics);

    let lifted = sysml_lift::lift_sysml_units(&[(
        "thermal_loop_rust.sysml".into(),
        THERMAL_LOOP_RUST_SYSML.into(),
    )]);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    (session, lifted.model)
}

fn summarize_ir(
    model: &Model,
) -> (
    BTreeSet<String>,
    BTreeSet<String>,
    BTreeSet<String>,
    BTreeSet<String>,
    usize,
) {
    let (mut parts, mut req_ids, mut states, mut rate_laws) = (
        BTreeSet::new(),
        BTreeSet::new(),
        BTreeSet::new(),
        BTreeSet::new(),
    );
    let mut conns = 0usize;
    for pkg in &model.packages {
        if pkg.comes_with_the_tool() {
            continue;
        }
        for m in &pkg.members {
            match m {
                PackageMember::PartDef(p) => {
                    parts.insert(p.name.clone());
                    conns += p.connections.len();
                }
                PackageMember::RequirementDef(r) => {
                    if let Some(id) = &r.short_name {
                        req_ids.insert(id.clone());
                    }
                }
                PackageMember::StateDef(s) => {
                    states.insert(s.name.clone());
                }
                PackageMember::CalcDef(c) => {
                    if let Some(r) = &c.rate_of {
                        rate_laws.insert(r.clone());
                    }
                }
                _ => {}
            }
        }
    }
    (parts, req_ids, states, rate_laws, conns)
}

struct SimSummary {
    temp: f64,
    req_all: i32,
    first_miss_step: Option<usize>,
    left_power_end: f64,
    right_power_end: f64,
    left_mode_after_start: i32,
    left_mode_end: i32,
    right_mode_end: i32,
}

#[derive(Clone, Copy)]
struct Scenario {
    steps: usize,
    heat_in: Option<f64>,
    start_at: Option<(usize, f64)>,
    stop_at: Option<usize>,
}

fn run_scenario(
    compiled: &CompiledWasm,
    heat_key: &str,
    flow_key: &str,
    left_power_key: &str,
    right_power_key: &str,
    sc: Scenario,
) -> SimSummary {
    let mut vm = WasmRunner::new(&compiled.bytes, 50_000_000).expect("load wasm");
    vm.call_void("init_defaults").unwrap();
    if let Some(h) = sc.heat_in {
        vm.write_f64(compiled.layout.attrs[heat_key], h).unwrap();
    }
    let left_m = "ThermalLoop_left_PumpMode";
    let right_m = "ThermalLoop_right_PumpMode";
    let left_off = compiled.layout.states[left_m];
    let right_off = compiled.layout.states[right_m];
    let start_id = compiled.layout.events["CmdStart"];
    let stop_id = compiled.layout.events["CmdStop"];
    let mut first_miss_step = None;
    let mut left_mode_after_start = vm.read_i32(left_off).unwrap();
    for step in 1..=sc.steps {
        vm.call_f64_void("rk4_step", 0.1).unwrap();
        if let Some((at, ratio)) = sc.start_at {
            if step == at {
                vm.write_f64(compiled.layout.attrs[flow_key], ratio)
                    .unwrap();
                vm.call_i32_i32(&format!("step_state_{left_m}"), start_id)
                    .unwrap();
                vm.call_i32_i32(&format!("step_state_{right_m}"), start_id)
                    .unwrap();
                left_mode_after_start = vm.read_i32(left_off).unwrap();
            }
        }
        if sc.stop_at == Some(step) {
            vm.call_i32_i32(&format!("step_state_{left_m}"), stop_id)
                .unwrap();
            vm.call_i32_i32(&format!("step_state_{right_m}"), stop_id)
                .unwrap();
        }
        if first_miss_step.is_none() && vm.call_i32("check_all_reqs").unwrap() == 0 {
            first_miss_step = Some(step);
        }
    }
    SimSummary {
        temp: vm.read_f64(compiled.layout.attrs["Tank::temp"]).unwrap(),
        req_all: vm.call_i32("check_all_reqs").unwrap(),
        first_miss_step,
        left_power_end: vm
            .read_f64(compiled.layout.instances[left_power_key])
            .unwrap(),
        right_power_end: vm
            .read_f64(compiled.layout.instances[right_power_key])
            .unwrap(),
        left_mode_after_start,
        left_mode_end: vm.read_i32(left_off).unwrap(),
        right_mode_end: vm.read_i32(right_off).unwrap(),
    }
}

fn assert_scene_parity(ms: &PaintScene, rs: &PaintScene) {
    assert_eq!(ms.has_init, rs.has_init);
    assert_eq!(ms.step_export, rs.step_export);
    assert_eq!(ms.verdict_export, rs.verdict_export);
    let m_reqs: BTreeSet<_> = ms.reqs.iter().map(|r| r.id.as_str()).collect();
    let r_reqs: BTreeSet<_> = rs.reqs.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(m_reqs, r_reqs);
    assert_eq!(ms.wires.len(), rs.wires.len());
    for inst in ["ThermalLoop.left", "ThermalLoop.right"] {
        let mp = ms.parts.iter().find(|p| p.id == inst).expect(inst);
        let rp = rs.parts.iter().find(|p| p.id == inst).expect(inst);
        assert!(mp.state.is_some(), ".msysml missing state on {inst}");
        assert!(rp.state.is_some(), "Rust IR missing state on {inst}");
        assert_eq!(
            mp.state.as_ref().unwrap().modes.len(),
            rp.state.as_ref().unwrap().modes.len()
        );
        assert_eq!(mp.actions.len(), rp.actions.len());
    }
    let m_ids: BTreeSet<_> = ms.parts.iter().map(|p| p.id.as_str()).collect();
    let r_ids: BTreeSet<_> = rs.parts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(m_ids, r_ids, "paint card IDs diverged");
}

#[test]
fn twin_models_match_across_ir_simulation_and_paint_scene() {
    let (msysml_session, rust_model) = load_twins();
    let msysml_model = msysml_session.model();

    assert!(check_ir_behavior(&msysml_model).is_empty());
    assert!(check_ir_behavior(&rust_model).is_empty());
    assert_eq!(summarize_ir(&msysml_model), summarize_ir(&rust_model));

    let mc = compile_ir_to_wasm(&msysml_model);
    let rc = compile_ir_to_wasm(&rust_model);
    validate_wasm_bytes(&mc.bytes).expect("valid msysml wasm");
    validate_wasm_bytes(&rc.bytes).expect("valid rust wasm");
    assert!(mc.layout.problems.is_empty(), "{:?}", mc.layout.problems);
    assert!(rc.layout.problems.is_empty(), "{:?}", rc.layout.problems);

    let scenarios = [
        Scenario {
            steps: 200,
            heat_in: None,
            start_at: None,
            stop_at: None,
        },
        Scenario {
            steps: 250,
            heat_in: None,
            start_at: Some((20, 0.8)),
            stop_at: None,
        },
        Scenario {
            steps: 100,
            heat_in: None,
            start_at: Some((20, 0.1)),
            stop_at: None,
        },
        Scenario {
            steps: 400,
            heat_in: Some(1200.0),
            start_at: None,
            stop_at: None,
        },
        Scenario {
            steps: 800,
            heat_in: Some(1200.0),
            start_at: None,
            stop_at: None,
        },
        Scenario {
            steps: 150,
            heat_in: None,
            start_at: Some((20, 0.8)),
            stop_at: Some(70),
        },
    ];
    for (idx, sc) in scenarios.into_iter().enumerate() {
        let m = run_scenario(
            &mc,
            "Tank::heat_in",
            "CmdStart::flow_ratio",
            "ThermalLoop::left::power",
            "ThermalLoop::right::power",
            sc,
        );
        let r = run_scenario(
            &rc,
            "Tank::heatIn",
            "CmdStart::flowRatio",
            "ThermalLoop::left::power",
            "ThermalLoop::right::power",
            sc,
        );
        assert_eq!(
            m.temp.to_bits(),
            r.temp.to_bits(),
            "S{} temp mismatch",
            idx + 1
        );
        assert_eq!(m.req_all, r.req_all, "S{} req verdict mismatch", idx + 1);
        assert_eq!(
            m.first_miss_step,
            r.first_miss_step,
            "S{} miss step mismatch",
            idx + 1
        );
        assert_eq!(
            m.left_power_end,
            r.left_power_end,
            "S{} left power mismatch",
            idx + 1
        );
        assert_eq!(
            m.right_power_end,
            r.right_power_end,
            "S{} right power mismatch",
            idx + 1
        );
        assert_eq!(
            m.left_mode_end,
            r.left_mode_end,
            "S{} left mode mismatch",
            idx + 1
        );
        assert_eq!(
            m.right_mode_end,
            r.right_mode_end,
            "S{} right mode mismatch",
            idx + 1
        );
        if idx == 1 {
            assert_eq!(m.left_mode_after_start, r.left_mode_after_start);
            assert_ne!(m.left_mode_after_start, m.left_mode_end);
        }
        if idx == 4 {
            assert_eq!(m.first_miss_step, Some(550));
            assert_eq!(m.req_all, 0);
        }
    }

    let ms = scene_from_micro(&msysml_session, "Twin").expect("msysml scene");
    let rs = scene_from_model(&rust_model, "Twin").expect("rust scene");
    assert_scene_parity(&ms, &rs);
}

#[test]
fn paint_html_embedded_zero_eval_vm_matches_v8_and_twins_agree() {
    let (msysml_session, rust_model) = load_twins();
    let mhtml = paint_model_html(&msysml_session, "Twin MSYSML", None).expect("msysml html");
    let rhtml = paint_ir_html(&rust_model, "Twin Rust", None).expect("rust html");

    let dir = tempfile::tempdir().unwrap();
    let mp = dir.path().join("msysml.html");
    let rp = dir.path().join("rust.html");
    std::fs::write(&mp, &mhtml).unwrap();
    std::fs::write(&rp, &rhtml).unwrap();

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
  return eval('(' + html.slice(s, e) + ')');
}
function findAttr(scene, attrName) {
  for (const p of scene.parts) {
    for (const a of p.attrs) {
      if (a.key.endsWith('::' + attrName)) return a.offset;
    }
  }
  throw new Error('missing attr ' + attrName);
}
async function checkOne(path, flowAttr) {
  const html = fs.readFileSync(path, 'utf8');
  const scene = extractPayload(html).scene;
  const bytes = Uint8Array.from(Buffer.from(scene.wasm_base64, 'base64'));
  const vmFn = extractVm(html);
  const nat = (await WebAssembly.instantiate(bytes)).instance.exports;
  const vm = vmFn(bytes).instance.exports;
  nat.init_defaults(); vm.init_defaults();
  const flowOff = findAttr(scene, flowAttr);
  const tempOff = findAttr(scene, 'temp');
  for (let i = 0; i < 200; i++) {
    nat.rk4_step(0.1); vm.rk4_step(0.1);
    if (i === 19) {
      new DataView(nat.memory.buffer).setFloat64(flowOff, 0.8, true);
      new DataView(vm.memory.buffer).setFloat64(flowOff, 0.8, true);
      nat.step_state_ThermalLoop_left_PumpMode(1);
      vm.step_state_ThermalLoop_left_PumpMode(1);
    }
  }
  const nf = new Float64Array(nat.memory.buffer);
  const vf = new Float64Array(vm.memory.buffer);
  for (let i = 0; i < Math.min(nf.length, vf.length); i++) {
    assert.strictEqual(nf[i], vf[i], `${path} f64[${i}] mismatch`);
  }
  assert.strictEqual(nat.check_all_reqs(), 1);
  assert.strictEqual(vm.check_all_reqs(), 1);
  return new DataView(nat.memory.buffer).getFloat64(tempOff, true);
}
(async () => {
  const mt = await checkOne(process.argv[1], 'flow_ratio');
  const rt = await checkOne(process.argv[2], 'flowRatio');
  assert.strictEqual(mt, rt, `twin paint temp mismatch: ${mt} vs ${rt}`);
  console.log('TWIN_PAINT_VM_OK', mt);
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
        .arg(&rp)
        .output()
        .expect("run node");
    assert!(
        out.status.success(),
        "node VM parity failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
