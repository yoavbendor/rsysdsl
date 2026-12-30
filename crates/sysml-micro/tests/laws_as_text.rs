//! A law computes the same in `.msysml`, where its parameters have units of their own, as in the SysML
//! text made of it, where it is on the part and takes the units of that.

use sysml_micro::{compile_ir_to_wasm, CompiledWasm, MicroSession, WasmRunner};

/// `x` of the part after 3 steps of 0.5 s.
fn after_three_steps(compiled: &CompiledWasm) -> f64 {
    let mut vm = WasmRunner::new(&compiled.bytes, 1_000_000).expect("starts");
    vm.call_void("init_defaults").unwrap();
    for _ in 0..3 {
        vm.call_f64_void("rk4_step", 0.5).unwrap();
    }
    vm.read_f64(compiled.layout.attrs["Tank::x"]).unwrap()
}

/// The SysML text of a law with `params` and `body`, which computes what the model does.
fn text_of(params: &str, body: &str) -> String {
    let src = format!(
        "pkg P {{
           part Tank {{ attr x = 1.0 [kg]; attr m = 2.0 [kg]; attr g = 500.0 [g]; attr rate = 3.0 [g/s];
             attr time = 2.0 [min]; attr angle = 30.0 [°]; attr count = 4.0 [1] }}
           calc more(a: g, b: g) -> kg {{ a + b }}
           pkg Inner {{ import P::*
             calc law({params}) -> kg/s (rate_of: Tank::x) {{ {body} }} }} }}"
    );
    let mut session = MicroSession::new();
    let report = session.apply_patch(&src, false);
    assert!(report.ok, "{body}: {:#?}", report.diagnostics);
    let (model, text) = (session.emit_wasm(), session.emit_sysml());
    let again = compile_ir_to_wasm(&session.sysml_model());
    let (expected, got) = (after_three_steps(&model), after_three_steps(&again));
    let is_same = (expected - got).abs() <= 1e-9 * expected.abs() && expected != 1.0;
    assert!(is_same, "{body}: {expected}, but {got} as\n{text}");
    let at = text.find("calc def law").expect("the law");
    let end = text[at..]
        .find("\n        }")
        .map_or(text.len(), |n| at + n);
    text[at..end].to_string()
}

#[test]
fn a_law_is_on_the_part() {
    let text = text_of("rate: kg/s", "rate * 2.0");
    assert!(text.contains("in tank : Tank"), "{text}");
    assert!(text.contains("tank.rate * 2.0"), "{text}");
}

#[test]
fn a_bare_number_is_in_the_unit_of_the_law() {
    for (params, body) in [
        ("m: g, time: s", "(m + 5.0) / time"),
        ("m: g, time: s", "(5.0 + m) / time"),
        ("m: g, time: s", "(m - -5.0) / time"),
        ("g: kg, time: s", "(g + 5.0) / time"),
        ("m: g, time: s", "(if m > 1900.0 then m else 7.0) / time"),
        ("m: g, time: s", "(if m < 1900.0 then m else 7.0) / time"),
        (
            "m: g, time: s",
            "(if not (m < 1900.0) and m > 3.0 then 3.0 else m) / time",
        ),
        ("m: g, time: s", "min(m, 5.0) / time"),
        ("m: g, time: s", "max(m, 5000.0) / time"),
        ("m: g, time: s", "clamp(m, 5.0, 1500.0) / time"),
        ("g: kg, time: s", "(-g + 5.0) / time"),
        ("m: g, g: kg, time: s", "(m + g + 5.0) / time"),
        ("m: g, time: s, count: 1", "(m * count + 5.0) / time"),
        ("m: g, time: s, count: 1", "(count * m + 5.0) / time"),
        ("m: g, time: s, count: 1", "(m / count + 5.0) / time"),
        ("m: g, time: s", "(m + 5.0) / (time + 1.0)"),
        ("m: g, time: s, count: 1", "(count + 5.0) * m / time"),
        ("m: g, time: s", "(m + 5.0 [g]) / time"),
    ] {
        text_of(params, body);
    }
}

#[test]
fn a_law_has_names_and_functions() {
    for (params, body) in [
        (
            "m: g, time: s",
            "let both = m + 5.0; let half = both / 2.0; (half + 1.0) / time",
        ),
        ("m: g, time: s", "let tank = m * 2.0; (tank + 1.0) / time"),
        ("m: g, g: g, time: s", "more(m, g) / time"),
        ("m: g, time: s, angle: °", "m * sin(angle) / time"),
        ("m: g, time: s, angle: rad", "m * sin(angle) / time"),
        ("m: g, time: s, count: 1", "abs(-m) * sqrt(count) / time"),
        ("m: g, time: s, count: 1", "m * pow(count, 2.0) / time"),
    ] {
        text_of(params, body);
    }
}

/// `out` of a part, in kg, that a `calc` with `params` and `body` in kg computes from `args`.
fn assert_same_value(params: &str, body: &str, args: &str) {
    let src = format!(
        "pkg P {{
           part Tank {{ attr m = 2.0 [kg]; attr g = 500.0 [g]; attr count = 4.0 [1]; attr angle = 30.0 [°]
             attr out = work({args}) [kg] }}
           calc more(a: g, b: g) -> kg {{ a + b }}
           calc work({params}) -> kg {{ {body} }} }}"
    );
    let mut session = MicroSession::new();
    let report = session.apply_patch(&src, false);
    assert!(report.ok, "{body}: {:#?}", report.diagnostics);
    let value = |compiled: CompiledWasm| {
        let mut vm = WasmRunner::new(&compiled.bytes, 1_000_000).expect("starts");
        vm.call_void("init_defaults").unwrap();
        vm.read_f64(compiled.layout.attrs["Tank::out"]).unwrap()
    };
    let expected = value(session.emit_wasm());
    let got = value(compile_ir_to_wasm(&session.sysml_model()));
    let text = session.emit_sysml();
    let is_same = (expected - got).abs() <= 1e-9 * expected.abs();
    assert!(is_same, "{body}: {expected}, but {got} as\n{text}");
}

/// A `calc` in SysML gets bare numbers, so every conversion is written.
#[test]
fn a_calc_has_its_conversions_written() {
    for (params, body, args) in [
        ("a: kg, b: g", "a + b", "m, g"),
        ("a: g, b: kg", "a + b", "m, g"),
        ("a: g, b: kg", "a - b * 0.5", "g, m"),
        ("a: g", "a", "m"),
        ("a: g", "-a", "m"),
        ("a: g", "a + 5.0 [kg]", "m"),
        ("a: g", "a * 2.0", "3.0"),
        ("a: g, b: kg", "if a > b then a else b", "m, g"),
        ("a: g, b: kg", "if a < b then a else b", "m, g"),
        (
            "a: g, b: kg",
            "if not (a < b) and a > 3.0 then b else 7.0",
            "m, g",
        ),
        ("a: g, b: kg", "min(a, b)", "m, g"),
        ("a: g, b: kg", "max(b, a)", "m, g"),
        ("a: kg, b: g", "clamp(a, b, 1.5)", "m, g"),
        ("a: kg, b: g", "let both = a + b; both + b", "m, g"),
        ("a: kg, b: g", "more(a, b) + b", "m, g"),
        ("a: kg, b: g", "a * (b / a)", "m, g"),
        ("a: kg, angle: °", "a * sin(angle)", "m, angle"),
        (
            "a: kg, count: 1",
            "a * pow(count, 2.0) * sqrt(count)",
            "m, count",
        ),
        ("a: kg, b: g", "sqrt(a * b)", "m, g"),
        ("a: kg, b: g", "sqrt(pow(b, 2.0))", "m, g"),
    ] {
        assert_same_value(params, body, args);
    }
}

#[test]
fn a_conversion_is_one_plain_factor() {
    let src = "pkg P { calc small(a: kg) -> g { a } calc big(a: g) -> kg { a } }";
    let mut session = MicroSession::new();
    assert!(session.apply_patch(src, true).ok);
    let text = session.emit_sysml();
    assert!(text.contains("Real = a * 1000.0;"), "{text}");
    assert!(text.contains("Real = a / 1000.0;"), "{text}");
}

/// What needs no conversion stays as it was written.
#[test]
fn a_calc_without_conversions_stays() {
    let src = "pkg P { calc sum(a: g, b: g) -> g { (a + b) * 1.0 }
        calc ratio(a: g, b: g) -> 1 { a / b }
        part A { attr x = 1.0 [g]; attr both = sum(x, 2.0) [g]; attr part_of = ratio(x, both) [1] }
        req R \"R-1\" { attr limit = 5.0 [kg]; attr got = 0.0 [g]; require sum(got, 1.0) <= limit }
        part B { attr x = 1.0 [g]; satisfy R id: \"R-1\" (bind got = x) } }";
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
    let text = session.emit_sysml();
    for line in [
        "= (a + b) * 1.0;",
        "= a / b;",
        "attribute both : Real default (sum(x, 2.0)) [g];",
        "attribute part_of : Real default ratio(x, both);",
        "require constraint { sum(got, 1.0) [g] <= limit }",
    ] {
        assert!(text.contains(line), "{line} in\n{text}");
    }
}

/// Every model of this repository does the same as the SysML text made of it.
#[test]
fn the_models_run_the_same_as_their_text() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut files = Vec::new();
    msysml_files(root.as_ref(), &mut files);
    assert!(files.len() > 9, "{files:?}");
    for file in files {
        let src = std::fs::read_to_string(&file).unwrap();
        let mut session = MicroSession::new();
        if !session.apply_patch(&src, false).ok {
            continue; // a patch of another file
        }
        let (model, text) = (session.emit_wasm(), session.emit_sysml());
        let lifted = sysml_lift::lift_sysml_source("m.sysml", &text).model;
        let (expected, got) = (
            after_a_run(&model),
            after_a_run(&compile_ir_to_wasm(&lifted)),
        );
        for (name, value) in &expected {
            let read = got.get(name).copied().unwrap_or(f64::NAN);
            let is_same = (value - read).abs() <= 1e-9 * value.abs() || value.is_nan();
            assert!(is_same, "{file:?}: {name} = {value}, but {read}");
        }
    }
}

fn msysml_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let is_built = ["target", "node_modules"].iter().any(|n| name == *n);
        if path.is_dir() && !is_built && !name.to_string_lossy().starts_with('.') {
            msysml_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "msysml") {
            out.push(path);
        }
    }
}

fn after_a_run(compiled: &CompiledWasm) -> std::collections::BTreeMap<String, f64> {
    let mut vm = WasmRunner::new(&compiled.bytes, 100_000_000).expect("starts");
    vm.call_void("init_defaults").unwrap();
    for _ in 0..20 {
        vm.call_f64_void("rk4_step", 0.1).unwrap();
    }
    let layout = &compiled.layout;
    for (machine, id) in layout
        .states
        .keys()
        .flat_map(|m| layout.events.values().map(move |id| (m, id)))
    {
        vm.call_i32_i32(&format!("step_state_{machine}"), *id)
            .unwrap();
        vm.call_f64_void("rk4_step", 0.1).unwrap();
    }
    let all = layout.attrs.iter().chain(&layout.instances);
    let mut out: std::collections::BTreeMap<_, _> = all
        .map(|(name, at)| (name.clone(), vm.read_f64(*at).unwrap()))
        .collect();
    for (machine, at) in &layout.states {
        let now = vm.read_i32(*at).unwrap();
        for (mode, id) in &layout.state_modes[machine] {
            out.insert(
                format!("{machine} is {mode}"),
                f64::from(u8::from(*id == now)),
            );
        }
    }
    out
}
