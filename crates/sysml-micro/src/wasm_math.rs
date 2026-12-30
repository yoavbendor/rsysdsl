//! Pure WebAssembly 1.0 MVP deterministic math library (zero host imports).
//!
//! Emits compact internal helper functions on demand for `round`, `clamp`, `exp`, `ln`, `log10`,
//! `pow`, `sin`, `cos`, `tan`, `atan`, and `atan2` using only MVP `f64` + `i32` arithmetic.
//! Because there are no host imports or `i64` bit-casts, every function executes identically in
//! `wasmi`, native V8/WebAssembly, and `asysdsl-paint`'s zero-`eval` JS WASM VM.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::expr::Expr;
use sysml_ir::names::last;

use crate::wasm_encode::{Body, FuncType, ValType, WasmModule};

/// Math helper functions emitted on demand into a compiled WASM module.
#[derive(Debug, Default)]
pub struct MathLib {
    needed: BTreeSet<MathFn>,
    indices: BTreeMap<MathFn, u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MathFn {
    Round,
    Clamp,
    Exp,
    Ln,
    Log10,
    Pow,
    /// `pow` with an exponent that the model writes as a whole number.
    WholePower(i32),
    SinCosCore,
    Sin,
    Cos,
    Tan,
    Atan,
    Atan2,
    /// The number itself, or not a number if it is infinite: no limit holds for that.
    Finite,
}

impl MathFn {
    /// Map a SysML/engineering function name (unqualified or `RealFunctions::*`) to a helper.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "round" => Some(Self::Round),
            "clamp" => Some(Self::Clamp),
            "exp" => Some(Self::Exp),
            "ln" | "log" => Some(Self::Ln),
            "log10" => Some(Self::Log10),
            "pow" => Some(Self::Pow),
            "sin" => Some(Self::Sin),
            "cos" => Some(Self::Cos),
            "tan" => Some(Self::Tan),
            "atan" => Some(Self::Atan),
            "atan2" => Some(Self::Atan2),
            _ => None,
        }
    }

    /// The helper that a call takes, and how many of its arguments go to it.
    pub fn for_call(name: &str, args: &[Expr]) -> Option<(Self, usize)> {
        let function = match args {
            [_, exponent] if name == "pow" => whole_power(exponent).unwrap_or(Self::Pow),
            _ => Self::from_name(name)?,
        };
        let fits = function.arity() == args.len() || matches!(function, Self::WholePower(_));
        fits.then(|| (function, function.arity()))
    }

    pub fn arity(self) -> usize {
        match self {
            Self::Round
            | Self::Exp
            | Self::Ln
            | Self::Log10
            | Self::WholePower(_)
            | Self::Sin
            | Self::Cos
            | Self::Tan
            | Self::Atan
            | Self::Finite => 1,
            Self::Pow | Self::SinCosCore | Self::Atan2 => 2,
            Self::Clamp => 3,
        }
    }
}

/// The largest exponent that is written out: more would make the module longer for nothing.
const LARGEST_POWER: f64 = 16.0;

fn whole_power(exponent: &Expr) -> Option<MathFn> {
    let value = match exponent {
        Expr::Num { value, .. } => *value,
        Expr::Neg(inner) => match &**inner {
            Expr::Num { value, .. } => -value,
            _ => return None,
        },
        _ => return None,
    };
    let is_written_out = value.fract() == 0.0 && value != 0.0 && value.abs() <= LARGEST_POWER;
    is_written_out.then_some(MathFn::WholePower(value as i32))
}

/// The function that `name` calls: `pow` for `RealFunctions::'^'`, as SysML writes it.
pub(crate) fn called_name(name: &str) -> &str {
    match last(name) {
        "^" | "'^'" => "pow",
        name => name,
    }
}

/// Whether a function of the language has this name.
pub fn is_function(name: &str) -> bool {
    (1..=3).any(|arity| is_builtin_math(name, arity))
}

/// True when `name` with `arity` arguments is a built-in pure-WASM math function
/// (either a native WebAssembly 1.0 MVP opcode or a `MathLib` helper).
pub fn is_builtin_math(name: &str, arity: usize) -> bool {
    let native = matches!(
        (name, arity),
        ("abs" | "floor" | "ceil" | "trunc" | "nearest" | "sqrt", 1)
            | ("min" | "max" | "copysign", 2)
    );
    native || MathFn::from_name(name).is_some_and(|mf| mf.arity() == arity)
}

impl MathLib {
    /// Mark `f` (and any transitive helper dependencies) as required.
    pub fn require(&mut self, f: MathFn) {
        if !self.needed.insert(f) {
            return;
        }
        match f {
            MathFn::Log10 => self.require(MathFn::Ln),
            MathFn::Pow => {
                self.require(MathFn::Exp);
                self.require(MathFn::Ln);
            }
            MathFn::Sin | MathFn::Cos | MathFn::Tan => self.require(MathFn::SinCosCore),
            MathFn::Atan2 => self.require(MathFn::Atan),
            _ => {}
        }
    }

    /// Look up the WASM function index of a previously required helper.
    pub fn index(&self, f: MathFn) -> Option<u32> {
        self.indices.get(&f).copied()
    }

    /// Reserve function indices and emit bodies for every required helper.
    pub fn emit(&mut self, module: &mut WasmModule) {
        let f1 = module.intern_type(FuncType {
            params: vec![ValType::F64],
            results: vec![ValType::F64],
        });
        let f2 = module.intern_type(FuncType {
            params: vec![ValType::F64, ValType::F64],
            results: vec![ValType::F64],
        });
        let f3 = module.intern_type(FuncType {
            params: vec![ValType::F64, ValType::F64, ValType::F64],
            results: vec![ValType::F64],
        });
        let fi = module.intern_type(FuncType {
            params: vec![ValType::F64, ValType::I32],
            results: vec![ValType::F64],
        });
        let list: Vec<MathFn> = self.needed.iter().copied().collect();
        for &f in &list {
            let ty = match f {
                MathFn::SinCosCore => fi,
                MathFn::Pow | MathFn::Atan2 => f2,
                MathFn::Clamp => f3,
                _ => f1,
            };
            let idx = module.reserve_func(ty, None);
            self.indices.insert(f, idx);
        }
        for &f in &list {
            let body = match f {
                MathFn::Round => body_round(),
                MathFn::Clamp => body_clamp(),
                MathFn::Exp => body_exp(),
                MathFn::Ln => body_ln(),
                MathFn::Log10 => body_log10(self.indices[&MathFn::Ln]),
                MathFn::Pow => body_pow(self.indices[&MathFn::Exp], self.indices[&MathFn::Ln]),
                MathFn::WholePower(n) => body_whole_power(n),
                MathFn::SinCosCore => body_sincos_core(),
                MathFn::Sin => body_trig_wrap(self.indices[&MathFn::SinCosCore], 0),
                MathFn::Cos => body_trig_wrap(self.indices[&MathFn::SinCosCore], 1),
                MathFn::Tan => body_tan(self.indices[&MathFn::SinCosCore]),
                MathFn::Atan => body_atan(),
                MathFn::Atan2 => body_atan2(self.indices[&MathFn::Atan]),
                MathFn::Finite => body_finite(),
            };
            module.set_func_body(self.indices[&f], body);
        }
    }
}

/// Emit Horner evaluation `c[0] + x*(c[1] + x*(... + x*c[n-1]))` where `x` is in local `x_loc`.
fn emit_horner(b: &mut Body, x_loc: u32, coeffs: &[f64]) {
    let mut it = coeffs.iter().rev();
    if let Some(&last) = it.next() {
        b.f64_const(last);
        for &c in it {
            b.local_get(x_loc);
            b.f64_mul();
            b.f64_const(c);
            b.f64_add();
        }
    }
}

fn body_round() -> Body {
    let mut b = Body::default();
    b.local_get(0);
    b.f64_const(0.0);
    b.f64_ge();
    b.if_f64();
    b.local_get(0);
    b.f64_const(0.5);
    b.f64_add();
    b.f64_floor();
    b.else_op();
    b.local_get(0);
    b.f64_const(0.5);
    b.f64_sub();
    b.f64_ceil();
    b.end();
    b
}

/// `x + (x - x)`
fn body_finite() -> Body {
    let mut b = Body::default();
    (0..3).for_each(|_| b.local_get(0));
    b.f64_sub();
    b.f64_add();
    b
}

fn body_clamp() -> Body {
    let mut b = Body::default();
    b.local_get(0);
    b.local_get(1);
    b.f64_max();
    b.local_get(2);
    b.f64_min();
    b
}

fn emit_exp_bounds(b: &mut Body) {
    b.local_get(0);
    b.f64_const(709.782_712_893_384);
    b.f64_gt();
    b.if_void();
    b.f64_const(f64::INFINITY);
    b.ret();
    b.end();
    b.local_get(0);
    b.f64_const(-745.133_219_101_941_2);
    b.f64_lt();
    b.if_void();
    b.f64_const(0.0);
    b.ret();
    b.end();
}

fn emit_exp_scale(b: &mut Body) {
    b.f64_const(1.0);
    b.local_set(5);
    b.local_get(1);
    b.i32_const(0);
    b.i32_lt_s();
    b.if_void();
    b.f64_const(0.5);
    b.local_set(4);
    b.i32_const(0);
    b.local_get(1);
    b.i32_sub();
    b.local_set(1);
    b.else_op();
    b.f64_const(2.0);
    b.local_set(4);
    b.end();
    emit_pow_loop(b, 1, 4, 5);
}

fn body_exp() -> Body {
    // param 0: x (f64)
    // locals: 1: k (i32), 2: r (f64), 3: p (f64), 4: base (f64), 5: scale (f64), 6: kf (f64)
    let mut b = Body::default();
    b.add_local(1, ValType::I32);
    b.add_local(5, ValType::F64);
    emit_exp_bounds(&mut b);
    b.local_get(0);
    b.f64_const(std::f64::consts::LOG2_E);
    b.f64_mul();
    b.f64_const(0.5);
    b.f64_add();
    b.f64_floor();
    b.local_tee(6);
    b.i32_trunc_f64_s();
    b.local_set(1);
    b.local_get(0);
    b.local_get(6);
    b.f64_const(0.693_147_180_369_123_8);
    b.f64_mul();
    b.f64_sub();
    b.local_get(6);
    b.f64_const(1.908_214_929_270_587_7e-10);
    b.f64_mul();
    b.f64_sub();
    b.local_set(2);
    const EXP_C: [f64; 12] = [
        1.0,
        1.0,
        1.0 / 2.0,
        1.0 / 6.0,
        1.0 / 24.0,
        1.0 / 120.0,
        1.0 / 720.0,
        1.0 / 5_040.0,
        1.0 / 40_320.0,
        1.0 / 362_880.0,
        1.0 / 3_628_800.0,
        1.0 / 39_916_800.0,
    ];
    emit_horner(&mut b, 2, &EXP_C);
    b.local_set(3);
    emit_exp_scale(&mut b);
    b.local_get(3);
    b.local_get(5);
    b.f64_mul();
    b
}

/// Emit binary exponentiation loop: `while n_loc > 0 { if n&1 { res *= base }; base *= base; n /= 2 }`.
fn emit_pow_loop(b: &mut Body, n_loc: u32, base_loc: u32, res_loc: u32) {
    b.block_void();
    b.loop_void();
    b.local_get(n_loc);
    b.i32_const(0);
    b.i32_le_s();
    b.br_if(1);
    b.local_get(n_loc);
    b.i32_const(1);
    b.i32_and();
    b.if_void();
    b.local_get(res_loc);
    b.local_get(base_loc);
    b.f64_mul();
    b.local_set(res_loc);
    b.end();
    b.local_get(base_loc);
    b.local_get(base_loc);
    b.f64_mul();
    b.local_set(base_loc);
    b.local_get(n_loc);
    b.i32_const(2);
    b.i32_div_s();
    b.local_set(n_loc);
    b.br(0);
    b.end();
    b.end();
}

fn emit_ln_bounds_and_scale(b: &mut Body) {
    b.local_get(0);
    b.f64_const(0.0);
    b.f64_lt();
    b.if_void();
    b.f64_const(f64::NAN);
    b.ret();
    b.end();
    b.local_get(0);
    b.f64_const(0.0);
    b.f64_eq();
    b.if_void();
    b.f64_const(f64::NEG_INFINITY);
    b.ret();
    b.end();
    b.i32_const(0);
    b.local_set(1);
    emit_scale_loop(b, 0, 1, 65_536.0, 1.0 / 65_536.0, 16, true);
    emit_scale_loop(b, 0, 1, 1.0 / 65_536.0, 65_536.0, -16, false);
    emit_scale_loop(b, 0, 1, std::f64::consts::SQRT_2, 0.5, 1, true);
    emit_scale_loop(b, 0, 1, std::f64::consts::FRAC_1_SQRT_2, 2.0, -1, false);
}

fn body_ln() -> Body {
    // param 0: x (f64)
    // locals: 1: k (i32), 2: t (f64), 3: t2 (f64)
    let mut b = Body::default();
    b.add_local(1, ValType::I32);
    b.add_local(2, ValType::F64);
    emit_ln_bounds_and_scale(&mut b);
    b.local_get(0);
    b.f64_const(1.0);
    b.f64_sub();
    b.local_get(0);
    b.f64_const(1.0);
    b.f64_add();
    b.f64_div();
    b.local_tee(2);
    b.local_get(2);
    b.f64_mul();
    b.local_set(3);
    const LN_C: [f64; 8] = [
        1.0,
        1.0 / 3.0,
        1.0 / 5.0,
        1.0 / 7.0,
        1.0 / 9.0,
        1.0 / 11.0,
        1.0 / 13.0,
        1.0 / 15.0,
    ];
    emit_horner(&mut b, 3, &LN_C);
    b.local_get(2);
    b.f64_mul();
    b.f64_const(2.0);
    b.f64_mul();
    b.local_get(1);
    b.f64_convert_i32_s();
    b.f64_const(std::f64::consts::LN_2);
    b.f64_mul();
    b.f64_add();
    b
}

fn emit_scale_loop(
    b: &mut Body,
    x_loc: u32,
    k_loc: u32,
    thresh: f64,
    mult: f64,
    k_delta: i32,
    ge: bool,
) {
    b.block_void();
    b.loop_void();
    b.local_get(x_loc);
    b.f64_const(thresh);
    if ge {
        b.f64_lt();
    } else {
        b.f64_ge();
    }
    b.br_if(1);
    b.local_get(x_loc);
    b.f64_const(mult);
    b.f64_mul();
    b.local_set(x_loc);
    b.local_get(k_loc);
    b.i32_const(k_delta);
    b.i32_add();
    b.local_set(k_loc);
    b.br(0);
    b.end();
    b.end();
}

fn body_log10(ln_idx: u32) -> Body {
    let mut b = Body::default();
    b.local_get(0);
    b.call(ln_idx);
    b.f64_const(std::f64::consts::LOG10_E);
    b.f64_mul();
    b
}

fn emit_pow_int(b: &mut Body) {
    b.local_get(1);
    b.local_get(1);
    b.f64_trunc();
    b.f64_eq();
    b.local_get(1);
    b.f64_abs();
    b.f64_const(1.0e9);
    b.f64_le();
    b.i32_and();
    b.if_void();
    b.local_get(1);
    b.i32_trunc_f64_s();
    b.local_set(2);
    b.local_get(0);
    b.local_set(4);
    b.local_get(2);
    b.i32_const(0);
    b.i32_lt_s();
    b.if_void();
    b.f64_const(1.0);
    b.local_get(4);
    b.f64_div();
    b.local_set(4);
    b.i32_const(0);
    b.local_get(2);
    b.i32_sub();
    b.local_set(2);
    b.end();
    b.f64_const(1.0);
    b.local_set(3);
    emit_pow_loop(b, 2, 4, 3);
    b.local_get(3);
    b.ret();
    b.end();
}

fn body_pow(exp_idx: u32, ln_idx: u32) -> Body {
    // param 0: base, param 1: exp
    // locals: 2: n (i32), 3: res (f64), 4: b (f64)
    let mut b = Body::default();
    b.add_local(1, ValType::I32);
    b.add_local(2, ValType::F64);
    b.local_get(1);
    b.f64_const(0.0);
    b.f64_eq();
    b.if_void();
    b.f64_const(1.0);
    b.ret();
    b.end();
    emit_pow_int(&mut b);
    b.local_get(0);
    b.f64_const(0.0);
    b.f64_eq();
    b.if_void();
    b.local_get(1);
    b.f64_const(0.0);
    b.f64_gt();
    b.if_f64();
    b.f64_const(0.0);
    b.else_op();
    b.f64_const(f64::INFINITY);
    b.end();
    b.ret();
    b.end();
    b.local_get(1);
    b.local_get(0);
    b.call(ln_idx);
    b.f64_mul();
    b.call(exp_idx);
    b
}

/// The multiplications of `emit_pow_loop` for a known exponent, in its order: the result is the same to the last bit.
fn body_whole_power(exponent: i32) -> Body {
    // param 0: the base, squared again and again; the result so far stays on the stack
    let mut b = Body::default();
    if exponent < 0 {
        b.f64_const(1.0);
        b.local_get(0);
        b.f64_div();
        b.local_set(0);
    }
    let (mut left, mut has_result) = (exponent.unsigned_abs(), false);
    while left > 0 {
        if left & 1 == 1 {
            b.local_get(0);
            if has_result {
                b.f64_mul();
            }
            has_result = true;
        }
        left >>= 1;
        if left > 0 {
            b.local_get(0);
            b.local_get(0);
            b.f64_mul();
            b.local_set(0);
        }
    }
    b
}

fn emit_sincos_reduce(b: &mut Body) {
    b.local_get(0);
    b.f64_const(std::f64::consts::FRAC_2_PI);
    b.f64_mul();
    b.f64_const(0.5);
    b.f64_add();
    b.f64_floor();
    b.local_set(3);
    b.local_get(3);
    b.f64_const(4.0);
    b.local_get(3);
    b.f64_const(0.25);
    b.f64_mul();
    b.f64_floor();
    b.f64_mul();
    b.f64_sub();
    b.i32_trunc_f64_s();
    b.local_get(1);
    b.i32_add();
    b.i32_const(3);
    b.i32_and();
    b.local_set(2);
    b.local_get(0);
    b.local_get(3);
    b.f64_const(1.570_796_326_734_125_6);
    b.f64_mul();
    b.f64_sub();
    b.local_get(3);
    b.f64_const(6.077_100_506_506_192e-11);
    b.f64_mul();
    b.f64_sub();
    b.local_tee(4);
    b.local_get(4);
    b.f64_mul();
    b.local_set(5);
}

fn body_sincos_core() -> Body {
    // param 0: x (f64), param 1: phase (i32; 0=sin, 1=cos)
    // locals: 2: q (i32), 3: n (f64), 4: r (f64), 5: r2 (f64), 6: val (f64)
    let mut b = Body::default();
    b.add_local(1, ValType::I32);
    b.add_local(4, ValType::F64);
    emit_sincos_reduce(&mut b);
    const SIN_C: [f64; 8] = [
        1.0,
        -1.0 / 6.0,
        1.0 / 120.0,
        -1.0 / 5_040.0,
        1.0 / 362_880.0,
        -1.0 / 39_916_800.0,
        1.0 / 6_227_020_800.0,
        -1.0 / 1_307_674_368_000.0,
    ];
    const COS_C: [f64; 8] = [
        1.0,
        -1.0 / 2.0,
        1.0 / 24.0,
        -1.0 / 720.0,
        1.0 / 40_320.0,
        -1.0 / 3_628_800.0,
        1.0 / 479_001_600.0,
        -1.0 / 87_178_291_200.0,
    ];
    b.local_get(2);
    b.i32_const(1);
    b.i32_and();
    b.i32_eqz();
    b.if_f64();
    emit_horner(&mut b, 5, &SIN_C);
    b.local_get(4);
    b.f64_mul();
    b.else_op();
    emit_horner(&mut b, 5, &COS_C);
    b.end();
    b.local_set(6);
    b.local_get(2);
    b.i32_const(2);
    b.i32_and();
    b.if_void();
    b.local_get(6);
    b.f64_neg();
    b.local_set(6);
    b.end();
    b.local_get(6);
    b
}

fn body_trig_wrap(core_idx: u32, phase: i32) -> Body {
    let mut b = Body::default();
    b.local_get(0);
    b.i32_const(phase);
    b.call(core_idx);
    b
}

fn body_tan(core_idx: u32) -> Body {
    let mut b = Body::default();
    b.local_get(0);
    b.i32_const(0);
    b.call(core_idx);
    b.local_get(0);
    b.i32_const(1);
    b.call(core_idx);
    b.f64_div();
    b
}

fn emit_atan_reduce(b: &mut Body) {
    b.i32_const(0);
    b.local_set(1);
    b.i32_const(0);
    b.local_set(2);
    b.i32_const(0);
    b.local_set(3);
    b.local_get(0);
    b.local_set(4);
    b.local_get(4);
    b.f64_const(0.0);
    b.f64_lt();
    b.if_void();
    b.local_get(4);
    b.f64_neg();
    b.local_set(4);
    b.i32_const(1);
    b.local_set(1);
    b.end();
    b.local_get(4);
    b.f64_const(1.0);
    b.f64_gt();
    b.if_void();
    b.f64_const(1.0);
    b.local_get(4);
    b.f64_div();
    b.local_set(4);
    b.i32_const(1);
    b.local_set(2);
    b.end();
    b.local_get(4);
    b.f64_const(0.267_949_192_431_122_7);
    b.f64_gt();
    b.if_void();
    b.local_get(4);
    b.f64_const(1.732_050_807_568_877_2);
    b.f64_mul();
    b.f64_const(1.0);
    b.f64_sub();
    b.local_get(4);
    b.f64_const(1.732_050_807_568_877_2);
    b.f64_add();
    b.f64_div();
    b.local_set(4);
    b.i32_const(1);
    b.local_set(3);
    b.end();
}

fn body_atan() -> Body {
    // param 0: x (f64)
    // locals: 1: neg (i32), 2: inv (i32), 3: hi (i32), 4: u (f64), 5: u2 (f64), 6: res (f64)
    let mut b = Body::default();
    b.add_local(3, ValType::I32);
    b.add_local(3, ValType::F64);
    emit_atan_reduce(&mut b);
    b.local_get(4);
    b.local_get(4);
    b.f64_mul();
    b.local_set(5);
    const ATAN_C: [f64; 9] = [
        1.0,
        -1.0 / 3.0,
        1.0 / 5.0,
        -1.0 / 7.0,
        1.0 / 9.0,
        -1.0 / 11.0,
        1.0 / 13.0,
        -1.0 / 15.0,
        1.0 / 17.0,
    ];
    emit_horner(&mut b, 5, &ATAN_C);
    b.local_get(4);
    b.f64_mul();
    b.local_set(6);
    b.local_get(3);
    b.if_void();
    b.local_get(6);
    b.f64_const(std::f64::consts::FRAC_PI_6);
    b.f64_add();
    b.local_set(6);
    b.end();
    b.local_get(2);
    b.if_void();
    b.f64_const(std::f64::consts::FRAC_PI_2);
    b.local_get(6);
    b.f64_sub();
    b.local_set(6);
    b.end();
    b.local_get(1);
    b.if_void();
    b.local_get(6);
    b.f64_neg();
    b.local_set(6);
    b.end();
    b.local_get(6);
    b
}

fn body_atan2(atan_idx: u32) -> Body {
    // param 0: y, param 1: x
    let mut b = Body::default();
    b.local_get(1);
    b.f64_const(0.0);
    b.f64_gt();
    b.if_void();
    b.local_get(0);
    b.local_get(1);
    b.f64_div();
    b.call(atan_idx);
    b.ret();
    b.end();
    b.local_get(1);
    b.f64_const(0.0);
    b.f64_lt();
    b.if_void();
    b.local_get(0);
    b.local_get(1);
    b.f64_div();
    b.call(atan_idx);
    b.local_get(0);
    b.f64_const(0.0);
    b.f64_ge();
    b.if_f64();
    b.f64_const(std::f64::consts::PI);
    b.else_op();
    b.f64_const(-std::f64::consts::PI);
    b.end();
    b.f64_add();
    b.ret();
    b.end();
    // x == 0
    b.local_get(0);
    b.f64_const(0.0);
    b.f64_gt();
    b.if_void();
    b.f64_const(std::f64::consts::FRAC_PI_2);
    b.ret();
    b.end();
    b.local_get(0);
    b.f64_const(0.0);
    b.f64_lt();
    b.if_void();
    b.f64_const(-std::f64::consts::FRAC_PI_2);
    b.ret();
    b.end();
    b.f64_const(0.0);
    b
}
