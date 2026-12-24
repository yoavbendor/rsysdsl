//! Proc-macro expansions for `#[sysml::port]`, `#[sysml::interface]`,
//! `#[sysml::item]`, `#[sysml::enum_def]`, and `#[sysml::connection]`.
//!
//! All compile-time contracts (`SysmlItemCore`, `SysmlPortCore`, `PortConnectable`,
//! `SymmetricPort`, `SysmlInterfaceCore`, `Specializes`) are `#![no_std]` zero-alloc;
//! IR reflection impls are gated under `#[cfg(feature = "reflect")]` when `no_std` is set.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Fields, ItemEnum, ItemStruct};

use crate::util::{
    analyze_rust_type, build_attr_usage_tokens, ensure_default_derives, extract_doc,
    extract_sysml_name_override, has_no_std_mode, is_sysml_attr, normalize_redefines_name,
    parse_multiplicity_str, path_to_sysml_string, quote_opt_mult, quote_opt_str, quote_vec_str,
    reflect_cfg, snake_to_camel, strip_sysml_attrs, KvArgs, PathList,
};

pub fn expand_item(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let is_abstract = kv.has_flag("abstract");
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    let mut specializes_paths = Vec::new();
    for attr in &item.attrs {
        if is_sysml_attr(attr, "specializes") {
            let list: PathList = attr.parse_args()?;
            specializes_paths.extend(list.paths.into_iter());
        }
    }
    let spec_names: Vec<String> = specializes_paths.iter().map(path_to_sysml_string).collect();

    let auto_default_impl = crate::util::build_auto_default_impl(&item)?;
    let mut attr_tokens = Vec::new();
    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            let fname = field.ident.as_ref().unwrap().to_string();
            attr_tokens.push(build_attr_usage_tokens(&fname, &field.ty, &field.attrs)?);
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    let def_tbd_tok = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    ensure_default_derives(&mut item, auto_default_impl.is_empty());
    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);
    let spec_impls = specializes_paths.iter().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_item_core::<#base>(); };
        }
    });

    Ok(quote! {
        #item
        #auto_default_impl

        impl ::sysml_dsl::core_contracts::SysmlItemCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }
        impl ::sysml_dsl::core_contracts::FlowEnd<#ident> for #ident {}


        #rcfg
        impl ::sysml_dsl::ir::SysmlItem for #ident {
            fn item_def() -> ::sysml_dsl::ir::ItemDef {
                ::sysml_dsl::ir::ItemDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    doc: #doc_tok,
                    specializes: #spec_tok,
                    attributes: ::std::vec![#(#attr_tokens),*],
                    tbd: #def_tbd_tok,
                }
            }
        }

        #(#spec_impls)*
    })
}

/// A definition with attributes only: `attribute def` or `flow def`.
pub fn expand_features(
    kind: &str,
    args: TokenStream,
    mut item: ItemStruct,
) -> syn::Result<TokenStream> {
    let kv: KvArgs = syn::parse2(args)?;
    let rcfg = reflect_cfg(has_no_std_mode(&kv, &item.attrs));
    let doc = quote_opt_str(&extract_doc(&item.attrs));
    let is_abstract = kv.has_flag("abstract");
    let name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());
    let mut bases = kv.get_all_str("specializes");
    let mut base_checks = Vec::new();
    for attr in item
        .attrs
        .iter()
        .filter(|a| is_sysml_attr(a, "specializes"))
    {
        for base in attr.parse_args::<PathList>()?.paths {
            bases.push(path_to_sysml_string(&base));
            base_checks.push(quote!(const _: fn(&#base) = |_| {};));
        }
    }
    let bases = quote_vec_str(&bases);
    let auto_default = crate::util::build_auto_default_impl(&item)?;
    let mut attributes = Vec::new();
    for field in &mut item.fields {
        let fname = field
            .ident
            .as_ref()
            .map(|i| i.to_string())
            .unwrap_or_default();
        attributes.push(build_attr_usage_tokens(&fname, &field.ty, &field.attrs)?);
        field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
    }
    crate::tbd::reject_tbd(&item.attrs, kind)?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    ensure_default_derives(&mut item, auto_default.is_empty());
    let ident = &item.ident;
    let (def, nested) = match kind {
        "flow_def" => (quote!(FlowDef), quote!()),
        _ => (
            quote!(AttributeDef),
            nested_impl(ident, &rcfg, quote!(Self::__sysml_def())),
        ),
    };
    Ok(quote! {
        #item
        #auto_default
        #rcfg
        impl #ident {
            #[doc(hidden)]
            pub fn __sysml_def() -> ::sysml_dsl::ir::#def {
                ::sysml_dsl::ir::#def {
                    name: ::std::string::String::from(#name),
                    is_abstract: #is_abstract,
                    doc: #doc,
                    specializes: #bases,
                    attributes: ::std::vec![#(#attributes),*],
                }
            }
        }
        #nested
        #(#base_checks)*
    })
}

/// The definition can stand inside a part: `#[sysml::nested(T)]`.
fn nested_impl(ident: &syn::Ident, rcfg: &TokenStream, def: TokenStream) -> TokenStream {
    quote! {
        #rcfg
        impl ::sysml_dsl::ir::SysmlNested for #ident {
            fn nest(part: &mut ::sysml_dsl::ir::PartDef) {
                ::sysml_dsl::ir::nest_member(part, #def);
            }
        }
    }
}

pub fn expand_enum_def(args: TokenStream, mut item: ItemEnum) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());
    let (value_names, values_impls) = match kv.has_flag("values") {
        true => crate::values::expand_enum(&item, &kv).map(|(n, i)| (Some(n), i))?,
        false => (None, quote!()),
    };

    let mut variant_names = Vec::new();
    let mut label_arms = Vec::new();
    for v in &mut item.variants {
        let over = extract_sysml_name_override(&v.attrs)?;
        if let Some(label) = &over {
            let vi = &v.ident;
            label_arms.push(quote!(Self::#vi { .. } => ::std::option::Option::Some(#label),));
        }
        let vname = over.unwrap_or_else(|| snake_to_camel(&v.ident.to_string().to_lowercase()));
        variant_names.push(vname);
        v.attrs = strip_sysml_attrs(std::mem::take(&mut v.attrs));
    }

    crate::tbd::reject_tbd(&item.attrs, "enum_def")?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);
    let variants_tok = quote_vec_str(value_names.as_ref().unwrap_or(&variant_names));
    let literals = value_names.as_ref().unwrap_or(&variant_names);
    let rust_names = item.variants.iter().map(|v| &v.ident);
    let nested = nested_impl(
        ident,
        &rcfg,
        quote!(<Self as ::sysml_dsl::ir::SysmlEnum>::enum_def()),
    );

    Ok(quote! {
        #item

        #values_impls
        #nested

        impl ::sysml_dsl::core_contracts::FlowEnd<#ident> for #ident {}
        impl ::sysml_dsl::core_contracts::SysmlEnumCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        impl #ident {
            #[doc(hidden)]
            #[allow(unreachable_patterns)]
            pub fn __sysml_literal(&self) -> &'static str {
                match self {
                    #(Self::#rust_names { .. } => #literals,)*
                    _ => "",
                }
            }
            /// The SysML name a `#[sysml::name(..)]` gives this variant (an attribute set to it refers to it so).
            #[doc(hidden)]
            #[allow(unreachable_patterns)]
            pub fn __sysml_label(&self) -> ::std::option::Option<&'static str> {
                match self {
                    #(#label_arms)*
                    _ => ::std::option::Option::None,
                }
            }
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlEnum for #ident {
            fn enum_def() -> ::sysml_dsl::ir::EnumDef {
                ::sysml_dsl::ir::EnumDef {
                    name: ::std::string::String::from(#sysml_name),
                    doc: #doc_tok,
                    variants: #variants_tok,
                }
            }
        }
    })
}

pub fn expand_port(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let is_abstract = kv.has_flag("abstract");
    let explicit_symmetric = kv.has_flag("symmetric");
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    let mut specializes_paths = Vec::new();
    for attr in &item.attrs {
        if is_sysml_attr(attr, "specializes") {
            let list: PathList = attr.parse_args()?;
            specializes_paths.extend(list.paths.into_iter());
        }
    }
    let spec_names: Vec<String> = specializes_paths.iter().map(path_to_sysml_string).collect();

    let values_impls = match kv.has_flag("values") {
        true => Some(crate::values::expand_struct(&item, &kv)?.impls),
        false => None,
    };
    let fill_values = values_impls
        .is_some()
        .then(|| crate::values::fill_attributes(&item.ident));
    let auto_default_impl = match &values_impls {
        Some(_) => quote!(),
        None => crate::util::build_auto_default_impl(&item)?,
    };

    let mut item_tokens = Vec::new();
    let mut attr_tokens = Vec::new();
    let mut item_type_checks = Vec::new();
    let mut carried: Vec<syn::Type> = Vec::new();
    let mut all_inout = true;
    let mut has_any_item = false;
    let mut declared_field_names: Vec<String> = Vec::new();
    let mut redef_checks = Vec::new();

    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            let fname_rust = field.ident.as_ref().unwrap().to_string();
            let fname_sysml = extract_sysml_name_override(&field.attrs)?
                .unwrap_or_else(|| snake_to_camel(&fname_rust));
            let is_in = field
                .attrs
                .iter()
                .any(|a| is_sysml_attr(a, "in_item") || is_sysml_attr(a, "in_param"));
            let is_out = field.attrs.iter().any(|a| {
                is_sysml_attr(a, "out")
                    || is_sysml_attr(a, "out_item")
                    || is_sysml_attr(a, "out_param")
            });
            let is_inout = field.attrs.iter().any(|a| {
                is_sysml_attr(a, "inout")
                    || is_sysml_attr(a, "inout_item")
                    || is_sysml_attr(a, "inout_param")
            });
            let is_attr = field.attrs.iter().any(|a| is_sysml_attr(a, "attr"));
            declared_field_names.push(fname_rust.clone());
            declared_field_names.push(fname_sysml.clone());
            if values_impls.is_some() {
                field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
                continue;
            }

            if is_attr {
                attr_tokens.push(build_attr_usage_tokens(
                    &fname_rust,
                    &field.ty,
                    &field.attrs,
                )?);
            } else {
                has_any_item = true;
                // `#[sysml::out_item(redefines)]` / `#[sysml::out_item(redefines = "reading")]`
                let mut ikv = KvArgs::default();
                for a in &field.attrs {
                    let is_dir_attr = [
                        "in_item",
                        "out_item",
                        "inout_item",
                        "in",
                        "out",
                        "inout",
                        "in_param",
                        "out_param",
                        "inout_param",
                    ]
                    .iter()
                    .any(|k| is_sysml_attr(a, k));
                    if is_dir_attr {
                        if let syn::Meta::List(_) = &a.meta {
                            ikv = a.parse_args()?;
                        }
                    }
                }
                let mut redefs: Vec<String> = ikv
                    .get_all_str("redefines")
                    .into_iter()
                    .map(normalize_redefines_name)
                    .collect();
                if redefs.is_empty() && ikv.has_flag("redefines") {
                    redefs.push(fname_sysml.clone());
                }
                if !redefs.is_empty() && specializes_paths.is_empty() {
                    return Err(syn::Error::new_spanned(
                        &field.ident,
                        "`redefines` on a port item needs `#[sysml::specializes(BasePort)]` on the port",
                    ));
                }
                for r in &redefs {
                    if !r.contains("::") && !r.contains('.') {
                        let r_str = r.as_str();
                        let ancestor_checks = specializes_paths
                            .iter()
                            .map(|base_path| quote!(#base_path::__sysml_has_field(#r_str)));
                        redef_checks.push(quote! {
                            const _: () = assert!(
                                #(#ancestor_checks)||*,
                                concat!("`redefines` target item `", #r_str, "` does not exist on any specialized ancestor port")
                            );
                        });
                    }
                }
                let redefs_tok = quote_vec_str(&redefs);
                let dir_tok = if is_in {
                    all_inout = false;
                    quote!(::std::option::Option::Some(::sysml_dsl::ir::Direction::In))
                } else if is_out {
                    all_inout = false;
                    quote!(::std::option::Option::Some(::sysml_dsl::ir::Direction::Out))
                } else if is_inout {
                    quote!(::std::option::Option::Some(
                        ::sysml_dsl::ir::Direction::InOut
                    ))
                } else {
                    all_inout = false;
                    quote!(::std::option::Option::None)
                };
                let (ty_name, _, mult) = analyze_rust_type(&field.ty);
                let mult_tok = quote_opt_mult(&mult);
                let fty = &field.ty;
                if !carried.contains(fty) {
                    carried.push(fty.clone());
                }
                item_type_checks
                    .push(quote! { ::sysml_dsl::core_contracts::assert_item_core::<#fty>(); });
                item_tokens.push(quote! {
                    ::sysml_dsl::ir::DirectedItem {
                        direction: #dir_tok,
                        name: ::std::string::String::from(#fname_sysml),
                        type_name: ::std::string::String::from(#ty_name),
                        multiplicity: #mult_tok,
                        subsets: ::std::vec![],
                        redefines: #redefs_tok,
                        doc: ::std::option::Option::None,
                    }
                });
            }
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    let own_field_checks = declared_field_names
        .iter()
        .map(|n| quote!(::sysml_dsl::core_contracts::const_str_eq(name, #n)));
    let parent_field_checks = specializes_paths
        .iter()
        .map(|base| quote!(#base::__sysml_has_field(name)));
    let has_field_expr = quote!(false #(|| #own_field_checks)* #(|| #parent_field_checks)*);

    let is_symmetric = explicit_symmetric || (has_any_item && all_inout);

    let def_tbd_tok = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let has_default = values_impls.is_some() || !auto_default_impl.is_empty();
    ensure_default_derives(&mut item, !has_default);
    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);

    let spec_impls = specializes_paths.iter().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_port_core::<#base>(); };
        }
    });

    let symmetric_impls = if is_symmetric {
        quote! {
            impl ::sysml_dsl::core_contracts::SymmetricPort for #ident {}
            impl ::sysml_dsl::core_contracts::PortConnectable<#ident> for #ident {}
        }
    } else {
        quote!()
    };

    Ok(quote! {
        #item
        #auto_default_impl
        #values_impls

        impl #ident {
            #[doc(hidden)]
            #[allow(dead_code)]
            pub const fn __sysml_has_field(name: &str) -> bool {
                #has_field_expr
            }
        }

        impl ::sysml_dsl::core_contracts::SysmlPortCore for #ident {
            type Conjugate = ::sysml_dsl::core_contracts::Conjugated<#ident>;
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlPort for #ident {
            fn port_def() -> ::sysml_dsl::ir::PortDef {
                #[allow(unused_mut)]
                let mut d = ::sysml_dsl::ir::PortDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    doc: #doc_tok,
                    specializes: #spec_tok,
                    is_symmetric: #is_symmetric,
                    items: ::std::vec![#(#item_tokens),*],
                    attributes: ::std::vec![#(#attr_tokens),*],
                    tbd: #def_tbd_tok,
                };
                #fill_values
                d
            }
        }

        #(impl ::sysml_dsl::core_contracts::FlowEnd<#carried> for #ident {})*

        impl ::sysml_dsl::core_contracts::PortConnectable<::sysml_dsl::core_contracts::Conjugated<#ident>> for #ident {}
        #symmetric_impls

        const _: fn() = || {
            #(#item_type_checks)*
        };

        #(#spec_impls)*
        #(#redef_checks)*
    })
}

pub fn expand_interface(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args.clone())?
    };
    if kv.has_flag("values") {
        return crate::values::expand_def("interface", args, item);
    }
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let is_abstract = kv.has_flag("abstract");
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    let mut specializes_paths = Vec::new();
    for attr in &item.attrs {
        if is_sysml_attr(attr, "specializes") {
            let list: PathList = attr.parse_args()?;
            specializes_paths.extend(list.paths.into_iter());
        }
    }
    let spec_names: Vec<String> = specializes_paths.iter().map(path_to_sysml_string).collect();

    let auto_default_impl = crate::util::build_auto_default_impl(&item)?;
    ensure_default_derives(&mut item, false);

    let mut end_tokens = Vec::new();
    let mut end_types = Vec::new();
    let mut attr_tokens = Vec::new();
    let mut redef_checks = Vec::new();
    let mut declared_field_names: Vec<String> = Vec::new();

    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            let fname_rust = field.ident.as_ref().unwrap().to_string();
            let fname_sysml_default = extract_sysml_name_override(&field.attrs)?
                .unwrap_or_else(|| snake_to_camel(&fname_rust));
            declared_field_names.push(fname_rust.clone());
            declared_field_names.push(fname_sysml_default.clone());
            let is_attr = field.attrs.iter().any(|a| is_sysml_attr(a, "attr"));
            if is_attr {
                if !specializes_paths.is_empty() {
                    let mut akv = KvArgs::default();
                    for a in &field.attrs {
                        if is_sysml_attr(a, "attr") {
                            if let syn::Meta::List(_) = &a.meta {
                                akv = a.parse_args()?;
                            }
                        }
                    }
                    let mut redefs = akv.get_all_str("redefines");
                    if redefs.is_empty() && akv.has_flag("redefines") {
                        redefs.push(fname_sysml_default.clone());
                    }
                    for r in &redefs {
                        if !r.contains("::") && !r.contains('.') {
                            let r_str = r.as_str();
                            let ancestor_checks = specializes_paths
                                .iter()
                                .map(|base_path| quote!(#base_path::__sysml_has_field(#r_str)));
                            redef_checks.push(quote! {
                                const _: () = assert!(
                                    #(#ancestor_checks)||*,
                                    concat!("`redefines` target field `", #r_str, "` does not exist on any specialized ancestor interface")
                                );
                            });
                        }
                    }
                }
                attr_tokens.push(build_attr_usage_tokens(
                    &fname_rust,
                    &field.ty,
                    &field.attrs,
                )?);
                field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
                continue;
            }

            let fname_sysml = fname_sysml_default;
            let mut fkv = KvArgs::default();
            for a in &field.attrs {
                if is_sysml_attr(a, "end") {
                    if let syn::Meta::List(_) = &a.meta {
                        fkv = a.parse_args()?;
                    }
                }
            }
            let (ty_name, conjugated, rust_mult) = analyze_rust_type(&field.ty);
            let mult = fkv
                .get_str("mult")
                .map(|m| parse_multiplicity_str(&m))
                .or(rust_mult);
            let mult_tok = quote_opt_mult(&mult);
            end_types.push(field.ty.clone());
            end_tokens.push(quote! {
                ::sysml_dsl::ir::InterfaceEnd {
                    name: ::std::string::String::from(#fname_sysml),
                    type_name: ::std::string::String::from(#ty_name),
                    conjugated: #conjugated,
                    multiplicity: #mult_tok,
                }
            });
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    let (end_a_tok, end_b_tok, ends_check_tok, has_ends_tok) = if end_types.len() == 2 {
        let end_a = &end_types[0];
        let end_b = &end_types[1];
        (
            quote!(#end_a),
            quote!(#end_b),
            if kv.has_flag("adapts") {
                // The interface itself says how two unlike ports fit.
                quote! {
                    const _: fn() = || {
                        ::sysml_dsl::core_contracts::assert_port_core::<#end_a>();
                        ::sysml_dsl::core_contracts::assert_port_core::<#end_b>();
                    };
                }
            } else {
                quote! {
                    const _: fn() = || {
                        ::sysml_dsl::core_contracts::assert_interface_ends_core::<#end_a, #end_b>();
                    };
                }
            },
            quote!(true),
        )
    } else if end_types.is_empty() && !specializes_paths.is_empty() {
        let base = &specializes_paths[0];
        let ident_str = item.ident.to_string();
        let concrete_check = if is_abstract {
            quote!()
        } else {
            let msg = format!(
                "concrete #[sysml::interface] `{ident_str}` inherits no `end` ports from its abstract base interface; declare two #[sysml::end] port fields"
            );
            quote! {
                const _: () = assert!(
                    <#base as ::sysml_dsl::core_contracts::SysmlInterfaceCore>::HAS_ENDS,
                    #msg
                );
            }
        };
        (
            quote!(<#base as ::sysml_dsl::core_contracts::SysmlInterfaceCore>::EndA),
            quote!(<#base as ::sysml_dsl::core_contracts::SysmlInterfaceCore>::EndB),
            concrete_check,
            quote!(<#base as ::sysml_dsl::core_contracts::SysmlInterfaceCore>::HAS_ENDS),
        )
    } else if end_types.is_empty() && is_abstract {
        // Pure taxonomy base (`#[sysml::interface(abstract)] pub struct EnergyChannel {}`):
        // emits `abstract interface def EnergyChannel;` and carries placeholder ends that
        // connect to nothing, so only specializations declaring real ends can be connected.
        (
            quote!(::sysml_dsl::core_contracts::NoInterfaceEnds),
            quote!(::sysml_dsl::core_contracts::NoInterfaceEnds),
            quote!(),
            quote!(false),
        )
    } else {
        return Err(syn::Error::new_spanned(
            &item.ident,
            "#[sysml::interface] struct must declare two `end` port fields (or inherit them via #[sysml::specializes(BaseInterface)]); only an `#[sysml::interface(abstract)]` classification base may declare none",
        ));
    };

    let def_tbd_tok = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);

    let spec_impls = specializes_paths.iter().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_interface_core::<#base>(); };
        }
    });

    let own_field_checks = declared_field_names
        .iter()
        .map(|n| quote!(::sysml_dsl::core_contracts::const_str_eq(name, #n)));
    let parent_field_checks = specializes_paths
        .iter()
        .map(|base| quote!(#base::__sysml_has_field(name)));
    let has_field_expr = quote!(false #(|| #own_field_checks)* #(|| #parent_field_checks)*);

    Ok(quote! {
        #item

        #auto_default_impl

        impl #ident {
            #[doc(hidden)]
            #[allow(dead_code)]
            pub const fn __sysml_has_field(name: &str) -> bool {
                #has_field_expr
            }
        }

        impl ::sysml_dsl::core_contracts::SysmlInterfaceCore for #ident {
            type EndA = #end_a_tok;
            type EndB = #end_b_tok;
            const SYSML_NAME: &'static str = #sysml_name;
            const HAS_ENDS: bool = #has_ends_tok;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlInterface for #ident {
            fn interface_def() -> ::sysml_dsl::ir::InterfaceDef {
                ::sysml_dsl::ir::InterfaceDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    doc: #doc_tok,
                    specializes: #spec_tok,
                    attributes: ::std::vec![#(#attr_tokens),*],
                    ends: ::std::vec![#(#end_tokens),*],
                    tbd: #def_tbd_tok,
                }
            }
        }

        #ends_check_tok
        #(#spec_impls)*
        #(#redef_checks)*
    })
}

pub fn expand_connection(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let is_abstract = kv.has_flag("abstract");
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    let mut end_tokens = Vec::new();
    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            let fname_rust = field.ident.as_ref().unwrap().to_string();
            let fname_sysml = extract_sysml_name_override(&field.attrs)?
                .unwrap_or_else(|| snake_to_camel(&fname_rust));
            let mut fkv = KvArgs::default();
            for a in &field.attrs {
                if is_sysml_attr(a, "end")
                    || is_sysml_attr(a, "part")
                    || is_sysml_attr(a, "requirement_ref")
                {
                    if let syn::Meta::List(_) = &a.meta {
                        fkv = a.parse_args()?;
                    }
                }
            }
            let kind_kw = fkv.get_str("kind").unwrap_or_else(|| "part".to_string());
            let is_ref = fkv.has_flag("ref") || true;
            let subsets = fkv.get_all_str("subsets");
            let subsets_tok = quote_vec_str(&subsets);
            let (ty_name, _, rust_mult) = analyze_rust_type(&field.ty);
            let mult = fkv
                .get_str("mult")
                .map(|m| parse_multiplicity_str(&m))
                .or(rust_mult);
            let mult_tok = quote_opt_mult(&mult);
            end_tokens.push(quote! {
                ::sysml_dsl::ir::ConnectionEndDecl {
                    is_ref: #is_ref,
                    kind_keyword: ::std::string::String::from(#kind_kw),
                    name: ::std::string::String::from(#fname_sysml),
                    type_name: ::std::string::String::from(#ty_name),
                    multiplicity: #mult_tok,
                    subsets: #subsets_tok,
                }
            });
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    crate::tbd::reject_tbd(&item.attrs, "connection")?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);

    Ok(quote! {
        #item

        #rcfg
        impl #ident {
            pub fn connection_def() -> ::sysml_dsl::ir::ConnectionDef {
                ::sysml_dsl::ir::ConnectionDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    doc: #doc_tok,
                    specializes: ::std::vec![],
                    ends: ::std::vec![#(#end_tokens),*],
                }
            }
        }
    })
}
