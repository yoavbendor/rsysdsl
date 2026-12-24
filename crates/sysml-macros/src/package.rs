//! Proc-macro expansion for `#[sysml::package]` on Rust modules.
//!
//! Enforces strict 3-tier anti-semantic-leakage purity at `rustc` compile time:
//! - Allowed items inside `#[sysml::package]`:
//!   - `use ...;`
//!   - `#[sysml::import("...")] const ...;`
//!   - `struct`/`enum`/`mod` annotated with a primary `#[sysml::*]` attribute
//!   - `fn` annotated with `#[sysml::calc]` or `#[sysml::action]`
//! - Logic statements (`#[sysml::logic_rule]`, `#[sysml::logic_fact]` on the module,
//!   `#[sysml::require_logic]` on requirements) are checked for contradiction (`logic.rs`).
//! - **Hard compile error:** raw `fn`, `impl`, `static`, `trait`, `macro_rules!`,
//!   unannotated `struct`/`enum`/`mod`/`const`, `type`, or `extern crate`.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Item, ItemMod, LitStr};

use crate::util::{
    extract_comments, extract_doc, extract_sysml_name_override, is_sysml_attr, quote_opt_str,
    reflect_cfg, snake_to_pascal, strip_sysml_attrs, KvArgs,
};

/// `"Lib::*"`, `"Lib::**"` or `"Lib::Name"`, with `public` or `protected` before it if the
/// package passes the names on.
fn import(spec: &str) -> TokenStream {
    let (visibility, target) = match spec.split_once(' ') {
        Some(("public", rest)) => (quote!(Public), rest.trim()),
        Some(("protected", rest)) => (quote!(Protected), rest.trim()),
        _ => (quote!(Private), spec),
    };
    let (target, wildcard) = if let Some(base) = target.strip_suffix("::**") {
        (base, quote!(RecursiveStar))
    } else if let Some(base) = target.strip_suffix("::*") {
        (base, quote!(Star))
    } else {
        (target, quote!(None))
    };
    quote! {
        ::sysml_dsl::ir::Import {
            visibility: ::sysml_dsl::ir::Visibility::#visibility,
            target: ::std::string::String::from(#target),
            wildcard: ::sysml_dsl::ir::ImportWildcard::#wildcard,
        }
    }
}

/// `require_source`: every attribute that states a value (`default` / `value`) carries a
/// `/// Source: ...` doc line, and every requirement a `Source:` rationale or doc line. Errors
/// point at the field or struct, so the author sees the exact line to fix.
fn check_sources(items: &[Item]) -> syn::Result<()> {
    let mut errors: Option<syn::Error> = None;
    let mut push = |e: syn::Error| match errors.as_mut() {
        Some(all) => all.combine(e),
        None => errors = Some(e),
    };
    let has_source =
        |attrs: &[syn::Attribute]| extract_doc(attrs).is_some_and(|d| d.contains("Source:"));
    for sub in items {
        let Item::Struct(s) = sub else { continue };
        let is_req = s.attrs.iter().any(|a| is_sysml_attr(a, "requirement"));
        let mut req_sourced = false;
        if is_req {
            let rationale_has_source = s.attrs.iter().any(|a| {
                is_sysml_attr(a, "rationale")
                    && a.parse_args::<LitStr>()
                        .is_ok_and(|l| l.value().contains("Source:"))
            });
            req_sourced = rationale_has_source || has_source(&s.attrs);
            if !req_sourced {
                push(syn::Error::new_spanned(
                    &s.ident,
                    format!(
                        "requirement `{}` has no source\n\
                         help: add `#[sysml::rationale(\"Source: <doc> › <section> (line N): <shall sentence>\")]`",
                        s.ident
                    ),
                ));
            }
        }
        if is_req && req_sourced {
            continue;
        }
        for field in &s.fields {
            let Some(attr) = field.attrs.iter().find(|a| is_sysml_attr(a, "attr")) else {
                continue;
            };
            let kv: KvArgs = match &attr.meta {
                syn::Meta::List(_) => attr.parse_args()?,
                _ => KvArgs::default(),
            };
            let valued = ["default", "value"].iter().any(|k| kv.get_str(k).is_some());
            if valued && !has_source(&field.attrs) {
                let name = field
                    .ident
                    .as_ref()
                    .map(|i| i.to_string())
                    .unwrap_or_default();
                push(syn::Error::new_spanned(
                    field.ident.as_ref().map_or_else(|| quote!(#field), |i| quote!(#i)),
                    format!(
                        "attribute `{}.{name}` states a value but has no source\n\
                         help: add `/// Source: <doc> › <section> (line N): \"<quote with the number>\"` above it, \
                         or use `tbd_value = \"<why the source gives no value>\"` instead of a number",
                        s.ident
                    ),
                ));
            }
        }
    }
    errors.map_or(Ok(()), Err)
}

/// Reject duplicate non-empty `id` / `short_name` across `#[sysml::requirement]` structs in the same package.
fn check_duplicate_req_ids(items: &[Item]) -> syn::Result<()> {
    let mut seen: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for sub in items {
        let Item::Struct(s) = sub else { continue };
        let Some(attr) = s.attrs.iter().find(|a| is_sysml_attr(a, "requirement")) else {
            continue;
        };
        let kv: KvArgs = match &attr.meta {
            syn::Meta::List(_) => attr.parse_args()?,
            _ => KvArgs::default(),
        };
        let Some(id) = kv.get_str("id").or_else(|| kv.get_str("short_name")) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        if let Some(first) = seen.get(&id) {
            return Err(syn::Error::new_spanned(
                &s.ident,
                format!(
                    "duplicate requirement id `{id}` in package (already declared on `{first}`)"
                ),
            ));
        }
        seen.insert(id, s.ident.to_string());
    }
    Ok(())
}

pub fn expand_package(args: TokenStream, mut item: ItemMod) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = kv.has_flag("no_std");
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let comments = extract_comments(&item.attrs)?;
    let comment_tokens: Vec<TokenStream> = comments
        .iter()
        .map(|(cname, body)| {
            let cname_tok = quote_opt_str(cname);
            quote! {
                ::sysml_dsl::ir::Comment {
                    name: #cname_tok,
                    body: ::std::string::String::from(#body),
                }
            }
        })
        .collect();
    let is_library = kv.has_flag("library");
    // Product line (R6): `layer = "modules" | "core" | "features" | "products"` admits only
    // its own product-line attribute.
    let layer = kv.get_str("layer");
    let layer_own: Option<&str> = match layer.as_deref() {
        None => None,
        Some("modules") => Some("module"),
        Some("core") => Some("product_core"),
        Some("features") => Some("feature"),
        Some("products") => Some("product"),
        Some(other) => {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!("unknown `layer = \"{other}\"`; expected \"modules\", \"core\", \"features\" or \"products\""),
            ))
        }
    };
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| snake_to_pascal(&item.ident.to_string()));

    let mut import_tokens = Vec::new();
    for attr in &item.attrs {
        if is_sysml_attr(attr, "import") {
            let s: LitStr = attr.parse_args()?;
            import_tokens.push(import(&s.value()));
        }
    }

    // reported next to the normal expansion, so the rest of the model still resolves and the
    // author sees only the missing sources
    let source_errors = match (&item.content, kv.has_flag("require_source")) {
        (Some((_, items)), true) => check_sources(items).err().map(|e| e.to_compile_error()),
        _ => None,
    };

    // statements of relations, named values and concepts: a contradiction fails the build here
    let logic_errors = match &item.content {
        Some((_, items)) => crate::logic::package_errors(&item.attrs, items),
        None => None,
    };

    let mut member_tokens = Vec::new();
    let link_tokens = package_links(&item.attrs)?;
    let mut probe_tokens: Vec<TokenStream> = Vec::new();
    if let Some((_, ref mut items)) = item.content {
        check_duplicate_req_ids(items)?;
        for sub in items.iter_mut() {
            match sub {
                Item::Use(_) => {}
                Item::Const(c) => {
                    let mut had_import = false;
                    for attr in &c.attrs {
                        if is_sysml_attr(attr, "import") {
                            let s: LitStr = attr.parse_args()?;
                            import_tokens.push(import(&s.value()));
                            had_import = true;
                        }
                    }
                    if c.attrs.iter().any(|a| is_sysml_attr(a, "attr")) {
                        let usage = crate::constant::attribute_usage(c)?;
                        member_tokens
                            .push(quote!(::sysml_dsl::ir::PackageMember::AttributeUsage(#usage)));
                    } else if !had_import {
                        return Err(syn::Error::new_spanned(
                            c,
                            "unmodeled `const` is forbidden inside `#[sysml::package]` (semantic leakage prevented): declare values as `#[sysml::attr(value = ...)]` or annotate imports with `#[sysml::import(...)]`",
                        ));
                    }
                    c.attrs = strip_sysml_attrs(std::mem::take(&mut c.attrs));
                }
                Item::Struct(s) => {
                    let id = &s.ident;
                    if let (Some(own), Some(lname)) = (layer_own, layer.as_deref()) {
                        for pl in ["module", "product_core", "feature", "product"] {
                            if pl != own {
                                if let Some(bad) = s.attrs.iter().find(|a| is_sysml_attr(a, pl)) {
                                    return Err(syn::Error::new_spanned(
                                        bad,
                                        format!("`#[sysml::{pl}]` does not belong in a `layer = \"{lname}\"` package (it holds `#[sysml::{own}]` items): move `{id}` to its own layer's package"),
                                    ));
                                }
                            }
                        }
                    }
                    if is_no_std {
                        s.attrs.push(syn::parse_quote!(#[sysml::no_std_reflect]));
                    }
                    if s.attrs.iter().any(is_inline) {
                        // It is written where a part has it.
                    } else if s
                        .attrs
                        .iter()
                        .any(|a| is_sysml_attr(a, "part") && has_flag(a, "usage"))
                    {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::PartUsage(#id::__sysml_usage())
                        });
                    } else if let Some(def) = features_def(&s.attrs) {
                        member_tokens
                            .push(quote!(::sysml_dsl::ir::PackageMember::#def(#id::__sysml_def())));
                    } else if s.attrs.iter().any(|a| {
                        ["part", "module", "product_core", "feature", "product"]
                            .iter()
                            .any(|n| is_sysml_attr(a, n))
                    }) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::PartDef(<#id as ::sysml_dsl::ir::SysmlPart>::part_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "port")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::PortDef(<#id as ::sysml_dsl::ir::SysmlPort>::port_def())
                        });
                    } else if s.attrs.iter().any(|a| {
                        is_sysml_attr(a, "data")
                            || is_sysml_attr(a, "flow")
                            || (is_sysml_attr(a, "interface")
                                && a.parse_args::<KvArgs>()
                                    .is_ok_and(|kv| kv.has_flag("values")))
                    }) {
                        member_tokens.push(quote!(#id::__sysml_members()));
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "interface")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::InterfaceDef(<#id as ::sysml_dsl::ir::SysmlInterface>::interface_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "connection")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::ConnectionDef(#id::connection_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "item")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::ItemDef(<#id as ::sysml_dsl::ir::SysmlItem>::item_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "action")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::ActionDef(<#id as ::sysml_dsl::ir::SysmlAction>::action_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "state")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::StateDef(<#id as ::sysml_dsl::ir::SysmlState>::state_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "requirement")) {
                        if crate::requirement::has_compiled_constraint(&s.attrs) {
                            probe_tokens.push(quote! {
                                __probes.requirements.push(#id::__sysml_requirement_probe());
                            });
                        }
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::RequirementDef(<#id as ::sysml_dsl::ir::SysmlRequirement>::requirement_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "specification")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::RequirementUsage(#id::requirement_usage())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "verification")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::VerificationDef(#id::verification_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "calc")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::CalcDef(<#id as ::sysml_dsl::ir::SysmlCalc>::calc_def())
                        });
                    } else if s.attrs.iter().any(|a| is_sysml_attr(a, "analysis")) {
                        member_tokens.push(quote! {
                            #id::analysis_member()
                        });
                    } else {
                        return Err(syn::Error::new_spanned(
                            &s.ident,
                            "unannotated `struct` is forbidden inside `#[sysml::package]` (semantic leakage prevented): annotate with a `#[sysml::*]` macro or move outside the model package",
                        ));
                    }
                }
                Item::Enum(e) => {
                    let id = &e.ident;
                    if is_no_std {
                        e.attrs.push(syn::parse_quote!(#[sysml::no_std_reflect]));
                    }
                    if e.attrs.iter().any(is_inline) {
                        // It is written where a part has it.
                    } else if e.attrs.iter().any(|a| is_sysml_attr(a, "data")) {
                        member_tokens.push(quote!(#id::__sysml_members()));
                    } else if e.attrs.iter().any(|a| is_sysml_attr(a, "state")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::StateDef(<#id as ::sysml_dsl::ir::SysmlState>::state_def())
                        });
                    } else if e.attrs.iter().any(|a| is_sysml_attr(a, "variation")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::PartDef(<#id as ::sysml_dsl::ir::SysmlPart>::part_def())
                        });
                    } else if e.attrs.iter().any(|a| is_sysml_attr(a, "enum_def")) {
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::EnumDef(<#id as ::sysml_dsl::ir::SysmlEnum>::enum_def())
                        });
                    } else {
                        return Err(syn::Error::new_spanned(
                            &e.ident,
                            "unannotated `enum` is forbidden inside `#[sysml::package]` (semantic leakage prevented): annotate with `#[sysml::state]`, `#[sysml::variation]`, or `#[sysml::enum_def]`",
                        ));
                    }
                }
                Item::Mod(m) => {
                    let id = &m.ident;
                    if m.attrs.iter().any(|a| is_sysml_attr(a, "package")) {
                        probe_tokens.push(quote! {
                            __probes.extend(#id::sysml_compiled_probes());
                        });
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::Package(#id::sysml_package())
                        });
                    } else {
                        return Err(syn::Error::new_spanned(
                            &m.ident,
                            "unannotated `mod` is forbidden inside `#[sysml::package]` (semantic leakage prevented): annotate nested packages with `#[sysml::package]`",
                        ));
                    }
                }
                Item::Fn(f) => {
                    if f.attrs.iter().any(|a| is_sysml_attr(a, "calc")) {
                        if is_no_std {
                            f.attrs.push(syn::parse_quote!(#[sysml::no_std_reflect]));
                        }
                        let marker = format_ident!("__sysml_calc_marker_{}", f.sig.ident);
                        if crate::calc::calc_probe_supported(f) {
                            probe_tokens.push(quote! {
                                __probes.calcs.push(#marker::__sysml_calc_probe());
                            });
                        }
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::CalcDef(<#marker as ::sysml_dsl::ir::SysmlCalc>::calc_def())
                        });
                    } else if f.attrs.iter().any(|a| is_sysml_attr(a, "action")) {
                        if is_no_std {
                            f.attrs.push(syn::parse_quote!(#[sysml::no_std_reflect]));
                        }
                        let marker = format_ident!("__sysml_action_marker_{}", f.sig.ident);
                        member_tokens.push(quote! {
                            ::sysml_dsl::ir::PackageMember::ActionDef(<#marker as ::sysml_dsl::ir::SysmlAction>::action_def())
                        });
                    } else {
                        return Err(syn::Error::new_spanned(
                            &f.sig.ident,
                            "unmodeled `fn` is forbidden inside `#[sysml::package]` (semantic leakage prevented): annotate modeled calculations with `#[sysml::calc]`, modeled steps with `#[sysml::action]`, or move imperative logic to an external runner crate",
                        ));
                    }
                }
                Item::Impl(imp) => {
                    return Err(syn::Error::new_spanned(
                        imp,
                        "raw `impl` blocks are forbidden inside `#[sysml::package]` (semantic leakage prevented): `Default` is auto-generated from `#[sysml::attr(value = ...)]`, constraints generate `evaluate()`, and imperative runners belong in a separate crate",
                    ));
                }
                // Another name for something modeled.
                Item::Type(_) => {}
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "unmodeled Rust item is forbidden inside `#[sysml::package]` (semantic leakage prevented)",
                    ));
                }
            }
        }

        member_tokens.extend(link_tokens);
        let doc_tok = quote_opt_str(&doc);
        let builder_fn: Item = syn::parse2(quote! {
            /// Deterministically builds the `sysml_ir::Package` IR for this module.
            #rcfg
            pub fn sysml_package() -> ::sysml_dsl::ir::Package {
                #[allow(unused_mut)]
                let mut __members: ::std::vec::Vec<::sysml_dsl::ir::PackageMember> = ::std::vec::Vec::new();
                #(::sysml_dsl::ir::PackageMembers::add_to(#member_tokens, &mut __members);)*
                ::sysml_dsl::ir::Package {
                    name: ::std::string::String::from(#sysml_name),
                    is_library: #is_library,
                    doc: #doc_tok,
                    comments: ::std::vec![#(#comment_tokens),*],
                    imports: ::std::vec![#(#import_tokens),*],
                    members: __members,
                }
            }
        })?;
        items.push(builder_fn);
        let probes_fn: Item = syn::parse2(quote! {
            /// Compiled-code probes of this package's requirements and calcs (IR-agreement
            /// tests only; see `sysml_ir::probe`).
            #[doc(hidden)]
            #rcfg
            pub fn sysml_compiled_probes() -> ::sysml_dsl::ir::CompiledProbes {
                #[allow(unused_mut)]
                let mut __probes = ::sysml_dsl::ir::CompiledProbes::default();
                #(#probe_tokens)*
                __probes
            }
        })?;
        items.push(probes_fn);
    }

    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));

    Ok(quote!(#source_errors #logic_errors #item))
}

/// `#[sysml::state(inline)]`, `#[sysml::part(inline)]`, `#[sysml::enum_def(inline)]`, ..: written
/// inside the part that has it, not in the package.
fn is_inline(attr: &syn::Attribute) -> bool {
    ["state", "part", "enum_def", "attribute_def", "data"]
        .iter()
        .any(|n| is_sysml_attr(attr, n))
        && ["inline", "snapshot", "timeslice"]
            .iter()
            .any(|f| has_flag(attr, f))
}

fn has_flag(attr: &syn::Attribute, flag: &str) -> bool {
    matches!(&attr.meta, syn::Meta::List(_))
        && attr
            .parse_args::<KvArgs>()
            .is_ok_and(|kv| kv.has_flag(flag))
}

/// `#[sysml::attribute_def]` / `#[sysml::flow_def]`: the package member they are.
fn features_def(attrs: &[syn::Attribute]) -> Option<TokenStream> {
    let has = |n: &str| attrs.iter().any(|a| is_sysml_attr(a, n));
    has("attribute_def")
        .then(|| quote!(AttributeDef))
        .or_else(|| has("flow_def").then(|| quote!(FlowDef)))
}

/// `flows`, `allocate` and `satisfy` on the package itself; their ends are SysML paths as text.
fn package_links(attrs: &[syn::Attribute]) -> syn::Result<Vec<TokenStream>> {
    let mut members = Vec::new();
    for attr in attrs {
        if is_sysml_attr(attr, "flows") {
            let (usage, _) = attr.parse_args::<crate::links::FlowArgs>()?.expand(None);
            members.push(quote!(::sysml_dsl::ir::PackageMember::FlowUsage(#usage)));
        } else if is_sysml_attr(attr, "allocate") {
            let kv: KvArgs = attr.parse_args()?;
            let name = quote_opt_str(&kv.get_str("name"));
            let (from, to) = (required(attr, &kv, "from")?, required(attr, &kv, "to")?);
            members.push(quote!(::sysml_dsl::ir::PackageMember::Allocation(
                ::sysml_dsl::ir::AllocationUsage {
                    name: #name,
                    from: ::std::string::String::from(#from),
                    to: ::std::string::String::from(#to),
                    doc: ::std::option::Option::None,
                }
            )));
        } else if is_sysml_attr(attr, "satisfy") {
            let kv: KvArgs = attr.parse_args()?;
            let requirement = required(attr, &kv, "requirement")?;
            let (by, asserted) = (quote_opt_str(&kv.get_str("by")), kv.has_flag("assert"));
            members.push(quote!(::sysml_dsl::ir::PackageMember::Satisfy(
                ::sysml_dsl::ir::SatisfyStmt {
                    asserted: #asserted,
                    is_typed: false,
                    name: ::std::option::Option::None,
                    requirement: ::std::string::String::from(#requirement),
                    by: #by,
                    bindings: ::std::vec![],
                }
            )));
        }
    }
    Ok(members)
}

fn required(attr: &syn::Attribute, kv: &KvArgs, key: &str) -> syn::Result<String> {
    kv.get_str(key).ok_or_else(|| {
        syn::Error::new_spanned(
            attr,
            format!("on a package, `{key} = \"SysML path\"` is needed"),
        )
    })
}
