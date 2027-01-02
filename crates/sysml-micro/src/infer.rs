//! The unit of a formula, and what is wrong with it: other quantities compared, unknown names,
//! calls that do not fit the `calc`.

use std::collections::{BTreeMap, BTreeSet};

use sysml_core::units::{check_unit, unit_mismatch, Dim, DimKind, DimVal, Unit, UnitCheck};
use sysml_ir::expr::{BinOp, Expr};
use sysml_ir::Formula;

use crate::check_exprs::number_in;
use crate::check_types::SymIndex;
use crate::diag::MicroDiagnostic;
use crate::expr_text::text_of;

/// The units of what a `calc` takes and gives.
#[derive(Debug, Clone, Default)]
pub(crate) struct CalcSig {
    pub params: Vec<(String, String)>,
    pub returns: String,
}

/// By the name of the `calc`.
pub(crate) type CalcSigs = BTreeMap<String, CalcSig>;

/// The unit that `text` names; none (`""`) is any.
pub(crate) fn unit_named(text: Option<&str>) -> DimVal<'_> {
    match text.map(str::trim).filter(|s| !s.is_empty()) {
        Some(unit) => DimVal::from_unit(unit),
        None => DimVal::WILDCARD,
    }
}

/// What the names in a formula mean.
#[derive(Default)]
pub(crate) struct Env<'a> {
    pub values: BTreeMap<String, DimVal<'a>>,
    /// The names among `values` that are true or false.
    pub truths: BTreeSet<String>,
    /// Parts whose values can be read: `h.power` with `("h", "Heater")`, and also `power` alone.
    pub parts: Vec<(&'a str, &'a str)>,
}

impl<'a> Env<'a> {
    pub fn unit_of(&self, idx: &SymIndex<'a>, path: &[String]) -> Option<DimVal<'a>> {
        if let Some(known) = self.values.get(&path.join(".")) {
            return Some(*known);
        }
        if matches!(path, [name] if idx.is_choice(name)) {
            return Some(DimVal::WILDCARD);
        }
        self.in_parts(path, |part, inner| idx.value_unit(part, inner))
            .map(|u| unit_named(Some(u)))
    }

    fn is_truth(&self, idx: &SymIndex<'a>, path: &[String]) -> bool {
        self.truths.contains(&path.join("."))
            || self.in_parts(path, |part, inner| idx.value_type(part, inner)) == Some("Boolean")
    }

    /// What `find` gives for the first part that has the value at `path`.
    fn in_parts<T>(
        &self,
        path: &[String],
        find: impl Fn(&'a str, &[String]) -> Option<T>,
    ) -> Option<T> {
        self.parts.iter().find_map(|(name, part)| {
            let inner = match path {
                [first, rest @ ..] if first == name && !rest.is_empty() => rest,
                all => all,
            };
            find(part, inner)
        })
    }
}

/// The unit of `expr`; what is wrong in it was told before.
pub(crate) fn unit_in<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    env: &Env<'a>,
    expr: &'a Expr,
) -> DimVal<'a> {
    let mut infer = Infer {
        idx,
        calcs,
        env,
        code: "",
        elem: "",
        diags: &mut Vec::new(),
    };
    infer.unit(expr)
}

/// Reads one formula of `elem`; what is wrong goes to `diags` with `code`.
pub(crate) struct Infer<'i, 'a> {
    pub idx: &'i SymIndex<'a>,
    pub calcs: &'a CalcSigs,
    pub env: &'i Env<'a>,
    pub code: &'i str,
    pub elem: &'i str,
    pub diags: &'i mut Vec<MicroDiagnostic>,
}

impl<'a> Infer<'_, 'a> {
    /// The unit of `formula`; one that cannot be read is an error.
    pub fn formula(&mut self, formula: &'a Formula) -> DimVal<'a> {
        match formula.tree() {
            Ok(tree) => {
                let before = self.diags.len();
                let unit = self.unit(tree);
                for d in &mut self.diags[before..] {
                    if !d.problem.contains(formula.as_str()) {
                        d.problem += &format!(", in `{}`", formula.as_str());
                    }
                }
                unit
            }
            Err(e) => {
                self.error(
                    "bad_expression_syntax",
                    format!("`{}` cannot be read: {e}", formula.as_str()),
                    "use numbers with units, names, + - * /, comparisons, and, or, not, if/then/else, and calls",
                );
                DimVal::UNKNOWN
            }
        }
    }

    /// Reads `formula`, which has to be true or false.
    pub fn condition(&mut self, formula: &'a Formula) {
        let before = self.diags.len();
        self.formula(formula);
        let is_condition = formula.tree().is_ok_and(|tree| self.is_truth(tree));
        if self.diags.len() == before && !is_condition {
            self.error(
                "not_a_condition",
                format!("`{}` is a value, not true or false", formula.as_str()),
                "compare it with something: `power > 3.0`",
            );
        }
    }

    fn is_truth(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Bool(_) => true,
            Expr::Not(e) => self.is_truth(e),
            Expr::If(_, t, e) => self.is_truth(t) && self.is_truth(e),
            Expr::Bin(BinOp::And | BinOp::Or, l, r) => self.is_truth(l) && self.is_truth(r),
            Expr::Bin(op, ..) => !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div),
            Expr::Ref(path) => self.env.is_truth(self.idx, path),
            _ => false,
        }
    }

    pub fn error(&mut self, code: &str, problem: String, fix: impl Into<String>) {
        let d = MicroDiagnostic::error(code, self.elem, problem, fix);
        self.diags.push(d);
    }

    /// An error unless the two sides are the same quantity.
    pub fn same(&mut self, op: &str, l: (&str, DimVal<'a>), r: (&str, DimVal<'a>)) {
        if let Some(why) = unit_mismatch(op, l.0, l.1, r.0, r.1) {
            let code = self.code;
            let why = why.as_str().replace('\n', "; ");
            self.error(
                code,
                why,
                "use values of the same SI dimension on both sides",
            );
        }
    }

    /// The unit of `expr`, which has to be true or false; else `say` gives the problem and the fix.
    fn truth(
        &mut self,
        expr: &'a Expr,
        say: impl FnOnce(String) -> (String, String),
    ) -> DimVal<'a> {
        let before = self.diags.len();
        let unit = self.unit(expr);
        let is_known = self.diags.len() == before && unit.kind != DimKind::Unknown;
        if is_known && !self.is_truth(expr) {
            let (problem, fix) = say(text_of(expr));
            self.error("not_a_condition", problem, fix);
        }
        unit
    }

    /// An error if `expr` is true or false where `user` needs a number.
    fn number(&mut self, user: &str, expr: &Expr) {
        if self.is_truth(expr) {
            let of = text_of(expr);
            self.error(
                "truth_as_number",
                format!("`{of}` is true or false, and {user} needs a number"),
                format!("say which numbers it stands for: `(if {of} then 1.0 else 0.0)`"),
            );
        }
    }

    /// The one of the two that is true or false, where the other is known and is not.
    fn truth_beside_other<'e>(
        &self,
        l: (&'e Expr, DimVal),
        r: (&'e Expr, DimVal),
    ) -> Option<(&'e Expr, &'e Expr)> {
        let is_other =
            |(expr, unit): (&Expr, DimVal)| unit.kind != DimKind::Unknown && !self.is_truth(expr);
        match (self.is_truth(l.0), self.is_truth(r.0)) {
            (true, false) if is_other(r) => Some((l.0, r.0)),
            (false, true) if is_other(l) => Some((r.0, l.0)),
            _ => None,
        }
    }

    /// An error if only one branch of an `if` is true or false: either may be the wrong one.
    fn same_branches(&mut self, then: (&Expr, DimVal), other: (&Expr, DimVal)) {
        if let Some((truth, value)) = self.truth_beside_other(then, other) {
            let (truth, value) = (text_of(truth), text_of(value));
            self.error(
                "truth_as_number",
                format!("in one `if`, `{truth}` is true or false and `{value}` is a value"),
                "give both branches a value, or make both true or false, such as `power > 3.0`",
            );
        }
    }

    pub fn unit(&mut self, expr: &'a Expr) -> DimVal<'a> {
        match expr {
            Expr::Num { .. } | Expr::Bool(_) | Expr::Str(_) => DimVal::WILDCARD,
            Expr::WithUnit(e, unit) => {
                self.unit(e);
                self.number("a unit", e);
                self.known_unit(unit);
                unit_named(Some(unit))
            }
            Expr::Ref(path) => self.name(path),
            Expr::Neg(e) => {
                self.number("`-`", e);
                self.unit(e)
            }
            Expr::Not(e) => self.truth(e, |of| {
                (
                    format!("`not {of}` is not of something true or false"),
                    format!("put what `not` is of in brackets: `not ({of} > 3.0)`"),
                )
            }),
            Expr::If(c, t, e) => {
                self.truth(c, |of| {
                    (
                        format!("`{of}` after `if` is a value, not true or false"),
                        format!("compare it with something: `if {of} > 3.0 then`"),
                    )
                });
                let (then, other) = (self.unit(t), self.unit(e));
                self.same("if/else", (&text_of(t), then), (&text_of(e), other));
                self.same_branches((t, then), (e, other));
                then.add(other)
            }
            Expr::Call(name, args) => self.call(name, args),
            Expr::Bin(op, l, r) => self.binary(*op, l, r, expr),
            Expr::Range(a, b) => {
                self.unit(a);
                self.unit(b)
            }
            Expr::New(..) => DimVal::UNKNOWN,
        }
    }

    fn known_unit(&mut self, unit: &str) {
        let (problem, fix) = match check_unit(unit) {
            UnitCheck::Ok(_) | UnitCheck::BareOne => return,
            UnitCheck::NotInOmg(def) => (
                format!("unit `{unit}` is not in the OMG SI library"),
                format!("use `{}` and convert the value", def.use_instead),
            ),
            UnitCheck::Unknown => (
                format!("unknown unit symbol `{unit}`"),
                "use an SI unit such as `m`, `kg`, `s`, `W`, `V`, `K`".into(),
            ),
        };
        self.error("bad_unit_symbol", problem, fix);
    }

    fn name(&mut self, path: &[String]) -> DimVal<'a> {
        if let Some(unit) = self.env.unit_of(self.idx, path) {
            return unit;
        }
        let name = path.join(".");
        let fix = match self.idx.choice_meant(&name) {
            Some(choice) => format!("did you mean `{choice}`?"),
            None => "declare the attribute on the requirement/subject or fix the spelling".into(),
        };
        let problem = format!("unknown field `{name}` referenced in expression");
        self.error("bad_constraint_field", problem, fix);
        DimVal::UNKNOWN
    }

    fn binary(&mut self, op: BinOp, l: &'a Expr, r: &'a Expr, whole: &Expr) -> DimVal<'a> {
        let (left, right) = (self.unit(l), self.unit(r));
        let user = format!("`{}`", op.symbol());
        match op {
            BinOp::And | BinOp::Or => {}
            BinOp::Eq | BinOp::Ne => {
                if let Some((truth, _)) = self.truth_beside_other((l, left), (r, right)) {
                    self.number(&user, truth);
                }
            }
            _ => [l, r].iter().for_each(|e| self.number(&user, e)),
        }
        match op {
            BinOp::Mul => left.mul(right),
            BinOp::Div => {
                if is_whole_number(l) && is_whole_number(r) {
                    let quotient = text_of(whole);
                    self.error(
                        "integer_division",
                        format!("`{quotient}` divides whole numbers, which drops the remainder"),
                        "write one of them with a decimal point: `1.0 / 2.0`",
                    );
                }
                left.div(right)
            }
            BinOp::And | BinOp::Or => DimVal::WILDCARD,
            BinOp::Add | BinOp::Sub => {
                self.same(op.symbol(), (&text_of(l), left), (&text_of(r), right));
                left.add(right)
            }
            _ => {
                self.same(op.symbol(), (&text_of(l), left), (&text_of(r), right));
                DimVal::WILDCARD
            }
        }
    }

    fn call(&mut self, name: &str, args: &'a [Expr]) -> DimVal<'a> {
        if name == "budget" {
            self.error(
                "budget_outside_bind",
                "`budget(...)` stands only in the `bind` of a `satisfy`".into(),
                "put the sum in a requirement: `satisfy PowerLimit id: \"R-1\" (bind total = budget(power))`",
            );
            return DimVal::UNKNOWN;
        }
        let units: Vec<DimVal> = args.iter().map(|a| self.unit(a)).collect();
        let user = format!("`{name}`");
        args.iter().for_each(|a| self.number(&user, a));
        let short = crate::wasm_math::called_name(name);
        if let Some(sig) = self.calcs.get(name).or_else(|| self.calcs.get(short)) {
            return self.calc_call(name, sig, args, &units);
        }
        if !crate::wasm_math::is_builtin_math(short, args.len()) {
            self.error(
                "opaque_call_in_calc",
                format!("call to unmodeled function `{name}`"),
                "declare a `calc` with that name inside the model",
            );
            return DimVal::UNKNOWN;
        }
        if matches!(short, "min" | "max" | "clamp" | "atan2") {
            for (arg, unit) in args.iter().zip(&units).skip(1) {
                self.same(
                    short,
                    (&text_of(&args[0]), units[0]),
                    (&text_of(arg), *unit),
                );
            }
        }
        math_unit(short, args, &units)
    }

    fn calc_call(
        &mut self,
        name: &str,
        sig: &'a CalcSig,
        args: &'a [Expr],
        units: &[DimVal<'a>],
    ) -> DimVal<'a> {
        if args.len() != sig.params.len() {
            self.error(
                "bad_call_count",
                format!(
                    "`{name}` takes {} values and is called with {}",
                    sig.params.len(),
                    args.len()
                ),
                format!("call `{name}({})`", signature(sig)),
            );
        }
        for ((param, declared), (arg, unit)) in sig.params.iter().zip(args.iter().zip(units)) {
            let declared = unit_named(Some(declared));
            if let Some(why) = unit_mismatch("=", param, declared, &text_of(arg), *unit) {
                self.error(
                    "bad_call_unit",
                    format!("call of `{name}`: {}", why.as_str().replace('\n', "; ")),
                    format!("call `{name}({})`", signature(sig)),
                );
            }
        }
        unit_named(Some(&sig.returns))
    }
}

fn signature(sig: &CalcSig) -> String {
    let params = sig
        .params
        .iter()
        .map(|(name, unit)| format!("{name}: {unit}"));
    params.collect::<Vec<_>>().join(", ")
}

fn is_whole_number(expr: &Expr) -> bool {
    match expr {
        Expr::Num { text, .. } => text.bytes().all(|b| b.is_ascii_digit()),
        Expr::Neg(e) => is_whole_number(e),
        Expr::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul, l, r) => {
            is_whole_number(l) && is_whole_number(r)
        }
        _ => false,
    }
}

/// The unit of what a function that comes with the language gives.
pub(crate) fn math_unit<'a>(name: &str, args: &[Expr], units: &[DimVal<'a>]) -> DimVal<'a> {
    let first = units.first().copied().unwrap_or(DimVal::UNKNOWN);
    match name {
        "abs" | "floor" | "ceil" | "trunc" | "nearest" | "round" | "copysign" => first,
        "min" | "max" | "clamp" => units.iter().fold(first, |all, u| all.add(*u)),
        "sqrt" => root(first),
        "pow" => match args.get(1).and_then(number_in) {
            Some(exponent) => power(first, exponent),
            None => DimVal::UNKNOWN,
        },
        // A plain number, which fits beside anything.
        _ => DimVal::WILDCARD,
    }
}

fn root<'a>(of: DimVal<'a>) -> DimVal<'a> {
    let Dim(exponents) = of.unit.dim;
    if of.kind != DimKind::Known {
        return of;
    }
    if exponents.iter().any(|e| e % 2 != 0) {
        return DimVal::UNKNOWN;
    }
    DimVal::known(Unit {
        dim: Dim(exponents.map(|e| e / 2)),
        scale: of.unit.scale.map(f64::sqrt),
    })
}

fn power<'a>(of: DimVal<'a>, exponent: f64) -> DimVal<'a> {
    match of.kind {
        DimKind::Known if exponent.fract() == 0.0 && exponent.abs() <= 6.0 => {
            DimVal::known(of.unit.powi(exponent as i8))
        }
        DimKind::Known => DimVal::UNKNOWN,
        _ => of,
    }
}
