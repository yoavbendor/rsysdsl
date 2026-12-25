//! Evaluates the expressions of a model.
//!
//! Constraints, calc bodies and derived attribute values are stored in the IR as SysML
//! expression **strings** (`require_constraints: Vec<String>`, `CalcDef::result_expr`, ...),
//! produced by our closed transpiler (`sysml-macros/src/expr_transpile.rs`) or lifted from a
//! `.sysml` file. [`sysml_ir::expr`] parses exactly that subset; this module evaluates it on the
//! values of a model, so every analysis works on `.sysml` files from any source.
//!
//! # Values, units and unknowns
//!
//! Numbers carry an SI dimension ([`DimVal`]): an attribute with a unit has a known dimension
//! (from the closed `sysml_core::units` table), a bare literal is a wildcard (compatible with
//! anything, as in the compile-time check), an attribute without a unit is a plain number: a factor
//! in products, and beside a quantity one in the unit of that (checks skipped). `+`, `-`, comparisons, `==` and `if` branches on two known, different
//! dimensions are an [`EvalError::Dimension`]. Two units of one dimension (`g` and `kg`) are
//! converted into that of the left one, as SysML does with quantities and the macros in compiled Rust
//! code; the branches of an `if` into that of the first one. An error where no factor leads from one
//! to the other (`°C`, `K`).
//!
//! Evaluation is three-valued: an operand without a value (a `tbd_value` attribute, an
//! `evidence` attribute nobody has measured, a declaration without a default) yields an
//! unknown number/truth carrying the reasons, never a guess. `and` / `or` use Kleene logic
//! (`false and unknown = false`), so a constraint is decided as soon as its known part decides.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use sysml_ir::expr::{render, BinOp, Expr, ParseError};
use sysml_ir::names::{last, owner_and_name};

use sysml_core::units::{rescale, unit_mismatch, DimKind, DimVal, MsgBuf};
use sysml_ir::{
    AttributeUsage, CalcDef, Formula, Model, Package, PackageMember, PartDef, RequirementDef,
    TbdKind, Verdict,
};

use crate::roles::{attr_key, RoleIndex};

// ---------------------------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------------------------

/// A number that is no quantity: an attribute without a unit, a count.
const PLAIN: DimVal<'static> = DimVal::from_unit("1");

/// The unit of a number (without its symbol, which is in [`Num::unit`]).
fn unit_val(unit: Option<&str>) -> DimVal<'static> {
    match DimVal::from_unit(unit.unwrap_or("").trim()) {
        _ if unit.is_none_or(|u| u.trim().is_empty()) => PLAIN,
        v if v.kind == DimKind::Known => DimVal::known(v.unit),
        _ => DimVal::UNKNOWN,
    }
}

fn render_dim(v: DimVal) -> String {
    match v.kind {
        DimKind::Unknown => "unknown dimension".into(),
        DimKind::Wildcard => "dimensionless literal".into(),
        DimKind::Known => MsgBuf::new().push_dim(v.unit.dim).as_str().to_string(),
    }
}

/// A number, possibly unknown, with its dimension.
#[derive(Debug, Clone, PartialEq)]
pub struct Num {
    /// `None` = unknown (see `why`).
    pub value: Option<f64>,
    pub dim: DimVal<'static>,
    /// Unit as written on a directly referenced attribute (`None` for compound expressions).
    pub unit: Option<String>,
    pub why: Vec<String>,
}

impl Num {
    /// Its unit, with the symbol.
    fn in_unit(&self) -> DimVal<'_> {
        DimVal {
            label: self.unit.as_deref().unwrap_or(self.dim.label).trim(),
            ..self.dim
        }
    }

    fn computed(value: Option<f64>, in_unit: DimVal<'_>, why: Vec<String>) -> Self {
        let DimVal { kind, unit, label } = in_unit;
        let is_plain = label == PLAIN.label;
        let nameless = DimVal {
            kind,
            unit,
            label: "",
        };
        Num {
            value,
            dim: if is_plain { PLAIN } else { nameless },
            unit: (!is_plain && !label.is_empty()).then(|| label.to_string()),
            why: match value {
                Some(_) => Vec::new(),
                None => why,
            },
        }
    }
}

/// The units of two values side by side. A plain number beside a quantity (`mass <= limit`, where
/// `limit` has no unit) is taken as one in the unit of the quantity.
fn side_by_side<'a>(a: &'a Num, b: &'a Num) -> (DimVal<'a>, DimVal<'a>) {
    let (a, b) = (a.in_unit(), b.in_unit());
    let open = |x: DimVal<'a>, beside: DimVal<'a>| {
        let is_quantity = !beside.unit.dim.eq(PLAIN.unit.dim) || beside.unit.scale.is_none();
        match x.label == PLAIN.label && beside.kind == DimKind::Known && is_quantity {
            true => DimVal::UNKNOWN,
            false => x,
        }
    };
    (open(a, b), open(b, a))
}

/// The unit of a sum, and of what may be either value.
fn sum_unit<'a>(a: &'a Num, b: &'a Num) -> DimVal<'a> {
    let (a, b) = side_by_side(a, b);
    a.add(b)
}

/// The value of the second branch of an `if`, in the unit of the first one.
fn in_unit_of_first(first: &Value, second: Value) -> Result<Value, EvalError> {
    let (Value::Num(a), Value::Num(b)) = (first, &second) else {
        return Ok(second);
    };
    let (to, from) = side_by_side(a, b);
    if let Some(why) = unit_mismatch("if", "the first branch", to, "the second", from) {
        return Err(EvalError::Dimension(why.as_str().to_string()));
    }
    Ok(match from.unit.scale.zip(to.unit.scale) {
        Some((f, t)) if !to.same_scale(from) => Value::Num(Num::computed(
            b.value.map(|x| rescale(x, f, t)),
            to,
            b.why.clone(),
        )),
        _ => second,
    })
}

/// Result of evaluating an expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Num(Num),
    /// `None` = unknown truth (see `why`).
    Bool(Option<bool>, Vec<String>),
    Str(String),
    /// Unknown value of unknown type (e.g. an untyped attribute with no value).
    Unknown(Vec<String>),
}

impl Value {
    pub fn number(v: f64, unit: Option<&str>) -> Value {
        Value::Num(Num {
            value: Some(v),
            dim: unit_val(unit),
            unit: unit.map(str::to_string),
            why: Vec::new(),
        })
    }

    pub fn unknown_number(unit: Option<&str>, why: impl Into<String>) -> Value {
        Value::Num(Num {
            value: None,
            dim: unit_val(unit),
            unit: unit.map(str::to_string),
            why: vec![why.into()],
        })
    }

    /// Three-valued truth of a boolean result (`None` when unknown or not a boolean).
    pub fn truth(&self) -> Option<bool> {
        match self {
            Value::Bool(b, _) => *b,
            _ => None,
        }
    }

    /// Known numeric value.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Num(n) => n.value,
            _ => None,
        }
    }

    /// Why the value is unknown (empty when known).
    pub fn reasons(&self) -> Vec<String> {
        match self {
            Value::Num(n) => n.why.clone(),
            Value::Bool(_, w) | Value::Unknown(w) => w.clone(),
            Value::Str(_) => Vec::new(),
        }
    }
}

/// An evaluation that cannot produce even an unknown value.
#[derive(Debug, Clone, PartialEq)]
pub enum EvalError {
    Parse(ParseError),
    /// Mismatched dimensions (or scales) in `+`, `-`, a comparison or `if` branches.
    Dimension(String),
    /// A reference that does not resolve in the scope.
    Unresolved(String),
    /// A call of something that is not a `calc def` in the IR, or with the wrong arity.
    Call(String),
    /// An operator applied to the wrong kind of value (e.g. `not 3.0`).
    Type(String),
    /// Calc recursion or a cyclic attribute definition.
    Recursion(String),
}

impl std::fmt::Display for EvalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EvalError::Parse(e) => write!(f, "parse error {e}"),
            EvalError::Dimension(m) => write!(f, "dimension error: {m}"),
            EvalError::Unresolved(m) => write!(f, "unresolved reference `{m}`"),
            EvalError::Call(m) => write!(f, "call error: {m}"),
            EvalError::Type(m) => write!(f, "type error: {m}"),
            EvalError::Recursion(m) => write!(f, "recursion: {m}"),
        }
    }
}

/// Where references are resolved.
pub trait Scope {
    /// Value of a plain (`[name]`) or dotted reference; `None` when it does not resolve.
    fn lookup(&self, path: &[String], ev: &Evaluator<'_>) -> Option<Result<Value, EvalError>>;
}

/// A flat name -> value scope (calc parameters and locals, tests).
#[derive(Debug, Clone, Default)]
pub struct MapScope(pub BTreeMap<String, Value>);

impl Scope for MapScope {
    fn lookup(&self, path: &[String], _ev: &Evaluator<'_>) -> Option<Result<Value, EvalError>> {
        match path {
            [name] => self.0.get(name).cloned().map(Ok),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Evaluator
// ---------------------------------------------------------------------------------------------

const MAX_CALL_DEPTH: usize = 64;

/// Evaluates parsed expressions; `calc def`s of the model are callable by name.
pub struct Evaluator<'m> {
    calcs: BTreeMap<String, &'m CalcDef>,
    depth: RefCell<usize>,
}

fn merge(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = a.to_vec();
    for x in b {
        if !out.contains(x) {
            out.push(x.clone());
        }
    }
    out
}

impl<'m> Evaluator<'m> {
    /// An evaluator whose callable calcs are every `calc def` in `model` (library included).
    pub fn new(model: &'m Model) -> Self {
        fn walk<'m>(pkg: &'m Package, out: &mut BTreeMap<String, &'m CalcDef>) {
            for m in &pkg.members {
                match m {
                    PackageMember::Package(sub) => walk(sub, out),
                    PackageMember::CalcDef(c) => {
                        out.entry(c.name.clone()).or_insert(c);
                    }
                    _ => {}
                }
            }
        }
        let mut calcs = BTreeMap::new();
        for p in &model.packages {
            walk(p, &mut calcs);
        }
        Evaluator {
            calcs,
            depth: RefCell::new(0),
        }
    }

    /// An evaluator without calcs.
    pub fn empty() -> Self {
        Evaluator {
            calcs: BTreeMap::new(),
            depth: RefCell::new(0),
        }
    }

    pub fn calc(&self, name: &str) -> Option<&'m CalcDef> {
        self.calcs.get(last(name)).copied()
    }

    /// The value of a formula of the model (requirement semantics: all arithmetic in `f64`).
    pub fn value_of(&self, formula: &Formula, scope: &dyn Scope) -> Result<Value, EvalError> {
        self.eval(tree(formula)?, scope)
    }

    /// Evaluate `e`: all arithmetic is that of real numbers, as in SysML (`7 / 2` is 3.5).
    pub fn eval(&self, e: &Expr, scope: &dyn Scope) -> Result<Value, EvalError> {
        match e {
            Expr::Num { value, .. } => Ok(Value::Num(Num {
                value: Some(*value),
                dim: DimVal::WILDCARD,
                unit: None,
                why: Vec::new(),
            })),
            Expr::Bool(b) => Ok(Value::Bool(Some(*b), Vec::new())),
            Expr::Str(s) => Ok(Value::Str(s.clone())),
            Expr::Ref(path) => match scope.lookup(path, self) {
                Some(r) => r,
                None => Err(EvalError::Unresolved(path.join("."))),
            },
            Expr::WithUnit(inner, unit) => {
                let v = self.eval(inner, scope)?;
                let n = self.num(v, "[unit]")?;
                Ok(Value::Num(Num {
                    dim: unit_val(Some(unit)),
                    unit: Some(unit.clone()),
                    ..n
                }))
            }
            Expr::Neg(inner) => {
                let v = self.eval(inner, scope)?;
                let n = self.num(v, "unary -")?;
                Ok(Value::Num(Num {
                    value: n.value.map(|x| -x),
                    ..n
                }))
            }
            Expr::Not(inner) => {
                let v = self.eval(inner, scope)?;
                let (b, why) = self.truth(v, "not")?;
                Ok(Value::Bool(b.map(|x| !x), why))
            }
            Expr::If(c, t, f) => {
                let cv = self.eval(c, scope)?;
                let (cb, cwhy) = self.truth(cv, "if")?;
                let tv = self.eval(t, scope)?;
                let fv = self.eval(f, scope)?;
                let fv = in_unit_of_first(&tv, fv)?;
                match cb {
                    Some(true) => Ok(tv),
                    Some(false) => Ok(fv),
                    None => Ok(match (tv, fv) {
                        (Value::Num(a), Value::Num(b)) => Value::Num(Num::computed(
                            a.value.filter(|_| a.value == b.value),
                            sum_unit(&a, &b),
                            merge(&cwhy, &merge(&a.why, &b.why)),
                        )),
                        (Value::Bool(a, aw), Value::Bool(b, bw)) => {
                            let v = if a.is_some() && a == b { a } else { None };
                            Value::Bool(v, merge(&cwhy, &merge(&aw, &bw)))
                        }
                        (x, y) if x == y => x,
                        _ => Value::Unknown(cwhy),
                    }),
                }
            }
            Expr::Call(name, args) => {
                let vals = args.iter().map(|a| self.eval(a, scope));
                let vals = vals.collect::<Result<Vec<_>, _>>()?;
                match self.calc(name) {
                    Some(calc) => self.call_calc(calc, vals),
                    None => self.library_function(name, args, vals),
                }
            }
            Expr::Range(..) | Expr::New(..) => Err(no_value(e)),
            Expr::Bin(op, l, r) => {
                let lv = self.eval(l, scope)?;
                // Short-circuit is not used: an error on either side is always reported.
                let rv = self.eval(r, scope)?;
                self.binary(*op, lv, rv, l, r)
            }
        }
    }

    /// The functions of `RealFunctions` that a `#[sysml::calc]` can call.
    fn library_function(
        &self,
        name: &str,
        args: &[Expr],
        vals: Vec<Value>,
    ) -> Result<Value, EvalError> {
        let mut nums = Vec::with_capacity(vals.len());
        for v in vals {
            nums.push(self.num(v, name)?);
        }
        let one = |x: &Num, f: fn(f64) -> f64| Num {
            value: x.value.map(f),
            ..x.clone()
        };
        let n = match (last(name), nums.as_slice()) {
            ("abs", [x]) => one(x, f64::abs),
            ("floor", [x]) => one(x, f64::floor),
            ("round", [x]) => one(x, f64::round),
            ("sqrt", [x]) => Num {
                dim: DimVal::UNKNOWN,
                unit: None,
                ..one(x, f64::sqrt)
            },
            (f @ ("min" | "max"), [a, b]) => {
                let pick = if f == "min" { f64::min } else { f64::max };
                let both = self.in_one_unit(BinOp::Lt, a, b, &args[0], &args[1])?;
                let value = both.map(|(x, y)| pick(x, y));
                Num::computed(value, sum_unit(a, b), merge(&a.why, &b.why))
            }
            _ => {
                return Err(EvalError::Call(format!(
                    "`{name}` is not a calc def in the model"
                )))
            }
        };
        Ok(Value::Num(n))
    }

    /// Call `calc` with positional argument values (dimensions flow from the arguments).
    pub fn call_calc(&self, calc: &CalcDef, args: Vec<Value>) -> Result<Value, EvalError> {
        let (given, params) = (args.len(), &calc.params);
        let left_out = params.get(given..).unwrap_or_default();
        if given > params.len() || left_out.iter().any(|p| p.value.is_none()) {
            return Err(EvalError::Call(format!(
                "`{}` takes {} argument(s), got {given}",
                calc.name,
                params.len(),
            )));
        }
        {
            let mut d = self.depth.borrow_mut();
            if *d >= MAX_CALL_DEPTH {
                return Err(EvalError::Recursion(format!(
                    "calc `{}` nests too deep",
                    calc.name
                )));
            }
            *d += 1;
        }
        let result = (|| {
            let mut scope = MapScope::default();
            for (p, v) in calc.params.iter().zip(args) {
                scope.0.insert(p.name.clone(), v);
            }
            for p in left_out {
                let own = p.value.as_ref().expect("checked above");
                let v = self.value_of(own, &scope)?;
                scope.0.insert(p.name.clone(), v);
            }
            for local in &calc.locals {
                let v = self.value_of(&local.expr, &scope)?;
                scope.0.insert(local.name.clone(), v);
            }
            self.value_of(&calc.result_expr, &scope)
        })();
        *self.depth.borrow_mut() -= 1;
        result
    }

    fn num(&self, v: Value, op: &str) -> Result<Num, EvalError> {
        match v {
            Value::Num(n) => Ok(n),
            Value::Unknown(why) => Ok(Num {
                value: None,
                dim: DimVal::UNKNOWN,
                unit: None,
                why,
            }),
            Value::Bool(..) => Err(EvalError::Type(format!(
                "`{op}` needs a number, got a boolean"
            ))),
            Value::Str(_) => Err(EvalError::Type(format!(
                "`{op}` needs a number, got a string"
            ))),
        }
    }

    fn truth(&self, v: Value, op: &str) -> Result<(Option<bool>, Vec<String>), EvalError> {
        match v {
            Value::Bool(b, why) => Ok((b, why)),
            Value::Unknown(why) => Ok((None, why)),
            Value::Num(_) => Err(EvalError::Type(format!(
                "`{op}` needs a boolean, got a number"
            ))),
            Value::Str(_) => Err(EvalError::Type(format!(
                "`{op}` needs a boolean, got a string"
            ))),
        }
    }

    /// The values of both sides, in the unit of `a`. An error when the units do not allow it.
    fn in_one_unit(
        &self,
        op: BinOp,
        a: &Num,
        b: &Num,
        l: &Expr,
        r: &Expr,
    ) -> Result<Option<(f64, f64)>, EvalError> {
        let (ua, ub) = side_by_side(a, b);
        if !ua.compatible(ub) {
            return Err(EvalError::Dimension(format!(
                "`{}` {} `{}`: {} vs {}",
                render(l),
                op.symbol(),
                render(r),
                render_dim(a.dim),
                render_dim(b.dim)
            )));
        }
        let both = a.value.zip(b.value);
        if ua.same_scale(ub) {
            return Ok(both);
        }
        match (ua.unit.scale, ub.unit.scale) {
            (Some(to), Some(from)) => Ok(both.map(|(x, y)| (x, rescale(y, from, to)))),
            _ => Err(EvalError::Dimension(format!(
                "`{}` {} `{}`: no factor converts `{}` to `{}`",
                render(l),
                op.symbol(),
                render(r),
                ub.label,
                ua.label
            ))),
        }
    }

    fn binary(
        &self,
        op: BinOp,
        lv: Value,
        rv: Value,
        l: &Expr,
        r: &Expr,
    ) -> Result<Value, EvalError> {
        match op {
            BinOp::And | BinOp::Or => {
                let (a, aw) = self.truth(lv, op.symbol())?;
                let (b, bw) = self.truth(rv, op.symbol())?;
                let (dominant, v) = if op == BinOp::And {
                    (false, a.zip(b).map(|(x, y)| x && y))
                } else {
                    (true, a.zip(b).map(|(x, y)| x || y))
                };
                Ok(if a == Some(dominant) || b == Some(dominant) {
                    Value::Bool(Some(dominant), Vec::new())
                } else {
                    Value::Bool(
                        v,
                        if v.is_some() {
                            Vec::new()
                        } else {
                            merge(&aw, &bw)
                        },
                    )
                })
            }
            BinOp::Eq | BinOp::Ne => {
                let eq = match (&lv, &rv) {
                    (Value::Str(a), Value::Str(b)) => Some(a == b),
                    (Value::Bool(a, _), Value::Bool(b, _)) => a.zip(*b).map(|(x, y)| x == y),
                    (Value::Num(_), _)
                    | (_, Value::Num(_))
                    | (Value::Unknown(_), Value::Unknown(_)) => {
                        let a = self.num(lv.clone(), op.symbol())?;
                        let b = self.num(rv.clone(), op.symbol())?;
                        self.in_one_unit(op, &a, &b, l, r)?.map(|(x, y)| x == y)
                    }
                    (Value::Unknown(_), _) | (_, Value::Unknown(_)) => None,
                    _ => {
                        return Err(EvalError::Type(format!(
                            "`{}` compares values of different kinds",
                            op.symbol()
                        )))
                    }
                };
                let why = merge(&lv.reasons(), &rv.reasons());
                Ok(Value::Bool(
                    eq.map(|x| if op == BinOp::Eq { x } else { !x }),
                    if eq.is_some() { Vec::new() } else { why },
                ))
            }
            _ => {
                let a = self.num(lv, op.symbol())?;
                let b = self.num(rv, op.symbol())?;
                let why = merge(&a.why, &b.why);
                match op {
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let v = self.in_one_unit(op, &a, &b, l, r)?.map(|(x, y)| match op {
                            BinOp::Lt => x < y,
                            BinOp::Le => x <= y,
                            BinOp::Gt => x > y,
                            _ => x >= y,
                        });
                        Ok(Value::Bool(v, if v.is_some() { Vec::new() } else { why }))
                    }
                    BinOp::Add | BinOp::Sub => {
                        let both = self.in_one_unit(op, &a, &b, l, r)?;
                        let v = both.map(|(x, y)| if op == BinOp::Add { x + y } else { x - y });
                        let unit = sum_unit(&a, &b);
                        Ok(Value::Num(Num::computed(v, unit, why)))
                    }
                    _ => {
                        let both = a.value.zip(b.value);
                        let v = both.map(|(x, y)| if op == BinOp::Mul { x * y } else { x / y });
                        let unit = match op {
                            BinOp::Mul => a.in_unit().mul(b.in_unit()),
                            _ => a.in_unit().div(b.in_unit()),
                        };
                        Ok(Value::Num(Num::computed(v, unit, why)))
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// IR scopes
// ---------------------------------------------------------------------------------------------

/// Scalar kind of an attribute, from its type (`Boolean`, `Integer` / `Natural` / `Positive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrKind {
    Real,
    Int,
    Bool,
}

fn kind_of(type_name: Option<&str>) -> Option<AttrKind> {
    match last(type_name?) {
        "Boolean" => Some(AttrKind::Bool),
        "Integer" | "Natural" | "Positive" => Some(AttrKind::Int),
        "Real" | "Rational" | "Number" => Some(AttrKind::Real),
        _ => None,
    }
}

/// One resolved attribute: its value expression (or why it has none), unit and kind.
#[derive(Debug, Clone)]
struct AttrSource {
    expr: Option<Formula>,
    evidence: bool,
    why: &'static str,
    unit: Option<String>,
    kind: AttrKind,
}

/// Resolved attributes of one definition (own and inherited, most-derived wins).
#[derive(Debug, Clone, Default)]
struct AttrTable {
    attrs: BTreeMap<String, AttrSource>,
}

impl AttrTable {
    /// `chain`: the definition's attribute lists, most-derived first.
    fn from_chain(chain: &[&[AttributeUsage]]) -> Self {
        let mut decls: BTreeMap<String, Vec<&AttributeUsage>> = BTreeMap::new();
        for attrs in chain {
            for a in attrs.iter() {
                if let Some(k) = attr_key(a) {
                    decls.entry(k).or_default().push(a);
                }
            }
        }
        let attrs = decls
            .into_iter()
            .map(|(k, list)| {
                let unit = list.iter().find_map(|a| a.unit.clone());
                let kind = list
                    .iter()
                    .find_map(|a| kind_of(a.type_name.as_deref()))
                    .unwrap_or(AttrKind::Real);
                let decider = list
                    .iter()
                    .find(|a| a.value.is_some() || a.tbd.iter().any(|m| m.kind == TbdKind::Value))
                    .copied();
                let expr = decider.and_then(|a| a.value.clone());
                let why = if expr.is_some() {
                    ""
                } else if decider.is_some() {
                    "tbd_value (open in the source)"
                } else if list.iter().any(|a| a.is_evidence) {
                    "evidence without a value"
                } else {
                    "no value"
                };
                let evidence = list.iter().any(|a| a.is_evidence);
                (
                    k,
                    AttrSource {
                        expr,
                        evidence,
                        why,
                        unit,
                        kind,
                    },
                )
            })
            .collect();
        AttrTable { attrs }
    }
}

/// Resolves plain references against a requirement definition's attributes (own, inherited
/// from specialized requirement definitions, redefined), with optional value overrides.
pub struct RequirementScope<'m> {
    table: AttrTable,
    overrides: BTreeMap<String, Value>,
    evaluating: RefCell<BTreeSet<String>>,
    _m: std::marker::PhantomData<&'m ()>,
}

impl<'m> RequirementScope<'m> {
    pub fn new(model: &'m Model, req: &'m RequirementDef) -> Self {
        let mut index: BTreeMap<String, &RequirementDef> = BTreeMap::new();
        fn walk<'m>(pkg: &'m Package, out: &mut BTreeMap<String, &'m RequirementDef>) {
            for m in &pkg.members {
                match m {
                    PackageMember::Package(sub) => walk(sub, out),
                    PackageMember::RequirementDef(r) => {
                        out.entry(r.name.clone()).or_insert(r);
                        if let Some(s) = &r.short_name {
                            out.entry(s.clone()).or_insert(r);
                        }
                    }
                    _ => {}
                }
            }
        }
        for p in &model.packages {
            walk(p, &mut index);
        }
        let mut chain: Vec<&[AttributeUsage]> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut queue = std::collections::VecDeque::from([req]);
        while let Some(r) = queue.pop_front() {
            if !seen.insert(r.name.clone()) {
                continue;
            }
            chain.push(&r.attributes);
            for s in &r.specializes {
                if let Some(p) = index.get(last(s)) {
                    queue.push_back(p);
                }
            }
        }
        RequirementScope {
            table: AttrTable::from_chain(&chain),
            overrides: BTreeMap::new(),
            evaluating: RefCell::new(BTreeSet::new()),
            _m: std::marker::PhantomData,
        }
    }

    /// Replace an attribute's value (in its declared unit) for this evaluation.
    pub fn set(&mut self, name: &str, v: f64) {
        let v = match self.table.attrs.get(name) {
            Some(a) if a.kind == AttrKind::Bool => Value::Bool(Some(v != 0.0), Vec::new()),
            Some(a) => Value::number(v, a.unit.as_deref()),
            None => Value::number(v, None),
        };
        self.overrides.insert(name.to_string(), v);
    }

    /// Replace an attribute's value with an already evaluated value (C3 bindings: a design value,
    /// possibly unknown with its reasons), in the unit of the attribute: `mass <= 500.0` is about
    /// the grams of `mass`, also if the design has kilograms.
    pub fn set_value(&mut self, name: &str, v: Value) {
        let v = match (self.table.attrs.get(name), v) {
            (Some(a), Value::Num(n)) if a.kind == AttrKind::Bool => {
                Value::Bool(n.value.map(|x| x != 0.0), n.why)
            }
            (Some(a), v) if a.unit.is_some() => {
                let declared = Value::number(0.0, a.unit.as_deref());
                in_unit_of_first(&declared, v.clone()).unwrap_or(v)
            }
            (_, v) => v,
        };
        self.overrides.insert(name.to_string(), v);
    }

    /// `true` when the attribute is marked `evidence` (a measured value).
    pub fn is_evidence(&self, name: &str) -> bool {
        self.table.attrs.get(name).is_some_and(|a| a.evidence)
    }

    /// Attribute names (resolved keys) of the requirement.
    pub fn attribute_names(&self) -> Vec<String> {
        self.table.attrs.keys().cloned().collect()
    }

    /// Declared unit of an attribute, if any.
    pub fn unit_of(&self, name: &str) -> Option<String> {
        self.table.attrs.get(name)?.unit.clone()
    }

    /// Scalar kind of an attribute (from its declared type).
    pub fn kind_of(&self, name: &str) -> Option<AttrKind> {
        Some(self.table.attrs.get(name)?.kind)
    }

    /// The attribute's own value (its default), when it is a plain literal.
    pub fn literal_of(&self, name: &str) -> Option<f64> {
        literal_value(self.table.attrs.get(name)?.expr.as_ref()?)
    }
}

/// The number of a literal value expression (`170.0`, `-3`, `170.0 [W]`).
fn literal_value(formula: &Formula) -> Option<f64> {
    let number = |e: &Expr| match e {
        Expr::Num { value, .. } => Some(*value),
        _ => None,
    };
    match formula.tree().ok()? {
        Expr::Neg(x) => number(x).map(|v| -v),
        Expr::WithUnit(x, _) => number(x),
        e => number(e),
    }
}

fn no_value(e: &Expr) -> EvalError {
    EvalError::Type(format!("`{}` is no value", render(e)))
}

fn tree(formula: &Formula) -> Result<&Expr, EvalError> {
    formula.tree().map_err(|e| EvalError::Parse(e.clone()))
}

fn resolve_attr(
    table: &AttrTable,
    name: &str,
    scope: &dyn Scope,
    evaluating: &RefCell<BTreeSet<String>>,
    ev: &Evaluator<'_>,
) -> Option<Result<Value, EvalError>> {
    let src = table.attrs.get(name)?;
    let Some(raw) = &src.expr else {
        let why = format!("`{name}`: {}", src.why);
        return Some(Ok(if src.kind == AttrKind::Bool {
            Value::Bool(None, vec![why])
        } else {
            Value::unknown_number(src.unit.as_deref(), why)
        }));
    };
    let unit = &src.unit;
    if !evaluating.borrow_mut().insert(name.to_string()) {
        return Some(Err(EvalError::Recursion(format!(
            "attribute `{name}` depends on itself"
        ))));
    }
    let r = tree(raw).and_then(|e| {
        let is_literal = match e {
            Expr::Neg(of) => matches!(**of, Expr::Num { .. }),
            _ => matches!(e, Expr::Num { .. } | Expr::WithUnit(..)),
        };
        let v = ev.eval(e, scope)?;
        Ok(match v {
            // A literal (or a wildcard result) takes the attribute's declared unit.
            Value::Num(n) if is_literal || (unit.is_some() && n.dim.kind == DimKind::Wildcard) => {
                let u = unit.clone().or(n.unit.clone());
                Value::Num(Num {
                    dim: unit_val(u.as_deref()),
                    unit: u,
                    ..n
                })
            }
            // A derived value keeps the computed unit, and has the declared symbol if that is the same.
            Value::Num(n) => Value::Num(Num {
                unit: (unit.clone().or(n.unit.clone()))
                    .filter(|u| unit_val(Some(u)).same_scale(n.dim)),
                ..n
            }),
            other => other,
        })
    });
    evaluating.borrow_mut().remove(name);
    Some(r)
}

impl Scope for RequirementScope<'_> {
    fn lookup(&self, path: &[String], ev: &Evaluator<'_>) -> Option<Result<Value, EvalError>> {
        let [name] = path else { return None };
        if let Some(v) = self.overrides.get(name) {
            return Some(Ok(v.clone()));
        }
        resolve_attr(&self.table, name, self, &self.evaluating, ev)
    }
}

/// Resolves references against a part definition: plain names are its effective attributes
/// (own, inherited, redefined), dotted names walk its effective part usages
/// (`motor.ratedPower`).
pub struct PartScope<'i, 'a> {
    idx: &'i RoleIndex<'a>,
    def: &'a PartDef,
    table: AttrTable,
    evaluating: RefCell<BTreeSet<String>>,
}

impl<'i, 'a> PartScope<'i, 'a> {
    pub fn new(idx: &'i RoleIndex<'a>, def: &'a PartDef) -> Self {
        let lineage = idx.lineage(def);
        let chain: Vec<&[AttributeUsage]> =
            lineage.iter().map(|d| d.attributes.as_slice()).collect();
        PartScope {
            idx,
            def,
            table: AttrTable::from_chain(&chain),
            evaluating: RefCell::new(BTreeSet::new()),
        }
    }
}

impl Scope for PartScope<'_, '_> {
    fn lookup(&self, path: &[String], ev: &Evaluator<'_>) -> Option<Result<Value, EvalError>> {
        // `Oven::power` is `power` in an `Oven` and in what specializes it.
        if let Some((owner, feature)) = path.first().and_then(|p| owner_and_name(p)) {
            let mut lineage = self.idx.lineage(self.def).into_iter();
            lineage.find(|d| d.name == last(owner))?;
            let path = [&[feature.to_string()], &path[1..]].concat();
            return self.lookup(&path, ev);
        }
        match path {
            [] => None,
            [name] => resolve_attr(&self.table, name, self, &self.evaluating, ev),
            [head, rest @ ..] => {
                let part = self
                    .idx
                    .effective_parts(self.def)
                    .into_iter()
                    .find(|p| &p.key == head)?;
                let child = self.idx.get(part.type_name.as_deref()?)?;
                PartScope::new(self.idx, child).lookup(rest, ev)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Requirement verdicts
// ---------------------------------------------------------------------------------------------

/// Outcome of evaluating one constraint string.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConstraintOutcome {
    pub constraint: String,
    pub verdict: Verdict,
    /// Why the verdict is `unknown` (operands without values) or `error` (the message).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

/// Evaluate one boolean constraint in `scope`.
pub fn evaluate_constraint(
    ev: &Evaluator<'_>,
    constraint: &Formula,
    scope: &dyn Scope,
) -> ConstraintOutcome {
    let (verdict, reasons) = match ev.value_of(constraint, scope) {
        Ok(Value::Bool(Some(true), _)) => (Verdict::Pass, Vec::new()),
        Ok(Value::Bool(Some(false), _)) => (Verdict::Fail, Vec::new()),
        Ok(Value::Bool(None, why)) | Ok(Value::Unknown(why)) => (Verdict::Unknown, why),
        Ok(other) => (
            Verdict::Error,
            vec![format!("constraint is not boolean (got {other:?})")],
        ),
        Err(e) => (Verdict::Error, vec![e.to_string()]),
    };
    ConstraintOutcome {
        constraint: constraint.to_string(),
        verdict,
        reasons,
    }
}

/// Combine constraint verdicts of one requirement: any `error` -> error, any `fail` -> fail,
/// any `unknown` -> unknown, else pass (an empty list is `unknown`: nothing decides it).
pub fn combine(outcomes: &[ConstraintOutcome]) -> Verdict {
    if outcomes.is_empty() {
        return Verdict::Unknown;
    }
    if outcomes.iter().any(|o| o.verdict == Verdict::Error) {
        Verdict::Error
    } else if outcomes.iter().any(|o| o.verdict == Verdict::Fail) {
        Verdict::Fail
    } else if outcomes.iter().any(|o| o.verdict == Verdict::Unknown) {
        Verdict::Unknown
    } else {
        Verdict::Pass
    }
}

// ---------------------------------------------------------------------------------------------
// Agreement with the compiled code (test support)
// ---------------------------------------------------------------------------------------------

/// Checks that the evaluator agrees with the compiled Rust behind a model's requirements and
/// calcs (`sysml_ir::CompiledProbes`, generated by the macros). Used by the workspace's
/// agreement tests; not part of any operator.
pub mod agreement {
    use super::*;
    use sysml_ir::CompiledProbes;

    /// Summary of one agreement run.
    #[derive(Debug, Clone, Default)]
    pub struct AgreementReport {
        pub requirements_compared: usize,
        pub calcs_compared: usize,
        /// Value sets on which both sides produced a decided result and were compared.
        pub cases_compared: usize,
        /// Value sets on which the evaluator was `unknown` (defaults with evidence/TBD operands).
        pub cases_unknown: usize,
        /// Compared requirement cases by outcome (both must occur, or the sets do not
        /// discriminate).
        pub requirement_passes: usize,
        pub requirement_fails: usize,
        /// Requirement definitions in the model with constraints but no compiled probe
        /// (string-literal constraints, or requirements from other crates).
        pub requirements_without_probe: Vec<String>,
        pub disagreements: Vec<String>,
        /// Probes whose requirement / calc definition is not in the model.
        pub unmatched_probes: Vec<String>,
    }

    /// Deterministic xorshift generator (no external crates).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    fn all_requirements(model: &Model) -> Vec<&RequirementDef> {
        fn walk<'m>(pkg: &'m Package, out: &mut Vec<&'m RequirementDef>) {
            for m in &pkg.members {
                match m {
                    PackageMember::Package(sub) => walk(sub, out),
                    PackageMember::RequirementDef(r) => out.push(r),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for p in &model.packages {
            walk(p, &mut out);
        }
        out
    }

    /// Compare every probe on its defaults plus `random_sets` perturbed value sets (and a
    /// boundary set where unvalued attributes equal a same-unit limit).
    pub fn check(model: &Model, probes: &CompiledProbes, random_sets: usize) -> AgreementReport {
        let ev = Evaluator::new(model);
        let reqs = all_requirements(model);
        let mut rep = AgreementReport::default();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);

        for probe in &probes.requirements {
            let Some(def) = reqs.iter().find(|r| {
                r.name == probe.name
                    && probe
                        .constraints
                        .iter()
                        .all(|c| r.require_constraints.iter().any(|x| x == c))
            }) else {
                rep.unmatched_probes
                    .push(format!("requirement {}", probe.name));
                continue;
            };
            rep.requirements_compared += 1;
            let base = RequirementScope::new(model, def);
            let names = base.attribute_names();
            let defaults: Vec<(String, Option<f64>)> = names
                .iter()
                .map(|n| (n.clone(), base.literal_of(n)))
                .collect();
            // Base magnitude for an attribute without a default: a same-unit default, else the
            // mean magnitude of the requirement's defaults, else 1.
            let mean = {
                let v: Vec<f64> = defaults
                    .iter()
                    .filter_map(|(_, d)| d.map(f64::abs))
                    .collect();
                if v.is_empty() {
                    1.0
                } else {
                    (v.iter().sum::<f64>() / v.len() as f64).max(1e-9)
                }
            };
            let base_of = |n: &str| -> f64 {
                if let Some(d) = base.literal_of(n) {
                    return d;
                }
                let u = base.unit_of(n);
                defaults
                    .iter()
                    .find(|(m, d)| d.is_some() && base.unit_of(m) == u)
                    .and_then(|(_, d)| *d)
                    .unwrap_or(mean)
            };

            // Value sets: None = defaults; Some(map) = every attribute assigned.
            let mut sets: Vec<Option<BTreeMap<String, f64>>> = vec![None];
            let boundary: BTreeMap<String, f64> = names
                .iter()
                .map(|n| {
                    let v = match base.kind_of(n) {
                        Some(AttrKind::Bool) => 1.0,
                        Some(AttrKind::Int) => base_of(n).round(),
                        _ => base_of(n),
                    };
                    (n.clone(), v)
                })
                .collect();
            sets.push(Some(boundary));
            for _ in 0..random_sets {
                let set = names
                    .iter()
                    .map(|n| {
                        let r = rng.next();
                        let v = match base.kind_of(n) {
                            Some(AttrKind::Bool) => (r < 0.5) as u8 as f64,
                            Some(AttrKind::Int) => (base_of(n) * 2.0 * r).round(),
                            _ => base_of(n) * (0.25 + 1.5 * r),
                        };
                        (n.clone(), v)
                    })
                    .collect();
                sets.push(Some(set));
            }

            for set in sets {
                let mut scope = RequirementScope::new(model, def);
                if let Some(m) = &set {
                    for (k, v) in m {
                        scope.set(k, *v);
                    }
                }
                let outcomes: Vec<_> = (def.require_constraints.iter())
                    .filter(|c| probe.constraints.contains(&c.as_str()))
                    .map(|c| evaluate_constraint(&ev, c, &scope))
                    .collect();
                let verdict = combine(&outcomes);
                let lookup = |name: &str| set.as_ref().and_then(|m| m.get(name).copied());
                let compiled = (probe.eval)(&lookup);
                match verdict {
                    Verdict::Pass | Verdict::Fail => {
                        rep.cases_compared += 1;
                        if verdict == Verdict::Pass {
                            rep.requirement_passes += 1;
                        } else {
                            rep.requirement_fails += 1;
                        }
                        if compiled != (verdict == Verdict::Pass) {
                            rep.disagreements.push(format!(
                                "requirement {}: IR {verdict:?}, compiled {compiled} on {}",
                                probe.name,
                                set.as_ref()
                                    .map(|m| format!("{m:?}"))
                                    .unwrap_or_else(|| "defaults".into())
                            ));
                        }
                    }
                    Verdict::Unknown if set.is_none() => rep.cases_unknown += 1,
                    _ => rep.disagreements.push(format!(
                        "requirement {}: IR {verdict:?} ({:?}) on {}",
                        probe.name,
                        outcomes
                            .iter()
                            .flat_map(|o| o.reasons.clone())
                            .collect::<Vec<_>>(),
                        set.as_ref()
                            .map(|m| format!("{m:?}"))
                            .unwrap_or_else(|| "defaults".into())
                    )),
                }
            }
        }

        for r in &reqs {
            if !r.require_constraints.is_empty()
                && !probes.requirements.iter().any(|p| p.name == r.name)
            {
                rep.requirements_without_probe.push(r.name.clone());
            }
        }

        for probe in &probes.calcs {
            let Some(calc) = ev.calc(probe.name) else {
                rep.unmatched_probes.push(format!("calc {}", probe.name));
                continue;
            };
            if calc.params.len() != probe.arity {
                rep.disagreements.push(format!(
                    "calc {}: IR has {} params, compiled {}",
                    probe.name,
                    calc.params.len(),
                    probe.arity
                ));
                continue;
            }
            rep.calcs_compared += 1;
            let mut arg_sets: Vec<Vec<f64>> = vec![vec![1.0; probe.arity], vec![2.5; probe.arity]];
            for k in 0..random_sets.max(1) {
                arg_sets.push(
                    (0..probe.arity)
                        .map(|_| {
                            let r = rng.next();
                            if k % 4 == 3 {
                                200.0 * r - 100.0
                            } else {
                                0.1 + 99.9 * r
                            }
                        })
                        .collect(),
                );
            }
            for args in arg_sets {
                let compiled = (probe.eval)(&args);
                let vals = args.iter().map(|a| Value::number(*a, None)).collect();
                match ev.call_calc(calc, vals) {
                    Ok(v) => match v.as_f64() {
                        Some(ir) => {
                            rep.cases_compared += 1;
                            let same = (ir.is_nan() && compiled.is_nan())
                                || ir == compiled
                                || (ir - compiled).abs() <= 1e-9 * ir.abs().max(compiled.abs());
                            if !same {
                                rep.disagreements.push(format!(
                                    "calc {}({args:?}): IR {ir}, compiled {compiled}",
                                    probe.name
                                ));
                            }
                        }
                        None => rep.disagreements.push(format!(
                            "calc {}({args:?}): IR gave no number ({v:?})",
                            probe.name
                        )),
                    },
                    Err(e) => rep
                        .disagreements
                        .push(format!("calc {}({args:?}): IR error {e}", probe.name)),
                }
            }
        }
        rep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(v: f64, u: &str) -> Value {
        Value::number(v, if u.is_empty() { None } else { Some(u) })
    }

    fn scope(pairs: &[(&str, Value)]) -> MapScope {
        MapScope(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    #[test]
    fn parses_the_transpiler_subset() {
        for src in [
            "measuredAirflowM3s >= minAirflowM3s",
            "a + b * c - d / e <= 3.5E-2",
            "not (a < b) and c or not d",
            "if x > 0 ? x else -x",
            "if x > 0 then x else 0.0",
            "-a * -2",
            "batteryRuntimeS(energyJ, loadPowerW) >= minRuntimeS",
            "payload.pressureDrop > target.alarmTriggerPa",
            "x == true",
            "name != \"idle\"",
            "'LM-5'.mass > 0",
            "170.0 [W]",
            "(a)",
        ] {
            assert!(Formula::from(src).tree().is_ok(), "{src}");
        }
        assert!(Formula::from("a +").tree().is_err());
        assert!(Formula::from("a b").tree().is_err());
        assert!(Formula::from("f(a,").tree().is_err());
    }

    #[test]
    fn precedence_matches_rust_for_transpiled_strings() {
        let ev = Evaluator::empty();
        let s = scope(&[]);
        let eval = |src: &str| ev.value_of(&src.into(), &s).unwrap();
        assert_eq!(eval("1 + 2 * 3").as_f64(), Some(7.0));
        assert_eq!(eval("(1 + 2) * 3").as_f64(), Some(9.0));
        assert_eq!(eval("10 - 4 - 3").as_f64(), Some(3.0));
        assert_eq!(eval("8 / 4 / 2").as_f64(), Some(1.0));
        assert_eq!(eval("-2 * 3").as_f64(), Some(-6.0));
        assert_eq!(eval("true or false and false").truth(), Some(true));
        assert_eq!(eval("not false and false").truth(), Some(false));
        assert_eq!(eval("if 1 < 2 ? 10 else 20").as_f64(), Some(10.0));
        assert_eq!(eval("1 + if 1 > 2 ? 10 else 20").as_f64(), Some(21.0));
        // As in SysML; the macros refuse Rust code that would drop the rest.
        assert_eq!(eval("1 / 2").as_f64(), Some(0.5));
    }

    #[test]
    fn dimensions_are_checked_and_carried() {
        let ev = Evaluator::empty();
        let s = scope(&[
            ("p", n(100.0, "W")),
            ("t", n(2.0, "s")),
            ("e", n(150.0, "J")),
            ("m", n(80.0, "g")),
            ("mMax", n(0.5, "kg")),
            ("x", n(1.0, "")),
        ]);
        assert_eq!(
            ev.value_of(&"p * t <= e".into(), &s).unwrap().truth(),
            Some(false)
        );
        assert_eq!(
            ev.value_of(&"p <= 120".into(), &s).unwrap().truth(),
            Some(true)
        );
        assert_eq!(
            ev.value_of(&"x <= p".into(), &s).unwrap().truth(),
            Some(true)
        );
        assert!(matches!(
            ev.value_of(&"p <= t".into(), &s),
            Err(EvalError::Dimension(_))
        ));
        assert!(matches!(
            ev.value_of(&"p + e".into(), &s),
            Err(EvalError::Dimension(_))
        ));
        assert!(matches!(
            ev.value_of(&"if x > 0 ? p else t".into(), &s),
            Err(EvalError::Dimension(_))
        ));
        // One dimension, two units: converted.
        assert_eq!(
            ev.value_of(&"m <= mMax".into(), &s).unwrap().truth(),
            Some(true)
        );
        assert_eq!(
            ev.value_of(&"m + mMax".into(), &s).unwrap().as_f64(),
            Some(580.0)
        );
        assert_eq!(
            ev.value_of(&"mMax - m > 419 [g]".into(), &s)
                .unwrap()
                .truth(),
            Some(true)
        );
        assert_eq!(
            ev.value_of(&"0.1 * p * t == e / 7.5".into(), &s)
                .unwrap()
                .truth(),
            Some(true)
        );
        // No factor leads from °C to K.
        assert!(matches!(
            ev.value_of(&"20 [°C] < 300 [K]".into(), &s),
            Err(EvalError::Dimension(_))
        ));
        assert_eq!(
            ev.value_of(&"20 [°C] < 30 [°C]".into(), &s)
                .unwrap()
                .truth(),
            Some(true)
        );
    }

    /// The left side is in kg, W, s and so on; what is on the right goes there, also in products.
    #[test]
    fn two_units_of_one_dimension_are_converted() {
        let ev = Evaluator::empty();
        let s = scope(&[
            ("load", n(1.0, "kg")),
            ("limit", n(500.0, "g")),
            ("way", n(36.0, "km")),
            ("time", n(1.0, "h")),
            ("step", n(20.0, "m")),
            ("tick", n(1.0, "s")),
            ("share", n(40.0, "%")),
            ("cold", n(20.0, "°C")),
            ("part", n(0.5, "")),
        ]);
        for (text, value) in [
            ("load + limit", 1.5),
            ("load + limit + 1.0", 2.5),
            ("(if load > limit ? load else limit)", 1.0),
            ("(if load < limit ? load else limit)", 0.5),
            ("min(load, limit)", 0.5),
            ("load / load + load / limit", 3.0),
            ("load * part + limit", 1.0),
            ("load + part", 1.5),
            ("part + share", 0.9),
            ("way / time - step / tick", -36.0),
        ] {
            let found = ev.value_of(&text.into(), &s).unwrap().as_f64();
            assert_eq!(found, Some(value), "{text}");
        }
        for (text, truth) in [
            ("load / limit <= 1.9", false),
            ("2.1 >= load / limit", true),
            ("way / time < step / tick", true),
            ("load * share < 0.5 * limit", false),
            ("share <= 50", true),
            ("-share <= -50", false),
            ("cold - 5 < 20 [°C]", true),
        ] {
            let found = ev.value_of(&text.into(), &s).unwrap().truth();
            assert_eq!(found, Some(truth), "{text}");
        }
        for text in ["cold + 1 < 300 [K]", "if load > limit ? load else time"] {
            let found = ev.value_of(&text.into(), &s);
            assert!(matches!(found, Err(EvalError::Dimension(_))), "{text}");
        }
    }

    #[test]
    fn unknowns_are_three_valued_never_guessed() {
        let ev = Evaluator::empty();
        let s = scope(&[
            (
                "measured",
                Value::unknown_number(Some("W"), "evidence without a value"),
            ),
            ("limit", n(100.0, "W")),
            ("flag", Value::Bool(Some(false), vec![])),
        ]);
        let v = ev.value_of(&"measured <= limit".into(), &s).unwrap();
        assert_eq!(v.truth(), None);
        assert!(v.reasons()[0].contains("evidence"));
        // Kleene: false and unknown = false; true or unknown = true.
        assert_eq!(
            ev.value_of(&"flag and measured <= limit".into(), &s)
                .unwrap()
                .truth(),
            Some(false)
        );
        assert_eq!(
            ev.value_of(&"not flag or measured <= limit".into(), &s)
                .unwrap()
                .truth(),
            Some(true)
        );
        // A dimension error is reported even when the value is unknown.
        assert!(matches!(
            ev.value_of(&"measured <= 3 [s]".into(), &s),
            Err(EvalError::Dimension(_))
        ));
        assert!(matches!(
            ev.value_of(&"missing > 0".into(), &s),
            Err(EvalError::Unresolved(_))
        ));
    }

    #[test]
    fn calcs_are_called_with_locals_nesting_and_library_functions() {
        let model = Model::new(vec![Package {
            name: "P".into(),
            members: vec![
                PackageMember::CalcDef(CalcDef {
                    name: "runtime".into(),
                    params: vec![
                        sysml_ir::CalcParam {
                            name: "energy".into(),
                            type_name: "Real".into(),
                            ..Default::default()
                        },
                        sysml_ir::CalcParam {
                            name: "power".into(),
                            type_name: "Real".into(),
                            ..Default::default()
                        },
                    ],
                    locals: vec![sysml_ir::CalcLocal {
                        name: "r".into(),
                        expr: "energy / power".into(),
                    }],
                    return_name: "result".into(),
                    return_type: "Real".into(),
                    result_expr: "r".into(),
                    ..Default::default()
                }),
                PackageMember::CalcDef(CalcDef {
                    name: "twice".into(),
                    params: vec![sysml_ir::CalcParam {
                        name: "x".into(),
                        type_name: "Real".into(),
                        ..Default::default()
                    }],
                    result_expr: "runtime(x, 1) * 2 + 1 / 2".into(),
                    ..Default::default()
                }),
                PackageMember::CalcDef(CalcDef {
                    name: "scaled".into(),
                    params: vec![
                        sysml_ir::CalcParam {
                            name: "x".into(),
                            ..Default::default()
                        },
                        sysml_ir::CalcParam {
                            name: "by".into(),
                            value: Some("x + 1".into()),
                            ..Default::default()
                        },
                    ],
                    result_expr: "x * by".into(),
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);
        let ev = Evaluator::new(&model);
        let s = scope(&[
            ("e", n(3600.0, "J")),
            ("p", n(100.0, "W")),
            ("tMin", n(30.0, "s")),
        ]);
        assert_eq!(
            ev.value_of(&"runtime(e, p) >= tMin".into(), &s)
                .unwrap()
                .truth(),
            Some(true)
        );
        // The calc result carries J / W = s; comparing it with W is a dimension error.
        assert!(matches!(
            ev.value_of(&"runtime(e, p) >= p".into(), &s),
            Err(EvalError::Dimension(_))
        ));
        assert_eq!(
            ev.value_of(&"twice(5.0)".into(), &s).unwrap().as_f64(),
            Some(10.5)
        );
        // A parameter with a value of its own can be left out.
        let result = |call: &str| ev.value_of(&call.into(), &s);
        assert_eq!(result("scaled(3)").unwrap().as_f64(), Some(12.0));
        assert_eq!(result("scaled(3, 5)").unwrap().as_f64(), Some(15.0));
        for wrong in ["scaled()", "scaled(1, 2, 3)", "twice()"] {
            assert!(matches!(result(wrong), Err(EvalError::Call(_))), "{wrong}");
        }
        // The functions of the library that a calc can call.
        for (src, value) in [
            ("RealFunctions::max(e, 1 [kJ])", 3600.0),
            ("RealFunctions::min(1, 2)", 1.0),
            (
                "RealFunctions::floor(7 / 2) + RealFunctions::round(0.6)",
                4.0,
            ),
            ("RealFunctions::sqrt(RealFunctions::abs(-16))", 4.0),
        ] {
            assert_eq!(
                ev.value_of(&src.into(), &s).unwrap().as_f64(),
                Some(value),
                "{src}"
            );
        }
        assert!(matches!(
            ev.value_of(&"runtime(e)".into(), &s),
            Err(EvalError::Call(_))
        ));
        assert!(matches!(
            ev.value_of(&"nope(e)".into(), &s),
            Err(EvalError::Call(_))
        ));
    }

    #[test]
    fn requirement_scope_resolves_inherited_redefined_and_tbd() {
        let base = RequirementDef {
            name: "Base".into(),
            attributes: vec![AttributeUsage {
                name: Some("limit".into()),
                value: Some("100.0".into()),
                unit: Some("W".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let derived = RequirementDef {
            name: "Derived".into(),
            specializes: vec!["Base".into()],
            attributes: vec![
                AttributeUsage {
                    redefines: vec!["limit".into()],
                    value: Some("80.0".into()),
                    ..Default::default()
                },
                AttributeUsage {
                    name: Some("measured".into()),
                    unit: Some("W".into()),
                    is_evidence: true,
                    ..Default::default()
                },
                AttributeUsage {
                    name: Some("margin".into()),
                    value: Some("limit - 10".into()),
                    unit: Some("W".into()),
                    ..Default::default()
                },
            ],
            require_constraints: vec!["measured <= limit".into()],
            ..Default::default()
        };
        let model = Model::new(vec![Package {
            name: "R".into(),
            members: vec![
                PackageMember::RequirementDef(base),
                PackageMember::RequirementDef(derived),
            ],
            ..Default::default()
        }]);
        let req = match &model.packages[0].members[1] {
            PackageMember::RequirementDef(r) => r,
            _ => unreachable!(),
        };
        let ev = Evaluator::new(&model);
        let mut scope = RequirementScope::new(&model, req);
        let o = evaluate_constraint(&ev, &"measured <= limit".into(), &scope);
        assert_eq!(o.verdict, Verdict::Unknown);
        assert!(o.reasons[0].contains("evidence"));
        assert_eq!(scope.unit_of("limit").as_deref(), Some("W"));
        assert_eq!(
            evaluate_constraint(&ev, &"margin == 70".into(), &scope).verdict,
            Verdict::Pass
        );
        scope.set("measured", 90.0);
        assert_eq!(
            evaluate_constraint(&ev, &"measured <= limit".into(), &scope).verdict,
            Verdict::Fail
        );
        scope.set("measured", 80.0);
        assert_eq!(
            evaluate_constraint(&ev, &"measured <= limit".into(), &scope).verdict,
            Verdict::Pass
        );
        assert_eq!(
            evaluate_constraint(&ev, &"measured <= 3 [s]".into(), &scope).verdict,
            Verdict::Error
        );
    }
}
