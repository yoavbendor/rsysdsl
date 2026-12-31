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
             attr time = 2.0 [min]; attr angle = 30.0 [°]; attr count = 4.0 [1]; attr warm = 20.0 [°C] }}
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

/// A mass and a plain number cannot be added in SysML, so the unit that the law says is written.
#[test]
fn a_bare_number_is_written_with_its_unit() {
    let all = "m: g, g: g, time: s, count: 1, angle: rad";
    for (params, body, written) in [
        ("m: g, time: s", "(m + 5.0) / time", "tank.m + 5.0 [g]"),
        ("m: g, time: s", "(5.0 + m) / time", "5.0 [g] + tank.m"),
        ("g: kg, time: s", "(-g + 5.0) / time", "-tank.g + 5.0 [kg]"),
        (
            "m: g, time: s",
            "(m + 5.0 [kg] + 5.0) / time",
            "[kg] + 5.0 [g]",
        ),
        (
            "m: g, time: s",
            "min(5.0, m) / time",
            "min(5.0 [g], tank.m)",
        ),
        (
            "m: g, time: s",
            "(more(m, m) + 5.0) / time",
            ") [kg] + 5.0 [kg]",
        ),
        // The first value that is a mass says the unit of a product and of a quotient.
        (all, "(count * m + 5.0) / time", "tank.m + 5.0 [g]"),
        (all, "(m / count + 5.0) / time", "tank.count + 5.0 [g]"),
        (all, "(m * g / g + 5.0) / time", "tank.g + 5.0 [g]"),
        (all, "(abs(m) + 5.0) / time", ") + 5.0 [g]"),
        (
            all,
            "((if m > g then m else g) + 5.0) / time",
            ") + 5.0 [g]",
        ),
        (all, "(-(m * count) + 5.0) / time", ") + 5.0 [g]"),
        (all, "(abs(m * count) + 5.0) / time", ") + 5.0 [g]"),
        // A ratio has no unit: it is said where the values of the part give another multiple.
        (all, "(count + 5.0) * m / time", "(tank.count + 5.0) *"),
        (all, "(m / g + 5.0) * m / time", "tank.g + 5.0 [1])"),
        (all, "let r = m / g; (r + 5.0) * m / time", "(r + 5.0 [1])"),
        (all, "sin(angle + 5.0) * m / time", "tank.angle + 5.0 [1])"),
        (
            "m: g, time: s, warm: °C",
            "(if warm > 5.0 then m else 2.0 * m) / time",
            "tank.warm > 5.0 [°C]",
        ),
    ] {
        let text = text_of(params, body);
        assert!(text.contains(written), "{body}: no `{written}` in\n{text}");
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

/// Also in a requirement, and in a package of a package.
#[test]
fn a_call_has_its_conversions_written_everywhere() {
    let src = "pkg P { calc sum(a: g, b: g) -> g { a + b }
        pkg Inner { import P::*
          part A { attr x = 1.0 [kg]; attr both = sum(x, 2.0) [g] }
          req R \"R-1\" { attr limit = 5.0 [kg]; attr got = 0.0 [kg]; require sum(got, 1.0) <= limit }
          part B { attr x = 1.0 [kg]; satisfy R id: \"R-1\" (bind got = x) } } }";
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
    let text = session.emit_sysml();
    for line in [
        "(sum(x * 1000.0, 2.0)) [g];",
        "{ sum(got * 1000.0, 1.0) [g] <= limit }",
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

/// Writes formulas at random: the same ones in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }

    fn mass(&mut self, depth: u32) -> String {
        if depth == 0 {
            return ["m", "g", "0.5 [kg]", "300.0 [g]", "m", "g"][self.roll(6) as usize].into();
        }
        let one = self.mass(depth - 1);
        // A plain number has the unit of what it meets.
        let other = match self.roll(3) {
            0 => format!("{}.5", self.roll(9)),
            _ => self.mass(depth - 1),
        };
        let (l, r) = match self.roll(2) {
            0 => (one, other),
            _ => (other, one),
        };
        match self.roll(10) {
            0 | 1 => format!("({l} + {r})"),
            2 => format!("({l} - {r})"),
            3 => format!("({} * {})", self.ratio(depth - 1), self.mass(depth - 1)),
            4 => format!("({} / {})", self.mass(depth - 1), self.ratio(depth - 1)),
            5 => format!("(if {} then {l} else {r})", self.truth(depth - 1)),
            6 => format!("min({l}, {r})"),
            7 => format!("more({l}, {r})"),
            8 => format!("(-{})", self.mass(depth - 1)),
            _ => {
                let all = self.mass(depth - 1);
                format!("sqrt({all} * {all})")
            }
        }
    }

    fn ratio(&mut self, depth: u32) -> String {
        match self.roll(4) {
            0 => format!("({} / 700.0 [g])", self.mass(depth.saturating_sub(1))),
            1 => "sin(angle)".into(),
            2 => "2.0".into(),
            _ => "count".into(),
        }
    }

    fn truth(&mut self, depth: u32) -> String {
        let depth = depth.saturating_sub(1);
        let (l, r) = (self.mass(depth), self.mass(depth));
        match self.roll(4) {
            0 => format!("{l} < {r}"),
            1 => format!("{l} >= 1.5"),
            2 => format!("not ({l} < {r})"),
            _ => format!("({l} > {r} or {r} > 0.4)"),
        }
    }
}

#[test]
fn formulas_at_random_are_the_same_as_text() {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let units = ["g", "kg"];
    for round in 0..12 {
        let mut calcs = String::from("calc more(a: g, b: kg) -> g { a + b }\n");
        let mut values = String::new();
        for i in 0..25 {
            let mut unit = || units[dice.roll(2) as usize];
            let (m, g, out, kept) = (unit(), unit(), unit(), unit());
            let (angle, body) = (["°", "rad"][dice.roll(2) as usize], dice.mass(3));
            let params = format!("m: {m}, g: {g}, count: 1, angle: {angle}");
            calcs += &format!(
                "calc f{i}({params}) -> {out} {{ let x = {body}; x + {} }}\n",
                dice.mass(1)
            );
            calcs += &format!("calc law{i}({params}) -> {out}/s (rate_of: Tank::x{i}) {{ ({body}) / 1.0 [min] }}\n");
            values += &format!(
                "attr x{i} = 1.0 [{kept}]; attr v{i} = f{i}(m, g, count, angle) [{kept}]\n"
            );
        }
        let src = format!(
            "pkg P {{ part Tank {{ attr m = 2.0 [kg]; attr g = 500.0 [g]; attr count = 4.0 [1]
               attr angle = 30.0 [°]\n{values} }}\n{calcs} }}"
        );
        let mut session = MicroSession::new();
        let report = session.apply_patch(&src, false);
        assert!(
            report.ok,
            "{:#?}",
            report.diagnostics.iter().find(|d| d.code != "never_used")
        );
        let (expected, got) = (
            after_a_run(&session.emit_wasm()),
            after_a_run(&compile_ir_to_wasm(&session.sysml_model())),
        );
        for (name, value) in expected {
            let is_same = (value - got[&name]).abs() <= 1e-9 * value.abs().max(1.0);
            let number = name.trim_start_matches(|c: char| !c.is_ascii_digit());
            let is_its = |l: &&str| {
                l.contains(&format!("f{number}(")) || l.contains(&format!("law{number}("))
            };
            let lines: Vec<_> = src.lines().filter(is_its).collect();
            assert!(
                is_same,
                "round {round}: {name} = {value}, but {} \n{lines:#?}\n{}",
                got[&name],
                session.emit_sysml()
            );
        }
    }
}
