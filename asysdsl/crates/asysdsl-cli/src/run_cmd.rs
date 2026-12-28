//! In-process deterministic WASM execution subcommands (`asysdsl run` and `asysdsl net-run`)
//! powered by `wasmi` (`MIT OR Apache-2.0`) with fuel metering.

use std::collections::BTreeMap;
use std::process::ExitCode;

use asysdsl_net::{compile_net_wasm, parse_network};
use serde_json::json;
use sysml_micro::WasmRunner;

use crate::{flag_val, load_session, read_text};

pub fn cmd_run(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!(
            "usage: asysdsl run <file.msysml> [--steps <N>] [--dt <S>] [--fuel <F>] [--no-stdlib]"
        );
        return ExitCode::from(2);
    };
    let no_stdlib = args.iter().any(|a| a == "--no-stdlib");
    let steps: u32 = flag_val(args, "", "--steps")
        .and_then(|s| s.parse().ok())
        .unwrap_or(100);
    let dt: f64 = flag_val(args, "", "--dt")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.05);
    let fuel: u64 = flag_val(args, "", "--fuel")
        .and_then(|s| s.parse().ok())
        .unwrap_or(50_000_000);

    let (session, _report) = match load_session(file, !no_stdlib) {
        Ok(r) => r,
        Err(rep) => {
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&rep.diagnostics).unwrap()
            );
            return ExitCode::from(1);
        }
    };
    let compiled = session.emit_wasm();
    let mut vm = match WasmRunner::new(&compiled.bytes, fuel) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if vm.has_func("init_defaults") {
        if let Err(e) = vm.call_void("init_defaults") {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    }
    if vm.has_func("rk4_step") {
        for _ in 0..steps {
            if let Err(e) = vm.call_f64_void("rk4_step", dt) {
                eprintln!("error: {e}");
                return ExitCode::from(1);
            }
        }
    }
    let mut attrs = BTreeMap::new();
    for (k, &off) in &compiled.layout.attrs {
        if let Ok(v) = vm.read_f64(off) {
            attrs.insert(k.clone(), v);
        }
    }
    let mut reqs = BTreeMap::new();
    for exp in &compiled.layout.exports {
        if let Some(id) = exp.strip_prefix("req_") {
            if let Ok(ok) = vm.call_i32(exp) {
                reqs.insert(id.to_string(), ok == 1);
            }
        }
    }
    let all_ok = if vm.has_func("check_all_reqs") {
        vm.call_i32("check_all_reqs").unwrap_or(0) == 1
    } else {
        reqs.values().all(|&v| v)
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": all_ok,
            "runtime": "wasmi",
            "wasm_bytes": compiled.bytes.len(),
            "steps": steps,
            "dt_s": dt,
            "fuel_consumed": vm.fuel_consumed(),
            "attrs": attrs,
            "requirements": reqs,
        }))
        .unwrap()
    );
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

pub fn cmd_net_run(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!("usage: asysdsl net-run <file.net|file.json> [--ticks <N>] [--burst <stream_idx>] [--fuel <F>]");
        return ExitCode::from(2);
    };
    let ticks: u32 = flag_val(args, "", "--ticks")
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);
    let burst: Option<i32> = flag_val(args, "", "--burst").and_then(|s| s.parse().ok());
    let fuel: u64 = flag_val(args, "", "--fuel")
        .and_then(|s| s.parse().ok())
        .unwrap_or(10_000_000);

    let text = match read_text(file) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let spec = match parse_network(&text) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let compiled = match compile_net_wasm(&spec) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let mut vm = match WasmRunner::new(&compiled.bytes, fuel) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = vm.call_void("init") {
        eprintln!("error: {e}");
        return ExitCode::from(1);
    }
    for _ in 0..ticks {
        if let Err(e) = vm.call_void("step_sync") {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    }
    if let Some(si) = burst {
        if let Err(e) = vm.call_i32_void("inject_burst", si) {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    }
    let verdict = vm.call_i32("run_verdict").unwrap_or(0) == 1;
    let mut clocks = BTreeMap::new();
    for n in &compiled.layout.nodes {
        clocks.insert(
            n.name.clone(),
            json!({
                "servo_state": vm.read_f64(n.servo_state_off).unwrap_or(0.0),
                "max_offset_s": vm.read_f64(n.max_offset_s_off).unwrap_or(0.0),
            }),
        );
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": verdict,
            "runtime": "wasmi",
            "wasm_bytes": compiled.bytes.len(),
            "ticks": ticks,
            "fuel_consumed": vm.fuel_consumed(),
            "clocks": clocks,
        }))
        .unwrap()
    );
    if verdict {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
