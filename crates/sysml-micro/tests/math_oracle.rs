//! Differential math oracle: proves `asysdsl` pure-WASM math (native MVP opcodes +
//! zero-import deterministic transcendentals) matches Rust `f64` libm across 500+ test points
//! in `wasmi 2.0.6`, and passes `validate_wasm_bytes` + deterministic compilation.
// The expected numbers come from other functions than the ones under test.
#![allow(clippy::disallowed_methods)]

use sysml_micro::{validate_wasm_bytes, MicroSession, WasmRunner};

const MATH_MODEL: &str = r#"
pkg MathOracle {
    calc c_abs(x: 1) -> 1 { abs(x) }
    calc c_floor(x: 1) -> 1 { floor(x) }
    calc c_ceil(x: 1) -> 1 { ceil(x) }
    calc c_trunc(x: 1) -> 1 { trunc(x) }
    calc c_round(x: 1) -> 1 { round(x) }
    calc c_sqrt(x: 1) -> 1 { sqrt(x) }
    calc c_min(a: 1, b: 1) -> 1 { min(a, b) }
    calc c_max(a: 1, b: 1) -> 1 { max(a, b) }
    calc c_clamp(x: 1, lo: 1, hi: 1) -> 1 { clamp(x, lo, hi) }
    calc c_copysign(a: 1, b: 1) -> 1 { copysign(a, b) }
    calc c_exp(x: 1) -> 1 { exp(x) }
    calc c_ln(x: 1) -> 1 { ln(x) }
    calc c_log10(x: 1) -> 1 { log10(x) }
    calc c_pow(a: 1, b: 1) -> 1 { pow(a, b) }
    calc c_sin(x: 1) -> 1 { sin(x) }
    calc c_cos(x: 1) -> 1 { cos(x) }
    calc c_tan(x: 1) -> 1 { tan(x) }
    calc c_atan(x: 1) -> 1 { atan(x) }
    calc c_atan2(y: 1, x: 1) -> 1 { atan2(y, x) }
    calc c_qual_sqrt(x: 1) -> 1 { RealFunctions::sqrt(x) }
    calc c_qual_pow(a: 1, b: 1) -> 1 { NumericalFunctions::pow(a, b) }
    calc c_orbital_vis_viva(mu: 1, r: 1, a: 1) -> 1 { sqrt(mu * (2.0 / r - 1.0 / a)) }
}
"#;

fn assert_close(label: &str, got: f64, want: f64, tol: f64) {
    let scale = want.abs().max(1.0);
    let err = (got - want).abs();
    assert!(
        err <= tol * scale,
        "{label}: got={got:.15e}, want={want:.15e}, err={err:.3e} > {:.3e}",
        tol * scale
    );
}

#[test]
fn pure_wasm_math_matches_libm_over_500_points() {
    let mut sess = MicroSession::new();
    let rep = sess.apply_patch(MATH_MODEL, false);
    assert!(rep.ok, "parse/check failed: {:?}", rep.diagnostics);

    let c1 = sess.emit_wasm();
    let c2 = sess.emit_wasm();
    assert_eq!(c1.bytes, c2.bytes, "math WASM must be byte-deterministic");
    validate_wasm_bytes(&c1.bytes).expect("pure-WASM validator must accept math helpers");

    let mut vm = WasmRunner::new(&c1.bytes, 10_000_000).expect("wasmi must load math module");
    let mut points = 0usize;

    let unary_xs: [f64; 15] = [
        -100.25, -12.7, -3.5, -2.5, -1.5, -0.5, -0.1, 0.0, 0.1, 0.5, 1.5, 2.5, 3.5, 12.7, 100.25,
    ];
    for &x in &unary_xs {
        assert_close(
            "abs",
            vm.call_f64_n("calc_c_abs", &[x]).unwrap(),
            x.abs(),
            1e-15,
        );
        assert_close(
            "floor",
            vm.call_f64_n("calc_c_floor", &[x]).unwrap(),
            x.floor(),
            1e-15,
        );
        assert_close(
            "ceil",
            vm.call_f64_n("calc_c_ceil", &[x]).unwrap(),
            x.ceil(),
            1e-15,
        );
        assert_close(
            "trunc",
            vm.call_f64_n("calc_c_trunc", &[x]).unwrap(),
            x.trunc(),
            1e-15,
        );
        assert_close(
            "round",
            vm.call_f64_n("calc_c_round", &[x]).unwrap(),
            x.round(),
            1e-15,
        );
        points += 5;
    }

    // sqrt + qualified RealFunctions::sqrt
    for i in 0..40 {
        let x = (i as f64) * 0.73 * (i as f64);
        let want = x.sqrt();
        assert_close(
            "sqrt",
            vm.call_f64_n("calc_c_sqrt", &[x]).unwrap(),
            want,
            1e-14,
        );
        assert_close(
            "qual_sqrt",
            vm.call_f64_n("calc_c_qual_sqrt", &[x]).unwrap(),
            want,
            1e-14,
        );
        points += 2;
    }

    // min / max / clamp / copysign
    let a_vals: [f64; 5] = [-10.0, -0.5, 0.0, 2.25, 100.0];
    let b_vals: [f64; 4] = [-5.0, 0.0, 2.25, 50.0];
    for &a in &a_vals {
        for &b in &b_vals {
            assert_close(
                "min",
                vm.call_f64_n("calc_c_min", &[a, b]).unwrap(),
                a.min(b),
                1e-15,
            );
            assert_close(
                "max",
                vm.call_f64_n("calc_c_max", &[a, b]).unwrap(),
                a.max(b),
                1e-15,
            );
            assert_close(
                "clamp",
                vm.call_f64_n("calc_c_clamp", &[a, -1.0, 5.0]).unwrap(),
                a.clamp(-1.0, 5.0),
                1e-15,
            );
            assert_close(
                "copysign",
                vm.call_f64_n("calc_c_copysign", &[a, b]).unwrap(),
                a.copysign(b),
                1e-15,
            );
            points += 4;
        }
    }

    // exp across [-50, 50]
    for i in -50..=50 {
        let x = (i as f64) * 0.87;
        assert_close(
            &format!("exp({x})"),
            vm.call_f64_n("calc_c_exp", &[x]).unwrap(),
            x.exp(),
            1e-12,
        );
        points += 1;
    }

    // ln and log10 across 1e-100..1e100
    let exps: [f64; 11] = [
        -100.0, -30.0, -5.0, -1.0, -0.2, 0.0, 0.3, 1.0, 4.5, 25.0, 100.0,
    ];
    let mants: [f64; 4] = [1.0, 1.73, std::f64::consts::PI, 7.5];
    for &e in &exps {
        for &m in &mants {
            let x = m * 10.0_f64.powf(e);
            assert_close(
                &format!("ln({x:e})"),
                vm.call_f64_n("calc_c_ln", &[x]).unwrap(),
                x.ln(),
                1e-12,
            );
            assert_close(
                &format!("log10({x:e})"),
                vm.call_f64_n("calc_c_log10", &[x]).unwrap(),
                x.log10(),
                1e-12,
            );
            points += 2;
        }
    }

    // pow (integer positive, integer negative, zero, negative base, fractional)
    let pow_cases: [(f64, f64); 13] = [
        (2.0, 0.0),
        (2.0, 1.0),
        (2.0, 10.0),
        (2.0, -5.0),
        (-3.0, 2.0),
        (-3.0, 3.0),
        (-2.0, -3.0),
        (0.0, 3.0),
        (0.0, 0.5),
        (9.0, 0.5),
        (27.0, 1.0 / 3.0),
        (1.5, 2.75),
        (10.0, -2.5),
    ];
    for &(a, b) in &pow_cases {
        let want = a.powf(b);
        assert_close(
            &format!("pow({a},{b})"),
            vm.call_f64_n("calc_c_pow", &[a, b]).unwrap(),
            want,
            1e-11,
        );
        assert_close(
            &format!("qual_pow({a},{b})"),
            vm.call_f64_n("calc_c_qual_pow", &[a, b]).unwrap(),
            want,
            1e-11,
        );
        points += 2;
    }

    // sin / cos / tan across [-100, 100]
    for i in -60..=60 {
        let x = (i as f64) * 0.43;
        assert_close(
            &format!("sin({x})"),
            vm.call_f64_n("calc_c_sin", &[x]).unwrap(),
            x.sin(),
            1e-11,
        );
        assert_close(
            &format!("cos({x})"),
            vm.call_f64_n("calc_c_cos", &[x]).unwrap(),
            x.cos(),
            1e-11,
        );
        if x.cos().abs() > 0.1 {
            assert_close(
                &format!("tan({x})"),
                vm.call_f64_n("calc_c_tan", &[x]).unwrap(),
                x.tan(),
                1e-11,
            );
        }
        points += 3;
    }

    // atan / atan2 across all 4 quadrants + axes
    let atan_xs: [f64; 11] = [
        -100.0, -2.5, -1.0, -0.5, -0.1, 0.0, 0.1, 0.5, 1.0, 2.5, 100.0,
    ];
    for &x in &atan_xs {
        assert_close(
            &format!("atan({x})"),
            vm.call_f64_n("calc_c_atan", &[x]).unwrap(),
            x.atan(),
            1e-11,
        );
        points += 1;
    }
    let y_vals: [f64; 5] = [-3.0, -0.5, 0.0, 0.5, 3.0];
    let x_vals: [f64; 5] = [-4.0, -0.5, 0.0, 0.5, 4.0];
    for &y in &y_vals {
        for &x in &x_vals {
            if x == 0.0 && y == 0.0 {
                continue;
            }
            assert_close(
                &format!("atan2({y},{x})"),
                vm.call_f64_n("calc_c_atan2", &[y, x]).unwrap(),
                y.atan2(x),
                1e-11,
            );
            points += 1;
        }
    }

    // Real engineering calc: orbital vis-viva equation
    let v = vm
        .call_f64_n(
            "calc_c_orbital_vis_viva",
            &[3.986_004_418e14, 6.771e6, 6.771e6],
        )
        .unwrap();
    let want = (3.986_004_418e14_f64 / 6.771e6).sqrt();
    assert_close("vis_viva", v, want, 1e-12);
    points += 1;

    assert!(
        points >= 500,
        "expected >= 500 math oracle points, got {points}"
    );
    println!(
        "math_oracle PASSED: {points} differential points (wasmi vs libm), {} B wasm",
        c1.bytes.len()
    );
}

/// A power that the model writes as a whole number is done with multiplications alone. It has to give the
/// very number that `pow` gives for an exponent known only at the run, and to cost far less.
#[test]
fn a_written_whole_power_is_the_same_number_for_less_work() {
    let exponents = -20..=20;
    let calcs: String = exponents
        .clone()
        .map(|n: i32| {
            let name = format!("{}{}", if n < 0 { "m" } else { "p" }, n.abs());
            format!("calc {name}(x: 1) -> 1 {{ pow(x, {n}.0) }}\n")
        })
        .collect();
    let mut session = MicroSession::new();
    let report = session.apply_patch(
        &format!("pkg Powers {{ calc any(x: 1, n: 1) -> 1 {{ pow(x, n) }}\n{calcs} }}"),
        false,
    );
    assert!(report.ok, "{:?}", report.diagnostics);
    let compiled = session.emit_wasm();
    validate_wasm_bytes(&compiled.bytes).expect("a valid module");
    let mut vm = WasmRunner::new(&compiled.bytes, 100_000_000).expect("a module that loads");
    let bases = [
        -7.3,
        -1.0,
        -0.0,
        0.0,
        1e-9,
        0.977,
        1.0,
        1.31,
        300.0,
        1e40,
        f64::INFINITY,
        f64::NAN,
    ];
    for n in exponents {
        let name = format!("calc_{}{}", if n < 0 { "m" } else { "p" }, n.abs());
        for x in bases {
            let written = vm.call_f64_n(&name, &[x]).unwrap();
            let general = vm.call_f64_n("calc_any", &[x, f64::from(n)]).unwrap();
            let is_same =
                written.to_bits() == general.to_bits() || (written.is_nan() && general.is_nan());
            assert!(is_same, "pow({x}, {n}): {written} and {general}");
        }
    }
    let mut fuel = |name: &str, args: &[f64]| {
        let before = vm.fuel_consumed();
        vm.call_f64_n(name, args).unwrap();
        vm.fuel_consumed() - before
    };
    for (name, n) in [("calc_p4", 4.0), ("calc_m4", -4.0)] {
        let (written, general) = (fuel(name, &[1.1]), fuel("calc_any", &[1.1, n]));
        assert!(
            written * 3 < general,
            "{name}: {written} and {general} units of work"
        );
    }
}

/// `formula` of `x`, as the only calculation of a model.
fn alone(formula: &str) -> impl Fn(f64) -> f64 {
    let mut session = MicroSession::new();
    let report = session.apply_patch(
        &format!("pkg P {{ calc f(x: 1) -> 1 {{ {formula} }} }}"),
        false,
    );
    assert!(report.ok, "{formula}: {:?}", report.diagnostics);
    let bytes = session.emit_wasm().bytes;
    move |x| {
        let mut vm = WasmRunner::new(&bytes, 1_000_000).expect("loads");
        vm.call_f64_n("calc_f", &[x]).expect("runs")
    }
}

type Function = fn(f64) -> f64;

/// A function brings those that it is made of with it, also where nothing else uses them.
#[test]
fn a_function_works_alone() {
    let functions: [(&str, Function); 9] = [
        ("exp(x)", f64::exp),
        ("ln(x)", f64::ln),
        ("log10(x)", f64::log10),
        ("sin(x)", f64::sin),
        ("cos(x)", f64::cos),
        ("tan(x)", f64::tan),
        ("atan(x)", f64::atan),
        ("atan2(x, 2.0)", |x| x.atan2(2.0)),
        ("pow(2.0, x)", f64::exp2),
    ];
    for (formula, expected) in functions {
        assert_close(formula, alone(formula)(1.3), expected(1.3), 1e-9);
    }
}

/// To the last bits, where the last terms of the series count most.
#[test]
fn an_angle_has_an_exact_sine() {
    let (sin, cos) = (alone("sin(x)"), alone("cos(x)"));
    for x in [0.78_f64, -0.78, 0.7, 2.3, -2.3] {
        assert_close("sin", sin(x), x.sin(), 5e-15);
        assert_close("cos", cos(x), x.cos(), 5e-15);
    }
}

/// A whole exponent is multiplied out: exact, and also of a negative number.
#[test]
fn a_whole_power_is_exact() {
    for (formula, expected) in [
        ("pow(x, 2.0)", 9.0),
        ("pow(x, 3.0)", -27.0),
        ("pow(x, 16.0)", 43_046_721.0),
        ("pow(x, -1.0)", 1.0 / -3.0),
        ("pow(x, -2.0)", 1.0 / 9.0),
    ] {
        assert_eq!(alone(formula)(-3.0), expected, "{formula}");
    }
}

#[test]
fn very_large_and_very_small_numbers_are_right_too() {
    let (exp, ln) = (alone("exp(x)"), alone("ln(x)"));
    assert_eq!(exp(1e300), f64::INFINITY);
    assert_eq!(exp(710.0), f64::INFINITY);
    assert_eq!((exp(-1e300), exp(-746.0)), (0.0, 0.0));
    for x in [1e300, 1e10, 70_000.0, 60_000.0, 1e-4, 1e-10, 1e-300] {
        assert_close("ln", ln(x), x.ln(), 1e-9);
    }
    assert_close("exp", exp(700.0) / 700_f64.exp(), 1.0, 1e-9);
}

#[test]
fn a_calculation_is_not_called_like_a_function() {
    for (name, is_free) in [
        ("sqrt", false),
        ("clamp", false),
        ("max", false),
        ("root", true),
    ] {
        let src = format!("pkg P {{ calc {name}(x: 1) -> 1 {{ x * 2.0 }} }}");
        assert_eq!(
            MicroSession::new().apply_patch(&src, false).ok,
            is_free,
            "{name}"
        );
    }
}
