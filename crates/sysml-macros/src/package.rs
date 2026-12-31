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
use syn::{Attribute, Ident, Item, ItemConst, ItemEnum, ItemFn, ItemMod, ItemStruct, LitStr};

use crate::util::{
    comment_tokens, extract_doc, extract_sysml_name_override, is_sysml_attr, lower_first,
    quote_opt_str, reflect_cfg, snake_to_camel, snake_to_pascal, strip_sysml_attrs, KvArgs,
    WithBody,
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
            let kv = crate::def::args_with_body(&field.attrs, "attr")?;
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

/// The product-line attributes, each with the `layer = "..."` that holds it.
const LAYERS: [(&str, &str); 4] = [
    ("modules", "module"),
    ("core", "product_core"),
    ("features", "feature"),
    ("products", "product"),
];

/// Reads the items of a package into its members, and refuses what is not modeled.
struct Reader {
    is_no_std: bool,
    /// Product line (R6): (layer, the one product-line attribute it admits).
    layer: Option<(&'static str, &'static str)>,
    imports: Vec<TokenStream>,
    members: Vec<TokenStream>,
    /// Code that hands the package's requirements and calcs to the IR-agreement tests.
    probes: Vec<TokenStream>,
    /// Its full path in the model.
    path: String,
    /// The names of its definitions, and the code that tells each type its path.
    own: Vec<String>,
    paths: Vec<Item>,
}

/// The error for an item that has no place in a model.
fn leak<T>(tokens: impl quote::ToTokens, what: &str, help: &str) -> syn::Result<T> {
    Err(syn::Error::new_spanned(
        tokens,
        format!("{what} forbidden inside `#[sysml::package]` (semantic leakage prevented){help}"),
    ))
}

fn has(attrs: &[Attribute], name: &str) -> bool {
    attrs.iter().any(|a| is_sysml_attr(a, name))
}

impl Reader {
    fn new(kv: &KvArgs, path: String) -> syn::Result<Self> {
        let layer = kv.get_str("layer").map(|name| {
            LAYERS.into_iter().find(|(layer, _)| *layer == name).ok_or_else(|| {
                syn::Error::new(
                    proc_macro2::Span::call_site(),
                    format!("unknown `layer = \"{name}\"`; expected \"modules\", \"core\", \"features\" or \"products\""),
                )
            })
        });
        Ok(Self {
            is_no_std: kv.has_flag("no_std"),
            layer: layer.transpose()?,
            imports: Vec::new(),
            members: Vec::new(),
            probes: Vec::new(),
            path,
            own: Vec::new(),
            paths: Vec::new(),
        })
    }

    /// The Rust type `ty` is the definition `name` of this package.
    fn define(&mut self, ty: &Ident, name: String) {
        let path = format!("{}::{name}", self.path);
        let reflect = reflect_cfg(self.is_no_std);
        self.paths.push(syn::parse_quote! {
            #reflect
            impl ::sysml_dsl::ir::rust_names::Defined for #ty {
                const PATH: &'static str = #path;
            }
        });
        self.own.push(name);
    }

    fn read_imports(&mut self, attrs: &[Attribute]) -> syn::Result<()> {
        for attr in attrs {
            if is_sysml_attr(attr, "import") {
                self.imports
                    .push(import(&attr.parse_args::<LitStr>()?.value()));
            }
        }
        Ok(())
    }

    /// Without the standard library, the model itself is compiled only on the host.
    fn mark_no_std(&self, attrs: &mut Vec<Attribute>) {
        if self.is_no_std {
            attrs.push(syn::parse_quote!(#[sysml::no_std_reflect]));
        }
    }

    fn item(&mut self, item: &mut Item) -> syn::Result<()> {
        match item {
            // `type`: another name for something modeled.
            Item::Use(_) | Item::Type(_) => Ok(()),
            Item::Const(c) => self.constant(c),
            Item::Struct(s) => {
                self.check_layer(s)?;
                self.mark_no_std(&mut s.attrs);
                self.structure(s)
            }
            Item::Enum(e) => {
                self.mark_no_std(&mut e.attrs);
                self.choice(e)
            }
            Item::Mod(m) => self.package(m),
            Item::Fn(f) => self.function(f),
            Item::Impl(i) => leak(
                i,
                "raw `impl` blocks are",
                ": `Default` is auto-generated from `#[sysml::attr(value = ...)]`, constraints generate `evaluate()`, and imperative runners belong in a separate crate",
            ),
            other => leak(other, "unmodeled Rust item is", ""),
        }
    }

    fn constant(&mut self, c: &mut ItemConst) -> syn::Result<()> {
        self.read_imports(&c.attrs)?;
        if has(&c.attrs, "attr") {
            let usage = crate::constant::attribute_usage(c)?;
            self.members
                .push(quote!(::sysml_dsl::ir::PackageMember::AttributeUsage(#usage)));
        } else if !has(&c.attrs, "import") {
            return leak(
                c,
                "unmodeled `const` is",
                ": declare values as `#[sysml::attr(value = ...)]` or annotate imports with `#[sysml::import(...)]`",
            );
        }
        c.attrs = strip_sysml_attrs(std::mem::take(&mut c.attrs));
        Ok(())
    }

    /// A package of one layer of a product line holds nothing of the others.
    fn check_layer(&self, s: &ItemStruct) -> syn::Result<()> {
        let Some((layer, own)) = self.layer else {
            return Ok(());
        };
        let id = &s.ident;
        for (_, other) in LAYERS.iter().filter(|(_, other)| *other != own) {
            if let Some(bad) = s.attrs.iter().find(|a| is_sysml_attr(a, other)) {
                return Err(syn::Error::new_spanned(
                    bad,
                    format!("`#[sysml::{other}]` does not belong in a `layer = \"{layer}\"` package (it holds `#[sysml::{own}]` items): move `{id}` to its own layer's package"),
                ));
            }
        }
        Ok(())
    }

    fn structure(&mut self, s: &ItemStruct) -> syn::Result<()> {
        let (id, attrs) = (&s.ident, &s.attrs);
        if attrs.iter().any(is_inline) {
            return Ok(()); // It is written where a part has it.
        }
        if has(attrs, "requirement") && crate::requirement::has_compiled_constraint(attrs) {
            self.probes
                .push(quote! { __probes.requirements.push(#id::__sysml_requirement_probe()); });
        }
        let Some(member) = struct_member(id, attrs) else {
            return leak(
                id,
                "unannotated `struct` is",
                ": annotate with a `#[sysml::*]` macro or move outside the model package",
            );
        };
        let rust = match has(attrs, "specification") {
            true => lower_first(&id.to_string()),
            false => id.to_string(),
        };
        self.define(id, definition_name(attrs, rust)?);
        self.members.push(member);
        Ok(())
    }

    fn choice(&mut self, e: &ItemEnum) -> syn::Result<()> {
        let (id, attrs) = (&e.ident, &e.attrs);
        if attrs.iter().any(is_inline) {
            return Ok(()); // It is written where a part has it.
        }
        self.define(id, definition_name(attrs, id.to_string())?);
        self.members.push(if has(attrs, "data") {
            quote!(#id::__sysml_members())
        } else if has(attrs, "state") {
            defined(id, "StateDef", "SysmlState", "state_def")
        } else if has(attrs, "variation") {
            defined(id, "PartDef", "SysmlPart", "part_def")
        } else if has(attrs, "enum_def") {
            defined(id, "EnumDef", "SysmlEnum", "enum_def")
        } else {
            return leak(
                id,
                "unannotated `enum` is",
                ": annotate with `#[sysml::state]`, `#[sysml::variation]`, or `#[sysml::enum_def]`",
            );
        });
        Ok(())
    }

    fn package(&mut self, m: &mut ItemMod) -> syn::Result<()> {
        let path = &self.path;
        m.attrs.push(syn::parse_quote!(#[sysml::inside(#path)]));
        let id = &m.ident;
        if !has(&m.attrs, "package") {
            return leak(
                id,
                "unannotated `mod` is",
                ": annotate nested packages with `#[sysml::package]`",
            );
        }
        self.probes
            .push(quote! { __probes.extend(#id::sysml_compiled_probes()); });
        self.members
            .push(quote! { ::sysml_dsl::ir::PackageMember::Package(#id::sysml_package()) });
        Ok(())
    }

    fn function(&mut self, f: &mut ItemFn) -> syn::Result<()> {
        let id = &f.sig.ident;
        if f.attrs.iter().any(is_inline) {
            self.mark_no_std(&mut f.attrs);
            return Ok(()); // It is written where a part performs it.
        }
        if has(&f.attrs, "calc") {
            let marker = format_ident!("__sysml_calc_marker_{id}");
            let name = definition_name(&f.attrs, snake_to_camel(&id.to_string()))?;
            self.define(&marker, name);
            self.mark_no_std(&mut f.attrs);
            if crate::calc::calc_probe_supported(f) {
                self.probes
                    .push(quote! { __probes.calcs.push(#marker::__sysml_calc_probe()); });
            }
            self.members
                .push(defined(&marker, "CalcDef", "SysmlCalc", "calc_def"));
        } else if has(&f.attrs, "action") {
            let marker = format_ident!("__sysml_action_marker_{id}");
            let name = definition_name(&f.attrs, snake_to_pascal(&id.to_string()))?;
            self.define(&marker, name);
            self.mark_no_std(&mut f.attrs);
            self.members
                .push(defined(&marker, "ActionDef", "SysmlAction", "action_def"));
        } else {
            return leak(
                id,
                "unmodeled `fn` is",
                ": annotate modeled calculations with `#[sysml::calc]`, modeled steps with `#[sysml::action]`, or move imperative logic to an external runner crate",
            );
        }
        Ok(())
    }
}

/// The SysML name of a definition: `#[sysml::name = ".."]`, `name = ".."` in its own attribute, or
/// the Rust one.
fn definition_name(attrs: &[Attribute], rust: String) -> syn::Result<String> {
    if let Some(name) = extract_sysml_name_override(attrs)? {
        return Ok(name);
    }
    let of_sysml = |a: &&Attribute| {
        a.path()
            .segments
            .first()
            .is_some_and(|s| s.ident == "sysml")
    };
    let own = attrs.iter().find(of_sysml);
    let args = own.and_then(|a| a.parse_args::<WithBody>().ok());
    let name = args.and_then(|args| args.0.get_str("name"));
    Ok(name.unwrap_or(rust))
}

/// The member that a type defines through its trait: `PartDef(<Tank as SysmlPart>::part_def())`.
fn defined(id: &Ident, member: &str, of_trait: &str, function: &str) -> TokenStream {
    let [member, of_trait, function] = [member, of_trait, function].map(|n| format_ident!("{n}"));
    quote! {
        ::sysml_dsl::ir::PackageMember::#member(<#id as ::sysml_dsl::ir::#of_trait>::#function())
    }
}

/// The member that a struct stands for, by its `#[sysml::...]` attribute.
fn struct_member(id: &Ident, attrs: &[Attribute]) -> Option<TokenStream> {
    let has_with = |kind: &str, flag: &str| {
        let is_it = |a: &Attribute| is_sysml_attr(a, kind) && has_flag(a, flag);
        attrs.iter().any(is_it)
    };
    let has_values = |a: &Attribute| {
        is_sysml_attr(a, "interface")
            && a.parse_args::<KvArgs>()
                .is_ok_and(|kv| kv.has_flag("values"))
    };
    if has_with("part", "usage") {
        return Some(quote!(::sysml_dsl::ir::PackageMember::PartUsage(#id::__sysml_usage())));
    }
    if let Some(def) = features_def(attrs) {
        return Some(quote!(::sysml_dsl::ir::PackageMember::#def(#id::__sysml_def())));
    }
    let is_product_line = LAYERS.iter().any(|(_, attr)| has(attrs, attr));
    Some(if has(attrs, "part") || is_product_line {
        defined(id, "PartDef", "SysmlPart", "part_def")
    } else if has(attrs, "port") {
        defined(id, "PortDef", "SysmlPort", "port_def")
    } else if has(attrs, "data") || has(attrs, "flow") || attrs.iter().any(has_values) {
        quote!(#id::__sysml_members())
    } else if has(attrs, "interface") {
        defined(id, "InterfaceDef", "SysmlInterface", "interface_def")
    } else if has(attrs, "connection") {
        quote!(::sysml_dsl::ir::PackageMember::ConnectionDef(#id::connection_def()))
    } else if has(attrs, "item") {
        defined(id, "ItemDef", "SysmlItem", "item_def")
    } else if has(attrs, "action") {
        defined(id, "ActionDef", "SysmlAction", "action_def")
    } else if has(attrs, "state") {
        defined(id, "StateDef", "SysmlState", "state_def")
    } else if has_with("requirement", "concern") {
        defined(id, "ConcernDef", "SysmlRequirement", "requirement_def")
    } else if has(attrs, "requirement") {
        defined(id, "RequirementDef", "SysmlRequirement", "requirement_def")
    } else if has(attrs, "specification") {
        quote!(::sysml_dsl::ir::PackageMember::RequirementUsage(#id::requirement_usage()))
    } else if has(attrs, "verification") {
        quote!(::sysml_dsl::ir::PackageMember::VerificationDef(#id::verification_def()))
    } else if has_with("view", "def") {
        quote!(::sysml_dsl::ir::PackageMember::ViewDef(#id::__sysml_view_def()))
    } else if has(attrs, "view") {
        quote!(::sysml_dsl::ir::PackageMember::ViewUsage(#id::__sysml_usage()))
    } else if has_with("calc", "usage") {
        defined(id, "CalcUsage", "SysmlCalc", "calc_def")
    } else if has(attrs, "calc") {
        defined(id, "CalcDef", "SysmlCalc", "calc_def")
    } else if has(attrs, "analysis") {
        quote!(#id::analysis_member())
    } else {
        return None;
    })
}

pub fn expand_package(args: TokenStream, mut item: ItemMod) -> syn::Result<TokenStream> {
    let kv: KvArgs = syn::parse2(args)?;
    let comments = comment_tokens(&item.attrs)?;
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| snake_to_pascal(&item.ident.to_string()));
    // Written by the package around this one.
    let outer = item.attrs.iter().find(|a| is_sysml_attr(a, "inside"));
    let outer = outer.map(|a| a.parse_args::<LitStr>()).transpose()?;
    let path = outer.map_or(String::new(), |o| o.value() + "::") + &sysml_name;
    let mut reader = Reader::new(&kv, path)?;
    reader.read_imports(&item.attrs)?;

    let (mut source_errors, mut logic_errors) = (None, None);
    let links = package_links(&item.attrs)?;
    if let Some((_, items)) = &mut item.content {
        // reported next to the normal expansion, so the rest of the model still resolves and the
        // author sees only the missing sources
        if kv.has_flag("require_source") {
            source_errors = check_sources(items).err().map(|e| e.to_compile_error());
        }
        // statements of relations, named values and concepts: a contradiction fails the build here
        logic_errors = crate::logic::package_errors(&item.attrs, items);

        check_duplicate_req_ids(items)?;
        for sub in items.iter_mut() {
            reader.item(sub)?;
        }
        reader.members.extend(links);
        items.append(&mut reader.paths);
        items.extend(builders(&kv, &item.attrs, &sysml_name, &comments, &reader)?);
    }
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));

    Ok(quote!(#source_errors #logic_errors #item))
}

/// The two functions added to the module: `sysml_package()` and `sysml_compiled_probes()`.
fn builders(
    kv: &KvArgs,
    attrs: &[Attribute],
    sysml_name: &str,
    comments: &[TokenStream],
    reader: &Reader,
) -> syn::Result<[Item; 2]> {
    let rcfg = reflect_cfg(reader.is_no_std);
    let is_library = kv.has_flag("library");
    let doc = quote_opt_str(&extract_doc(attrs));
    let Reader {
        members,
        imports,
        probes,
        path,
        own,
        ..
    } = reader;
    let package = syn::parse2(quote! {
        /// Deterministically builds the `sysml_ir::Package` IR for this module.
        #rcfg
        pub fn sysml_package() -> ::sysml_dsl::ir::Package {
            ::sysml_dsl::ir::rust_names::build(#path, &[#(#own),*], || {
                #[allow(unused_mut)]
                let mut __members: ::std::vec::Vec<::sysml_dsl::ir::PackageMember> = ::std::vec::Vec::new();
                #(::sysml_dsl::ir::PackageMembers::add_to(#members, &mut __members);)*
                ::sysml_dsl::ir::Package {
                    name: ::std::string::String::from(#sysml_name),
                    is_library: #is_library,
                    doc: #doc,
                    comments: ::std::vec![#(#comments),*],
                    imports: ::std::vec![#(#imports),*],
                    members: __members,
                    ..::std::default::Default::default()
                }
            })
        }
    })?;
    let compiled_probes = syn::parse2(quote! {
        /// Compiled-code probes of this package's requirements and calcs (IR-agreement
        /// tests only; see `sysml_ir::probe`).
        #[doc(hidden)]
        #rcfg
        pub fn sysml_compiled_probes() -> ::sysml_dsl::ir::CompiledProbes {
            #[allow(unused_mut)]
            let mut __probes = ::sysml_dsl::ir::CompiledProbes::default();
            #(#probes)*
            __probes
        }
    })?;
    Ok([package, compiled_probes])
}

/// `#[sysml::state(inline)]`, `#[sysml::part(inline)]`, `#[sysml::enum_def(inline)]`, ..: written
/// inside the part that has it, not in the package.
fn is_inline(attr: &syn::Attribute) -> bool {
    [
        "state",
        "part",
        "enum_def",
        "attribute_def",
        "data",
        "action",
        "specification",
    ]
    .iter()
    .any(|n| is_sysml_attr(attr, n))
        && ["inline", "snapshot", "timeslice"]
            .iter()
            .any(|f| has_flag(attr, f))
}

fn has_flag(attr: &syn::Attribute, flag: &str) -> bool {
    matches!(&attr.meta, syn::Meta::List(_))
        && attr
            .parse_args::<WithBody>()
            .is_ok_and(|args| args.0.has_flag(flag))
}

/// `#[sysml::attribute_def]`, `flow_def` or `metadata_def`: the package member they are.
fn features_def(attrs: &[syn::Attribute]) -> Option<TokenStream> {
    let has = |n: &str| attrs.iter().any(|a| is_sysml_attr(a, n));
    has("attribute_def")
        .then(|| quote!(AttributeDef))
        .or_else(|| has("flow_def").then(|| quote!(FlowDef)))
        .or_else(|| has("metadata_def").then(|| quote!(MetadataDef)))
}

/// `flows`, `allocate` and `satisfy` on the package itself; their ends are SysML paths as text.
fn package_links(attrs: &[syn::Attribute]) -> syn::Result<Vec<TokenStream>> {
    let mut members = Vec::new();
    for attr in attrs {
        if is_sysml_attr(attr, "flows") {
            let (usage, _) = attr.parse_args::<crate::links::FlowArgs>()?.expand(None)?;
            members.push(quote!(::sysml_dsl::ir::PackageMember::FlowUsage(#usage)));
        } else if is_sysml_attr(attr, "allocate") {
            let kv: KvArgs = attr.parse_args()?;
            let name = quote_opt_str(&kv.get_str("name"));
            let doc = quote_opt_str(&kv.get_str("doc"));
            let (from, to) = (required(attr, &kv, "from")?, required(attr, &kv, "to")?);
            members.push(quote!(::sysml_dsl::ir::PackageMember::Allocation(
                ::sysml_dsl::ir::AllocationUsage {
                    name: #name,
                    from: ::std::string::String::from(#from),
                    to: ::std::string::String::from(#to),
                    doc: #doc,
                }
            )));
        } else if is_sysml_attr(attr, "derivation") {
            let kv: KvArgs = attr.parse_args()?;
            let name = quote_opt_str(&kv.get_str("name"));
            let original = required(attr, &kv, "original")?;
            required(attr, &kv, "derived")?;
            let derived = crate::util::quote_vec_str(&kv.get_all_str("derived"));
            members.push(quote!(::sysml_dsl::ir::PackageMember::Derivation(
                ::sysml_dsl::ir::Derivation {
                    name: #name,
                    original: ::std::string::String::from(#original),
                    derived: #derived,
                }
            )));
        } else if is_sysml_attr(attr, "satisfy") || is_sysml_attr(attr, "not_satisfy") {
            let is_met = is_sysml_attr(attr, "satisfy");
            let kind = if is_met {
                quote!(Satisfy)
            } else {
                quote!(NotSatisfy)
            };
            let kv = attr.parse_args::<WithBody>()?.0;
            let bound = kv.body.requirement_bindings();
            let is_typed = kv.has_flag("typed");
            let requirement = required(attr, &kv, "requirement")?;
            let (by, asserted) = (quote_opt_str(&kv.get_str("by")), kv.has_flag("assert"));
            let name = quote_opt_str(&kv.get_str("name"));
            members.push(quote!(::sysml_dsl::ir::PackageMember::#kind(
                ::sysml_dsl::ir::SatisfyStmt {
                    asserted: #asserted,
                    is_typed: #is_typed,
                    name: #name,
                    requirement: ::std::string::String::from(#requirement),
                    by: #by,
                    bindings: ::std::vec![#(#bound),*],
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
