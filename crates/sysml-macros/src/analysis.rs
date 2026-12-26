//! Proc-macro expansion for `#[sysml::analysis]` (`analysis def` and `analysis` usages).

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Fields, ItemStruct, LitStr, Meta};

use crate::util::{
    analyze_rust_type, extract_doc, extract_sysml_name_override, has_no_std_mode, is_sysml_attr,
    parse_multiplicity_str, quote_formulas, quote_opt_mult, quote_opt_str, quote_vec_str,
    reflect_cfg, snake_to_camel, strip_sysml_attrs, KvArgs, PathList, RefName,
};

/// A field with `#[sysml::in_param(..)]`, `out_param`, `inout_param` or `attr`.
fn analysis_param(field: &syn::Field) -> syn::Result<TokenStream> {
    let mut direction = quote!(::std::option::Option::None);
    let mut kv = KvArgs::default();
    let kinds = [
        ("in_param", Some(quote!(In))),
        ("out_param", Some(quote!(Out))),
        ("inout_param", Some(quote!(InOut))),
        ("attr", None),
    ];
    for attr in &field.attrs {
        let Some((_, way)) = kinds.iter().find(|(word, _)| is_sysml_attr(attr, word)) else {
            continue;
        };
        if let Some(way) = way {
            direction = quote!(::std::option::Option::Some(::sysml_dsl::ir::Direction::#way));
        }
        if let Meta::List(_) = &attr.meta {
            kv = attr.parse_args()?;
        }
    }
    crate::units_check::validate_unit_kv(&kv)?;
    crate::tbd::reject_tbd(&field.attrs, "in_param")?;
    let doc = quote_opt_str(&extract_doc(&field.attrs));
    let rust_name = field.ident.as_ref().unwrap().to_string();
    let name = extract_sysml_name_override(&field.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| snake_to_camel(&rust_name));
    let (_, _, rust_mult) = analyze_rust_type(&field.ty);
    let mult = kv.get_str("mult").map(|m| parse_multiplicity_str(&m));
    let mult = quote_opt_mult(&mult.or(rust_mult));
    let subsets = quote_vec_str(&kv.get_all_str("subsets"));
    let redefines = quote_vec_str(&kv.get_all_str("redefines"));
    let type_name = kv.get_str("ty").or_else(|| kv.get_str("type"));
    let type_name = quote_opt_str(&type_name.filter(|t| !t.is_empty()));
    let (value, is_default) = crate::calc::param_value(&kv);
    let unit = quote_opt_str(&kv.get_str("unit"));
    Ok(quote! {
        ::sysml_dsl::ir::AnalysisParam {
            direction: #direction,
            name: ::std::string::String::from(#name),
            doc: #doc,
            type_name: #type_name,
            subsets: #subsets,
            redefines: #redefines,
            multiplicity: #mult,
            value: #value,
            is_default: #is_default,
            unit: #unit,
        }
    })
}

pub fn expand_analysis(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = syn::parse2(args)?;
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let is_usage = kv.has_flag("usage");
    let usage_ty = kv.get_str("ty").or_else(|| kv.get_str("type"));
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    let mut specializes: Vec<RefName> = Vec::new();
    let mut subject_tok = quote!(::std::option::Option::None);
    let mut assert_constraints = Vec::new();

    for attr in &item.attrs {
        if is_sysml_attr(attr, "specializes") {
            let list: PathList = attr.parse_args()?;
            for p in list.paths {
                specializes.push(RefName::of(&p));
            }
        } else if is_sysml_attr(attr, "subject") {
            let skv: KvArgs = attr.parse_args()?;
            let sname = skv.get_str("name").unwrap_or_else(|| "subject".to_string());
            let sty = skv.get_type("ty").unwrap_or_else(|| "".into());
            subject_tok = quote!(::std::option::Option::Some(::sysml_dsl::ir::SubjectDecl {
                name: ::std::string::String::from(#sname),
                type_name: ::std::string::String::from(#sty),
            }));
        } else if is_sysml_attr(attr, "assert_constraint") {
            let s: LitStr = attr.parse_args()?;
            assert_constraints.push(s.value());
        }
    }

    let mut param_tokens = Vec::new();
    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            param_tokens.push(analysis_param(field)?);
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    crate::tbd::reject_tbd(&item.attrs, "analysis")?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&specializes);
    let cons_tok = quote_formulas(&assert_constraints);

    let member_body = if is_usage {
        let usage_ty_tok = quote_opt_str(&usage_ty);
        quote! {
            ::sysml_dsl::ir::PackageMember::AnalysisUsage(::sysml_dsl::ir::AnalysisUsage {
                name: ::std::string::String::from(#sysml_name),
                type_name: #usage_ty_tok,
                doc: #doc_tok,
                subject: #subject_tok,
                params: ::std::vec![#(#param_tokens),*],
                assert_constraints: #cons_tok,
            })
        }
    } else {
        quote! {
            ::sysml_dsl::ir::PackageMember::AnalysisDef(::sysml_dsl::ir::AnalysisDef {
                name: ::std::string::String::from(#sysml_name),
                doc: #doc_tok,
                specializes: #spec_tok,
                subject: #subject_tok,
                params: ::std::vec![#(#param_tokens),*],
                assert_constraints: #cons_tok,
            })
        }
    };

    Ok(quote! {
        #item

        #rcfg
        impl #ident {
            pub fn analysis_member() -> ::sysml_dsl::ir::PackageMember {
                #member_body
            }
        }
    })
}
