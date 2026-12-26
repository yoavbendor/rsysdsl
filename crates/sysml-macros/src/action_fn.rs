//! `#[sysml::action]` on a function: its body, a small part of Rust, is both the code that runs
//! and the steps of the SysML `action def`.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::spanned::Spanned;
use syn::{
    BinOp, Block, Expr, FnArg, ItemFn, Local, Member, Pat, Path, RangeLimits, ReturnType, Stmt,
    Type,
};

use crate::attr_usage::{param, param_args};
use crate::expr_transpile::{calc_marker_path, transpile_expr, ExprContext};
use crate::field_names::{item_name, quoted, Roots};
use crate::util::{
    analyze_rust_type, element_name, extract_doc, extract_sysml_name_override, has_no_std_mode,
    quote_formula, quote_opt_str, reflect_cfg, snake_to_camel, snake_to_pascal, strip_sysml_attrs,
    KvArgs,
};

const ALLOWED: &str = "an action is a sequence of `let`, assignments, `if`, `while`, `for i in a..=b`, calls of other #[sysml::action] functions and `queue.send(Item { .. })`";

/// `heat` -> `__sysml_action_marker_heat`, the type that stands for the action.
pub fn action_marker_path(action: &Path) -> Path {
    let mut marker = action.clone();
    if let Some(last) = marker.segments.last_mut() {
        last.ident = format_ident!("__sysml_action_marker_{}", last.ident);
    }
    marker
}

fn refuse(span: proc_macro2::Span, what: &str) -> syn::Error {
    syn::Error::new(span, format!("{what} in #[sysml::action]\nhelp: {ALLOWED}"))
}

fn check_signature(sig: &syn::Signature) -> syn::Result<()> {
    if let Some(t) = &sig.asyncness {
        let what = "`async` is not possible (a wait is a state with an `after` transition)";
        return Err(refuse(t.span, what));
    }
    if let Some(t) = &sig.unsafety {
        return Err(refuse(t.span, "`unsafe` is not possible"));
    }
    if let ReturnType::Type(_, ty) = &sig.output {
        let what = "a return value is not possible (use `&mut` parameters, or #[sysml::calc])";
        return Err(refuse(ty.span(), what));
    }
    Ok(())
}

pub fn expand(args: TokenStream, mut func: ItemFn) -> syn::Result<TokenStream> {
    let kv: KvArgs = syn::parse2(args)?;
    check_signature(&func.sig)?;
    let rcfg = reflect_cfg(has_no_std_mode(&kv, &func.attrs));
    let ident = func.sig.ident.clone();
    let name = extract_sysml_name_override(&func.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| snake_to_pascal(&ident.to_string()));

    let mut body = Body {
        owner: name.clone(),
        ..Body::default()
    };
    let inputs = func.sig.inputs.iter_mut();
    let params: Vec<_> = inputs
        .map(|arg| body.param(arg))
        .collect::<syn::Result<_>>()?;
    let steps = body.block(&func.block)?;
    let (calcs, actions) = (&body.calcs, &body.actions);
    crate::tbd::reject_tbd(&func.attrs, "action")?;
    let doc = quote_opt_str(&extract_doc(&func.attrs));
    func.attrs = strip_sysml_attrs(std::mem::take(&mut func.attrs));
    let marker = format_ident!("__sysml_action_marker_{}", ident);
    let in_units = crate::one_unit::body(&func.sig, &mut func.block, &marker, &body.units)?;
    *func.block = crate::numbers::checked(*func.block);

    Ok(quote! {
        #func

        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        pub struct #marker;

        #in_units

        impl ::sysml_dsl::core_contracts::SysmlActionCore for #marker {
            const SYSML_NAME: &'static str = #name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlAction for #marker {
            fn action_params() -> ::std::vec::Vec<::sysml_dsl::ir::AttributeUsage> {
                ::std::vec![#(#params),*]
            }
            fn action_def() -> ::sysml_dsl::ir::ActionDef {
                ::sysml_dsl::ir::ActionDef {
                    name: ::std::string::String::from(#name),
                    doc: #doc,
                    params: Self::action_params(),
                    body: #steps,
                    ..::std::default::Default::default()
                }
            }
        }

        const _: fn() = || {
            #(::sysml_dsl::core_contracts::assert_calc_core::<#calcs>();)*
            #(::sysml_dsl::core_contracts::assert_action_core::<#actions>();)*
        };
    })
}

/// A queue, `impl Receives<T>`: in the model just something that things are sent to.
fn is_queue(ty: &Type) -> bool {
    match ty {
        Type::ImplTrait(_) => true,
        Type::Paren(p) => is_queue(&p.elem),
        _ => false,
    }
}

/// `&mut T` is `inout`, anything else `in`.
fn param_type(ty: &Type) -> syn::Result<(&'static str, Type)> {
    let (direction, inner) = match ty {
        Type::Reference(r) if r.mutability.is_some() => ("InOut", &*r.elem),
        Type::Reference(r) => ("In", &*r.elem),
        other => ("In", other),
    };
    if !is_queue(inner) && !matches!(analyze_rust_type(inner), (_, false, None)) {
        let help =
            "an action parameter is a number, a bool or a modeled type, by value or by reference";
        return Err(syn::Error::new(ty.span(), help));
    }
    Ok((direction, inner.clone()))
}

#[derive(Default)]
struct Body {
    /// The SysML name of the action.
    owner: String,
    /// Rust name -> SysML name of what is in scope.
    names: BTreeMap<String, String>,
    /// The types of the parameters.
    roots: Roots,
    /// Rust name of a parameter -> the unit that it has in every call.
    units: BTreeMap<String, String>,
    calcs: Vec<Path>,
    actions: Vec<Path>,
    /// Names of the actions performed so far: each usage needs its own.
    performed: BTreeSet<String>,
}

impl Body {
    /// The SysML name; expressions refer to it in quotes if it needs them.
    fn declare(&mut self, rust: &str) -> String {
        let sysml = snake_to_camel(rust);
        self.names.insert(rust.to_string(), quoted(&sysml));
        sysml
    }

    /// The parameter `arg` in the model. What is said of it is read: `rustc` must not see that.
    fn param(&mut self, arg: &mut FnArg) -> syn::Result<TokenStream> {
        let FnArg::Typed(p) = arg else {
            return Err(refuse(arg.span(), "`self` is not possible"));
        };
        let Pat::Ident(pat) = &*p.pat else {
            return Err(refuse(p.pat.span(), "a parameter needs a simple name"));
        };
        let rust = pat.ident.to_string();
        if let Some((args, _)) = param_args(&rust, &p.attrs)? {
            if args.get_str("name").is_some() {
                return Err(refuse(p.pat.span(), "a parameter with another name"));
            }
            // Nothing converts a unit that is not in the table.
            let is_other = args.has_flag("model_unit") || args.get_str("custom_unit").is_some();
            let unit = args.get_str("unit").filter(|_| !is_other);
            self.units.extend(unit.map(|unit| (rust.clone(), unit)));
        }
        let sysml = self.declare(&rust);
        self.roots.add_param(&quoted(&sysml), &p.ty);
        let (direction, ty) = param_type(&p.ty)?;
        let usage = param(&rust, &ty, &p.attrs, direction)?;
        p.attrs = strip_sysml_attrs(std::mem::take(&mut p.attrs));
        p.attrs.retain(|a| !a.path().is_ident("doc"));
        Ok(match is_queue(&ty) {
            true => quote!(::sysml_dsl::ir::AttributeUsage {
                type_name: ::std::option::Option::Some("Occurrences::Occurrence".into()),
                ..#usage
            }),
            false => usage,
        })
    }

    fn expr(&mut self, e: &Expr) -> syn::Result<String> {
        let ctx = ExprContext::Action {
            bindings: &self.names,
        };
        let t = transpile_expr(e, &ctx)?;
        for marker in t.calc_callees.iter().map(calc_marker_path) {
            self.roots.name(marker.clone());
            self.calcs.push(marker);
        }
        Ok(t.sysml)
    }

    /// The same, as code for its text.
    fn text(&mut self, e: &Expr) -> syn::Result<TokenStream> {
        let sysml = self.expr(e)?;
        Ok(self.roots.text(&sysml))
    }

    fn assign(&self, target: &str, value: &str) -> TokenStream {
        let (target, value) = (self.roots.formula(target), self.roots.formula(value));
        quote!(::sysml_dsl::ir::ActionNode::Assign { target: #target, value: #value })
    }

    /// The steps of a block, as an expression that builds them.
    fn block(&mut self, block: &Block) -> syn::Result<TokenStream> {
        let outer = self.names.clone();
        let nodes = (block.stmts.iter())
            .map(|s| self.stmt(s))
            .collect::<syn::Result<Vec<_>>>()?;
        self.names = outer;
        Ok(quote!(::sysml_dsl::ir::BodyStep::sequence(
            ::std::vec![#(#nodes),*]
        )))
    }

    fn stmt(&mut self, stmt: &Stmt) -> syn::Result<TokenStream> {
        match stmt {
            Stmt::Local(local) => self.local(local),
            Stmt::Expr(e, _) => self.step(e),
            other => Err(not_a_step(other.span())),
        }
    }

    fn local(&mut self, local: &Local) -> syn::Result<TokenStream> {
        let (pat, ty) = match &local.pat {
            Pat::Type(t) => (&*t.pat, Some(analyze_rust_type(&t.ty).0)),
            p => (p, None),
        };
        let (Pat::Ident(pat), Some(init)) = (pat, &local.init) else {
            return Err(not_a_step(local.span()));
        };
        if init.diverge.is_some() {
            return Err(not_a_step(local.span()));
        }
        let value = self.expr(&init.expr)?;
        let value = self.roots.formula(&value);
        let name = self.declare(&pat.ident.to_string());
        let ty = quote_opt_str(&ty);
        Ok(quote! {
            ::sysml_dsl::ir::ActionNode::Local {
                name: ::std::string::String::from(#name),
                type_name: #ty,
                value: ::std::option::Option::Some(#value),
            }
        })
    }

    fn step(&mut self, e: &Expr) -> syn::Result<TokenStream> {
        match e {
            Expr::Assign(a) => {
                let (target, value) = (self.expr(&a.left)?, self.expr(&a.right)?);
                Ok(self.assign(&target, &value))
            }
            Expr::Binary(b) => {
                let op = match b.op {
                    BinOp::AddAssign(_) => "+",
                    BinOp::SubAssign(_) => "-",
                    BinOp::MulAssign(_) => "*",
                    BinOp::DivAssign(_) => "/",
                    _ => return Err(not_a_step(e.span())),
                };
                let (target, value) = (self.expr(&b.left)?, self.expr(&b.right)?);
                let value = match &*b.right {
                    Expr::Binary(_) | Expr::If(_) => format!("({value})"),
                    _ => value,
                };
                Ok(self.assign(&target, &format!("{target} {op} {value}")))
            }
            Expr::If(i) => {
                let condition = quote_formula(self.text(&i.cond)?);
                let then_body = self.block(&i.then_branch)?;
                let else_body = match i.else_branch.as_ref().map(|(_, e)| &**e) {
                    None => quote!(::std::option::Option::None),
                    Some(Expr::Block(b)) => {
                        let body = self.block(&b.block)?;
                        quote!(::std::option::Option::Some(#body))
                    }
                    Some(nested) => {
                        let node = self.step(nested)?;
                        quote!(::std::option::Option::Some(
                            ::sysml_dsl::ir::BodyStep::sequence(::std::vec![#node])
                        ))
                    }
                };
                Ok(quote! {
                    ::sysml_dsl::ir::ActionNode::If {
                        condition: #condition,
                        then_body: #then_body,
                        else_body: #else_body,
                    }
                })
            }
            Expr::While(w) if w.label.is_none() => {
                let condition = quote_formula(self.text(&w.cond)?);
                let body = self.block(&w.body)?;
                Ok(quote! {
                    ::sysml_dsl::ir::ActionNode::While {
                        condition: ::std::option::Option::Some(#condition),
                        body: #body,
                        until: ::std::option::Option::None,
                    }
                })
            }
            Expr::ForLoop(f) if f.label.is_none() => self.for_loop(f),
            Expr::MethodCall(m) if m.method == "send" && m.args.len() == 1 => {
                let to = quote_formula(self.text(&m.receiver)?);
                let payload = self.item(&m.args[0])?;
                let payload = self.roots.formula(&payload);
                Ok(quote! {
                    ::sysml_dsl::ir::ActionNode::Send {
                        payload: ::std::option::Option::Some(#payload),
                        via: ::std::option::Option::None,
                        to: ::std::option::Option::Some(#to),
                    }
                })
            }
            Expr::Call(c) => {
                let Expr::Path(action) = &*c.func else {
                    return Err(not_a_step(e.span()));
                };
                let values = (c.args.iter())
                    .map(|a| self.text(a))
                    .collect::<syn::Result<Vec<_>>>()?;
                let marker = action_marker_path(&action.path);
                let type_name = element_name(&marker, "SysmlActionCore");
                let name = usage_name(&action.path, &mut self.performed);
                let owner = &self.owner;
                self.actions.push(marker.clone());
                Ok(quote! {
                    ::sysml_dsl::ir::perform_node::<#marker>(#type_name, #owner, #name, &[#(#values),*])
                })
            }
            other => Err(not_a_step(other.span())),
        }
    }

    fn for_loop(&mut self, f: &syn::ExprForLoop) -> syn::Result<TokenStream> {
        let (var, range) = match (&*f.pat, &*f.expr) {
            (Pat::Ident(p), Expr::Range(r)) => (p.ident.to_string(), r),
            (Pat::Wild(_), Expr::Range(r)) => ("step".to_string(), r),
            _ => return Err(not_a_step(f.pat.span())),
        };
        let (Some(from), Some(to)) = (&range.start, &range.end) else {
            return Err(not_a_step(range.span()));
        };
        let (from, mut to) = (self.expr(from)?, self.expr(to)?);
        if matches!(range.limits, RangeLimits::HalfOpen(_)) {
            // SysML ranges include their end.
            to = format!("({to} - 1)");
        }
        let sequence = self.roots.formula(&format!("{from} .. {to}"));
        let outer = self.names.clone();
        let var = self.declare(&var);
        let body = self.block(&f.body)?;
        self.names = outer;
        Ok(quote! {
            ::sysml_dsl::ir::ActionNode::For {
                var: ::std::string::String::from(#var),
                sequence: #sequence,
                body: #body,
            }
        })
    }

    /// `Item { a: x }` -> `new Item(a = x)`, `Item` -> `new Item()`.
    fn item(&mut self, e: &Expr) -> syn::Result<String> {
        match e {
            Expr::Path(p) => {
                self.roots.name(p.path.clone());
                Ok(format!("new {}()", item_name(&p.path)))
            }
            Expr::Struct(s) if s.rest.is_none() => {
                let mut fields = Vec::new();
                for f in &s.fields {
                    let Member::Named(name) = &f.member else {
                        return Err(not_a_step(f.span()));
                    };
                    let name = quoted(&snake_to_camel(&name.to_string()));
                    fields.push(format!("{name} = {}", self.expr(&f.expr)?));
                }
                self.roots.name(s.path.clone());
                let item = item_name(&s.path);
                Ok(format!("new {item}({})", fields.join(", ")))
            }
            other => Err(syn::Error::new(
                other.span(),
                "`send` takes an item written out here: `queue.send(DoorOpened { angle: x })`",
            )),
        }
    }
}

/// `allOff` for a call of `all_off`; `allOff2` for the second one beside it, as each usage needs
/// a name of its own.
pub fn usage_name(action: &Path, taken: &mut BTreeSet<String>) -> String {
    let last = action.segments.last();
    let base = last.map_or(String::new(), |s| snake_to_camel(&s.ident.to_string()));
    let mut name = base.clone();
    let mut n = 1;
    while !taken.insert(name.clone()) {
        n += 1;
        name = format!("{base}{n}");
    }
    name
}

fn not_a_step(span: proc_macro2::Span) -> syn::Error {
    syn::Error::new(
        span,
        format!("this is not a step of a #[sysml::action]\nhelp: {ALLOWED}"),
    )
}
