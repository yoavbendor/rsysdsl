//! Proc-macro expansion for `#[sysml::calc]` on Rust functions.
//!
//! Enforces Tier-2 modeled behavior purity:
//! - Every parameter and return type must map to a SysML v2 type.
//! - Every statement in the body must be either a `let name = <transpilable_expr>;`
//!   binding or the trailing `<transpilable_expr>` return value.
//! - Calling any function that is NOT itself annotated `#[sysml::calc]` fails
//!   `rustc` compilation via `__sysml_calc_marker_<callee>: SysmlCalc`!

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::BTreeMap;
use syn::{Fields, FnArg, Item, ItemFn, ItemStruct, LocalInit, Pat, ReturnType, Stmt};

use crate::expr_transpile::{calc_marker_path, transpile_expr, ExprContext};
use crate::field_names::{quoted, Roots};
use crate::util::{
    analyze_rust_type, element_name, extract_doc, extract_sysml_name_override, has_no_std_mode,
    is_sysml_attr, parse_multiplicity_str, quote_opt_mult, quote_opt_str, reflect_cfg,
    snake_to_camel, strip_sysml_attrs, KvArgs, RefName,
};

/// `value = "1.0"` or `default = "1.0"` of a parameter, and whether it is a default.
pub fn param_value(kv: &KvArgs) -> (TokenStream, bool) {
    let default = kv.get_str("default");
    let is_default = default.is_some();
    let value = default.or_else(|| kv.get_str("value").or_else(|| kv.get_str("expr")));
    (crate::util::quote_opt_formula(&value), is_default)
}

pub fn expand_calc(args: TokenStream, item: Item) -> syn::Result<TokenStream> {
    match item {
        Item::Fn(func) => expand_calc_fn(args, func),
        Item::Struct(st) => expand_calc_struct(args, st),
        other => Err(syn::Error::new_spanned(
            other,
            "#[sysml::calc] can only be applied to a `fn` (executable calc) or `struct` (declarative lifted calc)",
        )),
    }
}

/// A field with `#[sysml::in_param(..)]`.
fn calc_param(field: &syn::Field) -> syn::Result<TokenStream> {
    crate::tbd::reject_tbd(&field.attrs, "in_param")?;
    let kv = crate::def::args_of(&field.attrs, &["in_param"])?;
    let doc = quote_opt_str(&extract_doc(&field.attrs));
    let rust_name = field.ident.as_ref().unwrap().to_string();
    let name = extract_sysml_name_override(&field.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| snake_to_camel(&rust_name));
    let (rust_type, _, rust_mult) = analyze_rust_type(&field.ty);
    let subsets = kv.get_str("subsets");
    let type_name = match kv.get_str("ty").or_else(|| kv.get_str("type")) {
        Some(ty) => RefName::from(ty),
        None if subsets.is_some() => "".into(),
        None => rust_type,
    };
    let mult = kv.get_str("mult").map(|m| parse_multiplicity_str(&m));
    let (mult, subsets) = (quote_opt_mult(&mult.or(rust_mult)), quote_opt_str(&subsets));
    let (value, is_default) = param_value(&kv);
    let unit = quote_opt_str(&kv.get_str("unit"));
    Ok(quote! {
        ::sysml_dsl::ir::CalcParam {
            name: ::std::string::String::from(#name),
            doc: #doc,
            type_name: ::std::string::String::from(#type_name),
            subsets: #subsets,
            multiplicity: #mult,
            value: #value,
            is_default: #is_default,
            unit: #unit,
        }
    })
}

/// The fields of the definition that `#[sysml::return_expr(..)]` fills.
fn calc_returns(kv: &KvArgs) -> TokenStream {
    let name = kv.get_str("name").unwrap_or_default();
    let ty = kv.get_str("ty").or_else(|| kv.get_str("type"));
    let ty = ty.unwrap_or_default();
    let subsets = quote_opt_str(&kv.get_str("subsets"));
    let mult = quote_opt_mult(&kv.get_str("mult").map(|m| parse_multiplicity_str(&m)));
    let return_unit = quote_opt_str(&kv.get_str("unit"));
    let result = kv.get_str("expr").unwrap_or_default();
    quote! {
        return_name: ::std::string::String::from(#name),
        return_type: ::std::string::String::from(#ty),
        return_subsets: #subsets,
        return_multiplicity: #mult,
        return_unit: #return_unit,
        result_expr: ::sysml_dsl::ir::Formula::from(#result),
    }
}

fn expand_calc_struct(args: TokenStream, mut st: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = syn::parse2(args)?;
    let is_no_std = has_no_std_mode(&kv, &st.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&st.attrs);
    let sysml_name = extract_sysml_name_override(&st.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| st.ident.to_string());

    let mut local_tokens = Vec::new();
    let mut result = KvArgs::default();
    for attr in &st.attrs {
        if is_sysml_attr(attr, "local") {
            let lkv: KvArgs = attr.parse_args()?;
            let lname = lkv.get_str("name").unwrap_or_default();
            let lexpr = lkv.get_str("expr").unwrap_or_default();
            local_tokens.push(quote! {
                ::sysml_dsl::ir::CalcLocal {
                    name: ::std::string::String::from(#lname),
                    expr: ::sysml_dsl::ir::Formula::from(#lexpr),
                }
            });
        } else if is_sysml_attr(attr, "return_expr") {
            result = attr.parse_args()?;
        }
    }

    let mut param_tokens = Vec::new();
    if let Fields::Named(fields) = &mut st.fields {
        for field in &mut fields.named {
            param_tokens.push(calc_param(field)?);
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    let rate_of = quote_opt_str(&kv.get_str("rate_of"));
    // `calc c : Type { .. }`, with `#[sysml::calc(usage, ty = "Type")]`.
    let type_name = quote_opt_str(&kv.get_type("ty"));
    let short_name = quote_opt_str(&kv.get_str("short_name"));
    crate::tbd::reject_tbd(&st.attrs, "calc")?;
    st.attrs = strip_sysml_attrs(std::mem::take(&mut st.attrs));
    let ident = &st.ident;
    let doc_tok = quote_opt_str(&doc);
    let returns = calc_returns(&result);

    Ok(quote! {
        #st

        impl ::sysml_dsl::core_contracts::SysmlCalcCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlCalc for #ident {
            fn calc_def() -> ::sysml_dsl::ir::CalcDef {
                ::sysml_dsl::ir::CalcDef {
                    short_name: #short_name,
                    type_name: #type_name,
                    name: ::std::string::String::from(#sysml_name),
                    doc: #doc_tok,
                    params: ::std::vec![#(#param_tokens),*],
                    locals: ::std::vec![#(#local_tokens),*],
                    #returns
                    rate_of: #rate_of,
                }
            }
        }
    })
}

/// Accumulated while the function is read from top to bottom.
#[derive(Default)]
struct CalcBody {
    roots: Roots,
    /// The SysML name of each parameter and local so far.
    bindings: BTreeMap<String, String>,
    params: Vec<TokenStream>,
    locals: Vec<TokenStream>,
    /// The calcs it calls.
    callees: Vec<syn::Path>,
}

impl CalcBody {
    /// Its `///` is read here and taken out: `rustc` allows none on a parameter.
    fn param(&mut self, arg: &mut FnArg) -> syn::Result<()> {
        let arg = match arg {
            FnArg::Typed(arg) => arg,
            FnArg::Receiver(r) => {
                let help = "`self` receiver is not allowed on #[sysml::calc] free functions";
                return Err(syn::Error::new_spanned(r, help));
            }
        };
        let Pat::Ident(ident) = &*arg.pat else {
            let help = "#[sysml::calc] parameters must be simple identifiers";
            return Err(syn::Error::new_spanned(&arg.pat, help));
        };
        let rust_name = ident.ident.to_string();
        let name = snake_to_camel(&rust_name);
        let by_value = match &*arg.ty {
            syn::Type::Reference(r) => &*r.elem,
            ty => ty,
        };
        let (type_name, _, _) = analyze_rust_type(by_value);
        let doc = quote_opt_str(&extract_doc(&arg.attrs));
        arg.attrs.retain(|a| !a.path().is_ident("doc"));
        self.bindings.insert(rust_name, quoted(&name));
        self.roots.add_param(&quoted(&name), &arg.ty);
        self.params.push(quote! {
            ::sysml_dsl::ir::CalcParam {
                name: ::std::string::String::from(#name),
                doc: #doc,
                type_name: ::std::string::String::from(#type_name),
                subsets: ::std::option::Option::None,
                multiplicity: ::std::option::Option::None,
                value: ::std::option::Option::None,
                is_default: false,
                unit: ::std::option::Option::None,
            }
        });
        Ok(())
    }

    /// The `let` bindings and the expression after them: the result.
    fn statements(&mut self, block: &syn::Block) -> syn::Result<TokenStream> {
        let (last, lets) = match block.stmts.split_last() {
            Some((last, lets)) => (Some(last), lets),
            None => (None, &[][..]),
        };
        for stmt in lets {
            match stmt {
                Stmt::Local(local) => self.local(local)?,
                other => return Err(imperative(other)),
            }
        }
        match last {
            Some(Stmt::Expr(expr, None)) => self.expr(expr),
            Some(Stmt::Local(local)) => {
                let help = "#[sysml::calc] must end with a return expression";
                Err(syn::Error::new_spanned(local, help))
            }
            Some(other) => Err(imperative(other)),
            None => {
                let help =
                    "#[sysml::calc] body must end with a SysML-transpilable return expression";
                Err(syn::Error::new_spanned(block, help))
            }
        }
    }

    fn local(&mut self, local: &syn::Local) -> syn::Result<()> {
        let pat = match &local.pat {
            Pat::Type(typed) => &*typed.pat,
            pat => pat,
        };
        let Pat::Ident(ident) = pat else {
            let help = "#[sysml::calc] `let` binding must use a simple identifier";
            return Err(syn::Error::new_spanned(pat, help));
        };
        let LocalInit { expr, diverge, .. } = local.init.as_ref().ok_or_else(|| {
            syn::Error::new_spanned(local, "#[sysml::calc] `let` binding must be initialized")
        })?;
        if let Some((else_tok, _)) = diverge {
            let help = "`let ... else` is forbidden in #[sysml::calc]";
            return Err(syn::Error::new_spanned(else_tok, help));
        }
        let expr = self.expr(expr)?;
        let rust_name = ident.ident.to_string();
        let name = snake_to_camel(&rust_name);
        self.bindings.insert(rust_name, quoted(&name));
        self.locals.push(quote! {
            ::sysml_dsl::ir::CalcLocal {
                name: ::std::string::String::from(#name),
                expr: ::sysml_dsl::ir::Formula::from(#expr),
            }
        });
        Ok(())
    }

    /// An expression as SysML text.
    fn expr(&mut self, expr: &syn::Expr) -> syn::Result<TokenStream> {
        let ctx = ExprContext::Calc {
            bindings: &self.bindings,
        };
        let transpiled = transpile_expr(expr, &ctx)?;
        for marker in transpiled.calc_callees.iter().map(calc_marker_path) {
            self.roots.name(marker.clone());
            self.callees.push(marker);
        }
        Ok(self.roots.text(&transpiled.sysml))
    }
}

fn imperative(stmt: &Stmt) -> syn::Error {
    syn::Error::new_spanned(
        stmt,
        "forbidden imperative statement inside #[sysml::calc]; only `let` bindings and a trailing SysML-transpilable return expression are permitted",
    )
}

/// The rest of the signature: no `async`, no `unsafe`, and a return type.
fn return_type(sig: &syn::Signature) -> syn::Result<RefName> {
    match &sig.output {
        ReturnType::Type(_, ty) => Ok(analyze_rust_type(ty).0),
        ReturnType::Default => Err(syn::Error::new_spanned(
            sig,
            "#[sysml::calc] function must declare an explicit return type",
        )),
    }
}

fn reject_qualifiers(sig: &syn::Signature) -> syn::Result<()> {
    if sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            sig.asyncness,
            "`async fn` is forbidden in #[sysml::calc] (semantic leakage prevented)",
        ));
    }
    if sig.unsafety.is_some() {
        return Err(syn::Error::new_spanned(
            sig.unsafety,
            "`unsafe fn` is forbidden in #[sysml::calc] (semantic leakage prevented)",
        ));
    }
    Ok(())
}

/// The feature whose rate of change the function computes, and the code that applies it.
fn rate_law(args: &KvArgs, func: &ItemFn) -> syn::Result<(TokenStream, Option<TokenStream>)> {
    match args.get_path("rate_of") {
        Some(feature) => law(&feature, func).map(|(name, step)| (name, Some(step))),
        None if args.get_str("rate_of").is_some() => {
            let help = "`rate_of` of a function is a path: `rate_of = ThermalMass::temperature_c`";
            Err(syn::Error::new_spanned(&func.sig.ident, help))
        }
        None => Ok((quote!(::std::option::Option::None), None)),
    }
}

fn expand_calc_fn(args: TokenStream, mut func: ItemFn) -> syn::Result<TokenStream> {
    let args: KvArgs = syn::parse2(args)?;
    let reflect = reflect_cfg(has_no_std_mode(&args, &func.attrs));
    reject_qualifiers(&func.sig)?;
    let doc = quote_opt_str(&extract_doc(&func.attrs));
    let name = extract_sysml_name_override(&func.attrs)?
        .or_else(|| args.get_str("name"))
        .unwrap_or_else(|| snake_to_camel(&func.sig.ident.to_string()));
    let return_name = args.get_str("return_name");
    let return_name = return_name.unwrap_or_else(|| "result".to_string());

    let mut body = CalcBody::default();
    for arg in &mut func.sig.inputs {
        body.param(arg)?;
    }
    let return_type = return_type(&func.sig)?;
    let result = body.statements(&func.block)?;
    let (rate_of, step) = rate_law(&args, &func)?;
    crate::tbd::reject_tbd(&func.attrs, "calc")?;

    let marker = format_ident!("__sysml_calc_marker_{}", func.sig.ident);
    let step = step.map(|step| quote!(#reflect #step));
    let probe = calc_probe_supported(&func).then(|| probe_impl(&func, &marker, &name, &reflect));
    func.attrs = strip_sysml_attrs(std::mem::take(&mut func.attrs));
    let in_units = crate::one_unit::body(&func.sig, &mut func.block, &marker, &Default::default())?;
    *func.block = crate::numbers::checked(*func.block);
    let callees = &body.callees;
    let CalcBody { params, locals, .. } = &body;
    Ok(quote! {
        #func

        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        pub struct #marker;

        #in_units

        #probe

        #step

        impl ::sysml_dsl::core_contracts::SysmlCalcCore for #marker {
            const SYSML_NAME: &'static str = #name;
            const RESULT: ::sysml_dsl::core_contracts::units::DimVal<'static> = Self::RESULT;
        }

        #reflect
        impl ::sysml_dsl::ir::SysmlCalc for #marker {
            fn calc_def() -> ::sysml_dsl::ir::CalcDef {
                ::sysml_dsl::ir::CalcDef {
                    name: ::std::string::String::from(#name),
                    doc: #doc,
                    params: ::std::vec![#(#params),*],
                    locals: ::std::vec![#(#locals),*],
                    return_name: ::std::string::String::from(#return_name),
                    return_type: ::std::string::String::from(#return_type),
                    result_expr: ::sysml_dsl::ir::Formula::from(#result),
                    rate_of: #rate_of,
                    ..::std::default::Default::default()
                }
            }
        }

        const _: fn() = || {
            #(::sysml_dsl::core_contracts::assert_calc_core::<#callees>();)*
        };
    })
}

/// Lets a test call the compiled function with plain numbers and compare it with the SysML text.
fn probe_impl(
    func: &ItemFn,
    marker: &syn::Ident,
    name: &str,
    reflect: &TokenStream,
) -> TokenStream {
    let fn_ident = &func.sig.ident;
    let arity = func.sig.inputs.len();
    let args = (0..arity).map(|i| quote!(a[#i] as _));
    quote! {
        #reflect
        impl #marker {
            /// IR-agreement probe (tests only): call the compiled calc with `f64` arguments.
            #[doc(hidden)]
            pub fn __sysml_calc_probe() -> ::sysml_dsl::ir::CalcProbe {
                fn __eval(a: &[f64]) -> f64 {
                    #fn_ident(#(#args),*) as f64
                }
                ::sysml_dsl::ir::CalcProbe {
                    name: #name,
                    arity: #arity,
                    eval: __eval,
                }
            }
        }
    }
}

/// `rate_of = ThermalMass::temperature_c` on `fn heating(mass: &ThermalMass, ..)`: the SysML name
/// of the feature, and `fn heating_step(mass: &mut ThermalMass, .., dt_s: f64)`.
fn law(feature: &syn::Path, func: &ItemFn) -> syn::Result<(TokenStream, TokenStream)> {
    let mut part = feature.clone();
    let field = part.segments.pop().map(|f| f.into_value().ident);
    part.segments.pop_punct();
    let Some(field) = field.filter(|_| !part.segments.is_empty()) else {
        let help = "`rate_of` is a field of a modeled type: `rate_of = ThermalMass::temperature_c`";
        return Err(syn::Error::new_spanned(feature, help));
    };
    let typed: Vec<_> = (func.sig.inputs.iter())
        .filter_map(|a| match a {
            FnArg::Typed(p) => Some(p),
            FnArg::Receiver(_) => None,
        })
        .collect();
    let is_changed = |p: &&&syn::PatType| matches!(&*p.ty, syn::Type::Reference(r) if *r.elem == syn::parse_quote!(#part));
    let Some(changed) = typed.iter().find(is_changed) else {
        let part = quote!(#part).to_string();
        let help = format!("the law needs a parameter `&{part}`, whose feature changes");
        return Err(syn::Error::new_spanned(&func.sig.inputs, help));
    };
    let subject = &changed.pat;
    let params = typed.iter().map(|p| match p.pat == *subject {
        true => quote!(#subject: &mut #part),
        false => quote!(#p),
    });
    let args = typed.iter().map(|p| &p.pat);
    let (vis, name) = (&func.vis, &func.sig.ident);
    let step = format_ident!("{name}_step");
    let doc =
        format!("Changes `{field}` by [`{name}`] over `dt_s` seconds; the rest stays as it is.");
    let written = format!("feature.{}", quoted(&snake_to_camel(&field.to_string())));
    let part_name = element_name(&part, "SysmlPartCore");
    let name_of = quote!(::std::option::Option::Some(::std::format!(
        "{}::{}",
        #part_name,
        ::sysml_dsl::ir::with_field_names(#written, &[(
            "feature",
            &<#part as ::sysml_dsl::core_contracts::FieldNames>::ALL,
        )])
        .trim_start_matches("feature.")
    )));
    let rate = quote!(#name(#(#args),*).to_scalar());
    let rate = crate::one_unit::rate(rate, &name.clone().into(), &part, &field);
    let step = quote! {
        #[doc = #doc]
        #[allow(clippy::all)]
        #vis fn #step(#(#params,)* dt_s: f64) {
            use ::sysml_dsl::core_contracts::{SetScalar, ToScalar};
            let start = #subject.#field.to_scalar();
            let end = ::sysml_dsl::ir::integrate(start, dt_s, |x| {
                #subject.#field.set_scalar(x);
                #rate
            });
            #subject.#field.set_scalar(end);
        }
    };
    Ok((name_of, step))
}

/// `true` when every parameter and the return type of a `#[sysml::calc] fn` is a plain
/// numeric scalar, so the expansion generates `__sysml_calc_probe` (`f64` in, `f64` out).
pub fn calc_probe_supported(func: &ItemFn) -> bool {
    fn numeric(ty: &syn::Type) -> bool {
        match ty {
            syn::Type::Path(tp) => {
                tp.path.segments.len() == 1
                    && matches!(
                        tp.path.segments[0].ident.to_string().as_str(),
                        "f64" | "f32" | "i64" | "i32" | "u64" | "u32" | "usize"
                    )
            }
            _ => false,
        }
    }
    let params_ok = func.sig.inputs.iter().all(|a| match a {
        FnArg::Typed(pt) => numeric(&pt.ty),
        FnArg::Receiver(_) => false,
    });
    let ret_ok = match &func.sig.output {
        ReturnType::Type(_, ty) => numeric(ty),
        ReturnType::Default => false,
    };
    params_ok && ret_ok && func.sig.generics.params.is_empty()
}
