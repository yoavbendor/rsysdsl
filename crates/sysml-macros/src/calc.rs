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
use syn::{Fields, FnArg, Item, ItemFn, ItemStruct, LocalInit, Meta, Pat, ReturnType, Stmt};

use crate::expr_transpile::{calc_marker_path, transpile_expr, ExprContext};
use crate::field_names::{quoted, Roots};
use crate::util::{
    analyze_rust_type, extract_doc, extract_sysml_name_override, has_no_std_mode, is_sysml_attr,
    parse_multiplicity_str, quote_opt_mult, quote_opt_str, reflect_cfg, snake_to_camel,
    strip_sysml_attrs, KvArgs,
};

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

fn expand_calc_struct(args: TokenStream, mut st: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &st.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&st.attrs);
    let sysml_name = extract_sysml_name_override(&st.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| st.ident.to_string());

    let mut local_tokens = Vec::new();
    let mut return_name = String::new();
    let mut return_type = String::new();
    let mut return_subsets: Option<String> = None;
    let mut result_expr = String::new();

    for attr in &st.attrs {
        if is_sysml_attr(attr, "local") {
            let lkv: KvArgs = attr.parse_args()?;
            let lname = lkv.get_str("name").unwrap_or_default();
            let lexpr = lkv.get_str("expr").unwrap_or_default();
            local_tokens.push(quote! {
                ::sysml_dsl::ir::CalcLocal {
                    name: ::std::string::String::from(#lname),
                    expr: ::std::string::String::from(#lexpr),
                }
            });
        } else if is_sysml_attr(attr, "return_expr") {
            let rkv: KvArgs = attr.parse_args()?;
            return_name = rkv.get_str("name").unwrap_or_default();
            return_type = rkv
                .get_str("ty")
                .or_else(|| rkv.get_str("type"))
                .unwrap_or_default();
            return_subsets = rkv.get_str("subsets");
            result_expr = rkv.get_str("expr").unwrap_or_default();
        }
    }

    let mut param_tokens = Vec::new();
    if let Fields::Named(fields) = &mut st.fields {
        for field in &mut fields.named {
            let fname_rust = field.ident.as_ref().unwrap().to_string();
            let mut fkv = KvArgs::default();
            for attr in &field.attrs {
                if is_sysml_attr(attr, "in_param") {
                    if let Meta::List(_) = &attr.meta {
                        fkv = attr.parse_args()?;
                    }
                }
            }
            let pname = extract_sysml_name_override(&field.attrs)?
                .or_else(|| fkv.get_str("name"))
                .unwrap_or_else(|| snake_to_camel(&fname_rust));
            let (rust_ty, _, rust_mult) = analyze_rust_type(&field.ty);
            let subsets = fkv.get_str("subsets");
            let type_name = fkv
                .get_str("ty")
                .or_else(|| fkv.get_str("type"))
                .unwrap_or_else(|| {
                    if subsets.is_some() {
                        String::new()
                    } else {
                        rust_ty
                    }
                });
            let mult = fkv
                .get_str("mult")
                .map(|m| parse_multiplicity_str(&m))
                .or(rust_mult);
            let subsets_tok = quote_opt_str(&subsets);
            let mult_tok = quote_opt_mult(&mult);
            param_tokens.push(quote! {
                ::sysml_dsl::ir::CalcParam {
                    name: ::std::string::String::from(#pname),
                    type_name: ::std::string::String::from(#type_name),
                    subsets: #subsets_tok,
                    multiplicity: #mult_tok,
                }
            });
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    let rate_of = quote_opt_str(&kv.get_str("rate_of"));
    crate::tbd::reject_tbd(&st.attrs, "calc")?;
    st.attrs = strip_sysml_attrs(std::mem::take(&mut st.attrs));
    let ident = &st.ident;
    let doc_tok = quote_opt_str(&doc);
    let ret_sub_tok = quote_opt_str(&return_subsets);

    Ok(quote! {
        #st

        impl ::sysml_dsl::core_contracts::SysmlCalcCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlCalc for #ident {
            fn calc_def() -> ::sysml_dsl::ir::CalcDef {
                ::sysml_dsl::ir::CalcDef {
                    short_name: ::std::option::Option::None,
                    name: ::std::string::String::from(#sysml_name),
                    doc: #doc_tok,
                    params: ::std::vec![#(#param_tokens),*],
                    locals: ::std::vec![#(#local_tokens),*],
                    return_name: ::std::string::String::from(#return_name),
                    return_type: ::std::string::String::from(#return_type),
                    return_subsets: #ret_sub_tok,
                    result_expr: ::std::string::String::from(#result_expr),
                    rate_of: #rate_of,
                }
            }
        }
    })
}

fn expand_calc_fn(args: TokenStream, mut func: ItemFn) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &func.attrs);
    let rcfg = reflect_cfg(is_no_std);
    if func.sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            func.sig.asyncness,
            "`async fn` is forbidden in #[sysml::calc] (semantic leakage prevented)",
        ));
    }
    if func.sig.unsafety.is_some() {
        return Err(syn::Error::new_spanned(
            func.sig.unsafety,
            "`unsafe fn` is forbidden in #[sysml::calc] (semantic leakage prevented)",
        ));
    }

    let doc = extract_doc(&func.attrs);
    let fn_ident = func.sig.ident.clone();
    let sysml_name = extract_sysml_name_override(&func.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| snake_to_camel(&fn_ident.to_string()));
    let return_name = kv
        .get_str("return_name")
        .unwrap_or_else(|| "result".to_string());

    let mut roots = Roots::default();
    let mut bindings: BTreeMap<String, String> = BTreeMap::new();
    let mut param_tokens = Vec::new();
    for arg in &func.sig.inputs {
        match arg {
            FnArg::Typed(pt) => {
                let pname_ident = match &*pt.pat {
                    Pat::Ident(pi) => &pi.ident,
                    other => {
                        return Err(syn::Error::new_spanned(
                            other,
                            "#[sysml::calc] parameters must be simple identifiers",
                        ));
                    }
                };
                let p_rust = pname_ident.to_string();
                let p_sysml = snake_to_camel(&p_rust);
                let by_value = match &*pt.ty {
                    syn::Type::Reference(r) => &*r.elem,
                    ty => ty,
                };
                let (p_ty, _, _) = analyze_rust_type(by_value);
                bindings.insert(p_rust, quoted(&p_sysml));
                roots.add_param(&quoted(&p_sysml), &pt.ty);
                param_tokens.push(quote! {
                    ::sysml_dsl::ir::CalcParam {
                        name: ::std::string::String::from(#p_sysml),
                        type_name: ::std::string::String::from(#p_ty),
                        subsets: ::std::option::Option::None,
                        multiplicity: ::std::option::Option::None,
                    }
                });
            }
            FnArg::Receiver(r) => {
                return Err(syn::Error::new_spanned(
                    r,
                    "`self` receiver is not allowed on #[sysml::calc] free functions",
                ));
            }
        }
    }

    let return_type = match &func.sig.output {
        ReturnType::Type(_, ty) => analyze_rust_type(ty).0,
        ReturnType::Default => {
            return Err(syn::Error::new_spanned(
                &func.sig,
                "#[sysml::calc] function must declare an explicit return type",
            ));
        }
    };

    let mut local_tokens = Vec::new();
    let mut all_callees = Vec::new();
    let mut result_expr_sysml: Option<String> = None;

    let stmts = &func.block.stmts;
    for (idx, stmt) in stmts.iter().enumerate() {
        let is_last = idx + 1 == stmts.len();
        match stmt {
            Stmt::Local(loc) => {
                if is_last {
                    return Err(syn::Error::new_spanned(
                        loc,
                        "#[sysml::calc] must end with a return expression",
                    ));
                }
                let pat_ident = match &loc.pat {
                    Pat::Ident(pi) => &pi.ident,
                    Pat::Type(pt) => match &*pt.pat {
                        Pat::Ident(pi) => &pi.ident,
                        other => {
                            return Err(syn::Error::new_spanned(
                                other,
                                "#[sysml::calc] `let` binding must use a simple identifier",
                            ));
                        }
                    },
                    other => {
                        return Err(syn::Error::new_spanned(
                            other,
                            "#[sysml::calc] `let` binding must use a simple identifier",
                        ));
                    }
                };
                let LocalInit { expr, diverge, .. } = loc.init.as_ref().ok_or_else(|| {
                    syn::Error::new_spanned(loc, "#[sysml::calc] `let` binding must be initialized")
                })?;
                if let Some((else_tok, _)) = diverge {
                    return Err(syn::Error::new_spanned(
                        else_tok,
                        "`let ... else` is forbidden in #[sysml::calc]",
                    ));
                }
                let ctx = ExprContext::Calc {
                    bindings: &bindings,
                };
                let transpiled = transpile_expr(expr, &ctx)?;
                all_callees.extend(transpiled.calc_callees);
                let l_rust = pat_ident.to_string();
                let l_sysml = snake_to_camel(&l_rust);
                let expr_str = roots.text(&transpiled.sysml);
                bindings.insert(l_rust, quoted(&l_sysml));
                local_tokens.push(quote! {
                    ::sysml_dsl::ir::CalcLocal {
                        name: ::std::string::String::from(#l_sysml),
                        expr: #expr_str,
                    }
                });
            }
            Stmt::Expr(expr, None) if is_last => {
                let ctx = ExprContext::Calc {
                    bindings: &bindings,
                };
                let transpiled = transpile_expr(expr, &ctx)?;
                all_callees.extend(transpiled.calc_callees);
                result_expr_sysml = Some(transpiled.sysml);
            }
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "forbidden imperative statement inside #[sysml::calc]; only `let` bindings and a trailing SysML-transpilable return expression are permitted",
                ));
            }
        }
    }

    let result_expr = result_expr_sysml.ok_or_else(|| {
        syn::Error::new_spanned(
            &func.block,
            "#[sysml::calc] body must end with a SysML-transpilable return expression",
        )
    })?;

    let result_expr = roots.text(&result_expr);
    let callee_checks = all_callees.iter().map(|callee| {
        let marker = calc_marker_path(callee);
        quote! {
            ::sysml_dsl::core_contracts::assert_calc_core::<#marker>();
        }
    });

    let (rate_of, step) = match kv.get_path("rate_of") {
        Some(feature) => law(&feature, &func)?,
        None if kv.get_str("rate_of").is_some() => {
            let help = "`rate_of` of a function is a path: `rate_of = ThermalMass::temperature_c`";
            return Err(syn::Error::new_spanned(&func.sig.ident, help));
        }
        None => (quote!(::std::option::Option::None), quote!()),
    };
    crate::tbd::reject_tbd(&func.attrs, "calc")?;
    let probe_impl = if calc_probe_supported(&func) {
        let arity = func.sig.inputs.len();
        let args = (0..arity).map(|i| quote!(a[#i] as _));
        let marker_ident = format_ident!("__sysml_calc_marker_{}", fn_ident);
        quote! {
            #rcfg
            impl #marker_ident {
                /// IR-agreement probe (tests only): call the compiled calc with `f64` arguments.
                #[doc(hidden)]
                pub fn __sysml_calc_probe() -> ::sysml_dsl::ir::CalcProbe {
                    fn __eval(a: &[f64]) -> f64 {
                        #fn_ident(#(#args),*) as f64
                    }
                    ::sysml_dsl::ir::CalcProbe {
                        name: #sysml_name,
                        arity: #arity,
                        eval: __eval,
                    }
                }
            }
        }
    } else {
        quote!()
    };
    func.attrs = strip_sysml_attrs(std::mem::take(&mut func.attrs));
    let marker_ident = format_ident!("__sysml_calc_marker_{}", fn_ident);
    let doc_tok = quote_opt_str(&doc);

    let unit_checks = crate::units_check::body_unit_asserts(&func.sig, &func.block)?;
    *func.block = crate::numbers::checked(*func.block);
    Ok(quote! {
        #func
        #unit_checks

        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        pub struct #marker_ident;

        #probe_impl

        #rcfg
        #step

        impl ::sysml_dsl::core_contracts::SysmlCalcCore for #marker_ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlCalc for #marker_ident {
            fn calc_def() -> ::sysml_dsl::ir::CalcDef {
                ::sysml_dsl::ir::CalcDef {
                    short_name: ::std::option::Option::None,
                    name: ::std::string::String::from(#sysml_name),
                    doc: #doc_tok,
                    params: ::std::vec![#(#param_tokens),*],
                    locals: ::std::vec![#(#local_tokens),*],
                    return_name: ::std::string::String::from(#return_name),
                    return_type: ::std::string::String::from(#return_type),
                    return_subsets: ::std::option::Option::None,
                    result_expr: #result_expr,
                    rate_of: #rate_of,
                }
            }
        }

        const _: fn() = || {
            #(#callee_checks)*
        };
    })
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
    let name_of = quote!(::std::option::Option::Some(::std::format!(
        "{}::{}",
        <#part as ::sysml_dsl::core_contracts::SysmlPartCore>::SYSML_NAME,
        ::sysml_dsl::ir::with_field_names(#written, &[(
            "feature",
            <#part as ::sysml_dsl::core_contracts::FieldNames>::RENAMED,
        )])
        .trim_start_matches("feature.")
    )));
    let step = quote! {
        #[doc = #doc]
        #[allow(clippy::all)]
        #vis fn #step(#(#params,)* dt_s: f64) {
            use ::sysml_dsl::core_contracts::{SetScalar, ToScalar};
            let start = #subject.#field.to_scalar();
            let end = ::sysml_dsl::ir::integrate(start, dt_s, |x| {
                #subject.#field.set_scalar(x);
                #name(#(#args),*).to_scalar()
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
