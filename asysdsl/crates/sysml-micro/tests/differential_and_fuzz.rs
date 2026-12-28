//! 3-way differential expression oracle, parser/rollback fuzzing, and determinism proofs.

use std::process::Command;

use sysml_analyze::expr_eval::Evaluator;
use sysml_micro::{validate_wasm_bytes, MicroSession};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn range(&mut self, n: usize) -> usize {
        (self.next() as usize) % n
    }
}

fn gen_expr(rng: &mut Rng, depth: usize) -> (String, f64) {
    // Evaluate at fixed inputs a=3.5, b=2.25, c=-1.5
    let (a, b, c) = (3.5_f64, 2.25_f64, -1.5_f64);
    if depth == 0 {
        return match rng.range(5) {
            0 => ("a".into(), a),
            1 => ("b".into(), b),
            2 => ("c".into(), c),
            3 => {
                let v = (rng.range(9) as f64) + 1.0;
                (format!("{v:.1}"), v)
            }
            _ => {
                let v = (rng.range(5) as f64) + 0.5;
                (format!("{v:.1}"), v)
            }
        };
    }
    let (ls, lv) = gen_expr(rng, depth - 1);
    let (rs, rv) = gen_expr(rng, depth - 1);
    match rng.range(6) {
        0 => (format!("({ls} + {rs})"), lv + rv),
        1 => (format!("({ls} - {rs})"), lv - rv),
        2 => (format!("({ls} * {rs})"), lv * rv),
        3 => {
            if rv.abs() < 0.25 {
                (format!("({ls} / ({rs} + 1.5))"), lv / (rv + 1.5))
            } else {
                (format!("({ls} / {rs})"), lv / rv)
            }
        }
        4 => (format!("(-({ls}))"), -lv),
        _ => {
            let cond = if lv > rv { 1.0 } else { 0.0 };
            let (ts, tv) = gen_expr(rng, 0);
            let (es, ev) = gen_expr(rng, 0);
            (
                format!("(if {ls} > {rs} then {ts} else {es})"),
                if cond > 0.5 { tv } else { ev },
            )
        }
    }
}

#[test]
fn three_way_differential_expr_oracle_60_trees() {
    let mut rng = Rng(0xDEAD_BEEF_CAFE_BABE);
    let mut src = String::from("pkg Diff {\n");
    let mut expected = Vec::new();
    for i in 0..60 {
        let (expr, val) = gen_expr(&mut rng, 2 + (i % 2));
        if !val.is_finite() {
            continue;
        }
        src.push_str(&format!(
            "  calc f{i}(a: 1, b: 1, c: 1) -> 1 {{ {expr} }}\n"
        ));
        expected.push((format!("f{i}"), val));
    }
    src.push_str("}\n");

    let mut session = MicroSession::new();
    let rep = session.apply_patch(&src, false);
    assert!(rep.ok, "diff expr model failed: {:#?}", rep.diagnostics);

    // 1. Validate with built-in pure-Rust WASM 1.0 validator
    let compiled = session.emit_wasm();
    validate_wasm_bytes(&compiled.bytes).expect("pure-Rust WASM validator");

    // 2. Compare against sysml-analyze::expr_eval
    let model = session.model();
    let ev = Evaluator::new(&model);
    for (name, ref_val) in &expected {
        let c = ev.calc(name).expect("calc present");
        let res = ev
            .call_calc(
                c,
                vec![
                    sysml_analyze::expr_eval::Value::number(3.5, None),
                    sysml_analyze::expr_eval::Value::number(2.25, None),
                    sysml_analyze::expr_eval::Value::number(-1.5, None),
                ],
            )
            .expect("eval calc");
        let got = match res {
            sysml_analyze::expr_eval::Value::Num(n) => n.value.expect("numeric value"),
            other => panic!("{name}: expected numeric result, got {other:?}"),
        };
        assert!(
            (got - ref_val).abs() < 1e-9,
            "{name}: expr_eval={got} != ref={ref_val}"
        );
    }

    // 3. Validate & execute in Node.js V8 WebAssembly
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("diff.wasm");
    let exp_path = dir.path().join("expected.json");
    std::fs::write(&wasm_path, &compiled.bytes).expect("write wasm");
    std::fs::write(&exp_path, serde_json::to_string(&expected).unwrap()).expect("write expected");

    let js = r#"
const fs = require('fs');
const assert = require('assert');
(async () => {
  const bytes = fs.readFileSync(process.argv[1]);
  assert.strictEqual(WebAssembly.validate(bytes), true, 'WebAssembly.validate failed');
  const expected = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
  const { instance } = await WebAssembly.instantiate(bytes);
  const ex = instance.exports;
  for (const [name, refVal] of expected) {
    const got = ex['calc_' + name](3.5, 2.25, -1.5);
    assert.ok(Math.abs(got - refVal) < 1e-9, `${name}: wasm=${got} ref=${refVal}`);
  }
  console.log('DIFF_ORACLE_OK count=' + expected.length);
})();
"#;
    let out = Command::new("/opt/nvm/current/bin/node")
        .arg("-e")
        .arg(js)
        .arg(&wasm_path)
        .arg(&exp_path)
        .output()
        .expect("run node");
    assert!(
        out.status.success(),
        "node failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn parser_fuzzer_500_hostile_inputs_never_panics() {
    let tokens = [
        "pkg",
        "in",
        "upsert",
        "library",
        "part",
        "port",
        "req",
        "calc",
        "state",
        "action",
        "flow",
        "enum",
        "bind",
        "set",
        "remove",
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        ":",
        ":>",
        ":>>",
        "~",
        "=",
        "->",
        ";",
        ",",
        "\"str\"",
        "\"unterminated",
        "123.45",
        "TBD",
        "&&",
        "||",
        "@role(mass)",
        "let",
        "when",
        "after",
        "/// doc",
        "/*",
        "*/",
        "foo",
        "bar.baz",
    ];
    let mut rng = Rng(0x1234_5678_9ABC_DEF0);
    for _ in 0..500 {
        let len = 1 + rng.range(24);
        let mut s = String::new();
        for _ in 0..len {
            s.push_str(tokens[rng.range(tokens.len())]);
            s.push(' ');
        }
        let mut session = MicroSession::new();
        let _ = session.apply_patch(&s, false);
    }
}

#[test]
fn transactional_rollback_fuzzer_100_interleaved_steps() {
    let mut rng = Rng(0xCAFE_0123_4567_89AB);
    let mut session = MicroSession::new();
    let base = r#"
pkg LockedReqs {
  req MaxPower "P-1" {
    attr limit = 100.0 [W]
    attr actual = 50.0 [W]
    require actual <= limit
  }
}
pkg Design {
  part Unit {
    attr power = 50.0 [W]
    attr mass = 2.0 [kg]
  }
}
"#;
    assert!(session.apply_patch(base, false).ok);
    session.freeze_package("LockedReqs");

    for step in 0..100 {
        let before_sysml = session.emit_sysml();
        let before_wasm = session.emit_wasm().bytes;
        let patch = match rng.range(4) {
            0 => format!(
                "in pkg Design {{ set Unit.power = {}.0 [W] }}",
                10 + (step % 80)
            ),
            1 => "in pkg Design { set Unit.power = 50.0 [kg] }".to_string(), // bad unit
            2 => "in pkg LockedReqs { set MaxPower.limit = 999.0 [W] }".to_string(), // frozen
            _ => "in pkg Design { set Unit.missing = 1.0 [W] }".to_string(), // bad attr
        };
        let rep = session.apply_patch(&patch, false);
        if !rep.ok {
            assert_eq!(
                session.emit_sysml(),
                before_sysml,
                "sysml drifted on rollback"
            );
            assert_eq!(
                session.emit_wasm().bytes,
                before_wasm,
                "wasm drifted on rollback"
            );
        }
    }
}

#[test]
fn deterministic_wasm_and_sysml_emission() {
    let src = r#"
pkg Det {
  part Osc {
    attr x = 1.0 [m]
    attr v = 0.0 [m/s]
  }
  calc dx(x: m, v: m/s) -> m/s (rate_of: Osc::x) { v }
  calc dv(v: m/s, x: m) -> m/s^2 (rate_of: Osc::v) { -x * 1.0 [1/s^2] }
}
"#;
    let mut s1 = MicroSession::new();
    let mut s2 = MicroSession::new();
    assert!(s1.apply_patch(src, false).ok);
    assert!(s2.apply_patch(src, false).ok);
    assert_eq!(s1.emit_wasm().bytes, s2.emit_wasm().bytes);
    assert_eq!(s1.emit_sysml(), s2.emit_sysml());
}
