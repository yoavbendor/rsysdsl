//! Units in the formulas of constraints, guards, calcs and actions, which are written in Rust.
//!
//! One walk over a formula finds the unit of each part of it. Where the two sides of a sum, a
//! comparison or an assignment can be in different units, the right one is converted into the unit
//! of the left one, as SysML does with quantities; `sysml_core::one_unit` holds the code that runs.
//! Different dimensions, and units that no factor converts, are compile errors.
//!
//! The walk marks the places in the formula ([`in_unit`] reads the mark). The SysML text is that of
//! the formula as it was written.

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use std::cell::RefCell;
use std::collections::BTreeMap;
use syn::spanned::Spanned;
use syn::visit_mut::{self, VisitMut};
use syn::{
    parse_quote, parse_quote_spanned, BinOp, Block, Expr, ExprCall, FnArg, Lit, Member, Pat, Path,
    Signature, Stmt, Type, UnOp,
};

use sysml_core::units::{unit_mismatch, DimVal};

use crate::action_fn::action_marker_path;
use crate::expr_transpile::{calc_marker_path, quantity_parts};
use crate::field_names::Roots;
use crate::units_check::measure_unit;
use crate::util::is_quantity_type;

// ---------------------------------------------------------------------------------------------
// The mark, and what it becomes
// ---------------------------------------------------------------------------------------------

const MARK: &str = "__sysml_in_unit";

/// `of`, to be converted by `how`, a `Conversion`.
fn mark(of: &mut Expr, how: TokenStream) {
    let mark = syn::Ident::new(MARK, Span::call_site());
    *of = parse_quote!(#mark(#of, #how));
}

/// The expression, and the conversion it was marked with.
pub fn marked(e: &Expr) -> (&Expr, Option<&Expr>) {
    match e {
        Expr::Call(ExprCall { func, args, .. }) if matches!(&**func, Expr::Path(p) if p.path.is_ident(MARK)) => {
            (&args[0], Some(&args[1]))
        }
        e => (e, None),
    }
}

/// The code of a value that was marked with `how`.
pub fn in_unit(value: TokenStream, how: Option<&Expr>) -> TokenStream {
    match how {
        Some(how) => converted(how, quote!(of(#value, CONVERSION))),
        None => value,
    }
}

/// `left == right`, of which the right side was marked with `how`.
pub fn equal(left: &TokenStream, right: &TokenStream, how: &Expr) -> TokenStream {
    converted(how, quote!(equal(&(#left), &(#right), CONVERSION)))
}

fn converted(how: &Expr, call: TokenStream) -> TokenStream {
    let units = quote!(::sysml_dsl::core_contracts::one_unit);
    quote_spanned! {how.span()=> {
        const CONVERSION: #units::Conversion = #how;
        #units::InUnit::<{ CONVERSION.is_needed() }>::#call
    }}
}

/// Turns the marks in the body of a function into code.
struct Convert;

impl VisitMut for Convert {
    fn visit_expr_mut(&mut self, e: &mut Expr) {
        if let Some(code) = code_of(e) {
            *e = Expr::Block(parse_quote!(#code));
        }
        visit_mut::visit_expr_mut(self, e);
    }
}

fn code_of(e: &Expr) -> Option<TokenStream> {
    if let Expr::Binary(b) = e {
        let (left, (right, how)) = (&b.left, marked(&b.right));
        let is = equal(&quote!(#left), &quote!(#right), how?);
        return match b.op {
            BinOp::Eq(_) => Some(is),
            BinOp::Ne(_) => Some(quote!({ !#is })),
            _ => None,
        };
    }
    let (value, how) = marked(e);
    Some(in_unit(quote!(#value), Some(how?)))
}

// ---------------------------------------------------------------------------------------------
// The walk
// ---------------------------------------------------------------------------------------------

/// How the units are known: at once, or by a constant that the compiler evaluates later.
trait Units {
    type Unit: Clone;
    fn leaf(&self, e: &Expr) -> Self::Unit;
    fn known(&self, unit: &str) -> Self::Unit;
    /// Of a literal: it takes the unit of the other side.
    fn literal(&self) -> Self::Unit;
    fn unknown(&self) -> Self::Unit;
    /// The unit of what the calc returns for `args`.
    fn call(&self, calc: &Path, args: Vec<Self::Unit>) -> Self::Unit;
    fn mul(&self, a: Self::Unit, b: Self::Unit) -> Self::Unit;
    fn div(&self, a: Self::Unit, b: Self::Unit) -> Self::Unit;
    fn add(&self, a: Self::Unit, b: Self::Unit) -> Self::Unit;
    /// The `Conversion` of the right side of `op` into the unit of the left one, or `None` if
    /// none can be needed. An error if there is no way.
    fn conversion(
        &self,
        op: &str,
        at: &Expr,
        left: (&Expr, &Self::Unit),
        right: (&Expr, &Self::Unit),
    ) -> syn::Result<Option<TokenStream>>;
}

/// The source text of an expression, for errors.
fn render(e: &Expr) -> String {
    quote!(#e)
        .to_string()
        .replace(" . ", ".")
        .replace("( ", "(")
        .replace(" )", ")")
}

fn walk<U: Units>(e: &mut Expr, units: &U) -> syn::Result<U::Unit> {
    let written = e.clone();
    Ok(match e {
        Expr::Paren(p) => walk(&mut p.expr, units)?,
        Expr::Group(g) => walk(&mut g.expr, units)?,
        Expr::Lit(l) => match &l.lit {
            Lit::Int(_) | Lit::Float(_) => units.literal(),
            _ => units.unknown(),
        },
        Expr::Path(_) | Expr::Field(_) => units.leaf(e),
        Expr::Call(c) => call(&written, c, units)?,
        Expr::Cast(c) => walk(&mut c.expr, units)?,
        Expr::Index(i) => walk(&mut i.expr, units)?,
        Expr::MethodCall(m) => method(&written, m, units)?,
        Expr::Unary(u) => {
            let of = walk(&mut u.expr, units)?;
            match u.op {
                UnOp::Neg(_) => of,
                _ => units.unknown(),
            }
        }
        Expr::Binary(b) => binary(&written, b, units)?,
        Expr::If(choice) => either(&written, choice, units)?,
        _ => units.unknown(),
    })
}

/// Marks `right` if it can be in another unit than `left`.
fn convert<U: Units>(
    units: &U,
    op: &str,
    at: &Expr,
    left: (&Expr, &U::Unit),
    right: (&mut Expr, &U::Unit),
) -> syn::Result<()> {
    let written = match at {
        Expr::Binary(b) => (*b.right).clone(),
        _ => right.0.clone(),
    };
    if let Some(how) = units.conversion(op, at, left, (&written, right.1))? {
        mark(right.0, how);
    }
    Ok(())
}

fn call<U: Units>(at: &Expr, c: &mut ExprCall, units: &U) -> syn::Result<U::Unit> {
    if let Expr::Call(written) = at {
        if let Some((_, unit)) = quantity_parts(written)? {
            let unit = unit.value();
            walk(&mut c.args[0], units)?;
            return Ok(units.known(&unit));
        }
    }
    let args = c.args.iter_mut().map(|arg| walk(arg, units));
    let args = args.collect::<syn::Result<_>>()?;
    Ok(match &*c.func {
        Expr::Path(calc) => units.call(&calc.path, args),
        _ => units.unknown(),
    })
}

fn binary<U: Units>(at: &Expr, b: &mut syn::ExprBinary, units: &U) -> syn::Result<U::Unit> {
    let written = b.left.clone();
    let (left, right) = (walk(&mut b.left, units)?, walk(&mut b.right, units)?);
    let op = match b.op {
        BinOp::Mul(_) => return Ok(units.mul(left, right)),
        BinOp::Div(_) => return Ok(units.div(left, right)),
        BinOp::Add(_) => "+",
        BinOp::Sub(_) => "-",
        BinOp::Lt(_) => "<",
        BinOp::Le(_) => "<=",
        BinOp::Gt(_) => ">",
        BinOp::Ge(_) => ">=",
        BinOp::Eq(_) => "==",
        BinOp::Ne(_) => "!=",
        _ => return Ok(units.unknown()),
    };
    convert(units, op, at, (&written, &left), (&mut b.right, &right))?;
    Ok(match b.op {
        BinOp::Add(_) | BinOp::Sub(_) => units.add(left, right),
        _ => units.unknown(),
    })
}

/// The second branch of an `if` goes into the unit of the first one.
fn either<U: Units>(at: &Expr, choice: &mut syn::ExprIf, units: &U) -> syn::Result<U::Unit> {
    walk(&mut choice.cond, units)?;
    let otherwise = match choice.else_branch.as_mut().map(|(_, e)| &mut **e) {
        Some(Expr::Block(b)) => single_expr(&mut b.block),
        other => other,
    };
    let (Some(then), Some(otherwise)) = (single_expr(&mut choice.then_branch), otherwise) else {
        return Ok(units.unknown());
    };
    let written = then.clone();
    let (left, right) = (walk(then, units)?, walk(otherwise, units)?);
    convert(units, "if/else", at, (&written, &left), (otherwise, &right))?;
    Ok(units.add(left, right))
}

/// `a.max(b)` compares, `a.abs()` keeps the unit, `a.powi(2)` is `a * a`; others are not known.
fn method<U: Units>(at: &Expr, m: &mut syn::ExprMethodCall, units: &U) -> syn::Result<U::Unit> {
    let written = m.receiver.clone();
    let mut of = walk(&mut m.receiver, units)?;
    let name = m.method.to_string();
    let compares = matches!(name.as_str(), "min" | "max" | "clamp");
    for arg in &mut m.args {
        let unit = walk(arg, units)?;
        if compares {
            convert(units, &name, at, (&written, &of), (arg, &unit))?;
            of = units.add(of, unit);
        }
    }
    Ok(match (name.as_str(), m.args.first()) {
        ("value" | "abs" | "floor" | "ceil" | "round" | "min" | "max" | "clamp", _) => of,
        ("powi", Some(Expr::Lit(l))) => match &l.lit {
            Lit::Int(n) if n.base10_digits() == "2" => units.mul(of.clone(), of),
            _ => units.unknown(),
        },
        _ => units.unknown(),
    })
}

fn single_expr(block: &mut Block) -> Option<&mut Expr> {
    match block.stmts.as_mut_slice() {
        [Stmt::Expr(e, None)] => Some(e),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Constraints: the units of the requirement's own attributes
// ---------------------------------------------------------------------------------------------

/// Rust field name -> declared unit (`""`: none).
struct Declared<'a>(&'a BTreeMap<String, String>);

fn unit(symbol: &str) -> DimVal<'static> {
    DimVal::from_unit(Box::leak(symbol.to_string().into_boxed_str()))
}

impl Units for Declared<'_> {
    type Unit = DimVal<'static>;

    fn leaf(&self, e: &Expr) -> DimVal<'static> {
        let name = match e {
            Expr::Path(p) => p.path.get_ident(),
            Expr::Field(f) => match (&*f.base, &f.member) {
                (Expr::Path(root), Member::Named(m)) if root.path.is_ident("self") => Some(m),
                _ => None,
            },
            _ => None,
        };
        let declared = name.and_then(|n| self.0.get(&n.to_string()));
        declared.map_or(DimVal::UNKNOWN, |u| unit(u))
    }
    fn known(&self, symbol: &str) -> DimVal<'static> {
        unit(symbol)
    }
    fn literal(&self) -> DimVal<'static> {
        DimVal::WILDCARD
    }
    fn unknown(&self) -> DimVal<'static> {
        DimVal::UNKNOWN
    }
    fn call(&self, _: &Path, _: Vec<DimVal<'static>>) -> DimVal<'static> {
        DimVal::UNKNOWN
    }
    fn mul(&self, a: DimVal<'static>, b: DimVal<'static>) -> DimVal<'static> {
        a.mul(b)
    }
    fn div(&self, a: DimVal<'static>, b: DimVal<'static>) -> DimVal<'static> {
        a.div(b)
    }
    fn add(&self, a: DimVal<'static>, b: DimVal<'static>) -> DimVal<'static> {
        a.add(b)
    }
    fn conversion(
        &self,
        op: &str,
        at: &Expr,
        (left, to): (&Expr, &DimVal<'static>),
        (right, from): (&Expr, &DimVal<'static>),
    ) -> syn::Result<Option<TokenStream>> {
        if let Some(why) = unit_mismatch(op, &render(left), *to, &render(right), *from) {
            return Err(syn::Error::new_spanned(at, why.as_str()));
        }
        let scales = from.unit.scale.zip(to.unit.scale);
        Ok(match scales.filter(|_| !to.same_scale(*from)) {
            Some((from, scale)) => {
                let (units, symbol) = (quote!(::sysml_dsl::core_contracts::one_unit), to.label);
                Some(quote!(#units::Conversion::by_scale(#from, #scale, #symbol)))
            }
            None => None,
        })
    }
}

/// The formula of a `#[sysml::require_constraint]` or `#[sysml::assume_constraint]`, marked.
pub fn constraint(formula: &Expr, units: &BTreeMap<String, String>) -> syn::Result<Expr> {
    let mut marked = formula.clone();
    walk(&mut marked, &Declared(units))?;
    Ok(marked)
}

// ---------------------------------------------------------------------------------------------
// Guards and bodies: the units are declared on other types, so constants compute with them
// ---------------------------------------------------------------------------------------------

/// A unit that a constant computes.
#[derive(Clone)]
struct Computed {
    code: TokenStream,
    kind: Kind,
    /// It depends on the units of the arguments, which only a call knows.
    is_passed: bool,
}

/// What is known of it here.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Unknown,
    Literal,
    /// That of one field.
    Declared,
    /// Perhaps the ratio of two units.
    Product,
}

/// What the names in scope stand for.
#[derive(Clone)]
enum Name {
    /// A value of a modeled type: its fields have units.
    Modeled(Path),
    /// A `let`: the unit of its value.
    Local(Computed),
}

#[derive(Default)]
struct Names {
    known: BTreeMap<String, Name>,
    /// The calc itself: the unit of its result is not known inside it.
    of: String,
    /// A calc: an `if` is a value there, not a step.
    returns: bool,
    /// What a call has to check, with the units of its arguments in `units`.
    checks: RefCell<Vec<TokenStream>>,
}

fn dim_val(rest: TokenStream, kind: Kind) -> Computed {
    let code = quote!(::sysml_dsl::core_contracts::units::DimVal::#rest);
    Computed {
        code,
        kind,
        is_passed: false,
    }
}

fn field(ty: &Path, path: &[String]) -> Computed {
    let core = quote!(::sysml_dsl::core_contracts);
    let symbol = quote!(#core::unit_at(&<#ty as #core::FieldNames>::ALL, &[#(#path),*]));
    dim_val(quote!(from_unit(#symbol)), Kind::Declared)
}

impl Units for Names {
    type Unit = Computed;

    fn leaf(&self, e: &Expr) -> Computed {
        // `servo.settings.kp`: the root, then the fields on the way.
        let (mut root, mut path) = (e, Vec::new());
        while let Expr::Field(f) = root {
            let Member::Named(m) = &f.member else {
                return self.unknown();
            };
            path.insert(0, m.to_string());
            root = &f.base;
        }
        let known = match root {
            Expr::Path(p) => p.path.get_ident().map(|n| self.known.get(&n.to_string())),
            _ => None,
        };
        match known.flatten() {
            Some(Name::Modeled(ty)) if !path.is_empty() => field(ty, &path),
            Some(Name::Local(unit)) if path.is_empty() => unit.clone(),
            _ => self.unknown(),
        }
    }
    fn known(&self, symbol: &str) -> Computed {
        dim_val(quote!(from_unit(#symbol)), Kind::Declared)
    }
    fn literal(&self) -> Computed {
        dim_val(quote!(WILDCARD), Kind::Literal)
    }
    fn unknown(&self) -> Computed {
        dim_val(quote!(UNKNOWN), Kind::Unknown)
    }
    fn call(&self, calc: &Path, args: Vec<Computed>) -> Computed {
        if calc.is_ident(&self.of) {
            return self.unknown();
        }
        self.result_of(&calc_marker_path(calc), &args)
    }
    fn mul(&self, a: Computed, b: Computed) -> Computed {
        match (a.kind, b.kind) {
            (Kind::Unknown, _) | (_, Kind::Unknown) => self.unknown(),
            (Kind::Literal, _) => b,
            (_, Kind::Literal) => a,
            _ => a.with(quote!(mul), b, Kind::Product),
        }
    }
    fn div(&self, a: Computed, b: Computed) -> Computed {
        match (a.kind, b.kind) {
            (Kind::Unknown, _) | (_, Kind::Unknown) => self.unknown(),
            (_, Kind::Literal) => a,
            _ => a.with(quote!(div), b, Kind::Product),
        }
    }
    fn add(&self, a: Computed, b: Computed) -> Computed {
        // A number that is passed has to be in the unit of what it is added to.
        let is_known =
            |x: &Computed| !x.is_passed && matches!(x.kind, Kind::Declared | Kind::Product);
        match (is_known(&a), is_known(&b)) {
            (true, _) if b.is_passed => return a,
            (_, true) if a.is_passed => return b,
            _ => {}
        }
        let kind = match (a.kind, b.kind) {
            // A literal says nothing about the unit of what it stands beside.
            (Kind::Unknown, Kind::Literal) | (Kind::Literal, Kind::Literal) => return a,
            (Kind::Unknown, _) => return b,
            (_, Kind::Unknown) if a.kind == Kind::Literal => return b,
            (_, Kind::Unknown) => return a,
            (Kind::Product, _) | (_, Kind::Product) => Kind::Product,
            _ => Kind::Declared,
        };
        a.with(quote!(add), b, kind)
    }
    fn conversion(
        &self,
        op: &str,
        at: &Expr,
        (left, to): (&Expr, &Computed),
        (right, from): (&Expr, &Computed),
    ) -> syn::Result<Option<TokenStream>> {
        match (to.kind, from.kind) {
            (Kind::Unknown, _) | (_, Kind::Unknown) => return Ok(None),
            // A literal takes the unit of the other side, unless that is a ratio.
            (Kind::Literal, k) | (k, Kind::Literal) if k != Kind::Product => return Ok(None),
            _ => {}
        }
        let (left, right) = (render(left), render(right));
        let is_passed = to.is_passed || from.is_passed;
        let (to, from) = (&to.code, &from.code);
        // An error points at the formula.
        let sides = quote_spanned!(at.span()=> #op, #left, #to, #right, #from);
        let units = quote_spanned!(at.span()=> ::sysml_dsl::core_contracts::one_unit);
        if is_passed {
            let check = quote_spanned!(at.span()=> #units::assert_one_unit(#sides););
            self.checks.borrow_mut().push(check);
            return Ok(None);
        }
        Ok(Some(
            quote_spanned!(at.span()=> #units::Conversion::between(#sides)),
        ))
    }
}

impl Computed {
    fn with(self, op: TokenStream, other: Self, kind: Kind) -> Self {
        let (a, b) = (self.code, other.code);
        Self {
            code: quote!((#a).#op(#b)),
            kind,
            is_passed: self.is_passed || other.is_passed,
        }
    }
}

/// `event` and `subject`, as expressions on transitions have them.
fn event_and_subject(roots: &Roots) -> Names {
    let mut names = Names::default();
    for (name, sysml) in [("event", "payload"), ("subject", "target")] {
        let modeled =
            (roots.type_of(sysml)).map(|ty| (name.to_string(), Name::Modeled(ty.clone())));
        names.known.extend(modeled);
    }
    names
}

/// The formula of a guard, a `when` or an argument, marked.
pub fn formula(formula: &Expr, roots: &Roots) -> syn::Result<Expr> {
    let mut marked = formula.clone();
    walk(&mut marked, &event_and_subject(roots))?;
    Ok(marked)
}

/// The formula of an `after`, marked, and the unit it is in.
pub fn time(formula: &Expr, roots: &Roots) -> syn::Result<(Expr, TokenStream)> {
    let names = event_and_subject(roots);
    let mut marked = formula.clone();
    let unit = walk(&mut marked, &names)?;
    let seconds: Expr = parse_quote!(seconds);
    let to = (&seconds, &names.known("s"));
    if let Some(how) = names.conversion("after", formula, to, (formula, &unit))? {
        mark(&mut marked, how);
    }
    Ok((marked, unit.code))
}

/// The code of the rate that the law `calc` returns, in the unit of `field` per second.
pub fn rate(value: TokenStream, calc: &Path, part: &Path, field: &syn::Ident) -> TokenStream {
    let names = Names::default();
    let per_second = names.div(self::field(part, &[field.to_string()]), names.known("s"));
    let (per_second, marker) = (per_second.code, calc_marker_path(calc));
    let of = quote!(<#marker as ::sysml_dsl::core_contracts::SysmlCalcCore>::RESULT);
    let name = quote!(#calc).to_string();
    let changed = format!("{field} per second");
    let how: Expr = parse_quote_spanned! {field.span()=>
        ::sysml_dsl::core_contracts::one_unit::Conversion::between("rate_of", #changed, #per_second, #name, #of)
    };
    in_unit(value, Some(&how))
}

/// `f64`, `u8`, ..
fn is_number(ty: &Path) -> bool {
    let numbers = "f64 f32 u8 u16 u32 u64 usize i8 i16 i32 i64 isize";
    numbers.split(' ').any(|number| ty.is_ident(number))
}

/// Puts conversions into the body of a `#[sysml::calc]` or `#[sysml::action]` function. What it
/// returns gives the marker type of the function `in_units`: with the units of the arguments it checks
/// the formulas they are in, and returns the unit of the result. `RESULT` is that without a call.
/// A parameter with a unit in `declared` is in that one, and has to be passed in it.
pub fn body(
    sig: &Signature,
    body: &mut Block,
    marker: &syn::Ident,
    declared: &BTreeMap<String, String>,
) -> syn::Result<TokenStream> {
    let mut names = Names {
        returns: matches!(sig.output, syn::ReturnType::Type(..)),
        of: sig.ident.to_string(),
        ..Names::default()
    };
    for (i, arg) in sig.inputs.iter().enumerate() {
        let FnArg::Typed(arg) = arg else { continue };
        let ty = match &*arg.ty {
            Type::Reference(r) => &*r.elem,
            ty => ty,
        };
        if let (Pat::Ident(name), Type::Path(p)) = (&*arg.pat, ty) {
            let unit = Computed {
                code: quote!(units[#i]),
                kind: Kind::Product,
                is_passed: true,
            };
            let own = declared.get(&name.ident.to_string()).map(String::as_str);
            let own = own.or_else(|| measure_unit(ty));
            let known = match &p.path {
                number if is_number(number) || measure_unit(ty).is_some() => {
                    Name::Local(names.passed(&name.ident, unit, own))
                }
                _ if is_quantity_type(ty) => continue,
                modeled => Name::Modeled(modeled.clone()),
            };
            names.known.insert(name.ident.to_string(), known);
        }
    }
    let result = names.block(body)?.code;
    Convert.visit_block_mut(body);
    let (count, checks) = (sig.inputs.len(), names.checks.take());
    let dim_val = quote!(::sysml_dsl::core_contracts::units::DimVal);
    Ok(quote! {
        #[doc(hidden)]
        impl #marker {
            pub const RESULT: #dim_val<'static> = Self::in_units([#dim_val::UNKNOWN; #count]);

            pub const fn in_units(units: [#dim_val<'static>; #count]) -> #dim_val<'static> {
                let _ = units;
                #(#checks)*
                #result
            }
        }
        // Checks what it calls with units that are known here.
        const _: #dim_val<'static> = #marker::RESULT;
    })
}

/// The unit of an argument that a transition passes, and the argument, marked.
pub fn argument(formula: &Expr, roots: &Roots) -> syn::Result<(Expr, TokenStream)> {
    let mut marked = formula.clone();
    let unit = walk(&mut marked, &event_and_subject(roots))?;
    Ok((marked, unit.code))
}

/// Checks an action that a transition calls with arguments in `units`.
pub fn check_call(marker: &Path, units: &[TokenStream]) -> TokenStream {
    let unit = quote!(::sysml_dsl::core_contracts::units::DimVal<'static>);
    quote_spanned!(marker.span()=> const _: #unit = <#marker>::in_units([#(#units),*]);)
}

impl Names {
    /// The unit of the parameter `name`: the declared one, or else that of what is `passed`.
    fn passed(&self, name: &syn::Ident, passed: Computed, declared: Option<&str>) -> Computed {
        let name = name.to_string();
        let Some(unit) = declared else {
            return passed;
        };
        let (own, given) = (self.known(unit), passed.code);
        let own_unit = &own.code;
        self.checks.borrow_mut().push(quote! {
            ::sysml_dsl::core_contracts::one_unit::assert_one_unit(
                "=", #name, #own_unit, "what is passed", #given,
            );
        });
        own
    }

    /// The unit of what a calc or an action returns. Its own formulas are checked for these arguments.
    fn result_of(&self, marker: &Path, args: &[Computed]) -> Computed {
        let units = args.iter().map(|arg| &arg.code);
        let code = quote_spanned!(marker.span()=> <#marker>::in_units([#(#units),*]));
        let check = quote_spanned!(marker.span()=> let _ = #code;);
        self.checks.borrow_mut().push(check);
        Computed {
            code,
            kind: Kind::Product,
            is_passed: args.iter().any(|arg| arg.is_passed),
        }
    }

    /// The unit of its last expression.
    fn block(&mut self, block: &mut Block) -> syn::Result<Computed> {
        let outer = self.known.clone();
        let mut last = self.unknown();
        for stmt in &mut block.stmts {
            match stmt {
                Stmt::Local(local) => self.local(local)?,
                Stmt::Expr(e, _) => last = self.step(e)?,
                _ => {}
            }
        }
        // What a block assigns to an outer local does not change the unit of it.
        self.known = outer;
        Ok(last)
    }

    fn local(&mut self, local: &mut syn::Local) -> syn::Result<()> {
        let pat = match &local.pat {
            Pat::Type(t) => &*t.pat,
            pat => pat,
        };
        if let (Pat::Ident(name), Some(init)) = (pat, &mut local.init) {
            let unit = walk(&mut init.expr, self)?;
            self.known.insert(name.ident.to_string(), Name::Local(unit));
        }
        Ok(())
    }

    fn step(&mut self, e: &mut Expr) -> syn::Result<Computed> {
        let written = e.clone();
        match e {
            Expr::Assign(a) => self.assign("=", &written, &mut a.left, &mut a.right)?,
            Expr::Binary(b) => match b.op {
                BinOp::AddAssign(_) => self.assign("+=", &written, &mut b.left, &mut b.right)?,
                BinOp::SubAssign(_) => self.assign("-=", &written, &mut b.left, &mut b.right)?,
                BinOp::MulAssign(_) => self.assign("*=", &written, &mut b.left, &mut b.right)?,
                BinOp::DivAssign(_) => self.assign("/=", &written, &mut b.left, &mut b.right)?,
                _ => return walk(e, self),
            },
            Expr::If(i) if !self.returns => {
                walk(&mut i.cond, self)?;
                self.block(&mut i.then_branch)?;
                if let Some((_, otherwise)) = &mut i.else_branch {
                    self.step(otherwise)?;
                }
            }
            Expr::Block(b) => return self.block(&mut b.block),
            Expr::Call(c) if !self.returns => {
                let args = c.args.iter_mut().map(|arg| walk(arg, self));
                let args: Vec<_> = args.collect::<syn::Result<_>>()?;
                if let Expr::Path(action) = &*c.func {
                    self.result_of(&action_marker_path(&action.path), &args);
                }
            }
            Expr::While(w) => {
                walk(&mut w.cond, self)?;
                self.block(&mut w.body)?;
            }
            Expr::ForLoop(f) => {
                self.block(&mut f.body)?;
            }
            Expr::MethodCall(m) if m.method == "send" => {
                if let Some(Expr::Struct(item)) = m.args.first_mut() {
                    self.item(item)?;
                }
            }
            _ => return walk(e, self),
        }
        Ok(self.unknown())
    }

    fn assign(
        &mut self,
        op: &str,
        at: &Expr,
        target: &mut Expr,
        value: &mut Expr,
    ) -> syn::Result<()> {
        let written = target.clone();
        let (to, from) = (walk(target, self)?, walk(value, self)?);
        let from = match op {
            "*=" => self.mul(to.clone(), from),
            "/=" => self.div(to.clone(), from),
            _ => from,
        };
        convert(self, op, at, (&written, &to), (value, &from))
    }

    /// `Item { field: value }`
    fn item(&mut self, item: &mut syn::ExprStruct) -> syn::Result<()> {
        for f in &mut item.fields {
            let Member::Named(name) = &f.member else {
                continue;
            };
            let (target, at): (Expr, Expr) = (parse_quote!(#name), f.expr.clone());
            let to = field(&item.path, &[name.to_string()]);
            let from = walk(&mut f.expr, self)?;
            convert(self, ":", &at, (&target, &to), (&mut f.expr, &from))?;
            f.colon_token = Some(Default::default());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units() -> BTreeMap<String, String> {
        [
            ("temp_k", "K"),
            ("power_w", "W"),
            ("limit_k", "K"),
            ("limit_kw", "kW"),
            ("raw", ""),
        ]
        .map(|(field, unit)| (field.to_string(), unit.to_string()))
        .into()
    }

    #[test]
    fn a_constraint_mixes_no_dimensions() {
        let ok: Expr = parse_quote!(temp_k <= limit_k + 5.0 && self.raw > power_w);
        assert_eq!(constraint(&ok, &units()).unwrap(), ok);
        let ratio: Expr = parse_quote!(power_w / temp_k * limit_k <= power_w);
        assert_eq!(constraint(&ratio, &units()).unwrap(), ratio);
        let bad: Expr = parse_quote!(temp_k <= power_w);
        let err = constraint(&bad, &units()).unwrap_err().to_string();
        assert!(
            err.contains("`temp_k` [K]") && err.contains("`power_w` [W]"),
            "{err}"
        );
    }

    #[test]
    fn the_right_side_goes_into_the_unit_of_the_left() {
        let formula: Expr = parse_quote!(power_w <= 0.5 * limit_kw);
        let Expr::Binary(b) = constraint(&formula, &units()).unwrap() else {
            panic!()
        };
        let (right, how) = marked(&b.right);
        assert_eq!(render(right), "0.5 * limit_kw");
        assert!(render(how.unwrap()).ends_with("by_scale (1000f64 , 1f64 , \"W\")"));
        assert_eq!(marked(&b.left).1, None);
    }
}
