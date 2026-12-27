//! Product-line attributes, thin sugar over `#[sysml::part]`:
//!
//! - `#[sysml::module]`, `#[sysml::module(variant_of = M)]`
//! - `#[sysml::product_core]`
//! - `#[sysml::feature(core = C, requires(F..), excludes(F..))]`,
//!   `#[sysml::feature(variant_of = F, adapt(mod_a = ModAVariantX))]`
//! - `#[sysml::product(core = C, features(F..), adapt(base_a = V, feat_a.mod_a = W))]`
//!
//! Each adds the `@SysmlStdProductLine::PlElement` role, the specializations the role implies
//! (a product feature specializes the core; a product specializes the core and its product
//! features), `adapt` redefinitions, and the `rustc` checks of the layering:
//!
//! - R1: every part of a core or a feature is a module, or a variant of one;
//! - R2: `adapt(x = V)` replaces a part `x` of the core or of a selected feature, and `V` is a
//!   variant of the module that `x` is;
//! - R3: every feature of a product is a feature of the product's core;
//! - R4: the `requires` and `excludes` of a product's features hold.

use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Ident, ItemStruct, LitStr, Path, Token};

use crate::util::{camel_to_snake, is_sysml_attr, path_to_sysml_string, snake_to_camel, RefName};

/// Which product-line attribute is being expanded.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlAttr {
    Module,
    Core,
    Feature,
    Product,
}

impl PlAttr {
    fn label(self) -> &'static str {
        match self {
            PlAttr::Module => "#[sysml::module(...)]",
            PlAttr::Core => "#[sysml::product_core(...)]",
            PlAttr::Feature => "#[sysml::feature(...)]",
            PlAttr::Product => "#[sysml::product(...)]",
        }
    }
}

/// One `adapt(home.field = Variant)` entry: a usage of the core or of a product feature
/// redefined to a variant.
pub struct AdaptArg {
    pub path: Vec<Ident>,
    pub variant: Path,
}

impl Parse for AdaptArg {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let segs = Punctuated::<Ident, Token![.]>::parse_separated_nonempty(input)?;
        let _eq: Token![=] = input.parse()?;
        let variant: Path = input.parse()?;
        Ok(Self {
            path: segs.into_iter().collect(),
            variant,
        })
    }
}

/// Parsed arguments of any of the four attributes.
#[derive(Default)]
pub struct PlArgs {
    pub core: Option<Path>,
    pub variant_of: Option<Path>,
    pub features: Vec<Path>,
    pub requires: Vec<Path>,
    pub excludes: Vec<Path>,
    pub adapt: Vec<AdaptArg>,
    /// Flags and `name = "..."` passed on to `#[sysml::part(...)]`.
    pub passthrough: Vec<TokenStream>,
}

impl Parse for PlArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = PlArgs::default();
        while !input.is_empty() {
            let key = Ident::parse_any(input)?;
            let k = key.to_string();
            if input.peek(syn::token::Paren) {
                let content;
                syn::parenthesized!(content in input);
                match k.as_str() {
                    "features" | "requires" | "excludes" => {
                        let list = Punctuated::<Path, Token![,]>::parse_terminated(&content)?;
                        let v: Vec<Path> = list.into_iter().collect();
                        match k.as_str() {
                            "features" => out.features.extend(v),
                            "requires" => out.requires.extend(v),
                            _ => out.excludes.extend(v),
                        }
                    }
                    "adapt" => {
                        let list = Punctuated::<AdaptArg, Token![,]>::parse_terminated(&content)?;
                        out.adapt.extend(list);
                    }
                    other => {
                        return Err(syn::Error::new(
                            key.span(),
                            format!("unknown list `{other}(...)`; expected features(...), requires(...), excludes(...) or adapt(...)"),
                        ))
                    }
                }
            } else if input.peek(Token![=]) {
                let _eq: Token![=] = input.parse()?;
                match k.as_str() {
                    "core" => out.core = Some(input.parse()?),
                    "variant_of" => out.variant_of = Some(input.parse()?),
                    "name" => {
                        let s: LitStr = input.parse()?;
                        out.passthrough.push(quote!(name = #s));
                    }
                    other => {
                        return Err(syn::Error::new(
                            key.span(),
                            format!(
                                "unknown key `{other} = ...`; expected core, variant_of or name"
                            ),
                        ))
                    }
                }
            } else {
                match k.as_str() {
                    "abstract" | "no_std" | "individual" => out.passthrough.push(quote!(#key)),
                    other => {
                        return Err(syn::Error::new(
                            key.span(),
                            format!(
                                "unknown flag `{other}`; expected abstract, no_std or individual"
                            ),
                        ))
                    }
                }
            }
            if input.peek(Token![,]) {
                let _c: Token![,] = input.parse()?;
            }
        }
        Ok(out)
    }
}

/// What `expand_part` needs to know about the product-line role of the part it expands.
pub struct PlContext {
    /// `Option<PlMark>` IR tokens (inside the reflect impl).
    pub mark: TokenStream,
    /// Every non-`ref` `#[sysml::part]` field must be typed by a `#[sysml::module]`.
    pub parts_are_modules: bool,
    /// `connect` path roots that reach inherited elements: `core` -> the product core type,
    /// `feat_a` -> the product feature `FeatA`.
    pub aliases: Vec<(String, TokenStream)>,
    /// Trait impls and checks appended after the part's own expansion.
    pub extra: TokenStream,
}

fn last_ident(p: &Path) -> String {
    p.segments
        .last()
        .map(|s| s.ident.to_string())
        .unwrap_or_default()
}

fn mark_tokens(
    role: &str,
    variant_of: Option<&Path>,
    requires: &[Path],
    excludes: &[Path],
) -> TokenStream {
    let names = |v: &[Path]| -> Vec<RefName> { v.iter().map(RefName::of).collect() };
    let vo = match variant_of {
        Some(p) => {
            let s = RefName::of(p);
            quote!(::std::option::Option::Some(::std::string::String::from(#s)))
        }
        None => quote!(::std::option::Option::None),
    };
    let req = names(requires);
    let exc = names(excludes);
    quote! {
        ::std::option::Option::Some(::sysml_dsl::ir::PlMark {
            role: ::sysml_dsl::ir::PlRole::parse(#role).unwrap(),
            variant_of: #vo,
            requires: ::std::vec![#(::std::string::String::from(#req)),*],
            excludes: ::std::vec![#(::std::string::String::from(#exc)),*],
        })
    }
}

fn require(opt: &Option<Path>, attr: PlAttr, key: &str, ident: &Ident) -> syn::Result<Path> {
    opt.clone().ok_or_else(|| {
        syn::Error::new(
            ident.span(),
            format!("{} needs `{key} = ...`", attr.label()),
        )
    })
}

fn reject(cond: bool, ident: &Ident, msg: &str) -> syn::Result<()> {
    if cond {
        Err(syn::Error::new(ident.span(), msg))
    } else {
        Ok(())
    }
}

/// Adds `#[sysml::part(anonymous, redefines = "x")] pub x: V` for every `adapt(...)` entry
/// and returns the `assert_pl_adapt` checks (rustc: `V` specializes the adapted usage's type).
fn adapt_fields(
    item: &mut ItemStruct,
    adapt: &[AdaptArg],
    home: &TokenStream,
    aliases: &[(String, TokenStream)],
) -> syn::Result<TokenStream> {
    let mut checks = Vec::new();
    for a in adapt {
        let (host, field) = match a.path.as_slice() {
            [f] => (home.clone(), f.clone()),
            [root, f] => {
                let r = root.to_string();
                let ty = aliases.iter().find(|(n, _)| *n == r).map(|(_, t)| t.clone()).ok_or_else(|| {
                    let known: Vec<&str> = aliases.iter().map(|(n, _)| n.as_str()).collect();
                    syn::Error::new(
                        root.span(),
                        format!("`adapt({r}.{f} = ...)`: `{r}` is not the core or a selected product feature (known: {})", known.join(", ")),
                    )
                })?;
                (ty, f.clone())
            }
            _ => {
                return Err(syn::Error::new(
                    a.path[0].span(),
                    "`adapt(...)` reaches one usage: `field` or `core.field` / `feat_x.field`",
                ))
            }
        };
        let v = &a.variant;
        let redef = snake_to_camel(&field.to_string());
        if let syn::Fields::Named(fields) = &mut item.fields {
            let f: syn::Field = syn::Field::parse_named.parse2(quote! {
                #[sysml::part(anonymous, redefines = #redef)]
                pub #field: #v
            })?;
            fields.named.push(f);
        } else {
            return Err(syn::Error::new(
                item.ident.span(),
                "`adapt(...)` needs a struct with named fields (write `struct X {}`)",
            ));
        }
        checks.push(quote! {
            const _: fn() = || {
                ::sysml_dsl::core_contracts::assert_pl_adapt::<#host, _, #v>(|h: &#host| &h.#field);
            };
        });
    }
    Ok(quote!(#(#checks)*))
}

use syn::parse::Parser;

/// Expands one of the product-line attributes into `#[sysml::part]` plus the role.
pub fn expand(attr: PlAttr, args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let a: PlArgs = if args.is_empty() {
        PlArgs::default()
    } else {
        syn::parse2(args)?
    };
    let ident = item.ident.clone();
    let cc = quote!(::sysml_dsl::core_contracts);
    let mut specializes: Vec<Path> = Vec::new();
    let mut aliases: Vec<(String, TokenStream)> = Vec::new();
    let mut extra = Vec::new();
    let mut passthrough = a.passthrough.clone();
    let (mark, parts_are_modules) = match attr {
        PlAttr::Module => {
            reject(a.core.is_some() || !a.features.is_empty() || !a.requires.is_empty() || !a.excludes.is_empty() || !a.adapt.is_empty(),
                &ident, "#[sysml::module] takes only `variant_of = Module`; a module variant changes values and sub-parts by redefinition")?;
            extra.push(quote!(impl #cc::PlModule for #ident {}));
            if let Some(base) = &a.variant_of {
                specializes.push(base.clone());
                extra.push(quote!(const _: fn() = || { #cc::assert_pl_module::<#base>(); };));
                (mark_tokens("module_variant", Some(base), &[], &[]), false)
            } else {
                (mark_tokens("module", None, &[], &[]), false)
            }
        }
        PlAttr::Core => {
            reject(
                a.core.is_some()
                    || a.variant_of.is_some()
                    || !a.features.is_empty()
                    || !a.requires.is_empty()
                    || !a.excludes.is_empty()
                    || !a.adapt.is_empty(),
                &ident,
                "#[sysml::product_core] takes no arguments: its parts are the base modules",
            )?;
            passthrough.push(quote!(abstract));
            extra.push(quote!(impl #cc::PlCore for #ident {}));
            (mark_tokens("core", None, &[], &[]), true)
        }
        PlAttr::Feature => {
            reject(
                !a.features.is_empty(),
                &ident,
                "#[sysml::feature] takes `core = C` or `variant_of = F`, not features(...)",
            )?;
            passthrough.push(quote!(abstract));
            let name = ident.to_string();
            let path = quote!(::core::concat!(::core::module_path!(), "::", #name));
            let paths = |of: &[Path]| {
                let paths = of.iter().map(|p| quote!(<#p as #cc::PlFeature>::PATH));
                paths.collect::<Vec<_>>()
            };
            let (paths_req, paths_exc) = (paths(&a.requires), paths(&a.excludes));
            let feature_checks = a.requires.iter().chain(a.excludes.iter()).map(|p| {
                quote!(
                    const _: fn() = || { fn f<F: #cc::PlFeature + ?Sized>() {} f::<#p>(); };
                )
            });
            extra.push(quote!(#(#feature_checks)*));
            if let Some(parent) = &a.variant_of {
                reject(
                    a.core.is_some(),
                    &ident,
                    "a product feature variant takes its core from `variant_of`; drop `core = ...`",
                )?;
                specializes.push(parent.clone());
                let core_ty = quote!(<#parent as #cc::PlFeature>::Core);
                aliases.push(("core".to_string(), core_ty.clone()));
                aliases.push((camel_to_snake(&last_ident(parent)), quote!(#parent)));
                let req = if a.requires.is_empty() {
                    quote!(<#parent as #cc::PlFeature>::REQUIRES)
                } else {
                    quote!(&[#(#paths_req),*])
                };
                let exc = if a.excludes.is_empty() {
                    quote!(<#parent as #cc::PlFeature>::EXCLUDES)
                } else {
                    quote!(&[#(#paths_exc),*])
                };
                extra.push(quote! {
                    impl #cc::PlFeature for #ident {
                        type Core = #core_ty;
                        const PATH: &'static str = #path;
                        const PATHS: &'static [&'static str] = &[Self::PATH, <#parent as #cc::PlFeature>::PATH];
                        const REQUIRES: &'static [&'static str] = #req;
                        const EXCLUDES: &'static [&'static str] = #exc;
                    }
                });
                let home = quote!(#parent);
                extra.push(adapt_fields(&mut item, &a.adapt, &home, &aliases)?);
                (
                    mark_tokens("feature_variant", Some(parent), &a.requires, &a.excludes),
                    true,
                )
            } else {
                reject(!a.adapt.is_empty(), &ident, "`adapt(...)` belongs on a product or on a product feature variant (`variant_of = F`)")?;
                let core = require(&a.core, attr, "core", &ident)?;
                specializes.push(core.clone());
                aliases.push(("core".to_string(), quote!(#core)));
                extra.push(quote! {
                    const _: fn() = || { #cc::assert_pl_core::<#core>(); };
                    impl #cc::PlFeature for #ident {
                        type Core = #core;
                        const PATH: &'static str = #path;
                        const PATHS: &'static [&'static str] = &[Self::PATH];
                        const REQUIRES: &'static [&'static str] = &[#(#paths_req),*];
                        const EXCLUDES: &'static [&'static str] = &[#(#paths_exc),*];
                    }
                });
                (mark_tokens("feature", None, &a.requires, &a.excludes), true)
            }
        }
        PlAttr::Product => {
            reject(a.variant_of.is_some() || !a.requires.is_empty() || !a.excludes.is_empty(), &ident,
                "#[sysml::product] takes core = C, features(...) and adapt(...); requires/excludes belong on the product feature")?;
            let core = require(&a.core, attr, "core", &ident)?;
            specializes.push(core.clone());
            specializes.extend(a.features.iter().cloned());
            aliases.push(("core".to_string(), quote!(#core)));
            for f in &a.features {
                aliases.push((camel_to_snake(&last_ident(f)), quote!(#f)));
            }
            extra.push(quote! {
                const _: fn() = || { #cc::assert_pl_core::<#core>(); };
                impl #cc::PlProduct for #ident { type Core = #core; }
            });
            let pname = ident.to_string();
            let sel: Vec<TokenStream> = a
                .features
                .iter()
                .map(|f| quote!(<#f as #cc::PlFeature>::PATHS))
                .collect();
            for f in &a.features {
                let fname = path_to_sysml_string(f);
                let msg_req = format!("product `{pname}` selects product feature `{fname}`, which `requires(...)` a product feature `{pname}` does not select: add it to features(...)");
                let msg_exc = format!("product `{pname}` selects product feature `{fname}` together with a product feature that `{fname}` `excludes(...)`");
                extra.push(quote! {
                    const _: fn() = || { #cc::assert_pl_feature_of::<#f, #core>(); };
                    const _: () = {
                        const SEL: &[&[&str]] = &[#(#sel),*];
                        assert!(#cc::pl_all_selected(SEL, <#f as #cc::PlFeature>::REQUIRES), #msg_req);
                        assert!(#cc::pl_none_selected(SEL, <#f as #cc::PlFeature>::EXCLUDES), #msg_exc);
                    };
                });
            }
            let home = quote!(#core);
            extra.push(adapt_fields(&mut item, &a.adapt, &home, &aliases)?);
            (mark_tokens("product", None, &[], &[]), false)
        }
    };
    if !specializes.is_empty() {
        item.attrs
            .push(syn::parse_quote!(#[sysml::specializes(#(#specializes),*)]));
    }
    // A `#[sysml::part(...)]` left on the struct would expand twice.
    if let Some(a) = item.attrs.iter().find(|a| is_sysml_attr(a, "part")) {
        return Err(syn::Error::new_spanned(
            a,
            format!(
                "{} already makes this a part: remove `#[sysml::part]`",
                attr.label()
            ),
        ));
    }
    let ctx = PlContext {
        mark,
        parts_are_modules,
        aliases,
        extra: quote!(#(#extra)*),
    };
    let part = crate::part::expand_part_with(quote!(#(#passthrough),*), item.clone(), Some(ctx))?;
    crate::field_names::with_names(&item, false, part)
}
