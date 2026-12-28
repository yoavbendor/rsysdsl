//! In-process deterministic WASM execution subcommands (`asysdsl run` and `asysdsl net-run`)
//! powered by `wasmi` (`MIT OR Apache-2.0`) with fuel metering.

use std::collections::BTreeMap;
use std::process::ExitCode;

use asysdsl_net::{compile_net_wasm, parse_network};
use serde_json::json;
use sysml_micro::{CompiledWasm, WasmLayout, WasmRunner};

use crate::{flag_val, flag_vals, load_session, read_text};

const RUN_USAGE: &str = "usage: asysdsl run <file.msysml> [--steps <N>] [--dt <S>] \
[--set <Part::attr>=<number>]... [--event <seconds>:<Event>]... [--fuel <F>] [--no-stdlib]";

pub fn cmd_run(args: &[String]) -> ExitCode {
    let Some(file) = args.first() else {
        eprintln!("{RUN_USAGE}");
        return ExitCode::from(2);
    };
    let run = match Run::from_args(args) {
        Ok(run) => run,
        Err(e) => {
            eprintln!("error: {e}\n{RUN_USAGE}");
            return ExitCode::from(2);
        }
    };
    let (session, _report) = match load_session(file, !args.iter().any(|a| a == "--no-stdlib")) {
        Ok(r) => r,
        Err(rep) => {
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&rep.diagnostics).unwrap()
            );
            return ExitCode::from(1);
        }
    };
    match run.simulate(&session.emit_wasm()) {
        Ok((is_ok, result)) => {
            println!("{}", serde_json::to_string_pretty(&result).unwrap());
            ExitCode::from(u8::from(!is_ok))
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

/// What `asysdsl run` is asked to do.
struct Run {
    steps: u32,
    dt: f64,
    fuel: u64,
    /// Values that begin differently from the model.
    set: Vec<(String, f64)>,
    /// Events and the times at which they come, in order.
    events: Vec<(f64, String)>,
}

impl Run {
    fn from_args(args: &[String]) -> Result<Self, String> {
        fn number<T: std::str::FromStr>(args: &[String], flag: &str, or: T) -> Result<T, String> {
            let Some(text) = flag_val(args, "", flag) else {
                return Ok(or);
            };
            text.parse()
                .map_err(|_| format!("`{flag} {text}` is no number"))
        }
        let pairs = |flag: &str, sign: char| -> Result<Vec<(String, String)>, String> {
            let split = |v: String| {
                let (a, b) = v
                    .split_once(sign)
                    .ok_or(format!("`{flag} {v}` has no `{sign}`"))?;
                Ok((a.trim().to_string(), b.trim().to_string()))
            };
            flag_vals(args, flag).into_iter().map(split).collect()
        };
        let parse = |s: &str| s.parse::<f64>().map_err(|_| format!("`{s}` is no number"));
        let set = pairs("--set", '=')?.into_iter();
        let events = pairs("--event", ':')?.into_iter();
        let mut events = events
            .map(|(time, name)| Ok((parse(&time)?, name)))
            .collect::<Result<Vec<_>, String>>()?;
        events.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(Self {
            steps: number(args, "--steps", 100)?,
            dt: number(args, "--dt", 0.05)?,
            fuel: number(args, "--fuel", 50_000_000)?,
            set: set
                .map(|(key, value)| Ok((key, parse(&value)?)))
                .collect::<Result<_, String>>()?,
            events,
        })
    }

    /// The result, and whether all requirements hold and everything could be computed.
    fn simulate(&self, compiled: &CompiledWasm) -> Result<(bool, serde_json::Value), String> {
        let layout = &compiled.layout;
        let mut vm = WasmRunner::new(&compiled.bytes, self.fuel)?;
        vm.call_void("init_defaults")?;
        for (key, value) in &self.set {
            vm.write_f64(offset(layout, key)?, *value)?;
        }
        let mut history = Vec::new();
        let mut modes = modes(&vm, layout)?;
        let first = modes
            .iter()
            .map(|(m, mode)| json!({"t": 0.0, "state": m, "mode": mode}));
        history.extend(first);
        let mut limits = Limits::new(layout);
        limits.look(&mut vm, 0.0)?;
        let mut events = self.events.iter().peekable();
        for step in 0..=self.steps {
            let now = f64::from(step) * self.dt;
            while let Some((_, event)) = events.next_if(|(t, _)| *t <= now + 1e-9) {
                send(&mut vm, layout, event)?;
                note_changes(&vm, layout, now, &mut modes, &mut history)?;
                limits.look(&mut vm, now)?;
            }
            if step < self.steps {
                vm.call_f64_void("rk4_step", self.dt)?;
                note_changes(&vm, layout, now + self.dt, &mut modes, &mut history)?;
                limits.look(&mut vm, now + self.dt)?;
            }
        }
        if let Some((time, event)) = events.next() {
            return Err(format!(
                "`{event}` at {time} s comes after the end of the run"
            ));
        }
        let requirements = limits.verdicts();
        let mut attrs = BTreeMap::new();
        for (key, offset) in layout.attrs.iter().chain(&layout.instances) {
            // What a requirement takes from the design stands there.
            if !layout.bound.contains(key) {
                attrs.insert(key.clone(), json!(vm.read_f64(*offset)?));
            }
        }
        let is_ok = requirements.values().all(|holds| *holds) && layout.problems.is_empty();
        let mut result = json!({
            "ok": is_ok,
            "runtime": "wasmi",
            "wasm_bytes": compiled.bytes.len(),
            "steps": self.steps,
            "dt_s": self.dt,
            "fuel_consumed": vm.fuel_consumed(),
            "attrs": attrs,
            "states": modes,
            "history": history,
            "requirements": requirements,
        });
        if !limits.missed_at.is_empty() {
            result["missed_first_at_s"] = json!(limits.missed_at);
        }
        if !layout.problems.is_empty() {
            result["not_simulated"] = json!(layout.problems);
        }
        if !layout.no_value.is_empty() {
            result["began_with_0_as_the_model_gives_no_value"] = json!(layout.no_value);
        }
        Ok((is_ok, result))
    }
}

/// The requirements over the whole run.
struct Limits {
    /// Name, and whether it holds now.
    now: BTreeMap<String, bool>,
    /// When one that held was first missed. What has yet to be reached is not missed.
    missed_at: BTreeMap<String, f64>,
}

impl Limits {
    fn new(layout: &WasmLayout) -> Self {
        let names = layout.exports.iter().filter_map(|e| e.strip_prefix("req_"));
        Self {
            now: names.map(|name| (name.to_string(), false)).collect(),
            missed_at: BTreeMap::new(),
        }
    }

    fn look(&mut self, vm: &mut WasmRunner, time: f64) -> Result<(), String> {
        for (name, held) in &mut self.now {
            let holds = vm.call_i32(&format!("req_{name}"))? == 1;
            if *held && !holds {
                let first = self.missed_at.entry(name.clone());
                first.or_insert((time * 1e9).round() / 1e9);
            }
            *held = holds;
        }
        Ok(())
    }

    /// Whether each holds at the end and was never missed after it held.
    fn verdicts(&self) -> BTreeMap<&str, bool> {
        let verdict =
            |(name, holds): (&'_ String, &bool)| *holds && !self.missed_at.contains_key(name);
        self.now
            .iter()
            .map(|r| (r.0.as_str(), verdict(r)))
            .collect()
    }
}

fn offset(layout: &WasmLayout, key: &str) -> Result<u32, String> {
    let found = layout.attrs.get(key).or(layout.instances.get(key));
    found.copied().ok_or_else(|| {
        let all: Vec<_> = layout.attrs.keys().chain(layout.instances.keys()).collect();
        format!("the model has no value `{key}`, only {all:?}")
    })
}

/// The current mode of each state machine.
fn modes(vm: &WasmRunner, layout: &WasmLayout) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (machine, offset) in &layout.states {
        let now = vm.read_i32(*offset)?;
        let mode = layout.state_modes[machine]
            .iter()
            .find(|(_, id)| **id == now);
        out.extend(mode.map(|(mode, _)| (machine.clone(), mode.clone())));
    }
    Ok(out)
}

fn note_changes(
    vm: &WasmRunner,
    layout: &WasmLayout,
    time: f64,
    before: &mut BTreeMap<String, String>,
    history: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    let now = modes(vm, layout)?;
    let time = (time * 1e9).round() / 1e9;
    for (machine, mode) in now.iter().filter(|(m, mode)| before.get(*m) != Some(*mode)) {
        history.push(json!({"t": time, "state": machine, "mode": mode}));
    }
    *before = now;
    Ok(())
}

/// Sends `event` to every state machine.
fn send(vm: &mut WasmRunner, layout: &WasmLayout, event: &str) -> Result<(), String> {
    let id = layout.events.get(event).ok_or_else(|| {
        let all: Vec<_> = layout.events.keys().collect();
        format!("no state waits for `{event}`, only for {all:?}")
    })?;
    for machine in layout.states.keys() {
        vm.call_i32_i32(&format!("step_state_{machine}"), *id)?;
    }
    Ok(())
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
