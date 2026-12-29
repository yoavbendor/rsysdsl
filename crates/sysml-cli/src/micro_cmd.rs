//! Unified `rsysdsl run` (local deterministic WebAssembly via `wasmi`) and `rsysdsl paint`
//! (self-painting CSS/DOM HTML bound to WebAssembly memory).

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use sysml_micro::{
    compile_ir_to_wasm, validate_wasm_bytes, CompiledWasm, MicroSession, WasmLayout, WasmRunner,
};

use crate::output::{exit, print_json, write_file, Outcome};
use crate::source::{format_micro_errors, is_msysml, load_msysml_session, Source};
use crate::tool::Tool;

#[derive(clap::Args)]
pub(crate) struct PaintArgs {
    #[command(flatten)]
    source: Source,

    /// Output `.html` path (defaults to `<stem>.paint.html` alongside the first file).
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Optional custom CSS graphical style sheet to append to the auto-generated rules.
    #[arg(long)]
    css: Option<PathBuf>,

    /// Custom HTML page title.
    #[arg(long)]
    title: Option<String>,

    /// Skip OMG stdlib audit when loading `.msysml` inputs.
    #[arg(long)]
    no_stdlib: bool,
}

#[derive(clap::Args)]
pub(crate) struct RunArgs {
    #[command(flatten)]
    source: Source,

    /// Number of RK4 integration steps to execute.
    #[arg(long, default_value_t = 100)]
    steps: u32,

    /// Integration step size in seconds.
    #[arg(long, default_value_t = 0.05)]
    dt: f64,

    /// Override an initial attribute value (`Part::attr=number`).
    #[arg(long = "set", value_name = "KEY=VAL")]
    set: Vec<String>,

    /// Inject a discrete event at a simulation timestamp (`seconds:Event`).
    #[arg(long = "event", value_name = "TIME:EVENT")]
    events: Vec<String>,

    /// The most instructions (`wasmi` fuel) that one step may take: a step that never ends is stopped.
    /// The length of the run has no limit.
    #[arg(long, default_value_t = 50_000_000)]
    fuel: u64,

    /// Write the validated WebAssembly module bytes to this path.
    #[arg(long)]
    emit_wasm: Option<PathBuf>,

    /// Skip OMG stdlib audit when loading `.msysml` inputs.
    #[arg(long)]
    no_stdlib: bool,
}

fn default_paint_path(files: &[PathBuf], label: &str) -> PathBuf {
    match files.first() {
        Some(f) if f.is_dir() => f.join(format!("{label}.paint.html")),
        Some(f) => f.with_extension("paint.html"),
        None => PathBuf::from(format!("{label}.paint.html")),
    }
}

fn default_title(files: &[PathBuf], label: &str) -> String {
    match files.first() {
        Some(f) if f.is_dir() => f
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| label.to_string()),
        Some(f) => f
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| label.to_string()),
        None => label.to_string(),
    }
}

fn load_single_msysml(
    source: &Source,
    audit_stdlib: bool,
) -> Result<Option<(PathBuf, MicroSession)>, String> {
    let files = source.files();
    if files.len() == 1 && is_msysml(&files[0]) {
        let (session, _) =
            load_msysml_session(&files, audit_stdlib).map_err(|rep| format_micro_errors(&rep))?;
        return Ok(Some((files[0].clone(), session)));
    }
    Ok(None)
}

fn is_rust_crate(files: &[PathBuf]) -> bool {
    files.len() == 1 && files[0].is_dir() && files[0].join("Cargo.toml").is_file()
}

/// A network is drawn as the simulator of `net-sim` runs it.
#[cfg(feature = "net")]
fn paint_single_net(files: &[PathBuf], a: &PaintArgs) -> Result<Option<(String, String)>, String> {
    if files.len() != 1 || files[0].extension().is_none_or(|e| e != "net") {
        return Ok(None);
    }
    if a.css.is_some() {
        return Err("`--css` is for the parts of a model: a network has no such page".into());
    }
    let label = files[0].display().to_string();
    let title = a.title.clone();
    let title = title.unwrap_or_else(|| default_title(files, &label));
    let html = crate::net::page_of_run(&files[0], &title)?;
    Ok(Some((title, html)))
}

#[cfg(not(feature = "net"))]
fn paint_single_net(_: &[PathBuf], _: &PaintArgs) -> Result<Option<(String, String)>, String> {
    Ok(None)
}

pub(crate) fn cmd_paint(a: PaintArgs, tool: &Tool) -> Outcome {
    let css = match &a.css {
        Some(path) => Some(
            fs::read_to_string(path)
                .map_err(|e| format!("failed to read CSS '{}': {e}", path.display()))?,
        ),
        None => None,
    };
    let files = a.source.files();
    let (label, html) = if is_rust_crate(&files) {
        let sysml_path = crate::check::emit_crate_sysml(&files[0])?;
        let units = crate::source::read_units_with_std(&[sysml_path])?;
        let mut model = crate::source::lifted_model(&units)?;
        model.packages.retain(|p| !p.comes_with_the_tool());
        let label = files[0].display().to_string();
        let title = a.title.unwrap_or_else(|| default_title(&files, &label));
        let html = sysml_paint::paint_ir_html(&model, &title, css.as_deref())?;
        (title, html)
    } else if let Some(pair) = paint_single_net(&files, &a)? {
        pair
    } else if let Some((path, session)) = load_single_msysml(&a.source, !a.no_stdlib)? {
        let label = path.display().to_string();
        let title = a.title.unwrap_or_else(|| default_title(&files, &label));
        let html = sysml_paint::paint_model_html(&session, &title, css.as_deref())?;
        (title, html)
    } else {
        let mut loaded = a.source.load(tool)?;
        if loaded.units.is_some() {
            loaded.model.packages.retain(|p| !p.comes_with_the_tool());
        }
        let title = a
            .title
            .unwrap_or_else(|| default_title(&files, &loaded.label));
        let html = sysml_paint::paint_ir_html(&loaded.model, &title, css.as_deref())?;
        (title, html)
    };
    let out = a
        .output
        .unwrap_or_else(|| default_paint_path(&files, &label));
    write_file(&out, &html)?;
    print_json(
        &json!({
            "ok": true,
            "output": out.display().to_string(),
            "bytes": html.len(),
            "title": label,
        }),
        tool.pretty,
    );
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn cmd_run(a: RunArgs, tool: &Tool) -> Outcome {
    if !(a.dt.is_finite() && a.dt > 0.0) {
        return Err(format!(
            "`--dt {}` is no time step: give a number of seconds above 0",
            a.dt
        ));
    }
    let set = parse_sets(&a.set)?;
    let events = parse_events(&a.events)?;
    let compiled = compile_source_wasm(&a.source, !a.no_stdlib, tool)?;
    if let Some(out) = &a.emit_wasm {
        validate_wasm_bytes(&compiled.bytes)
            .map_err(|e| format!("generated wasm failed validation: {e}"))?;
        if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
        }
        fs::write(out, &compiled.bytes)
            .map_err(|e| format!("failed to write '{}': {e}", out.display()))?;
    }
    let sim = SimConfig {
        steps: a.steps,
        dt: a.dt,
        fuel: a.fuel,
        set,
        events,
    };
    let (is_ok, report) = simulate_wasm(&compiled, &sim)?;
    print_json(&report, tool.pretty);
    Ok(exit(is_ok))
}

fn compile_source_wasm(
    source: &Source,
    audit_stdlib: bool,
    tool: &Tool,
) -> Result<CompiledWasm, String> {
    let files = source.files();
    if files.len() == 1 && files[0].is_dir() && files[0].join("Cargo.toml").is_file() {
        let sysml_path = crate::check::emit_crate_sysml(&files[0])?;
        let units = crate::source::read_units_with_std(&[sysml_path])?;
        let model = crate::source::lifted_model(&units)?;
        return Ok(compile_ir_to_wasm(&model));
    }
    if let Some((_, session)) = load_single_msysml(source, audit_stdlib)? {
        return Ok(session.emit_wasm());
    }
    let loaded = source.load(tool)?;
    Ok(compile_ir_to_wasm(&loaded.model))
}

struct ScheduledEvent {
    time: f64,
    name: String,
    payload: Vec<(String, f64)>,
}

/// `inf` and `nan` can be read as numbers, but are no value of a model.
fn number(text: &str, of: &str) -> Result<f64, String> {
    let value = text.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    value.ok_or_else(|| format!("`{text}` in `{of}` is not a number"))
}

fn parse_sets(raw: &[String]) -> Result<Vec<(String, f64)>, String> {
    raw.iter()
        .map(|entry| {
            let (k, v) = entry.split_once('=').ok_or_else(|| {
                format!("`--set {entry}` has no `=`: usage `--set <Part::value>=<number>`")
            })?;
            let val = number(v, &format!("--set {entry}"))?;
            Ok((k.trim().to_string(), val))
        })
        .collect()
}

fn parse_event_spec(spec: &str) -> Result<(String, Vec<(String, f64)>), String> {
    let spec = spec.trim();
    let Some((name, rest)) = spec.split_once('(') else {
        return Ok((spec.to_string(), Vec::new()));
    };
    let inner = rest
        .strip_suffix(')')
        .ok_or_else(|| format!("`{spec}` is missing closing `)`"))?;
    let mut payload = Vec::new();
    for item in inner.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (k, v) = item
            .split_once('=')
            .ok_or_else(|| format!("payload `{item}` in `{spec}` has no `=`"))?;
        let val = number(v, spec)?;
        payload.push((k.trim().to_string(), val));
    }
    Ok((name.trim().to_string(), payload))
}

fn parse_events(raw: &[String]) -> Result<Vec<ScheduledEvent>, String> {
    let mut events = raw
        .iter()
        .map(|entry| {
            let (t, rest) = entry.split_once(':').ok_or_else(|| {
                format!("`--event {entry}` has no `:`: usage `--event <seconds>:<Item>`")
            })?;
            let time = number(t, &format!("--event {entry}"))?;
            if time < 0.0 {
                return Err(format!(
                    "`--event {entry}` is before the start: the run begins at 0 s"
                ));
            }
            let (name, payload) = parse_event_spec(rest)?;
            Ok(ScheduledEvent {
                time,
                name,
                payload,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    events.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(events)
}

struct SimConfig {
    steps: u32,
    dt: f64,
    fuel: u64,
    set: Vec<(String, f64)>,
    events: Vec<ScheduledEvent>,
}

fn simulate_wasm(compiled: &CompiledWasm, cfg: &SimConfig) -> Result<(bool, Value), String> {
    let layout = &compiled.layout;
    let mut vm = WasmRunner::new(&compiled.bytes, cfg.fuel)?;
    vm.call_void("init_defaults")?;
    let mut overridden = std::collections::BTreeSet::new();
    for (key, value) in &cfg.set {
        let (canonical, off) = attr_offset(layout, key)?;
        vm.write_f64(off, *value)?;
        overridden.insert(canonical);
    }
    let mut modes = read_modes(&vm, layout)?;
    let mut history: Vec<Value> = modes
        .iter()
        .map(|(m, mode)| json!({ "t": 0.0, "state": m, "mode": mode }))
        .collect();
    let mut limits = Limits::new(layout);
    limits.sample(&mut vm, 0.0)?;
    step_loop(&mut vm, layout, cfg, &mut modes, &mut history, &mut limits)?;
    build_run_report(compiled, &vm, cfg, modes, history, limits, &overridden)
}

fn step_loop(
    vm: &mut WasmRunner,
    layout: &WasmLayout,
    cfg: &SimConfig,
    modes: &mut BTreeMap<String, String>,
    history: &mut Vec<Value>,
    limits: &mut Limits,
) -> Result<(), String> {
    let mut events = cfg.events.iter().peekable();
    for step in 0..=cfg.steps {
        let now = f64::from(step) * cfg.dt;
        while let Some(ev) = events.next_if(|e| e.time <= now + 1e-9) {
            send_event(vm, layout, ev)?;
            record_mode_changes(vm, layout, now, modes, history)?;
            limits.sample(vm, now)?;
        }
        if step < cfg.steps {
            vm.refuel()?;
            vm.call_f64_void("rk4_step", cfg.dt)?;
            record_mode_changes(vm, layout, now + cfg.dt, modes, history)?;
            limits.sample(vm, now + cfg.dt)?;
        }
    }
    if let Some(ev) = events.next() {
        return Err(format!(
            "`{}` at {} s comes after the end of the run",
            ev.name, ev.time
        ));
    }
    Ok(())
}

fn missing_by_req(
    layout: &WasmLayout,
    overridden: &std::collections::BTreeSet<String>,
) -> BTreeMap<String, Vec<String>> {
    layout
        .req_missing
        .iter()
        .filter_map(|(req, keys)| {
            let left: Vec<String> = keys
                .iter()
                .filter(|k| !overridden.contains(*k))
                .cloned()
                .collect();
            (!left.is_empty()).then(|| (req.clone(), left))
        })
        .collect()
}

fn build_run_report(
    compiled: &CompiledWasm,
    vm: &WasmRunner,
    cfg: &SimConfig,
    modes: BTreeMap<String, String>,
    history: Vec<Value>,
    limits: Limits,
    overridden: &std::collections::BTreeSet<String>,
) -> Result<(bool, Value), String> {
    let layout = &compiled.layout;
    let tbd_required = missing_by_req(layout, overridden);
    let mut requirements: BTreeMap<String, bool> = limits
        .verdicts()
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    for req in tbd_required.keys() {
        requirements.insert(req.clone(), false);
    }
    requirements.retain(|req, _| !layout.checked_elsewhere.contains(req));
    let (mut attrs, mut not_a_number) = (BTreeMap::new(), Vec::new());
    for (key, off) in layout.attrs.iter().chain(&layout.instances) {
        if !layout.bound.contains(key) {
            let value = vm.read_f64(*off)?;
            if !value.is_finite() {
                not_a_number.push(key.clone());
            }
            attrs.insert(key.clone(), json!(value));
        }
    }
    let is_ok = requirements.values().all(|holds| *holds)
        && layout.problems.is_empty()
        && tbd_required.is_empty();
    let mut result = json!({
        "ok": is_ok,
        "runtime": "wasmi",
        "wasm_bytes": compiled.bytes.len(),
        "steps": cfg.steps,
        "dt_s": cfg.dt,
        "fuel_consumed": vm.fuel_consumed(),
        "attrs": attrs,
        "states": modes,
        "history": history,
        "requirements": requirements,
    });
    if !limits.missed_at.is_empty() {
        result["missed_first_at_s"] = json!(limits.missed_at);
    }
    add_what_is_open(&mut result, layout, &not_a_number, overridden);
    if !tbd_required.is_empty() {
        result["tbd_required"] = json!(tbd_required);
        result["tbd_fix"] = json!(
            "pass --set <Attr>=<value> to test a candidate value, or replace TBD(...) in the model"
        );
    }
    Ok((is_ok, result))
}

/// What the run could not simulate, check or compute.
fn add_what_is_open(
    result: &mut Value,
    layout: &WasmLayout,
    not_a_number: &[String],
    overridden: &std::collections::BTreeSet<String>,
) {
    if !layout.problems.is_empty() {
        result["not_simulated"] = json!(layout.problems);
    }
    let no_value = layout
        .no_value
        .iter()
        .filter(|key| !overridden.contains(*key));
    let lists = [
        ("not_linked", layout.not_linked.clone()),
        ("checked_elsewhere", layout.checked_elsewhere.clone()),
        ("not_a_number", not_a_number.to_vec()),
        (
            "began_with_0_as_the_model_gives_no_value",
            no_value.cloned().collect(),
        ),
    ];
    for (name, list) in lists.into_iter().filter(|(_, list)| !list.is_empty()) {
        result[name] = json!(list);
    }
    if !layout.not_linked.is_empty() {
        result["not_linked_fix"] = json!(
            "nothing of the design reaches these requirements: `bind` an attribute of each to a value of the part that satisfies it"
        );
    }
}

struct Limits {
    now: BTreeMap<String, bool>,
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

    fn sample(&mut self, vm: &mut WasmRunner, time: f64) -> Result<(), String> {
        for (name, held) in &mut self.now {
            let holds = vm.call_i32(&format!("req_{name}"))? == 1;
            if *held && !holds {
                self.missed_at
                    .entry(name.clone())
                    .or_insert((time * 1e9).round() / 1e9);
            }
            *held = holds;
        }
        Ok(())
    }

    fn verdicts(&self) -> BTreeMap<&str, bool> {
        self.now
            .iter()
            .map(|(name, holds)| (name.as_str(), *holds && !self.missed_at.contains_key(name)))
            .collect()
    }
}

fn norm_key(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn suggest_key<'a>(needle: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let n = norm_key(needle);
    let list: Vec<&'a str> = candidates.collect();
    list.iter().copied().find(|c| norm_key(c) == n).or_else(|| {
        let tail = sysml_ir::names::last(needle);
        let nt = norm_key(tail);
        list.iter().copied().find(|c| {
            let ct = sysml_ir::names::last(c);
            norm_key(ct) == nt || (!nt.is_empty() && norm_key(c).contains(&nt))
        })
    })
}

fn attr_offset(layout: &WasmLayout, key: &str) -> Result<(String, u32), String> {
    let lookup = |k: &str| {
        layout
            .attrs
            .get(k)
            .or_else(|| layout.instances.get(k))
            .copied()
    };
    let key = layout.by_place.get(key).map_or(key, String::as_str);
    if let Some(off) = lookup(key) {
        return Ok((key.to_string(), off));
    }
    let norm = norm_key(key);
    let mut norm_hits = layout
        .attrs
        .iter()
        .chain(layout.instances.iter())
        .filter(|(k, _)| norm_key(k) == norm);
    if let (Some((k, off)), None) = (norm_hits.next(), norm_hits.next()) {
        return Ok((k.clone(), *off));
    }
    let all: Vec<&str> = layout
        .attrs
        .keys()
        .chain(layout.instances.keys())
        .map(String::as_str)
        .collect();
    let hint = suggest_key(key, all.iter().copied())
        .map(|s| format!("; did you mean `{s}`?"))
        .unwrap_or_default();
    Err(format!(
        "the model has no value `{key}`{hint}; available: {all:?}"
    ))
}

fn read_modes(vm: &WasmRunner, layout: &WasmLayout) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (machine, off) in &layout.states {
        let now = vm.read_i32(*off)?;
        let mode = layout.state_modes[machine]
            .iter()
            .find(|(_, id)| **id == now);
        out.extend(mode.map(|(m, _)| (machine.clone(), m.clone())));
    }
    Ok(out)
}

fn record_mode_changes(
    vm: &WasmRunner,
    layout: &WasmLayout,
    time: f64,
    before: &mut BTreeMap<String, String>,
    history: &mut Vec<Value>,
) -> Result<(), String> {
    let now = read_modes(vm, layout)?;
    let time = (time * 1e9).round() / 1e9;
    for (machine, mode) in now.iter().filter(|(m, mode)| before.get(*m) != Some(*mode)) {
        history.push(json!({ "t": time, "state": machine, "mode": mode }));
    }
    *before = now;
    Ok(())
}

fn send_event(
    vm: &mut WasmRunner,
    layout: &WasmLayout,
    event: &ScheduledEvent,
) -> Result<(), String> {
    let resolved = layout
        .events
        .get_key_value(&event.name)
        .or_else(|| {
            let n = norm_key(&event.name);
            layout.events.iter().find(|(k, _)| norm_key(k) == n)
        })
        .ok_or_else(|| {
            let all: Vec<&str> = layout.events.keys().map(String::as_str).collect();
            let hint = suggest_key(&event.name, all.iter().copied())
                .map(|s| format!("; did you mean `{s}`?"))
                .unwrap_or_default();
            format!(
                "no state waits for `{}`{hint}; available: {all:?}",
                event.name
            )
        })?;
    let (ev_name, id) = resolved;
    let mut before = Vec::new();
    for (field, value) in &event.payload {
        let key = format!("{ev_name}::{field}");
        let (_, off) = attr_offset(layout, &key)?;
        before.push((off, vm.read_f64(off)?));
        vm.write_f64(off, *value)?;
    }
    for machine in layout.states.keys() {
        vm.call_i32_i32(&format!("step_state_{machine}"), *id)?;
    }
    // The values belong to this event only, not to the next of its kind.
    for (off, value) in before.into_iter().rev() {
        vm.write_f64(off, value)?;
    }
    Ok(())
}
