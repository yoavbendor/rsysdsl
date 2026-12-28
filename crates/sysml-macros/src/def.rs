//! What `#[sysml::port]`, `interface`, `item` and `connection` have in common.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::{spanned::Spanned, Attribute, Field, Ident, Meta, Path};

use crate::util::{
    extract_doc, extract_sysml_name_override, has_no_std_mode, is_sysml_attr, quote_opt_str,
    quote_vec_str, reflect_cfg, snake_to_camel, specialized, strip_sysml_attrs, KvArgs, RefName,
    WithBody,
};

/// A definition as its attributes describe it.
pub struct Def {
    pub args: KvArgs,
    /// `#[cfg(feature = "reflect")]` where the crate runs without `std`.
    pub reflect: TokenStream,
    pub doc: TokenStream,
    pub name: String,
    pub is_abstract: bool,
    pub bases: Vec<Path>,
    pub base_names: TokenStream,
}

impl Def {
    pub fn read(args: TokenStream, attrs: &[Attribute], ident: &Ident) -> syn::Result<Self> {
        let args: KvArgs = syn::parse2(args)?;
        let name = extract_sysml_name_override(attrs)?
            .or_else(|| args.get_str("name"))
            .unwrap_or_else(|| ident.to_string());
        let bases = specialized(attrs)?;
        let base_names: Vec<RefName> = bases.iter().map(RefName::of).collect();
        Ok(Self {
            reflect: reflect_cfg(has_no_std_mode(&args, attrs)),
            doc: quote_opt_str(&extract_doc(attrs)),
            name,
            is_abstract: args.has_flag("abstract"),
            bases,
            base_names: quote_vec_str(&base_names),
            args,
        })
    }

    /// `Specializes` for each base, which must be of the same kind: `assert_core`.
    pub fn specializes(&self, ident: &Ident, assert_core: &TokenStream) -> TokenStream {
        let bases = &self.bases;
        quote! {
            #(
                impl ::sysml_dsl::core_contracts::Specializes<#bases> for #ident {}
                const _: fn() = || { ::sysml_dsl::core_contracts::#assert_core::<#bases>(); };
            )*
        }
    }

    /// The check of the names that this field redefines.
    pub fn check_redefined(&self, field: &Field, names: &[String], what: Redefined) -> TokenStream {
        check_redefined(&self.name, &self.bases, field, names, what)
    }
}

/// What is redefined and in what, in words: `("item", "port")`.
pub type Redefined = (&'static str, &'static str);

/// A redefined feature must exist in a base, however far up and in whatever crate. Names with a
/// path say themselves where they are. The error marks the field and names the bases.
pub fn check_redefined(
    owner: &str,
    bases: &[Path],
    field: &Field,
    names: &[String],
    (feature, def): Redefined,
) -> TokenStream {
    let base_names: Vec<String> = bases
        .iter()
        .map(|b| format!("`{}`", b.segments.last().unwrap().ident))
        .collect();
    let end = format!(
        "does not exist on any specialized ancestor {def} (`{owner}` specializes {})",
        base_names.join(", ")
    );
    let names = names
        .iter()
        .filter(|n| !bases.is_empty() && !n.contains("::") && !n.contains('.'));
    let checks = names.map(|name| {
        let message = format!("`redefines` target {feature} `{name}` {end}");
        quote_spanned! {field.ident.span()=>
            const _: () = assert!(#(#bases::__sysml_has_field(#name))||*, #message);
        }
    });
    checks.collect()
}

/// `__sysml_has_field`: whether a field of this name, in Rust or SysML, is here or in a
/// definition this one specializes. Redefinitions are checked against it. With a base that is only
/// a name (`has_unseen_base`) nobody can tell.
pub fn has_field_fn(
    ident: &Ident,
    names: &[String],
    bases: &[Path],
    has_unseen_base: bool,
) -> TokenStream {
    quote! {
        impl #ident {
            #[doc(hidden)]
            #[allow(dead_code)]
            pub const fn __sysml_has_field(name: &str) -> bool {
                #has_unseen_base #(|| ::sysml_dsl::core_contracts::const_str_eq(name, #names))* #(|| #bases::__sysml_has_field(name))*
            }
        }
    }
}

/// The name of a field in Rust and in SysML.
pub fn field_names(field: &Field) -> syn::Result<(String, String)> {
    let rust = field.ident.as_ref().unwrap().to_string();
    let sysml = extract_sysml_name_override(&field.attrs)?.unwrap_or_else(|| snake_to_camel(&rust));
    Ok((rust, sysml))
}

/// The arguments of the attribute of one of these kinds.
pub fn args_of(attrs: &[Attribute], kinds: &[&str]) -> syn::Result<KvArgs> {
    let mut args = KvArgs::default();
    for a in attrs {
        if kinds.iter().any(|k| is_sysml_attr(a, k)) && matches!(a.meta, Meta::List(_)) {
            args = a.parse_args()?;
        }
    }
    Ok(args)
}

/// The arguments of `#[sysml::<kind>(..)]`, a usage that can have attributes in place.
pub fn args_with_body(attrs: &[Attribute], kind: &str) -> syn::Result<KvArgs> {
    let last = attrs
        .iter()
        .rfind(|a| is_sysml_attr(a, kind) && matches!(a.meta, Meta::List(_)));
    last.map_or_else(
        || Ok(KvArgs::default()),
        |a| Ok(a.parse_args::<WithBody>()?.0),
    )
}

/// What a field's `redefines` names: with no name given, the inherited field of its own name.
pub fn redefined(args: &KvArgs, own_name: &str) -> Vec<String> {
    let mut names = args.get_all_str("redefines");
    if names.is_empty() && args.has_flag("redefines") {
        names.push(own_name.into());
    }
    names
}

/// The SysML attributes are read: `rustc` must not see them.
pub fn strip(attrs: &mut Vec<Attribute>) {
    *attrs = strip_sysml_attrs(std::mem::take(attrs));
}
