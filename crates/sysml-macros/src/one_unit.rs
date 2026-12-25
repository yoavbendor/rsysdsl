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
use std::collections::BTreeMap;
use syn::spanned::Spanned;
use syn::visit_mut::{self, VisitMut};
use syn::{
    parse_quote, parse_quote_spanned, BinOp, Block, Expr, ExprCall, FnArg, Lit, Member, Pat, Path,
    Signature, Stmt, Type, UnOp,
};

use sysml_core::units::{unit_mismatch, DimVal};

use crate::expr_transpile::{calc_marker_path, quantity_parts};
use crate::field_names::Roots;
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
    /// The unit of what the calc returns.
    fn call(&self, calc: &Path) -> Self::Unit;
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
    for arg in &mut c.args {
        walk(arg, units)?;
    }
    Ok(match &*c.func {
        Expr::Path(calc) => units.call(&calc.path),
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
    fn call(&self, _: &Path) -> DimVal<'static> {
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
}

fn dim_val(rest: TokenStream, kind: Kind) -> Computed {
    let code = quote!(::sysml_dsl::core_contracts::units::DimVal::#rest);
    Computed { code, kind }
}

fn field(ty: &Path, field: &str) -> Computed {
    let core = quote!(::sysml_dsl::core_contracts);
    let symbol = quote!(#core::unit_of(<#ty as #core::FieldNames>::UNITS, #field));
    dim_val(quote!(from_unit(#symbol)), Kind::Declared)
}

impl Units for Names {
    type Unit = Computed;

    fn leaf(&self, e: &Expr) -> Computed {
        let of = |root: &Expr| match root {
            Expr::Path(p) => self.known.get(&p.path.get_ident()?.to_string()),
            _ => None,
        };
        match e {
            Expr::Field(f) => match (of(&f.base), &f.member) {
                (Some(Name::Modeled(ty)), Member::Named(m)) => field(ty, &m.to_string()),
                _ => self.unknown(),
            },
            _ => match of(e) {
                Some(Name::Local(unit)) => unit.clone(),
                _ => self.unknown(),
            },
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
    fn call(&self, calc: &Path) -> Computed {
        if calc.is_ident(&self.of) {
            return self.unknown();
        }
        let marker = calc_marker_path(calc);
        Computed {
            code: quote!(<#marker as ::sysml_dsl::core_contracts::SysmlCalcCore>::RESULT),
            kind: Kind::Product,
        }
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
        let (to, from) = (&to.code, &from.code);
        Ok(Some(quote_spanned! {at.span()=>
            ::sysml_dsl::core_contracts::one_unit::Conversion::between(#op, #left, #to, #right, #from)
        }))
    }
}

impl Computed {
    fn with(self, op: TokenStream, other: Self, kind: Kind) -> Self {
        let (a, b) = (self.code, other.code);
        let code = quote!((#a).#op(#b));
        Self { code, kind }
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
    let per_second = names.div(self::field(part, &field.to_string()), names.known("s"));
    let (per_second, of) = (per_second.code, names.call(calc).code);
    let name = quote!(#calc).to_string();
    let changed = format!("{field} per second");
    let how: Expr = parse_quote_spanned! {field.span()=>
        ::sysml_dsl::core_contracts::one_unit::Conversion::between("rate_of", #changed, #per_second, #name, #of)
    };
    in_unit(value, Some(&how))
}

/// Puts conversions into the body of a `#[sysml::calc]` or `#[sysml::action]` function. The unit of
/// what it returns.
pub fn body(sig: &Signature, body: &mut Block) -> syn::Result<TokenStream> {
    let mut names = Names {
        returns: matches!(sig.output, syn::ReturnType::Type(..)),
        of: sig.ident.to_string(),
        ..Names::default()
    };
    for arg in &sig.inputs {
        let FnArg::Typed(arg) = arg else { continue };
        let ty = match &*arg.ty {
            Type::Reference(r) => &*r.elem,
            ty => ty,
        };
        if let (Pat::Ident(name), Type::Path(p)) = (&*arg.pat, ty) {
            if !is_quantity_type(ty) {
                let modeled = Name::Modeled(p.path.clone());
                names.known.insert(name.ident.to_string(), modeled);
            }
        }
    }
    let result = names.block(body)?;
    Convert.visit_block_mut(body);
    Ok(result.code)
}

impl Names {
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
            let to = field(&item.path, &name.to_string());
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
