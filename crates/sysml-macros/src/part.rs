//! Proc-macro expansion for `#[sysml::part]`.
//!
//! Enforces at `rustc` compile time:
//! - Every `#[sysml::specializes(Base1, Base2)]` target implements `SysmlPart`.
//! - Every `#[sysml::perform(name: ActionTy)]` target implements `SysmlAction`.
//! - Every `#[sysml::satisfy(req = ReqTy, ...)]` target implements `SysmlRequirement`,
//!   and any explicit `id = "..."` matches `ReqTy::REQ_ID` at compile time.
//! - Every `#[sysml::verify(req = ReqTy, ...)]` target implements `SysmlRequirement`.
//! - Every `#[sysml::connect(from = a.p1, to = b.p2)]` (with optional `interface = Iface`)
//!   references real Rust fields on `Self` whose port types satisfy `PortConnectable`
//!   (and match `Iface::EndA` / `Iface::EndB` when an interface is given).

mod args;
mod fields;
mod links;
mod safety;

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Fields, Ident, ItemStruct, LitStr, Path};

pub use args::{PerformArgs, ReqLinkArgs};
pub(crate) use links::expr_chain_to_sysml;

use crate::util::{
    analyze_rust_type, build_auto_default_impl, ensure_default_derives, extract_comments,
    extract_doc, extract_refinements, extract_sysml_name_override, has_no_std_mode, is_sysml_attr,
    parse_multiplicity_str, path_to_sysml_string, quote_opt_mult, quote_opt_str, quote_vec_str,
    reflect_cfg, snake_to_camel, strip_sysml_attrs, KvArgs, PathList,
};
use args::{AllocateArgs, ConnectArgs, PerformRef};

/// What an attribute turns into: pieces of the model, and checks for `rustc`.
#[derive(Default)]
struct Expanded {
    model: Vec<TokenStream>,
    checks: Vec<TokenStream>,
}

/// The `#[sysml::...]` attributes on the struct of a part.
#[derive(Default)]
struct PartAttrs {
    specializes: Vec<Path>,
    performs: Vec<PerformArgs>,
    perform_refs: Vec<TokenStream>,
    satisfies: Vec<ReqLinkArgs>,
    verifies: Vec<ReqLinkArgs>,
    connects: Vec<ConnectArgs>,
    allocates: Vec<AllocateArgs>,
    exhibits: Vec<links::Exhibit>,
    fmea: Vec<TokenStream>,
    asil_decompositions: Expanded,
    independent: Vec<Path>,
    flows: Vec<TokenStream>,
    bindings: Vec<TokenStream>,
    /// Checks of `flows` and `bind`.
    link_checks: Vec<TokenStream>,
    nested_defs: Vec<Path>,
}

impl PartAttrs {
    fn read(item: &ItemStruct) -> syn::Result<Self> {
        let mut out = Self::default();
        for attr in &item.attrs {
            let is = |name| is_sysml_attr(attr, name);
            if is("specializes") {
                out.specializes.extend(attr.parse_args::<PathList>()?.paths);
            } else if is("perform") {
                if let Ok(PerformRef { path, redefines }) = attr.parse_args() {
                    out.perform_refs.push(
                        quote!(::sysml_dsl::ir::PerformAction::of_reference(#path, #redefines)),
                    );
                } else {
                    out.performs.push(attr.parse_args()?);
                }
            } else if is("satisfy") {
                out.satisfies.push(attr.parse_args()?);
            } else if is("verify") {
                out.verifies.push(attr.parse_args()?);
            } else if is("connect") {
                out.connects.push(attr.parse_args()?);
            } else if is("flows") {
                let flow: crate::links::FlowArgs = attr.parse_args()?;
                let (usage, check) = flow.expand(Some(&item.ident));
                out.flows.push(usage);
                out.link_checks.push(check);
            } else if is("bind") {
                let bind: crate::links::BindFeatures = attr.parse_args()?;
                let (usage, check) = bind.expand(&item.ident);
                out.bindings.push(usage);
                out.link_checks.push(check);
            } else if is("nested") {
                out.nested_defs.extend(attr.parse_args::<PathList>()?.paths);
            } else if is("allocate") {
                out.allocates.push(attr.parse_args()?);
            } else if is("exhibit") {
                out.exhibits.push(links::Exhibit::read(attr)?);
            } else if is("fmea") {
                out.fmea.push(safety::fmea(attr)?);
            } else if is("independent") {
                out.independent.extend(attr.parse_args::<PathList>()?.paths);
            } else if is("asil_decompose") {
                let (entry, check) = safety::asil_decomposition(attr)?;
                out.asil_decompositions.model.push(entry);
                out.asil_decompositions.checks.push(check);
            }
        }
        Ok(out)
    }
}

pub fn expand_part(args: TokenStream, item: ItemStruct) -> syn::Result<TokenStream> {
    expand_part_with(args, item, None)
}

/// [`expand_part`] with a product-line role (`#[sysml::module]`, `#[sysml::product_core]`,
/// `#[sysml::feature]`, `#[sysml::product]`, see [`crate::product_line`]).
pub fn expand_part_with(
    args: TokenStream,
    mut item: ItemStruct,
    pl: Option<crate::product_line::PlContext>,
) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());
    let mut attrs = PartAttrs::read(&item)?;
    let ident = item.ident.clone();

    let has_values = kv.has_flag("values");
    // How the struct gets a `Default`: with `values`, from the values in the model.
    let default_impl = if has_values {
        let values = crate::values::expand_struct(&item, &kv)?;
        attrs.specializes.extend(values.bases);
        values.impls
    } else {
        build_auto_default_impl(&item)?
    };
    ensure_default_derives(&mut item, false);
    let field_table = crate::units_check::sysml_fields_impl(&ident, &item.fields)?;

    let scope = fields::Scope {
        bases: &attrs.specializes,
        inherits_from_usage: kv.get_str("subsets").is_some() || kv.get_str("redefines").is_some(),
        parts_are_modules: pl.as_ref().is_some_and(|c| c.parts_are_modules),
        has_values,
    };
    let fields = scope.read(&mut item.fields)?;
    let aliases = pl.as_ref().map_or(&[][..], |c| &c.aliases);
    let links = Links::expand(
        &ident,
        &attrs,
        &links::Reach {
            aliases,
            fields: &fields,
        },
    )?;

    let (pl_mark, pl_extra) = match pl {
        Some(c) => (c.mark, c.extra),
        None => (quote!(::std::option::Option::None), quote!()),
    };
    let model = part_def(&kv, &item, &sysml_name, &attrs, &fields, &links, pl_mark)?;
    let usage_fn = as_usage(&kv, &item.attrs, &ident, &rcfg(&kv, &item))?;
    let has_field = has_field_fn(&ident, &fields.names, &attrs.specializes);
    let checks = checks(&ident, &attrs, &fields, &links);
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));

    Ok(quote! {
        #item

        #default_impl

        #field_table

        #has_field

        impl ::sysml_dsl::core_contracts::SysmlPartCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #model
        #checks
        #usage_fn
        #pl_extra
    })
}

/// The condition under which the part's model is compiled.
fn rcfg(kv: &KvArgs, item: &ItemStruct) -> TokenStream {
    reflect_cfg(has_no_std_mode(kv, &item.attrs))
}

/// What a part says about other elements.
struct Links {
    performs: Vec<TokenStream>,
    satisfies: Vec<TokenStream>,
    verifies: Vec<TokenStream>,
    connections: Vec<TokenStream>,
    allocations: Vec<TokenStream>,
    exhibits: Vec<TokenStream>,
    checks: Vec<TokenStream>,
}

impl Links {
    fn expand(ident: &Ident, attrs: &PartAttrs, reach: &links::Reach) -> syn::Result<Self> {
        let mut checks = Vec::new();
        let mut take = |mut e: Expanded| {
            checks.append(&mut e.checks);
            e.model
        };
        let performs = take(links::performs(ident, &attrs.performs));
        let satisfies = take(links::satisfies(ident, &attrs.satisfies)?);
        let verifies = take(links::verifies(ident, &attrs.verifies));
        let connections = take(links::connects(ident, &attrs.connects, reach)?);
        let allocations = take(links::allocates(ident, &attrs.allocates));
        let exhibits = take(links::exhibits(&attrs.exhibits));
        Ok(Self {
            performs,
            satisfies,
            verifies,
            connections,
            allocations,
            exhibits,
            checks,
        })
    }
}

/// The function that gives the part's definition in the model.
fn part_def(
    kv: &KvArgs,
    item: &ItemStruct,
    sysml_name: &str,
    attrs: &PartAttrs,
    fields: &fields::FieldsOut,
    links: &Links,
    pl_mark: TokenStream,
) -> syn::Result<TokenStream> {
    let ident = &item.ident;
    let rcfg = rcfg(kv, item);
    let is_abstract = kv.has_flag("abstract");
    let is_individual = kv.has_flag("individual");
    let doc = quote_opt_str(&extract_doc(&item.attrs));
    let comments = comments(item)?;
    let refinements = refinements(item, sysml_name)?;
    let tbd = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    let bases: Vec<String> = attrs.specializes.iter().map(path_to_sysml_string).collect();
    let bases = quote_vec_str(&bases);
    let fields::FieldsOut {
        attributes,
        parts,
        ports,
        items,
        requirements,
        ..
    } = fields;
    let Links {
        performs,
        satisfies,
        verifies,
        connections,
        allocations,
        exhibits,
        ..
    } = links;
    let PartAttrs {
        perform_refs,
        fmea,
        flows,
        bindings,
        nested_defs,
        ..
    } = attrs;
    let asil_decompositions = &attrs.asil_decompositions.model;
    let fill_values = kv
        .has_flag("values")
        .then(|| crate::values::fill_part(ident));
    Ok(quote! {
        #rcfg
        impl ::sysml_dsl::ir::SysmlPart for #ident {
            fn part_def() -> ::sysml_dsl::ir::PartDef {
                #[allow(unused_mut)]
                let mut d = ::sysml_dsl::ir::PartDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    is_individual: #is_individual,
                    is_variation: false,
                    doc: #doc,
                    comments: ::std::vec![#(#comments),*],
                    specializes: #bases,
                    attributes: ::std::vec![#(#attributes),*],
                    parts: ::std::vec![#(#parts),*],
                    variants: ::std::vec![],
                    ports: ::std::vec![#(#ports),*],
                    items: ::std::vec![#(#items),*],
                    performs: ::std::vec![#(#performs,)* #(#perform_refs),*],
                    connections: ::std::vec![#(#connections),*],
                    allocations: ::std::vec![#(#allocations),*],
                    exhibit_states: ::std::vec![#(#exhibits),*],
                    requirements: ::std::vec![#(#requirements),*],
                    satisfies: ::std::vec![#(#satisfies),*],
                    verifies: ::std::vec![#(#verifies),*],
                    refinements: ::std::vec![#(#refinements),*],
                    fmea: ::std::vec![#(#fmea),*],
                    asil_decompositions: ::std::vec![#(#asil_decompositions),*],
                    tbd: #tbd,
                    attribute_defs: ::std::vec![],
                    enum_defs: ::std::vec![],
                    flows: ::std::vec![#(#flows),*],
                    bindings: ::std::vec![#(#bindings),*],
                    pl: #pl_mark,
                };
                #(<#nested_defs as ::sysml_dsl::ir::SysmlNested>::nest(&mut d);)*
                #fill_values
                d
            }
        }
    })
}

fn comments(item: &ItemStruct) -> syn::Result<Vec<TokenStream>> {
    let comments = extract_comments(&item.attrs)?;
    let tokens = comments.iter().map(|(name, body)| {
        let name = quote_opt_str(name);
        quote! {
            ::sysml_dsl::ir::Comment {
                name: #name,
                body: ::std::string::String::from(#body),
            }
        }
    });
    Ok(tokens.collect())
}

fn refinements(item: &ItemStruct, sysml_name: &str) -> syn::Result<Vec<TokenStream>> {
    let refinements = extract_refinements(&item.attrs, sysml_name)?;
    let tokens = refinements.iter().map(|(client, supplier)| {
        quote! {
            ::sysml_dsl::ir::RefinementDependency {
                client: ::std::string::String::from(#client),
                supplier: ::std::string::String::from(#supplier),
            }
        }
    });
    Ok(tokens.collect())
}

/// `__sysml_has_field`: whether a field of this name, in Rust or SysML, is here or in a part this
/// one specializes. Redefinitions are checked against it.
fn has_field_fn(ident: &Ident, names: &[String], bases: &[Path]) -> TokenStream {
    quote! {
        impl #ident {
            #[doc(hidden)]
            #[allow(dead_code)]
            pub const fn __sysml_has_field(name: &str) -> bool {
                false #(|| ::sysml_dsl::core_contracts::const_str_eq(name, #names))* #(|| #bases::__sysml_has_field(name))*
            }
        }
    }
}

/// Everything `rustc` checks about the part, and the traits that say what it is.
fn checks(
    ident: &Ident,
    attrs: &PartAttrs,
    fields: &fields::FieldsOut,
    links: &Links,
) -> TokenStream {
    let bases = &attrs.specializes;
    let mut seen = std::collections::BTreeSet::from([ident.to_string()]);
    let subjects = bases
        .iter()
        .filter(|base| seen.insert(path_to_sysml_string(base)));
    let independent = &attrs.independent;
    let type_checks = &fields.type_checks;
    let redefinition_checks = &fields.redefinition_checks;
    let asil_checks = &attrs.asil_decompositions.checks;
    let element_checks = &links.checks;
    let link_checks = &attrs.link_checks;
    quote! {
        const _: fn() = || {
            #(#type_checks)*
        };

        #(
            impl ::sysml_dsl::core_contracts::Specializes<#bases> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_part_core::<#bases>(); };
        )*
        impl ::sysml_dsl::core_contracts::SatisfiesSubject<#ident> for #ident {}
        #(impl ::sysml_dsl::core_contracts::SatisfiesSubject<#subjects> for #ident {})*
        #(#redefinition_checks)*
        #(
            impl ::sysml_dsl::core_contracts::IndependentFrom<#independent> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_part_core::<#independent>(); };
        )*
        #(#asil_checks)*
        #(#element_checks)*
        #(#link_checks)*
    }
}

/// Expands `#[sysml::variation(of = BasePart)]` on a Rust `enum` whose tuple variants
/// name concrete product-line variants specializing `BasePart`.
pub fn expand_variation(args: TokenStream, mut item: syn::ItemEnum) -> syn::Result<TokenStream> {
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

    let base_path = kv.get_path("of");
    let spec_names: Vec<String> = base_path.iter().map(path_to_sysml_string).collect();

    let mut variant_tokens = Vec::new();
    let mut variant_checks = Vec::new();

    for v in &mut item.variants {
        let vdoc = extract_doc(&v.attrs);
        let vdoc_tok = quote_opt_str(&vdoc);
        let vname_rust = v.ident.to_string();
        let vname_sysml = extract_sysml_name_override(&v.attrs)?
            .unwrap_or_else(|| snake_to_camel(&crate::util::camel_to_snake(&vname_rust)));

        let payload_ty = match &v.fields {
            Fields::Unnamed(u) if u.unnamed.len() == 1 => u.unnamed[0].ty.clone(),
            _ => {
                return Err(syn::Error::new_spanned(
                    v,
                    "#[sysml::variation] variants must be single-field tuple variants like `Compact(Battery2Ah)`",
                ));
            }
        };

        let (ty_name, _, _) = analyze_rust_type(&payload_ty);
        variant_checks.push(quote! {
            ::sysml_dsl::core_contracts::assert_part_core::<#payload_ty>();
        });
        if let Some(base) = &base_path {
            variant_checks.push(quote! {
                ::sysml_dsl::core_contracts::assert_specializes::<#payload_ty, #base>();
            });
        }
        variant_tokens.push(quote! {
            ::sysml_dsl::ir::VariantPart {
                name: ::std::string::String::from(#vname_sysml),
                type_name: ::std::string::String::from(#ty_name),
                doc: #vdoc_tok,
            }
        });
        v.attrs = strip_sysml_attrs(std::mem::take(&mut v.attrs));
    }

    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);
    let base_impl = base_path.as_ref().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_part_core::<#base>(); };
        }
    });

    let def_tbd_tok = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));

    Ok(quote! {
        #item

        impl ::sysml_dsl::core_contracts::SysmlPartCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #base_impl

        #rcfg
        impl ::sysml_dsl::ir::SysmlPart for #ident {
            fn part_def() -> ::sysml_dsl::ir::PartDef {
                ::sysml_dsl::ir::PartDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: false,
                    is_individual: false,
                    is_variation: true,
                    doc: #doc_tok,
                    comments: ::std::vec![],
                    specializes: #spec_tok,
                    attributes: ::std::vec![],
                    parts: ::std::vec![],
                    variants: ::std::vec![#(#variant_tokens),*],
                    ports: ::std::vec![],
                    items: ::std::vec![],
                    performs: ::std::vec![],
                    connections: ::std::vec![],
                    allocations: ::std::vec![],
                    exhibit_states: ::std::vec![],
                    requirements: ::std::vec![],
                    satisfies: ::std::vec![],
                    verifies: ::std::vec![],
                    refinements: ::std::vec![],
                    fmea: ::std::vec![],
                    asil_decompositions: ::std::vec![],
                    tbd: #def_tbd_tok,
                    attribute_defs: ::std::vec![],
                    enum_defs: ::std::vec![],
                    flows: ::std::vec![],
                    bindings: ::std::vec![],
                    pl: ::std::option::Option::None,
                }
            }
        }

        const _: fn() = || {
            #(#variant_checks)*
        };
    })
}

/// `#[sysml::part(usage)]` / `#[sysml::part(inline)]`: this struct as a part usage.
fn as_usage(
    kv: &KvArgs,
    attrs: &[syn::Attribute],
    ident: &Ident,
    rcfg: &TokenStream,
) -> syn::Result<TokenStream> {
    let kind = match (kv.has_flag("snapshot"), kv.has_flag("timeslice")) {
        (true, _) => Some(quote!(Snapshot)),
        (_, true) => Some(quote!(Timeslice)),
        _ => None,
    };
    if !kv.has_flag("usage") && !kv.has_flag("inline") && kind.is_none() {
        return Ok(quote!());
    }
    let mut portions = Vec::new();
    let mut conditions = Vec::new();
    for attr in attrs {
        if is_sysml_attr(attr, "portions") {
            portions.extend(attr.parse_args::<PathList>()?.paths);
        } else if is_sysml_attr(attr, "assert_constraint") {
            conditions.push(attr.parse_args::<LitStr>()?.value());
        }
    }
    let conditions = quote_vec_str(&conditions);
    let is_then = kv.has_flag("then");
    let as_portion = kind.map(|kind| {
        quote! {
            /// This struct as a snapshot or time slice of the part that lists it.
            #[doc(hidden)]
            pub fn __sysml_portion() -> ::sysml_dsl::ir::PortionUsage {
                let kind = ::sysml_dsl::ir::PortionKind::#kind;
                ::sysml_dsl::ir::PortionUsage::of_body(kind, #is_then, #conditions, Self::__sysml_usage())
            }
        }
    });
    let subsets = quote_vec_str(&kv.get_all_str("subsets"));
    let redefines = quote_vec_str(&kv.get_all_str("redefines"));
    let mult = quote_opt_mult(&kv.get_str("mult").map(|m| parse_multiplicity_str(&m)));
    let value = quote_opt_str(&kv.get_str("default"));
    let (is_ref, is_bare_ref) = (kv.has_flag("ref"), kv.has_flag("bare_ref"));
    let (is_ordered, bound) = (kv.has_flag("ordered"), kv.has_flag("bound"));
    let anonymous = kv
        .has_flag("anonymous")
        .then(|| quote!(u.name = ::std::option::Option::None;));
    Ok(quote! {
        #rcfg
        impl #ident {
            #[doc(hidden)]
            pub fn __sysml_usage() -> ::sysml_dsl::ir::PartUsage {
                let mut u = <Self as ::sysml_dsl::ir::SysmlPart>::part_def().into_usage();
                #anonymous
                u.subsets = #subsets;
                u.redefines = #redefines;
                u.multiplicity = #mult;
                u.default_value = #value;
                u.value_is_bound = #bound;
                u.is_ref = #is_ref;
                u.is_bare_ref = #is_bare_ref;
                u.is_ordered = #is_ordered;
                u.portions = ::std::vec![#(#portions::__sysml_portion()),*];
                u
            }
            #as_portion
        }
    })
}
