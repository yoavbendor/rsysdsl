//! Closed, 1:1 SysML v2 <-> Rust expression transpiler for `#[sysml::require_constraint]`,
//! `#[sysml::transition(..., guard = ...)]`, and `#[sysml::calc]`.
//!
//! Any Rust construct that cannot be faithfully emitted to OMG SysML v2 (arbitrary
//! function calls, method calls, closures, macros, `unsafe`, `async`, loops, etc.)
//! is rejected at `rustc` compile time with a `syn::Error`, preventing semantic leakage.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::BTreeMap;
use syn::{
    BinOp, Expr, ExprBinary, ExprCall, ExprField, ExprIf, ExprLit, ExprMethodCall, ExprParen,
    ExprPath, ExprUnary, Ident, Lit, Member, Path, UnOp,
};

use crate::field_names::{calc_name, quoted};
use crate::one_unit::{equal, in_unit, marked};
use crate::util::snake_to_camel;

/// Transpilation target context controlling identifier resolution and allowed callees.
pub enum ExprContext<'a> {
    /// Inside `#[sysml::require_constraint(...)]` on a requirement struct.
    /// Maps Rust field name -> SysML field name.
    Requirement {
        fields: &'a BTreeMap<String, String>,
    },
    /// Inside `#[sysml::transition(..., guard = ...)]` on a state machine enum.
    /// Allows `event.<field>` and (if `has_subject`) `subject.<field>`.
    TransitionGuard { has_subject: bool },
    /// Inside `#[sysml::calc] fn`.
    /// Maps Rust local/param name -> SysML name.
    Calc {
        bindings: &'a BTreeMap<String, String>,
    },
    /// Inside `#[sysml::action] fn`: the same names, and references to them.
    Action {
        bindings: &'a BTreeMap<String, String>,
    },
}

/// Result of transpiling one closed expression into both OMG SysML v2 and Rust.
pub struct TranspiledExpr {
    pub sysml: String,
    pub rust: TokenStream,
    /// Callee paths invoked inside `#[sysml::calc]` — each must be a modeled `#[sysml::calc]`
    /// (verified at compile time via `__sysml_calc_marker_<name>: SysmlCalc`).
    pub calc_callees: Vec<Path>,
}

pub fn transpile_expr(expr: &Expr, ctx: &ExprContext<'_>) -> syn::Result<TranspiledExpr> {
    let mut translator = Translator {
        ctx,
        callees: Vec::new(),
    };
    let (sysml, rust) = translator.visit(expr)?;
    Ok(TranspiledExpr {
        sysml,
        rust,
        calc_callees: translator.callees,
    })
}

/// What an expression turns into: SysML text and Rust code.
type Both = (String, TokenStream);

fn refuse<T>(tokens: impl quote::ToTokens, why: impl std::fmt::Display) -> syn::Result<T> {
    Err(syn::Error::new_spanned(tokens, why))
}

/// Translates one expression; `callees` collects the calcs it calls.
struct Translator<'a> {
    ctx: &'a ExprContext<'a>,
    callees: Vec<Path>,
}

impl Translator<'_> {
    /// In a calc or an action the names are typed Rust values, and calls are possible.
    fn in_code(&self) -> bool {
        matches!(
            self.ctx,
            ExprContext::Calc { .. } | ExprContext::Action { .. }
        )
    }

    fn in_guard(&self) -> bool {
        matches!(self.ctx, ExprContext::TransitionGuard { .. })
    }

    fn in_action(&self) -> bool {
        matches!(self.ctx, ExprContext::Action { .. })
    }

    fn visit(&mut self, expr: &Expr) -> syn::Result<Both> {
        match expr {
            Expr::Paren(p) => self.paren(p),
            Expr::Lit(l) => self.literal(l),
            // `Mode::Boost`: the names of an `enum def` are its own business.
            Expr::Path(p) if self.in_action() && p.path.segments.len() > 1 => {
                Ok((crate::field_names::enum_value(&p.path), quote!(#p)))
            }
            Expr::Path(p) => self.name(p),
            Expr::Field(f) => self.field(f),
            Expr::Unary(u) => self.unary(u),
            Expr::Binary(b) => self.binary(b),
            Expr::If(i) => self.conditional(i),
            Expr::Call(c) => self.call(c),
            Expr::Reference(r) if self.in_action() => {
                let (sysml, inner) = self.visit(&r.expr)?;
                let mutability = &r.mutability;
                Ok((sysml, quote!(& #mutability #inner)))
            }
            // A cast says nothing in SysML: `numbers` refuses those that change the number.
            Expr::Cast(c) if self.in_code() => Ok((self.visit(&c.expr)?.0, quote!(#c))),
            Expr::MethodCall(m) if self.in_code() || self.in_guard() => self.method(m),
            other => refuse(
                other,
                "untranspilable Rust expression forbidden inside SysML model (semantic leakage prevented: move imperative logic to an external runner crate)",
            ),
        }
    }

    fn paren(&mut self, p: &ExprParen) -> syn::Result<Both> {
        let (sysml, rust) = self.visit(&p.expr)?;
        // `(n as f64)`: SysML does not see the cast.
        let is_cast = matches!(&*p.expr, Expr::Cast(c)
            if matches!(&*c.expr, Expr::Paren(_) | Expr::Path(_) | Expr::Field(_)));
        let sysml = match is_cast {
            true => sysml,
            false => format!("({sysml})"),
        };
        Ok((sysml, quote!((#rust))))
    }

    fn literal(&self, l: &ExprLit) -> syn::Result<Both> {
        Ok(match &l.lit {
            Lit::Int(i) => {
                let sysml = i.base10_digits().to_string();
                let value: f64 = sysml.parse().unwrap_or(0.0);
                let rust = match self.in_code() {
                    true => quote!(#l),
                    false => quote!(#value),
                };
                (sysml, rust)
            }
            Lit::Float(f) => (f.base10_digits().to_string(), quote!(#l)),
            Lit::Bool(b) => (b.value.to_string(), quote!(#l)),
            Lit::Str(s) => {
                let escaped = s.value().replace('\\', "\\\\").replace('"', "\\\"");
                (format!("\"{escaped}\""), quote!(#l))
            }
            _ => {
                return refuse(
                    l,
                    "unsupported literal kind in SysML expression (semantic leakage prevented)",
                )
            }
        })
    }

    /// A name alone: an attribute of the requirement, or a parameter or local of the calc.
    fn name(&self, p: &ExprPath) -> syn::Result<Both> {
        let Some(ident) = p.path.get_ident() else {
            return refuse(
                p,
                "qualified paths are not allowed as values in SysML expressions; reference local fields or parameters",
            );
        };
        let name = ident.to_string();
        match self.ctx {
            ExprContext::Requirement { fields } => match fields.get(&name) {
                Some(sysml) => Ok((sysml.clone(), quote!(self.#ident))),
                None => {
                    let known = fields.keys().collect::<Vec<_>>();
                    refuse(ident, format!("unknown requirement attribute `{name}` in #[sysml::require_constraint]; expected one of: {known:?}"))
                }
            },
            ExprContext::TransitionGuard { has_subject } => {
                refuse(ident, bare_name_in_guard(&name, *has_subject))
            }
            ExprContext::Calc { bindings } | ExprContext::Action { bindings } => {
                match bindings.get(&name) {
                    Some(sysml) => Ok((sysml.clone(), quote!(#ident))),
                    None => refuse(ident, format!("unknown variable `{name}` in a #[sysml::calc] or #[sysml::action]; only its parameters and `let` locals are allowed")),
                }
            }
        }
    }

    fn field(&mut self, f: &ExprField) -> syn::Result<Both> {
        let member = match &f.member {
            Member::Named(id) => id,
            Member::Unnamed(idx) => {
                return refuse(
                    idx,
                    "tuple index access is not supported in SysML expressions",
                )
            }
        };
        let name = member.to_string();
        let sysml = crate::field_names::quoted(&snake_to_camel(&name));
        match &*f.base {
            Expr::Path(root) => {
                let Some(root) = root.path.get_ident() else {
                    return refuse(root, "expected simple identifier at field chain root");
                };
                self.field_of(root, member, &sysml)
            }
            Expr::Field(_) => {
                let (base, rust) = self.visit(&f.base)?;
                Ok((format!("{base}.{sysml}"), quote!(#rust.#member)))
            }
            other => refuse(other, "unsupported receiver in SysML field access"),
        }
    }

    /// `root.member`; `sysml` is the name of the member in SysML.
    fn field_of(&self, root: &Ident, member: &Ident, sysml: &str) -> syn::Result<Both> {
        let root_name = root.to_string();
        match self.ctx {
            ExprContext::Requirement { fields } => {
                if root_name != "self" {
                    return refuse(
                        root,
                        "in #[sysml::require_constraint], access requirement attributes as `<field>` or `self.<field>`",
                    );
                }
                match fields.get(&member.to_string()) {
                    Some(sysml) => Ok((sysml.clone(), quote!(self.#member))),
                    None => refuse(member, format!("unknown requirement field `self.{member}`")),
                }
            }
            ExprContext::TransitionGuard { has_subject } => match root_name.as_str() {
                "event" => Ok((format!("payload.{sysml}"), quote!(__sysml_event.#member))),
                "subject" if *has_subject => {
                    Ok((format!("target.{sysml}"), quote!(__sysml_subject.#member)))
                }
                "subject" => refuse(
                    root,
                    "`subject.<field>` requires `#[sysml::state(subject = PartType)]` on the state machine enum",
                ),
                _ => {
                    let or_subject = if *has_subject { " or `subject`" } else { "" };
                    refuse(root, format!("guard root must be `event`{or_subject} (found `{root_name}`)"))
                }
            },
            ExprContext::Calc { bindings } | ExprContext::Action { bindings } => {
                match bindings.get(&root_name) {
                    Some(base) => Ok((format!("{base}.{sysml}"), quote!(#root.#member))),
                    None => refuse(root, format!("unknown variable `{root_name}` in #[sysml::calc]")),
                }
            }
        }
    }

    fn unary(&mut self, u: &ExprUnary) -> syn::Result<Both> {
        let (sysml, rust) = self.visit(&u.expr)?;
        // SysML has no `--a`, and it says `not (not a)`.
        let sysml = match &*u.expr {
            Expr::Unary(_) => format!("({sysml})"),
            e => operand(sysml, e),
        };
        match u.op {
            UnOp::Not(_) => Ok((format!("not {sysml}"), quote!(!(#rust)))),
            UnOp::Neg(_) => {
                let number = self.number(rust);
                Ok((format!("-{sysml}"), quote!(-(#number))))
            }
            UnOp::Deref(_) if self.in_action() => Ok((sysml, quote!(*#rust))),
            _ => refuse(
                u,
                "only `!` and unary `-` are supported in SysML expressions",
            ),
        }
    }

    fn binary(&mut self, b: &ExprBinary) -> syn::Result<Both> {
        let (of, how) = marked(&b.right);
        let (left, left_rust) = self.visit(&b.left)?;
        let (right, right_rust) = self.visit(of)?;
        let (left, right) = (operand(left, &b.left), operand(right, of));
        let op = &b.op;
        let Some((sysml_op, takes_numbers)) = operator(op) else {
            return refuse(op, "unsupported binary operator in SysML expression");
        };
        let rust = match (takes_numbers, how) {
            (true, _) => {
                let (left, right) = (self.number(left_rust), self.number(right_rust));
                let right = in_unit(right, how);
                quote!((#left #op #right))
            }
            (false, None) => quote!(((#left_rust) #op (#right_rust))),
            (false, Some(how)) => {
                let is = equal(&left_rust, &right_rust, how);
                match op {
                    BinOp::Eq(_) => is,
                    _ => quote!((!#is)),
                }
            }
        };
        Ok((format!("{left} {sysml_op} {right}"), rust))
    }

    /// In requirements and guards a field may be a `Quantity<f64>`; in calcs and actions the
    /// parameters are plain numbers.
    fn number(&self, rust: TokenStream) -> TokenStream {
        match self.in_code() {
            true => rust,
            false => quote!(::sysml_dsl::core_contracts::ToScalar::to_scalar(#rust)),
        }
    }

    /// `if c { a } else { b }` is `if c ? a else b`.
    fn conditional(&mut self, i: &ExprIf) -> syn::Result<Both> {
        let (cond, cond_rust) = self.visit(&i.cond)?;
        let then = extract_single_block_expr(&i.then_branch)?;
        let Some((_, otherwise)) = &i.else_branch else {
            return refuse(
                i,
                "SysML conditional expressions require an `else` branch (`if cond { a } else { b }`)",
            );
        };
        let otherwise = match &**otherwise {
            Expr::Block(b) => extract_single_block_expr(&b.block)?,
            other => other,
        };
        let (then, then_rust) = self.visit(then)?;
        let (otherwise, how) = marked(otherwise);
        let (otherwise, otherwise_rust) = self.visit(otherwise)?;
        let otherwise_rust = in_unit(otherwise_rust, how);
        Ok((
            format!("if {cond} ? {then} else {otherwise}"),
            quote!(if #cond_rust { #then_rust } else { #otherwise_rust }),
        ))
    }

    /// A call of another `#[sysml::calc]`: the macro has `rustc` check that it is one, through
    /// `__sysml_calc_marker_<fn>`.
    fn call(&mut self, call: &ExprCall) -> syn::Result<Both> {
        if !self.in_code() {
            return refuse(
                call,
                "arbitrary function calls are forbidden in SysML constraints/guards (semantic leakage prevented)",
            );
        }
        let Expr::Path(ExprPath { path, .. }) = &*call.func else {
            return refuse(
                &call.func,
                "only direct calls to modeled `#[sysml::calc]` functions are allowed inside `#[sysml::calc]`",
            );
        };
        if let Some((value, unit)) = quantity_parts(call)? {
            let (sysml, rust) = self.visit(value)?;
            let sysml = match value {
                Expr::Binary(_) | Expr::Unary(_) | Expr::If(_) => format!("({sysml})"),
                _ => sysml,
            };
            let unit_ref = unit_reference(&unit.value());
            return Ok((format!("{sysml} [{unit_ref}]"), quote!(#path(#rust, #unit))));
        }
        let args = call.args.iter().map(|arg| self.visit(arg));
        let (sysml, rust): (Vec<_>, Vec<_>) =
            args.collect::<syn::Result<Vec<_>>>()?.into_iter().unzip();
        self.callees.push(path.clone());
        let name = calc_name(&calc_marker_path(path));
        Ok((
            format!("{name}({})", sysml.join(", ")),
            quote!(#path(#(#rust),*)),
        ))
    }

    /// Functions of the library package `RealFunctions`; `value()` of a quantity is its number in
    /// the unit it is declared in.
    fn method(&mut self, m: &ExprMethodCall) -> syn::Result<Both> {
        let method = m.method.to_string();
        // `(a + b).abs()` is `abs(a + b)`.
        let receiver = match &*m.receiver {
            Expr::Paren(p) if method != "value" => &*p.expr,
            e => e,
        };
        let (first, first_rust) = self.visit(receiver)?;
        let (mut values, mut args) = (vec![first], Vec::new());
        for a in &m.args {
            let (of, how) = marked(a);
            let (sysml, rust) = self.visit(of)?;
            values.push(sysml);
            args.push(in_unit(self.number(rust), how));
        }
        let name = &m.method;
        // In a guard the names are not those of the code around it.
        let rust = match (self.in_code(), method.as_str()) {
            (true, _) => quote!(#m),
            (false, "value") => quote!(#first_rust.value()),
            (false, _) => {
                let number = self.number(first_rust);
                quote!(#number.#name(#(#args),*))
            }
        };
        match (method.as_str(), values.len()) {
            ("value", 1) => Ok((values.remove(0), rust)),
            ("min" | "max", 2) | ("abs" | "sqrt" | "floor" | "round", 1) => Ok((
                format!("RealFunctions::{method}({})", values.join(", ")),
                rust,
            )),
            _ => refuse(
                m,
                "SysML has no function for this method; `value()`, `min(..)`, `max(..)`, `abs()`, `sqrt()`, `floor()` and `round()` are possible",
            ),
        }
    }
}

/// The operator in SysML, and whether its two sides are read as numbers. `==` and `!=` compare
/// the values as they are.
fn operator(op: &BinOp) -> Option<(&'static str, bool)> {
    Some(match op {
        BinOp::Add(_) => ("+", true),
        BinOp::Sub(_) => ("-", true),
        BinOp::Mul(_) => ("*", true),
        BinOp::Div(_) => ("/", true),
        BinOp::Lt(_) => ("<", true),
        BinOp::Le(_) => ("<=", true),
        BinOp::Gt(_) => (">", true),
        BinOp::Ge(_) => (">=", true),
        BinOp::Eq(_) => ("==", false),
        BinOp::Ne(_) => ("!=", false),
        BinOp::And(_) => ("and", false),
        BinOp::Or(_) => ("or", false),
        _ => return None,
    })
}

fn bare_name_in_guard(name: &str, has_subject: bool) -> String {
    match name {
        "event" => {
            "use `event.<field>` to access a trigger item attribute in #[sysml::transition] guard"
                .into()
        }
        "subject" if has_subject => {
            "use `subject.<field>` to access a subject part attribute in #[sysml::transition] guard"
                .into()
        }
        _ => {
            let or_subject = if has_subject {
                " or `subject.<field>`"
            } else {
                ""
            };
            format!("unqualified identifier `{name}` is not allowed in #[sysml::transition] guard; use `event.<field>`{or_subject}")
        }
    }
}

/// The SysML of an operand. A Rust `if` ends at its brace, but a SysML `else` takes all that follows:
/// `if c ? a else b + 1` is `if c ? a else (b + 1)`.
fn operand(sysml: String, e: &Expr) -> String {
    match e {
        Expr::If(_) => format!("({sysml})"),
        _ => sysml,
    }
}

/// `Quantity::new(value, "unit")`: the value and the unit, which has to be a known one.
pub fn quantity_parts(call: &ExprCall) -> syn::Result<Option<(&Expr, &syn::LitStr)>> {
    let Expr::Path(f) = &*call.func else {
        return Ok(None);
    };
    let mut names = f.path.segments.iter().rev().map(|s| s.ident.to_string());
    if (names.next().as_deref(), names.next().as_deref()) != (Some("new"), Some("Quantity")) {
        return Ok(None);
    }
    let mut args = call.args.iter();
    let (
        Some(value),
        Some(Expr::Lit(ExprLit {
            lit: Lit::Str(unit),
            ..
        })),
        None,
    ) = (args.next(), args.next(), args.next())
    else {
        return refuse(call, "write the unit out: `Quantity::new(value, \"K\")`");
    };
    crate::units_check::validate_unit_str(&unit.value(), unit.span())?;
    Ok(Some((value, unit)))
}

/// `W/°C` -> `W/'°C'`: a unit as an expression over the names of the library.
fn unit_reference(unit: &str) -> String {
    let mut out = String::new();
    let mut atom = String::new();
    for c in unit.chars().chain(['\0']) {
        if matches!(c, '*' | '/' | '^' | '(' | ')' | '\0') {
            let name = std::mem::take(&mut atom);
            match name.trim_start_matches('-').parse::<u32>() {
                Ok(_) => out += &name,
                Err(_) if name.is_empty() => {}
                Err(_) => out += &quoted(name.trim()),
            }
            out.extend((c != '\0').then_some(c));
        } else {
            atom.push(c);
        }
    }
    out
}

fn extract_single_block_expr(block: &syn::Block) -> syn::Result<&Expr> {
    if block.stmts.len() != 1 {
        return Err(syn::Error::new_spanned(
            block,
            "SysML conditional branch must contain a single result expression",
        ));
    }
    match &block.stmts[0] {
        syn::Stmt::Expr(e, None) => Ok(e),
        other => Err(syn::Error::new_spanned(
            other,
            "SysML conditional branch must evaluate to a single expression without semicolon",
        )),
    }
}

/// Build the hidden marker struct path `__sysml_calc_marker_<fn>` corresponding to a callee path.
pub fn calc_marker_path(callee: &Path) -> Path {
    let mut marker = callee.clone();
    if let Some(last) = marker.segments.last_mut() {
        last.ident = format_ident!("__sysml_calc_marker_{}", last.ident);
    }
    marker
}

#[cfg(test)]
mod tests;
