//! Head-to-head A/B benchmark comparing:
//!   A) Current `rsysdsl` Rust DSL + `rustc` (`cargo check` + `emit` + `audit` + `lint`)
//!   B) `sysml-micro` Hybrid Declarative + Incremental Patch Micro-DSL + Direct `IR -> .wasm` JIT
//!
//! Run with:
//!   SYSML_LIBRARY_DIR=.../third_party/omg/sysml.library cargo test --release --test ab_benchmark -- --nocapture

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use sysml_analyze::model_checks::{audit_problems, gap_problems, lint_problems, product_problems};
use sysml_analyze::{expr_eval, lint_model};
use sysml_emit::emit_model;
use sysml_micro::MicroSession;

const POWER_TOOLS_MSYSML: &str = r#"
pkg PowerToolsModules (layer: modules) {
  port DcPowerPort {}
  port ShaftPort {}
  port SignalPort {}
  module BatteryPack {
    attr mass = 0.40 [kg] @role(mass)
    attr energyCapacity = 129600.0 [J]
    port power_out : DcPowerPort
  }
  module BatteryPack5Ah (variant_of: BatteryPack) {
    attr :>> mass = 0.65 [kg]
    attr :>> energyCapacity = 324000.0 [J]
  }
  module MotorController {
    attr mass = 0.08 [kg] @role(mass)
    attr overcurrentLimit = 30.0 [A]
    port power_in : ~DcPowerPort
    port motor_drive : DcPowerPort
    port trigger_in : ~SignalPort
    port sensor_in : ~SignalPort
    port guard_in : ~SignalPort
  }
  module BrushlessMotor {
    attr mass = 0.45 [kg] @role(mass)
    attr ratedPower = 500.0 [W]
    port power_in : ~DcPowerPort
    port shaft_out : ShaftPort
  }
  module BrushlessMotorHighPower (variant_of: BrushlessMotor) {
    attr :>> mass = 0.62 [kg]
    attr :>> ratedPower = 1100.0 [W]
  }
  module TriggerSwitch {
    attr mass = 0.03 [kg] @role(mass)
    port cmd_out : SignalPort
  }
  module TemperatureSensor {
    attr mass = 0.005 [kg] @role(mass)
    attr maxMeasurableTemp = 423.15 [K]
    port reading_out : SignalPort
  }
  module PlanetaryGearbox {
    attr mass = 0.30 [kg] @role(mass)
    attr gearRatio = 18.0 [1]
    port shaft_in : ~ShaftPort
    port shaft_out : ShaftPort
  }
  module PlanetaryGearboxMetal (variant_of: PlanetaryGearbox) {
    attr :>> mass = 0.42 [kg]
  }
  module KeylessChuck {
    attr mass = 0.25 [kg] @role(mass)
    attr capacity = 0.013 [m]
    port shaft_in : ~ShaftPort
  }
  module HammerClutch {
    attr mass = 0.12 [kg] @role(mass)
    attr impactEnergy = 0.0003 [J]
  }
  module ImpactAnvil {
    attr mass = 0.42 [kg] @role(mass)
    attr impactRate = 55.0 [Hz]
    port shaft_in : ~ShaftPort
  }
  module BladeArbor {
    attr mass = 0.48 [kg] @role(mass)
    attr bladeDiameter = 0.165 [m]
    port shaft_in : ~ShaftPort
  }
  module GuardInterlock {
    attr mass = 0.04 [kg] @role(mass)
    attr cutoffLatency = 0.012 [s]
    port status_out : SignalPort
  }
  module LedWorkLight {
    attr mass = 0.01 [kg] @role(mass)
    port power_in : ~DcPowerPort
  }
}
pkg PowerToolsCore (layer: core) {
  import PowerToolsModules::*
  core CordlessPlatform {
    part battery : BatteryPack
    part controller : MotorController
    part motor : BrushlessMotor
    part trigger : TriggerSwitch
    part temp_sensor : TemperatureSensor
    connect battery.power_out -> controller.power_in
    connect controller.motor_drive -> motor.power_in
    connect trigger.cmd_out -> controller.trigger_in
    connect temp_sensor.reading_out -> controller.sensor_in
  }
}
pkg PowerToolsFeatures (layer: features) {
  import PowerToolsModules::*
  import PowerToolsCore::*
  feature Drilling (core: CordlessPlatform, excludes: [Impact, Cutting]) {
    part gearbox : PlanetaryGearbox
    part chuck : KeylessChuck
    connect core.motor.shaft_out -> gearbox.shaft_in
    connect gearbox.shaft_out -> chuck.shaft_in
  }
  feature DrillingHeavyDuty (variant_of: Drilling, adapt: { gearbox = PlanetaryGearboxMetal }) {}
  feature Hammer (core: CordlessPlatform, requires: [Drilling]) {
    part hammer_clutch : HammerClutch
  }
  feature Impact (core: CordlessPlatform, excludes: [Cutting]) {
    part anvil : ImpactAnvil
    connect core.motor.shaft_out -> anvil.shaft_in
  }
  feature Cutting (core: CordlessPlatform) {
    part arbor : BladeArbor
    part guard : GuardInterlock
    connect core.motor.shaft_out -> arbor.shaft_in
    connect guard.status_out -> core.controller.guard_in
  }
  feature WorkLight (core: CordlessPlatform) {
    part work_light : LedWorkLight
    connect core.battery.power_out -> work_light.power_in
  }
}
pkg PowerToolsProducts (layer: products) {
  import PowerToolsModules::*
  import PowerToolsCore::*
  import PowerToolsFeatures::*
  part FleetTrackingFirmware { attr reportPeriod = 2.0 [s] }
  product Drill (core: CordlessPlatform, features: [Drilling, WorkLight]) {}
  product HammerDrill (core: CordlessPlatform, features: [DrillingHeavyDuty, Hammer, WorkLight], adapt: { motor = BrushlessMotorHighPower }) {}
  product ImpactDriver (core: CordlessPlatform, features: [Impact, WorkLight]) { part fleet_firmware : FleetTrackingFirmware }
  product CircularSaw (core: CordlessPlatform, features: [Cutting], adapt: { motor = BrushlessMotorHighPower, battery = BatteryPack5Ah }) {}
}
"#;

const THERMAL_ODE_MSYSML: &str = r#"
pkg ThermalBench {
  part Heater {
    attr temp = 300.0 [K]
    attr power = 500.0 [W]
    attr cap = 100.0 [J/K]
  }
  req MaxTemp "T-01" on Heater {
    attr limit = 330.0 [K]
    attr actual = 300.0 [K]
    require actual <= limit
  }
  calc warming(temp: K, power: W, cap: J/K) -> K/s (rate_of: Heater::temp) {
    (power - (temp - 293.15) * 20.0 [W/K]) / cap
  }
  part Sys {
    part heater : Heater
    satisfy MaxTemp id: "T-01" by heater (bind actual = heater.temp)
  }
}
"#;

fn approx_tokens(text: &str) -> usize {
    // Simple deterministic code-token estimator (words + punctuation clusters)
    text.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | ')' | '{' | '}' | '[' | ']' | ',' | ';' | ':' | '=' | '<' | '>'
            )
    })
    .filter(|s| !s.is_empty())
    .count()
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    values[values.len() / 2]
}

fn setup_rust_power_tools_crate(dir: &Path, rsysdsl_root: &Path) -> String {
    let lib_src =
        std::fs::read_to_string(rsysdsl_root.join("examples/power_tools_line/src/lib.rs"))
            .expect("read power_tools_line lib.rs");
    // Keep only up to build_model() + emit helper so it mirrors a real user crate
    let end = lib_src.find("#[cfg(test)]").unwrap_or(lib_src.len());
    let trimmed = lib_src[..end].to_string();
    let crate_dir = dir.join("pt_rust");
    std::fs::create_dir_all(crate_dir.join("src/bin")).unwrap();
    let dep = |k: &str| rsysdsl_root.join("crates").join(k).display().to_string();
    let cargo = format!(
        "[package]\nname = \"pt-rust\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[[bin]]\nname = \"emit\"\npath = \"src/bin/emit.rs\"\n\n[dependencies]\nsysml-dsl = {{ path = \"{}\" }}\nsysml-std = {{ path = \"{}\" }}\nsysml-emit = {{ path = \"{}\" }}\n\n[dev-dependencies]\nsysml-analyze = {{ path = \"{}\" }}\n",
        dep("sysml-dsl"),
        dep("sysml-std"),
        dep("sysml-emit"),
        dep("sysml-analyze"),
    );
    std::fs::write(crate_dir.join("Cargo.toml"), &cargo).unwrap();
    // The versions that the repository uses, and not the newest ones of today.
    std::fs::copy(
        rsysdsl_root.join("Cargo.lock"),
        crate_dir.join("Cargo.lock"),
    )
    .unwrap();
    std::fs::write(crate_dir.join("src/lib.rs"), &trimmed).unwrap();
    std::fs::write(
        crate_dir.join("src/bin/emit.rs"),
        "fn main() { print!(\"{}\", sysml_emit::emit_model(&pt_rust::build_model())); }\n",
    )
    .unwrap();
    trimmed
}

fn bench_rust_warm_edit(crate_dir: &Path, base_lib: &str, rsysdsl_root: &Path) -> Vec<f64> {
    let stdlib_dir = rsysdsl_root.join("third_party/omg/sysml.library");
    // Warm dependency build once
    let warm = Command::new("cargo")
        .args(["build", "--bin", "emit"])
        .current_dir(crate_dir)
        .output()
        .expect("warm cargo build");
    assert!(
        warm.status.success(),
        "warm build failed: {}",
        String::from_utf8_lossy(&warm.stderr)
    );

    let mut samples_ms = Vec::new();
    for i in 0..5 {
        let new_mass = format!("default = {:.2}, unit = \"kg\"", 0.40 + (i as f64) * 0.01);
        let edited = base_lib.replacen("default = 0.40, unit = \"kg\"", &new_mass, 1);
        std::fs::write(crate_dir.join("src/lib.rs"), edited).unwrap();

        let t0 = Instant::now();
        let chk = Command::new("cargo")
            .args(["check", "--message-format=json", "--quiet"])
            .current_dir(crate_dir)
            .output()
            .expect("cargo check");
        assert!(
            chk.status.success(),
            "cargo check failed: {}",
            String::from_utf8_lossy(&chk.stderr)
        );
        let emit = Command::new("cargo")
            .args(["run", "-q", "--bin", "emit"])
            .current_dir(crate_dir)
            .output()
            .expect("cargo run emit");
        assert!(emit.status.success());
        let sysml_text = String::from_utf8_lossy(&emit.stdout);
        let rep = sysml_analyze::validate_sysml_source_with_stdlib(
            "pt_rust.sysml",
            &sysml_text,
            Some(&stdlib_dir),
        );
        assert!(rep.valid, "rust emitted invalid sysml");
        samples_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    samples_ms
}

#[test]
#[ignore = "slow benchmark: compiles an external Cargo crate"]
fn ab_benchmark_rust_vs_micro_dsl_and_wasm_jit() {
    let rsysdsl_root = &Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tmp = tempfile::tempdir().expect("tempdir");

    // 1. Authoring Footprint
    let rust_lib = setup_rust_power_tools_crate(tmp.path(), rsysdsl_root);
    let patch_text = "in pkg PowerToolsModules { set BatteryPack.mass = 0.45 [kg] }";

    // 2. Edit -> Check Latency (warm rustc vs micro cold / live+audit / live-fast)
    let rust_samples = bench_rust_warm_edit(&tmp.path().join("pt_rust"), &rust_lib, rsysdsl_root);
    let rust_med_ms = median(rust_samples);

    let mut cold_ms = Vec::new();
    for _ in 0..5 {
        let mut s = MicroSession::new();
        let r = s.apply_patch(POWER_TOOLS_MSYSML, true);
        assert!(r.ok);
        cold_ms.push(r.timings.total_us as f64 / 1000.0);
    }
    let micro_cold_ms = median(cold_ms);

    let mut session = MicroSession::new();
    assert!(session.apply_patch(POWER_TOOLS_MSYSML, false).ok);
    let mut live_audit_ms = Vec::new();
    let mut live_fast_ms = Vec::new();
    for i in 0..5 {
        let p = format!(
            "in pkg PowerToolsModules {{ set BatteryPack.mass = {:.2} [kg] }}",
            0.40 + (i as f64) * 0.01
        );
        let ra = session.apply_patch(&p, true);
        assert!(ra.ok);
        live_audit_ms.push(ra.timings.total_us as f64 / 1000.0);
        let rf = session.apply_patch(&p, false);
        assert!(rf.ok);
        live_fast_ms.push(rf.timings.total_us as f64 / 1000.0);
    }
    let micro_live_audit_ms = median(live_audit_ms);
    let micro_live_fast_ms = median(live_fast_ms);

    // Quick sanity on direct model_checks call
    let m = session.model();
    let _ = (
        audit_problems("bench", &m, &[]).len(),
        lint_problems(&lint_model("bench", &m), &[]).len(),
        gap_problems(&m).len(),
        product_problems(&m, &[]).len(),
        emit_model(&m).len(),
    );

    // 3. 100,000-step behavioral compile + sim (expr_eval vs WASM JIT vs native rustc --release)
    let mut ode_session = MicroSession::new();
    assert!(ode_session.apply_patch(THERMAL_ODE_MSYSML, false).ok);
    let ode_model = ode_session.model();

    let t_eval = Instant::now();
    let ev = expr_eval::Evaluator::new(&ode_model);
    let warming = ev.calc("warming").expect("warming calc");
    let mut eval_sum = 0.0f64;
    for _ in 0..10_000 {
        let res = ev.call_calc(
            warming,
            vec![
                expr_eval::Value::number(300.0, Some("K")),
                expr_eval::Value::number(500.0, Some("W")),
                expr_eval::Value::number(100.0, Some("J/K")),
            ],
        );
        if let Ok(expr_eval::Value::Num(n)) = res {
            eval_sum += n.value.unwrap_or(0.0);
        }
    }
    let expr_eval_100k_est_ms = t_eval.elapsed().as_secs_f64() * 1000.0 * 10.0;
    assert!(eval_sum > 0.0);

    let t_jit = Instant::now();
    let wasm = ode_session.emit_wasm();
    let wasm_compile_us = t_jit.elapsed().as_micros();
    let wasm_path = tmp.path().join("ode.wasm");
    std::fs::write(&wasm_path, &wasm.bytes).unwrap();

    let node_js = r#"
const fs = require('fs');
const { performance } = require('perf_hooks');
(async () => {
  const bytes = fs.readFileSync(process.argv[1]);
  const t0 = performance.now();
  const { instance } = await WebAssembly.instantiate(bytes);
  const t1 = performance.now();
  instance.exports.init_defaults();
  const t2 = performance.now();
  const ok = instance.exports.run_steps(100000, 0.001);
  const t3 = performance.now();
  console.log(JSON.stringify({ ok, inst_ms: t1 - t0, run_ms: t3 - t2, bytes: bytes.length }));
})();
"#;
    let node_bin = if Command::new("node").arg("--version").output().is_ok() {
        "node"
    } else {
        "/opt/nvm/current/bin/node"
    };
    let node_out = Command::new(node_bin)
        .arg("-e")
        .arg(node_js)
        .arg(&wasm_path)
        .output()
        .expect("node bench");
    let v8_json: serde_json::Value =
        serde_json::from_slice(&node_out.stdout).expect("parse v8 bench json");

    // Native rustc --release baseline for the same 100k RK4 loop
    let nat_rs = tmp.path().join("nat.rs");
    let nat_bin = tmp.path().join("nat");
    std::fs::write(
        &nat_rs,
        "fn warming(t: f64, p: f64, c: f64) -> f64 { (p - (t - 293.15) * 20.0) / c }\n\
         fn main() {\n\
           let t0 = std::time::Instant::now();\n\
           let (mut y, p, c, dt) = (300.0_f64, 500.0_f64, 100.0_f64, 0.001_f64);\n\
           let mut ok = true;\n\
           for _ in 0..100_000 {\n\
             let k1 = warming(y, p, c);\n\
             let k2 = warming(y + 0.5*dt*k1, p, c);\n\
             let k3 = warming(y + 0.5*dt*k2, p, c);\n\
             let k4 = warming(y + dt*k3, p, c);\n\
             y += (dt/6.0)*(k1 + 2.0*k2 + 2.0*k3 + k4);\n\
             if y > 330.0 { ok = false; break; }\n\
           }\n\
           println!(\"{{\\\"ok\\\":{ok},\\\"run_ms\\\":{:.4}}}\", t0.elapsed().as_secs_f64()*1000.0);\n\
         }\n",
    )
    .unwrap();
    let t_nat_c = Instant::now();
    let nat_c = Command::new("rustc")
        .args([
            "-O",
            nat_rs.to_str().unwrap(),
            "-o",
            nat_bin.to_str().unwrap(),
        ])
        .output()
        .expect("rustc -O");
    assert!(nat_c.status.success());
    let nat_compile_ms = t_nat_c.elapsed().as_secs_f64() * 1000.0;
    let nat_r = Command::new(&nat_bin).output().expect("run nat");
    let nat_json: serde_json::Value =
        serde_json::from_slice(&nat_r.stdout).expect("parse nat json");

    println!("\n=== A/B Benchmark: Rust DSL (`rustc`) vs `sysml-micro` + Direct WASM JIT ===");
    println!("| Metric | Rust DSL (`rustc`) | `.msysml` Full | `.msysml` Live Patch |");
    println!("| --- | ---: | ---: | ---: |");
    println!(
        "| Lines | {} | {} | {} |",
        rust_lib.lines().count(),
        POWER_TOOLS_MSYSML.trim().lines().count(),
        1
    );
    println!(
        "| Bytes | {} | {} | {} |",
        rust_lib.len(),
        POWER_TOOLS_MSYSML.trim().len(),
        patch_text.len()
    );
    println!(
        "| Approx Tokens | {} | {} | {} |",
        approx_tokens(&rust_lib),
        approx_tokens(POWER_TOOLS_MSYSML),
        approx_tokens(patch_text)
    );
    println!();
    println!("| Edit -> Check Turnaround (median of 5) | Latency (ms) | Speedup vs `rustc` |");
    println!("| --- | ---: | ---: |");
    println!(
        "| Warm `cargo check` + `emit` + OMG audit | {:.2} ms | 1.0x |",
        rust_med_ms
    );
    println!(
        "| `sysml-micro` cold full + OMG + 4 products | {:.2} ms | {:.1}x |",
        micro_cold_ms,
        rust_med_ms / micro_cold_ms.max(0.001)
    );
    println!(
        "| `sysml-micro` live patch + OMG + 4 products | {:.2} ms | {:.1}x |",
        micro_live_audit_ms,
        rust_med_ms / micro_live_audit_ms.max(0.001)
    );
    println!(
        "| `sysml-micro` live patch (static+lint+gaps) | {:.2} ms | {:.1}x |",
        micro_live_fast_ms,
        rust_med_ms / micro_live_fast_ms.max(0.001)
    );
    println!();
    println!("| 100k-Step RK4 + Req Monitor | Compile | Instantiate | 100k Run | Total |");
    println!("| --- | ---: | ---: | ---: | ---: |");
    println!(
        "| `rustc -O` native | {:.2} ms | - | {:.3} ms | {:.2} ms |",
        nat_compile_ms,
        nat_json["run_ms"].as_f64().unwrap(),
        nat_compile_ms + nat_json["run_ms"].as_f64().unwrap()
    );
    println!(
        "| `sysml-analyze::expr_eval` (10k->100k est) | 0.00 ms | - | {:.2} ms | {:.2} ms |",
        expr_eval_100k_est_ms, expr_eval_100k_est_ms
    );
    println!(
        "| `sysml-micro` WASM JIT (V8, {} B) | {:.3} ms | {:.3} ms | {:.3} ms | {:.3} ms |",
        v8_json["bytes"],
        wasm_compile_us as f64 / 1000.0,
        v8_json["inst_ms"].as_f64().unwrap(),
        v8_json["run_ms"].as_f64().unwrap(),
        wasm_compile_us as f64 / 1000.0
            + v8_json["inst_ms"].as_f64().unwrap()
            + v8_json["run_ms"].as_f64().unwrap(),
    );
}
