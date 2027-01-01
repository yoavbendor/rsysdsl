//! Proc-macro expansions for `#[sysml::port]`, `#[sysml::item]`, `#[sysml::enum_def]` and
//! `#[sysml::connection]`.
//!
//! All compile-time contracts (`SysmlItemCore`, `SysmlPortCore`, `PortConnectable`,
//! `SymmetricPort`, `SysmlInterfaceCore`, `Specializes`) are `#![no_std]` zero-alloc;
//! IR reflection impls are gated under `#[cfg(feature = "reflect")]` when `no_std` is set.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Attribute, Field, Fields, Ident, ItemEnum, ItemStruct};

use crate::attr_usage::build_attr_usage_tokens;
use crate::def::{args_of, field_names, has_field_fn, redefined, strip, Def};
use crate::util::{
    analyze_rust_type, ensure_default_derives, extract_doc, extract_sysml_name_override,
    has_no_std_mode, is_sysml_attr, normalize_redefines_name, parse_multiplicity_str,
    quote_opt_mult, quote_opt_str, quote_vec_str, reflect_cfg, snake_to_camel, strip_sysml_attrs,
    unwrap_container_type, KvArgs, PathList, RefName,
};

pub fn expand_item(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let def = Def::read(args, &item.attrs, &item.ident)?;
    let auto_default_impl = crate::util::build_auto_default_impl(&mut item)?;
    let mut attributes = Vec::new();
    for field in &mut item.fields {
        if let Some(name) = &field.ident {
            attributes.push(build_attr_usage_tokens(
                &name.to_string(),
                &field.ty,
                &field.attrs,
            )?);
            strip(&mut field.attrs);
        }
    }

    let tbd = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    strip(&mut item.attrs);
    ensure_default_derives(&mut item, auto_default_impl.is_empty());
    let ident = &item.ident;
    let specializes = def.specializes(ident, &quote!(assert_item_core));
    let Def {
        reflect,
        doc,
        name,
        is_abstract,
        base_names,
        ..
    } = &def;
    Ok(quote! {
        #item
        #auto_default_impl

        impl ::sysml_dsl::core_contracts::SysmlItemCore for #ident {
            const SYSML_NAME: &'static str = #name;
        }
        impl ::sysml_dsl::core_contracts::FlowEnd<#ident> for #ident {}


        #reflect
        impl ::sysml_dsl::ir::SysmlItem for #ident {
            fn item_def() -> ::sysml_dsl::ir::ItemDef {
                ::sysml_dsl::ir::ItemDef {
                    name: ::std::string::String::from(#name),
                    is_abstract: #is_abstract,
                    doc: #doc,
                    specializes: #base_names,
                    attributes: ::std::vec![#(#attributes),*],
                    tbd: #tbd,
                }
            }
        }

        #specializes
    })
}

/// The attributes that the fields are, and every name that a field goes by.
fn attribute_fields(item: &mut ItemStruct) -> syn::Result<(Vec<TokenStream>, Vec<String>)> {
    let mut attributes = Vec::new();
    let mut names = Vec::new();
    for field in &mut item.fields {
        let (rust_name, sysml_name) = field_names(field)?;
        names.extend([rust_name.clone(), sysml_name]);
        names.extend(field.attrs.iter().find_map(crate::field_names::name_in));
        attributes.push(build_attr_usage_tokens(
            &rust_name,
            &field.ty,
            &field.attrs,
        )?);
        field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
    }
    Ok((attributes, names))
}

/// The names in `specializes = ".."`, then the types in `#[sysml::specializes(..)]`, and these types.
fn written_bases(kv: &KvArgs, attrs: &[Attribute]) -> syn::Result<(Vec<RefName>, Vec<syn::Path>)> {
    let names = kv.get_all_str("specializes").into_iter();
    let mut names = Vec::from_iter(names.map(RefName::from));
    let mut types = Vec::new();
    for attr in attrs.iter().filter(|a| is_sysml_attr(a, "specializes")) {
        types.extend(attr.parse_args::<PathList>()?.paths);
    }
    names.extend(types.iter().map(RefName::of));
    Ok((names, types))
}

/// A definition with attributes only: `attribute def`, `flow def` or `metadata def`.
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
    let (bases, base_types) = written_bases(&kv, &item.attrs)?;
    let has_unseen_base = bases.len() > base_types.len();
    let bases = quote_vec_str(&bases);
    let auto_default = crate::util::build_auto_default_impl(&mut item)?;
    let (attributes, names) = attribute_fields(&mut item)?;
    crate::tbd::reject_tbd(&item.attrs, kind)?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    ensure_default_derives(&mut item, auto_default.is_empty());
    let ident = &item.ident;
    let has_field = has_field_fn(ident, &names, &base_types, has_unseen_base);
    let mut more = quote!();
    let (def, nested) = match kind {
        "flow_def" => (quote!(FlowDef), quote!()),
        "metadata_def" => {
            let short_name = quote_opt_str(&kv.get_str("short"));
            let base_type = quote_opt_str(&kv.get_str("base_type"));
            more = quote!(short_name: #short_name, base_type: #base_type,);
            (quote!(MetadataDef), quote!())
        }
        _ => (
            quote!(AttributeDef),
            nested_impl(ident, &rcfg, quote!(Self::__sysml_def())),
        ),
    };
    Ok(quote! {
        #item
        #auto_default
        #has_field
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
                    #more
                }
            }
        }
        #nested
        #(const _: fn(&#base_types) = |_| {};)*
    })
}

fn check_view(def: &Def, item: &ItemStruct) -> syn::Result<()> {
    if !item.fields.is_empty() {
        let text = "a view has no fields: write `pub struct Name;`";
        return Err(syn::Error::new_spanned(&item.fields, text));
    }
    let what = "#[sysml::view(...)]";
    let flags = ["no_std", "def", "abstract"];
    (def.args).reject_unknown_keys(item.ident.span(), what, &flags, &["name", "ty"], &["ty"])?;
    if !def.args.has_flag("def") && (def.is_abstract || !def.bases.is_empty()) {
        let text = "only a view definition is `abstract` or `specializes`: `#[sysml::view(def)]`";
        return Err(syn::Error::new_spanned(&item.ident, text));
    }
    crate::tbd::reject_tbd(&item.attrs, "view")
}

/// `view name : Type;`, or `view def Name :> Base;` with `#[sysml::view(def)]`.
pub fn expand_view(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let def = Def::read(args, &item.attrs, &item.ident)?;
    check_view(&def, &item)?;
    strip(&mut item.attrs);
    let ident = &item.ident;
    let type_name = quote_opt_str(&def.args.get_type("ty"));
    let Def {
        reflect,
        doc,
        name,
        is_abstract,
        base_names,
        ..
    } = &def;
    if def.args.has_flag("def") {
        return Ok(quote! {
            #item
            #reflect
            impl #ident {
                #[doc(hidden)]
                pub fn __sysml_view_def() -> ::sysml_dsl::ir::ViewDef {
                    ::sysml_dsl::ir::ViewDef {
                        name: ::std::string::String::from(#name),
                        is_abstract: #is_abstract,
                        doc: #doc,
                        specializes: #base_names,
                    }
                }
            }
        });
    }
    Ok(quote! {
        #item
        #reflect
        impl #ident {
            #[doc(hidden)]
            pub fn __sysml_usage() -> ::sysml_dsl::ir::ViewUsage {
                ::sysml_dsl::ir::ViewUsage {
                    name: ::std::string::String::from(#name),
                    type_name: #type_name,
                    doc: #doc,
                }
            }
        }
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
    let kv: KvArgs = syn::parse2(args)?;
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

/// What the fields of a port say.
#[derive(Default)]
struct PortFields {
    /// Every name a specializing port may redefine.
    names: Vec<String>,
    attributes: Vec<TokenStream>,
    items: Vec<TokenStream>,
    /// The types that flow through the port, each once.
    carried: Vec<syn::Type>,
    checks: Vec<TokenStream>,
    redefinition_checks: TokenStream,
    /// Every item goes both ways: the port fits itself.
    symmetric: bool,
}

const DIRECTIONS: [(&str, [&str; 3]); 3] = [
    ("In", ["in_item", "in_param", "in"]),
    ("Out", ["out_item", "out_param", "out"]),
    ("InOut", ["inout_item", "inout_param", "inout"]),
];

/// An `item` in a port or a part. `redefines` are SysML names.
pub fn item_usage(
    field: &Field,
    name: &str,
    args: &KvArgs,
    direction: &TokenStream,
    redefines: &[String],
) -> TokenStream {
    let (rust_type, _, rust_mult) = analyze_rust_type(&field.ty);
    let type_name = match args.has_flag("untyped") {
        true => "".into(),
        false => rust_type,
    };
    let mult = args.get_str("mult").map(|m| parse_multiplicity_str(&m));
    let mult = quote_opt_mult(&mult.or(rust_mult));
    let (subsets, redefines) = (
        quote_vec_str(&args.get_all_str("subsets")),
        quote_vec_str(redefines),
    );
    let doc = quote_opt_str(&extract_doc(&field.attrs));
    quote! {
        ::sysml_dsl::ir::DirectedItem {
            direction: #direction,
            name: ::std::string::String::from(#name),
            type_name: ::std::string::String::from(#type_name),
            multiplicity: #mult,
            subsets: #subsets,
            redefines: #redefines,
            doc: #doc,
        }
    }
}

/// The `Direction` variant a field's attributes name.
pub fn direction(attrs: &[Attribute]) -> Option<&'static str> {
    let named = |kinds: &[&str]| {
        attrs
            .iter()
            .any(|a| kinds.iter().any(|k| is_sysml_attr(a, k)))
    };
    let found = DIRECTIONS.iter().find(|(_, kinds)| named(kinds));
    found.map(|(direction, _)| *direction)
}

impl PortFields {
    /// `with_values`: the attributes are read from a value of the port, not here.
    fn read(fields: &mut Fields, def: &Def, with_values: bool) -> syn::Result<Self> {
        let mut out = Self {
            symmetric: true,
            ..Self::default()
        };
        for field in fields.iter_mut().filter(|f| f.ident.is_some()) {
            let (rust_name, name) = field_names(field)?;
            let is_attr = field.attrs.iter().any(|a| is_sysml_attr(a, "attr"));
            if with_values {
                // Nothing to read.
            } else if is_attr {
                let usage = build_attr_usage_tokens(&rust_name, &field.ty, &field.attrs)?;
                out.attributes.push(usage);
            } else {
                out.item(field, &name, def)?;
            }
            out.names.extend([rust_name, name]);
            strip(&mut field.attrs);
        }
        out.symmetric &= !out.items.is_empty();
        Ok(out)
    }

    fn item(&mut self, field: &Field, name: &str, def: &Def) -> syn::Result<()> {
        // `#[sysml::out_item(redefines)]` / `#[sysml::out_item(redefines = "reading")]`
        let mut kinds = DIRECTIONS.map(|(_, kinds)| kinds).concat();
        kinds.push("item");
        let args = args_of(&field.attrs, &kinds)?;
        let sysml_name = |given: String| match given == name {
            true => given,
            false => normalize_redefines_name(given),
        };
        let redefines = redefined(&args, name).into_iter();
        let redefines: Vec<String> = redefines.map(sysml_name).collect();
        if !redefines.is_empty() && def.bases.is_empty() {
            return Err(syn::Error::new_spanned(
                &field.ident,
                "`redefines` on a port item needs `#[sysml::specializes(BasePort)]` on the port",
            ));
        }
        self.redefinition_checks
            .extend(def.check_redefined(field, &redefines, ("item", "port")));

        let direction = direction(&field.attrs);
        self.symmetric &= direction == Some("InOut");
        let direction = match direction.map(|d| format_ident!("{d}")) {
            Some(d) => quote!(::std::option::Option::Some(::sysml_dsl::ir::Direction::#d)),
            None => quote!(::std::option::Option::None),
        };
        if !args.has_flag("untyped") {
            let ty = unwrap_container_type(&field.ty).unwrap_or_else(|| field.ty.clone());
            self.checks
                .push(quote! { ::sysml_dsl::core_contracts::assert_item_core::<#ty>(); });
            if !self.carried.contains(&ty) {
                self.carried.push(ty);
            }
        }
        self.items
            .push(item_usage(field, name, &args, &direction, &redefines));
        Ok(())
    }
}

pub fn expand_port(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let def = Def::read(args, &item.attrs, &item.ident)?;
    let (default_impl, values_impls, fill_values) = if def.args.has_flag("values") {
        let values = crate::values::expand_struct(&item, &def.args)?.impls;
        let fill = crate::values::fill_attributes(&item.ident);
        (quote!(), Some(values), Some(fill))
    } else {
        (crate::util::build_auto_default_impl(&mut item)?, None, None)
    };
    let fields = PortFields::read(&mut item.fields, &def, values_impls.is_some())?;
    let tbd = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    strip(&mut item.attrs);
    let has_default = values_impls.is_some() || !default_impl.is_empty();
    ensure_default_derives(&mut item, !has_default);

    let contracts = port_contracts(&item.ident, &def, &fields);
    let port_def = port_def(&item.ident, &def, &fields, &tbd, fill_values);
    Ok(quote! {
        #item
        #default_impl
        #values_impls
        #contracts
        #port_def
    })
}

/// What `rustc` checks about the port: its items, what it connects to, its bases.
fn port_contracts(ident: &Ident, def: &Def, fields: &PortFields) -> TokenStream {
    let PortFields {
        names,
        carried,
        checks,
        redefinition_checks,
        ..
    } = fields;
    let name = &def.name;
    let has_field = has_field_fn(ident, names, &def.bases, false);
    let specializes = def.specializes(ident, &quote!(assert_port_core));
    let bases = def.bases.iter().rev();
    let bases = bases.fold(quote!(()), |rest, base| quote!((#base, #rest)));
    let symmetric = is_symmetric(def, fields).then(|| {
        quote! {
            impl ::sysml_dsl::core_contracts::SymmetricPort for #ident {}
            impl ::sysml_dsl::core_contracts::PortConnectable<#ident> for #ident {}
        }
    });
    quote! {
        #has_field

        impl ::sysml_dsl::core_contracts::SysmlPortCore for #ident {
            type Conjugate = ::sysml_dsl::core_contracts::Conjugated<#ident>;
            const SYSML_NAME: &'static str = #name;
        }
        impl ::sysml_dsl::core_contracts::port_fit::PortBases for #ident {
            type Bases = #bases;
        }

        #(impl ::sysml_dsl::core_contracts::FlowEnd<#carried> for #ident {})*

        impl ::sysml_dsl::core_contracts::PortConnectable<::sysml_dsl::core_contracts::Conjugated<#ident>> for #ident {}
        #symmetric

        const _: fn() = || {
            #(#checks)*
        };

        #specializes
        #redefinition_checks
    }
}

fn is_symmetric(def: &Def, fields: &PortFields) -> bool {
    def.args.has_flag("symmetric") || fields.symmetric
}

/// The port as data.
fn port_def(
    ident: &Ident,
    def: &Def,
    fields: &PortFields,
    tbd: &TokenStream,
    fill_values: Option<TokenStream>,
) -> TokenStream {
    let Def {
        reflect,
        doc,
        name,
        is_abstract,
        base_names,
        ..
    } = def;
    let PortFields {
        items, attributes, ..
    } = fields;
    let is_symmetric = is_symmetric(def, fields);
    quote! {
        #reflect
        impl ::sysml_dsl::ir::SysmlPort for #ident {
            fn port_def() -> ::sysml_dsl::ir::PortDef {
                #[allow(unused_mut)]
                let mut d = ::sysml_dsl::ir::PortDef {
                    name: ::std::string::String::from(#name),
                    is_abstract: #is_abstract,
                    doc: #doc,
                    specializes: #base_names,
                    is_symmetric: #is_symmetric,
                    items: ::std::vec![#(#items),*],
                    attributes: ::std::vec![#(#attributes),*],
                    tbd: #tbd,
                };
                #fill_values
                d
            }
        }
    }
}

fn connection_end(field: &Field, name: &str) -> syn::Result<TokenStream> {
    let args = args_of(&field.attrs, &["end", "part", "requirement_ref"])?;
    let is_end = field.attrs.iter().any(|a| is_sysml_attr(a, "end"));
    let is_ref = args.has_flag("ref");
    let kind = args.get_str("kind").unwrap_or_else(|| "part".to_string());
    let subsets = quote_vec_str(&args.get_all_str("subsets"));
    let (type_name, _, rust_mult) = analyze_rust_type(&field.ty);
    let mult = args.get_str("mult").map(|m| parse_multiplicity_str(&m));
    let mult = quote_opt_mult(&mult.or(rust_mult));
    Ok(quote! {
        ::sysml_dsl::ir::ConnectionEndDecl {
            is_end: #is_end,
            is_ref: #is_ref,
            kind_keyword: ::std::string::String::from(#kind),
            name: ::std::string::String::from(#name),
            type_name: ::std::string::String::from(#type_name),
            multiplicity: #mult,
            subsets: #subsets,
        }
    })
}

pub fn expand_connection(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let def = Def::read(args, &item.attrs, &item.ident)?;
    let default_impl = crate::util::build_auto_default_impl(&mut item)?;
    let (mut ends, mut attributes, mut names) = (Vec::new(), Vec::new(), Vec::new());
    for field in item.fields.iter_mut().filter(|f| f.ident.is_some()) {
        let (rust_name, name) = field_names(field)?;
        names.extend([rust_name.clone(), name.clone()]);
        if field.attrs.iter().any(|a| is_sysml_attr(a, "attr")) {
            let usage = build_attr_usage_tokens(&rust_name, &field.ty, &field.attrs)?;
            attributes.push(usage);
            strip(&mut field.attrs);
            continue;
        }
        ends.push(connection_end(field, &name)?);
        strip(&mut field.attrs);
    }

    crate::tbd::reject_tbd(&item.attrs, "connection")?;
    strip(&mut item.attrs);
    let ident = &item.ident;
    let has_field = has_field_fn(ident, &names, &def.bases, false);
    let Def {
        reflect,
        doc,
        name,
        is_abstract,
        bases,
        base_names,
        ..
    } = &def;
    Ok(quote! {
        #item
        #default_impl
        #has_field

        // Each base must exist.
        #(const _: ::core::marker::PhantomData<#bases> = ::core::marker::PhantomData;)*

        #reflect
        impl #ident {
            pub fn connection_def() -> ::sysml_dsl::ir::ConnectionDef {
                ::sysml_dsl::ir::ConnectionDef {
                    name: ::std::string::String::from(#name),
                    is_abstract: #is_abstract,
                    doc: #doc,
                    specializes: #base_names,
                    ends: ::std::vec![#(#ends),*],
                    attributes: ::std::vec![#(#attributes),*],
                }
            }
        }
    })
}
