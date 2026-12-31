//! Shared parsing, naming, and attribute helpers for `sysml-macros`.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned, ToTokens};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned as _;
use syn::{
    Attribute, Expr, ExprLit, GenericArgument, Ident, Lit, Meta, Path, PathArguments, Token, Type,
};
use sysml_core::units::CONVERSIONS;

use crate::in_place::InPlace;

/// Extract concatenated Rust `///` doc comments from attributes, if any.
pub fn extract_doc(attrs: &[Attribute]) -> Option<String> {
    let mut lines = Vec::new();
    for attr in attrs {
        if attr.path().is_ident("doc") {
            if let Meta::NameValue(nv) = &attr.meta {
                if let Expr::Lit(ExprLit {
                    lit: Lit::Str(s), ..
                }) = &nv.value
                {
                    let val = s.value();
                    lines.push(val.trim().to_string());
                }
            }
        }
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Check whether an attribute path ends with `name` (matches both `#[sysml::part]`
/// and `#[part]` or `#[sysml_macros::part]`).
pub fn is_sysml_attr(attr: &Attribute, name: &str) -> bool {
    let segs: Vec<String> = attr
        .path()
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect();
    match segs.as_slice() {
        [last] => last == name,
        [first, last] => {
            (first == "sysml" || first == "sysml_macros" || first == "sysml_dsl") && last == name
        }
        [.., prev, last] => {
            (prev == "sysml" || prev == "sysml_macros" || prev == "sysml_dsl") && last == name
        }
        _ => false,
    }
}

/// Convert camelCase SysML field identifier to snake_case Rust field identifier
/// for compile-time parent field redefinition checks.
pub fn camel_to_snake(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Convert a Rust `snake_case` field name into SysML `camelCase`.
pub fn snake_to_camel(s: &str) -> String {
    let s = s.trim_start_matches("r#");
    let mut out = String::with_capacity(s.len());
    let mut upper_next = false;
    for ch in s.chars() {
        if ch == '_' {
            if !out.is_empty() {
                upper_next = true;
            }
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Convert a Rust `snake_case` module name into SysML `PascalCase`.
pub fn snake_to_pascal(s: &str) -> String {
    let s = s.trim_start_matches("r#");
    let mut out = String::with_capacity(s.len());
    let mut upper_next = true;
    for ch in s.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Extract an explicit `#[sysml::name = "..."]` override if present.
pub fn extract_sysml_name_override(attrs: &[Attribute]) -> syn::Result<Option<String>> {
    for attr in attrs {
        if is_sysml_attr(attr, "name") {
            if let Meta::NameValue(nv) = &attr.meta {
                if let Expr::Lit(ExprLit {
                    lit: Lit::Str(s), ..
                }) = &nv.value
                {
                    return Ok(Some(s.value()));
                }
            }
            if let Meta::List(list) = &attr.meta {
                let s: syn::LitStr = list.parse_args()?;
                return Ok(Some(s.value()));
            }
        }
    }
    Ok(None)
}

/// The SysML name of a Rust type: in quoted code, how the package refers to the definition that the
/// type is (`sysml_ir::rust_names`); as text, what Rust calls it.
#[derive(Clone)]
pub struct RefName {
    text: String,
    of: Option<TokenStream>,
}

impl RefName {
    fn new(text: String, ty: impl ToTokens) -> Self {
        Self {
            text,
            of: Some(quote!(#ty)),
        }
    }

    /// The type that `path` names.
    pub fn of(path: &Path) -> Self {
        Self::new(path_to_sysml_string(path), path)
    }
}

impl From<String> for RefName {
    /// A name in SysML, as the author wrote it.
    fn from(text: String) -> Self {
        Self { text, of: None }
    }
}

impl From<&str> for RefName {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl std::ops::Deref for RefName {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl ToTokens for RefName {
    fn to_tokens(&self, out: &mut TokenStream) {
        let text = &self.text;
        out.extend(match &self.of {
            Some(ty) => name_in_package(ty, &quote!(#text)),
            None => quote!(#text),
        });
    }
}

/// How the package refers to the definition that `ty` is; `otherwise` if it is none.
fn name_in_package(ty: &impl ToTokens, otherwise: &TokenStream) -> TokenStream {
    quote!({
        #[allow(unused_imports)]
        use ::sysml_dsl::ir::rust_names::Undefined as _;
        ::sysml_dsl::ir::rust_names::TypeName::<#ty>::OF.name(#otherwise)
    })
}

/// Refuses `ty = "Lamp"` on a field of the type `Motor`.
pub fn type_text_check(text: &str, ty: &Type) -> TokenStream {
    let why = format!("`ty = \"{text}\"` is another definition than the Rust type of the field");
    quote_spanned!(ty.span()=> const {
        #[allow(unused_imports)]
        use ::sysml_dsl::ir::rust_names::{can_mean, TypeName, Undefined as _};
        assert!(can_mean(#text, TypeName::<#ty>::PATH), #why);
    };)
}

/// The same for a type with the core trait `of_trait` (`SysmlPartCore`, ..).
pub fn element_name(ty: &impl ToTokens, of_trait: &str) -> TokenStream {
    let of_trait = quote::format_ident!("{of_trait}");
    let name = quote!(<#ty as ::sysml_dsl::core_contracts::#of_trait>::SYSML_NAME);
    name_in_package(ty, &name)
}

/// Convert a `syn::Path` to a SysML qualified name string (`A::B`).
pub fn path_to_sysml_string(path: &Path) -> String {
    let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    match names.first().map(String::as_str) {
        // Where a type is in the crate is not where it is in the model.
        Some("crate" | "self" | "super") => names.last().cloned().unwrap_or_default(),
        _ => names.join("::"),
    }
}

/// A multiplicity: the lower bound, when it is given, and the upper one.
pub type Multiplicity = (Option<String>, String);

pub fn inner_type(ty: &Type) -> Type {
    unwrap_container_type(ty).unwrap_or_else(|| ty.clone())
}

/// The `T` of `Vec<T>`, `Option<T>`, `Box<T>` and `[T; N]`, for the checks of its type.
pub fn unwrap_container_type(ty: &Type) -> Option<Type> {
    match ty {
        Type::Array(arr) => Some((*arr.elem).clone()),
        Type::Path(tp) => {
            let last = tp.path.segments.last()?;
            if ["Vec", "Option", "Box"].iter().any(|c| last.ident == c) {
                if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        return Some(inner.clone());
                    }
                }
            }
            Some(ty.clone())
        }
        _ => None,
    }
}

/// The multiplicity given as an argument, or else that of the Rust type.
pub fn multiplicity(args: &KvArgs, rust: Option<Multiplicity>) -> Option<Multiplicity> {
    args.get_str("mult")
        .map(|m| parse_multiplicity_str(&m))
        .or(rust)
}

/// The SysML type of a single value whose Rust type is `path`, which ends in `name`.
fn value_type(ty: &Type, path: &Path, name: &str) -> RefName {
    let quantity = crate::units_check::measure_unit(ty);
    if let Some(name) = quantity.and_then(sysml_core::measures::quantity_type) {
        return name.to_string().into();
    }
    match name {
        "f64" | "f32" | "Quantity" => "Real".into(),
        "i64" | "i32" | "i16" | "i8" | "isize" | "u64" | "u32" | "u16" | "u8" | "usize" => {
            "Integer".into()
        }
        "bool" => "Boolean".into(),
        "String" => "String".into(),
        _ => RefName::of(path),
    }
}

/// Inspect a Rust field type to extract `(sysml_type_name, is_conjugated, implicit_multiplicity)`.
pub fn analyze_rust_type(ty: &Type) -> (RefName, bool, Option<Multiplicity>) {
    if let Type::Path(tp) = ty {
        if let Some(last) = tp.path.segments.last() {
            let ident = last.ident.to_string();
            if ident == "Conjugated" {
                if let PathArguments::AngleBracketed(args) = &last.arguments {
                    if let Some(GenericArgument::Type(inner)) = args.args.first() {
                        let (inner_name, _, mult) = analyze_rust_type(inner);
                        return (inner_name, true, mult);
                    }
                }
            }
            if ident == "Vec" {
                if let PathArguments::AngleBracketed(args) = &last.arguments {
                    if let Some(GenericArgument::Type(inner)) = args.args.first() {
                        let (inner_name, conj, _) = analyze_rust_type(inner);
                        return (inner_name, conj, Some((None, "*".to_string())));
                    }
                }
            }
            if ident == "Option" {
                if let PathArguments::AngleBracketed(args) = &last.arguments {
                    if let Some(GenericArgument::Type(inner)) = args.args.first() {
                        let (inner_name, conj, _) = analyze_rust_type(inner);
                        return (
                            inner_name,
                            conj,
                            Some((Some("0".to_string()), "1".to_string())),
                        );
                    }
                }
            }
            return (value_type(ty, &tp.path, &ident), false, None);
        }
    }
    if let Type::Array(arr) = ty {
        let (inner_name, conj, _) = analyze_rust_type(&arr.elem);
        let len_str = quote!(#arr.len).to_string();
        let _ = len_str;
        let len = &arr.len;
        let upper = quote!(#len).to_string();
        return (inner_name, conj, Some((None, upper)));
    }
    if let Type::Reference(r) = ty {
        if matches!(&*r.elem, Type::Path(tp) if tp.path.is_ident("str")) {
            return ("String".into(), false, None);
        }
    }
    (quote!(#ty).to_string().into(), false, None)
}

/// Quote an `Option<String>`.
pub fn quote_opt_str(opt: &Option<impl ToTokens>) -> TokenStream {
    match opt {
        Some(s) => quote!(::std::option::Option::Some(::std::string::String::from(#s))),
        None => quote!(::std::option::Option::None),
    }
}

/// Quote a `Vec<String>`.
pub fn quote_vec_str(v: &[impl ToTokens]) -> TokenStream {
    quote!(::std::vec![#(::std::string::String::from(#v)),*])
}

/// The same for the names of `paths`.
pub fn quote_vec_names(paths: &[Path]) -> TokenStream {
    let names: Vec<_> = paths.iter().map(RefName::of).collect();
    quote_vec_str(&names)
}

/// The code for a formula of the model with the text `text`, itself code.
pub fn quote_formula(text: impl ToTokens) -> TokenStream {
    quote!(::sysml_dsl::ir::Formula::from(#text))
}

pub fn quote_opt_formula(text: &Option<impl ToTokens>) -> TokenStream {
    match text.as_ref().map(quote_formula) {
        Some(formula) => quote!(::std::option::Option::Some(#formula)),
        None => quote!(::std::option::Option::None),
    }
}

pub fn quote_formulas(texts: &[impl ToTokens]) -> TokenStream {
    let formulas = texts.iter().map(quote_formula);
    quote!(::std::vec![#(#formulas),*])
}

/// Parse a comma-separated list of Rust type paths, e.g. `HardwareComponent, PowerConsumer`.
pub struct PathList {
    pub paths: Punctuated<Path, Token![,]>,
}

impl Parse for PathList {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        Ok(Self {
            paths: Punctuated::parse_terminated(input)?,
        })
    }
}

/// Parse key-value or flag arguments inside `#[sysml::foo(...)]`.
#[derive(Default)]
pub struct KvArgs {
    pub flags: Vec<String>,
    pub strings: Vec<(String, String)>,
    pub paths: Vec<(String, Path)>,
    /// Source spans of string-literal values (for precise diagnostics, e.g. `unit = "..."`).
    pub str_spans: Vec<(String, proc_macro2::Span)>,
    /// Other expressions (`default = Some(3)`), which only a `values` type takes.
    pub exprs: Vec<(String, Expr)>,
    /// Compile-time unit conversions parsed from `<num> * <CONST>` (`(key, expected_si_unit, const_name, span)`).
    pub conv_units: Vec<(String, &'static str, String, proc_macro2::Span)>,
    /// `set(..)` and `attrs(..)`, which only [`WithBody`] reads.
    pub body: InPlace,
}

/// The arguments of a usage that can have attributes in place: `set(..)` and `attrs(..)`.
pub struct WithBody(pub KvArgs);

impl Parse for WithBody {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        KvArgs::read(input, true).map(Self)
    }
}

fn format_si_value(v: f64) -> String {
    // Round to 12 significant digits to eliminate binary-float artifacts like `300.00000000000006`.
    let cleaned = if v == 0.0 || !v.is_finite() {
        v
    } else {
        let mag = v.abs().log10().floor();
        let scale = 10f64.powf(11.0 - mag);
        if scale.is_finite() && scale > 0.0 {
            (v * scale).round() / scale
        } else {
            v
        }
    };
    let s = format!("{cleaned}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

/// Normalize a `redefines = "..."` string: plain `snake_case` (`dry_mass`) becomes SysML
/// `camelCase` (`dryMass`) so authors can write either the Rust field name or the SysML name.
pub fn normalize_redefines_name(raw: String) -> String {
    if raw.contains('_') && !raw.contains("::") && !raw.chars().any(|c| c.is_ascii_uppercase()) {
        snake_to_camel(&raw)
    } else {
        raw
    }
}

/// Inject missing `Debug` / `Clone` (and `Default` when `include_default` is true, e.g. for
/// types which do not generate a custom `impl Default`).
pub fn ensure_default_derives(item: &mut syn::ItemStruct, include_default: bool) {
    let wanted: &[&str] = match include_default {
        true => &["fmt::Debug", "clone::Clone", "default::Default"],
        false => &["fmt::Debug", "clone::Clone"],
    };
    ensure_derives(&mut item.attrs, wanted);
}

/// Adds those of the `wanted` derives (paths in `core`) that are not there yet.
pub fn ensure_derives(attrs: &mut Vec<Attribute>, wanted: &[&str]) {
    let mut present = Vec::new();
    for attr in attrs.iter().filter(|a| a.path().is_ident("derive")) {
        let _ = attr.parse_nested_meta(|meta| {
            present.extend(meta.path.segments.last().map(|s| s.ident.to_string()));
            Ok(())
        });
    }
    let is_missing = |path: &&&str| !present.iter().any(|p| path.ends_with(&format!("::{p}")));
    let missing: Vec<Path> = wanted
        .iter()
        .filter(is_missing)
        .map(|path| syn::parse_str(&format!("::core::{path}")).expect("a path in `core`"))
        .collect();
    if !missing.is_empty() {
        attrs.push(syn::parse_quote!(#[derive(#(#missing),*)]));
    }
}

impl Parse for KvArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        Self::read(input, false)
    }
}

impl KvArgs {
    fn read(input: ParseStream, with_body: bool) -> syn::Result<Self> {
        let mut out = KvArgs::default();
        while !input.is_empty() {
            let key = input.call(Ident::parse_any)?;
            if with_body && out.body.read(&key, input)? {
                // `set(..)` or `attrs(..)`.
            } else if input.parse::<Option<Token![=]>>()?.is_some() {
                out.value(key.to_string(), input)?;
            } else {
                out.flags.push(key.to_string());
            }
            input.parse::<Option<Token![,]>>()?;
        }
        Ok(out)
    }

    /// The value of `key = ..`.
    fn value(&mut self, key: String, input: ParseStream) -> syn::Result<()> {
        if !is_simple_value(input) {
            self.exprs.push((key, input.parse()?));
        } else if input.peek(syn::LitStr) {
            let s: syn::LitStr = input.parse()?;
            self.str_spans.push((key.clone(), s.span()));
            self.strings.push((key, s.value()));
        } else if input.peek(syn::LitBool) {
            let b: syn::LitBool = input.parse()?;
            self.strings.push((key, b.value.to_string()));
        } else if input.peek(syn::LitFloat) {
            let n: syn::LitFloat = input.parse()?;
            self.number(key, (n.to_string(), n.base10_parse()?), input)?;
        } else if input.peek(syn::LitInt) {
            let n: syn::LitInt = input.parse()?;
            self.number(key, (n.to_string(), n.base10_parse()?), input)?;
        } else {
            self.paths.push((key, input.parse()?));
        }
        Ok(())
    }

    /// A number, or `<number> * <CONSTANT>`, which converts it to an SI unit.
    fn number(
        &mut self,
        key: String,
        (text, number): (String, f64),
        input: ParseStream,
    ) -> syn::Result<()> {
        if input.parse::<Option<Token![*]>>()?.is_none() {
            self.strings.push((key, text));
            return Ok(());
        }
        let constant: Ident = input.parse()?;
        let name = constant.to_string();
        let Some((_, factor, si_unit)) = CONVERSIONS.iter().find(|c| c.0 == name) else {
            let names: Vec<&str> = CONVERSIONS.iter().map(|c| c.0).collect();
            let text = format!(
                "unknown compile-time unit conversion constant `{name}`\n\
                 help: supported constants: {}",
                names.join(", ")
            );
            return Err(syn::Error::new(constant.span(), text));
        };
        self.conv_units
            .push((key.clone(), si_unit, name, constant.span()));
        self.strings.push((key, format_si_value(number * factor)));
        Ok(())
    }
}

/// Whether the next value is a literal, a path or `<number> * <CONSTANT>`.
fn is_simple_value(input: ParseStream) -> bool {
    let ahead = input.fork();
    let ended = |p: ParseStream| p.is_empty() || p.peek(Token![,]);
    if ahead.parse::<Lit>().is_ok() {
        return ended(&ahead)
            || (ahead.parse::<Token![*]>().is_ok()
                && ahead.parse::<Ident>().is_ok()
                && ended(&ahead));
    }
    let ahead = input.fork();
    // Anything else is left to the path parser, whose error is the clearer one.
    match ahead.parse::<Path>() {
        Ok(_) => ended(&ahead),
        Err(_) => input.fork().parse::<Expr>().is_err(),
    }
}

impl KvArgs {
    pub fn has_flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    pub fn get_str(&self, name: &str) -> Option<String> {
        self.strings
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    /// Span of the string literal bound to `name`, if any.
    pub fn get_str_span(&self, name: &str) -> Option<proc_macro2::Span> {
        self.str_spans
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, sp)| *sp)
    }

    pub fn get_all_str(&self, name: &str) -> Vec<String> {
        self.strings
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .collect()
    }

    pub fn get_path(&self, name: &str) -> Option<Path> {
        self.paths
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    /// The type given as `name = Path` or as `name = "Text"`.
    pub fn get_type(&self, name: &str) -> Option<RefName> {
        let path = self.get_path(name).map(|p| RefName::of(&p));
        path.or_else(|| self.get_str(name).map(RefName::from))
    }

    /// Reject any unrecognized flag, string key, or path key with a clear compile error.
    pub fn reject_unknown_keys(
        &self,
        span: proc_macro2::Span,
        attr_name: &str,
        allowed_flags: &[&str],
        allowed_strings: &[&str],
        allowed_paths: &[&str],
    ) -> syn::Result<()> {
        for f in &self.flags {
            if !allowed_flags.contains(&f.as_str()) {
                return Err(syn::Error::new(
                    span,
                    format!(
                        "unknown flag `{f}` in {attr_name}\nhelp: allowed flags: {}",
                        allowed_flags.join(", ")
                    ),
                ));
            }
        }
        for (k, _) in &self.strings {
            if !allowed_strings.contains(&k.as_str()) {
                let hint = if k == "multiplicity" && allowed_strings.contains(&"mult") {
                    "\nhelp: use `mult = \"...\"` (not `multiplicity = \"...\"`)"
                } else {
                    ""
                };
                return Err(syn::Error::new(
                    span,
                    format!(
                        "unknown key `{k}` in {attr_name}{hint}\nhelp: allowed keys: {}",
                        allowed_strings.join(", ")
                    ),
                ));
            }
        }
        for (k, _) in &self.paths {
            if !allowed_paths.contains(&k.as_str()) {
                return Err(syn::Error::new(
                    span,
                    format!(
                        "unknown path key `{k}` in {attr_name}\nhelp: allowed path keys: {}",
                        allowed_paths.join(", ")
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// Parse a multiplicity string such as `"*"`, `"1..*"`, `"0..2"`, `"3"`.
pub fn parse_multiplicity_str(s: &str) -> Multiplicity {
    let trimmed = s.trim().trim_start_matches('[').trim_end_matches(']');
    if let Some((l, u)) = trimmed.split_once("..") {
        (Some(l.trim().to_string()), u.trim().to_string())
    } else {
        (None, trimmed.to_string())
    }
}

/// Quote an `Option<Multiplicity>` as `Option<sysml_ir::Multiplicity>`.
/// `direction = "in"` of an attribute or an item.
pub fn quote_opt_direction(args: &KvArgs, at: proc_macro2::Span) -> syn::Result<TokenStream> {
    let direction = match args.get_str("direction").as_deref() {
        None => return Ok(quote!(::std::option::Option::None)),
        Some("in") => quote!(In),
        Some("out") => quote!(Out),
        Some("inout") => quote!(InOut),
        Some(_) => {
            let text = "`direction` is \"in\", \"out\" or \"inout\"";
            return Err(syn::Error::new(at, text));
        }
    };
    Ok(quote!(::std::option::Option::Some(::sysml_dsl::ir::Direction::#direction)))
}

pub fn quote_opt_mult(opt: &Option<Multiplicity>) -> TokenStream {
    match opt {
        Some((lower, upper)) => {
            let l = quote_opt_str(lower);
            quote!(::std::option::Option::Some(::sysml_dsl::ir::Multiplicity {
                lower: #l,
                upper: ::std::string::String::from(#upper),
            }))
        }
        None => quote!(::std::option::Option::None),
    }
}

/// Strip all `sysml::*` helper attributes from an attribute slice so `rustc`
/// never sees unresolved custom helper attributes.
const HELPER_NAMES: &[&str] = &[
    "entry",
    "flows",
    "bind",
    "nested",
    "portions",
    "during",
    "subaction",
    "exit",
    "name",
    "inside",
    "specializes",
    "perform",
    "satisfy",
    "not_satisfy",
    "derivation",
    "stakeholder",
    "actor",
    "concern",
    "pass_if",
    "verify",
    "connect",
    "allocate",
    "attr",
    "part",
    "port",
    "item",
    "in",
    "out",
    "inout",
    "in_item",
    "out_item",
    "inout_item",
    "in_param",
    "out_param",
    "inout_param",
    "end",
    "rationale",
    "require_constraint",
    "require_logic",
    "logic_rule",
    "logic_fact",
    "assume_constraint",
    "subject",
    "refines",
    "do_action",
    "entry_action",
    "exit_action",
    "initial",
    "transition",
    "import",
    "exhibit",
    "step",
    "requirement_ref",
    "comment",
    "assert_constraint",
    "local",
    "return_expr",
    "safety_goal",
    "fmea",
    "metadata",
    "independent",
    "asil_decompose",
    "no_std_reflect",
    "tbd",
    "base",
    "reference",
    "usage_name",
    "skip",
];

pub fn strip_sysml_attrs(attrs: Vec<Attribute>) -> Vec<Attribute> {
    attrs
        .into_iter()
        .filter(|a| !HELPER_NAMES.iter().any(|h| is_sysml_attr(a, h)))
        .collect()
}

/// Returns `true` when an item or its enclosing `#[sysml::package(no_std)]` opted into
/// `#![no_std]` Ferrocene-compatible compilation with `#[cfg(feature = "reflect")]` IR gating.
pub fn has_no_std_mode(kv: &KvArgs, attrs: &[Attribute]) -> bool {
    kv.has_flag("no_std") || attrs.iter().any(|a| is_sysml_attr(a, "no_std_reflect"))
}

/// Returns `#[cfg(feature = "reflect")]` in `no_std` mode, or empty tokens on standard host builds.
pub fn reflect_cfg(is_no_std: bool) -> TokenStream {
    if is_no_std {
        quote!(#[cfg(feature = "reflect")])
    } else {
        quote!()
    }
}

/// Parse `#[sysml::comment("...")]` or `#[sysml::comment(name = "...", body = "...")]`.
fn extract_comments(attrs: &[Attribute]) -> syn::Result<Vec<(Option<String>, String)>> {
    let mut out = Vec::new();
    for attr in attrs {
        if is_sysml_attr(attr, "comment") {
            if let Ok(lit) = attr.parse_args::<syn::LitStr>() {
                out.push((None, lit.value()));
            } else {
                let kv: KvArgs = attr.parse_args()?;
                let name = kv.get_str("name");
                let body = kv.get_str("body").ok_or_else(|| {
                    syn::Error::new_spanned(
                        attr,
                        "expected `body = \"...\"` in #[sysml::comment(...)]",
                    )
                })?;
                out.push((name, body));
            }
        }
    }
    Ok(out)
}

/// Parse `#refinement dependency` helper attributes:
/// `#[sysml::refines(supplier = "Pkg::Target")]` or `#[sysml::refines(client = "...", supplier = "...")]`
fn extract_refinements(
    attrs: &[Attribute],
    default_client: &str,
) -> syn::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for attr in attrs {
        if is_sysml_attr(attr, "refines") {
            let args: KvArgs = attr.parse_args()?;
            let client = args
                .get_str("client")
                .unwrap_or_else(|| default_client.to_string());
            let supplier = args.get_str("supplier").ok_or_else(|| {
                syn::Error::new_spanned(
                    attr,
                    "expected `supplier = \"...\"` in #[sysml::refines(...)]",
                )
            })?;
            out.push((client, supplier));
        }
    }
    Ok(out)
}

/// Returns `true` if `#[derive(..., Default, ...)]` is already present on `attrs`.
pub fn has_derive_default(attrs: &[Attribute]) -> bool {
    for attr in attrs {
        if attr.path().is_ident("derive") {
            let mut found = false;
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("Default") {
                    found = true;
                }
                Ok(())
            });
            if found {
                return true;
            }
        }
    }
    false
}

/// Whether the field says what it starts with: a value, an open value (NaN), or a quantity's unit.
fn states_a_start(field: &syn::Field) -> syn::Result<bool> {
    let kv = crate::def::args_with_body(&field.attrs, "attr")?;
    let given = ["value", "default", "expr"]
        .iter()
        .any(|k| kv.get_str(k).is_some() || kv.get_path(k).is_some());
    let open = kv.has_flag("evidence") || kv.get_str("tbd_value").is_some();
    Ok(given || open || (is_quantity_type(&field.ty) && kv.get_str("unit").is_some()))
}

/// Takes `Default` out of the struct's `#[derive(...)]` lists; the other derives stay.
fn remove_derive_default(attrs: &mut [Attribute]) -> syn::Result<()> {
    type Paths = syn::punctuated::Punctuated<syn::Path, syn::Token![,]>;
    for attr in attrs.iter_mut().filter(|a| a.path().is_ident("derive")) {
        let kept: Paths = attr
            .parse_args_with(Paths::parse_terminated)?
            .into_iter()
            .filter(|p| p.segments.last().is_some_and(|s| s.ident != "Default"))
            .collect();
        *attr = syn::parse_quote!(#[derive(#kept)]);
    }
    Ok(())
}

/// Auto-generates `impl Default for #ident` from `#[sysml::attr(value = "...", default = "...", unit = "...")]`.
///
/// A `#[derive(Default)]` stays only when no field states what it starts with. Rust's derive would
/// start a stated 68 °C at 0 and an open value at 0 instead of NaN, so it is taken out otherwise.
///
/// Works in both `std` and `#![no_std]` crates.
pub fn build_auto_default_impl(item: &mut syn::ItemStruct) -> syn::Result<TokenStream> {
    if has_derive_default(&item.attrs) {
        let mut stated = false;
        for field in item.fields.iter().filter(|f| f.ident.is_some()) {
            stated |= states_a_start(field)?;
        }
        if !stated {
            return Ok(quote!());
        }
        remove_derive_default(&mut item.attrs)?;
    }
    let syn::Fields::Named(fields) = &item.fields else {
        return Ok(quote!());
    };
    let mut inits = Vec::new();
    for field in &fields.named {
        let name = &field.ident;
        let start = start_value(field)?;
        inits.push(quote!(#name: #start));
    }
    let ident = &item.ident;
    Ok(quote! {
        impl ::core::default::Default for #ident {
            fn default() -> Self {
                Self {
                    #(#inits),*
                }
            }
        }
    })
}

/// What a field starts with in Rust: the value its attribute states, NaN when the value is open or
/// a formula over other attributes, else the type's own default.
fn start_value(field: &syn::Field) -> syn::Result<TokenStream> {
    let kv = crate::def::args_with_body(&field.attrs, "attr")?;
    let stated = ["value", "default", "expr"]
        .iter()
        .find_map(|k| kv.get_str(k));
    let unit = kv.get_str("unit").unwrap_or_default();
    let is_quantity = is_quantity_type(&field.ty);
    if let Some(text) = &stated {
        if let Some(literal) = stated_literal(&field.ty, text.trim(), &unit) {
            return Ok(literal);
        }
    }
    // `default = Mode::CutThrough`: that variant
    let variant = kv.get_path("value").or_else(|| kv.get_path("default"));
    if let Some(path) = variant.filter(|p| crate::attr_usage::enum_literal_value(p).is_some()) {
        return Ok(quote!(#path));
    }
    // Unmeasured evidence and `tbd_value` parameters are NaN: every comparison is false, so
    // `evaluate()` cannot pass until a real value is supplied. So is a formula: 0 would be wrong.
    let is_open = stated.is_some() || kv.has_flag("evidence") || kv.get_str("tbd_value").is_some();
    let quantity = quote!(::sysml_dsl::core_contracts::Quantity::new);
    Ok(match (is_quantity, is_open) {
        (true, true) => quote!(#quantity(f64::NAN, #unit)),
        (true, false) if !unit.is_empty() => quote!(#quantity(0.0, #unit)),
        (false, true) if is_one_of(&field.ty, &["f64", "f32"]) => quote!(f64::NAN as _),
        _ => quote!(::core::default::Default::default()),
    })
}

/// The Rust literal of a value written in an attribute, if Rust can hold it in a field of type `ty`.
fn stated_literal(ty: &Type, text: &str, unit: &str) -> Option<TokenStream> {
    const INTEGERS: [&str; 9] = [
        "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "usize",
    ];
    if is_quantity_type(ty) {
        let number = constant(text)?;
        return Some(quote!(::sysml_dsl::core_contracts::Quantity::new(#number, #unit)));
    }
    if is_one_of(ty, &["f64", "f32"]) {
        return constant(text).map(|n| quote!(#n as _));
    }
    if is_one_of(ty, &INTEGERS) {
        let whole = |n: &f64| n.fract() == 0.0 && n.abs() < 2f64.powi(53);
        let computed = || constant(text).filter(whole).map(|n| n as i64);
        let number = text.parse::<i64>().ok().or_else(computed);
        return number.map(|n| quote!(#n as _));
    }
    if is_prim_ident(ty, "bool") {
        return text.parse::<bool>().ok().map(|b| quote!(#b));
    }
    let text = unquoted(text);
    if is_prim_ident(ty, "String") {
        return Some(quote!(::std::string::String::from(#text)));
    }
    is_str_ref(ty).then(|| quote!(#text))
}

/// The number of a formula with nothing but numbers in it: `2.0 * (3 + 1)`.
fn constant(text: &str) -> Option<f64> {
    fn number(e: &Expr) -> Option<f64> {
        match e {
            Expr::Lit(l) => match &l.lit {
                Lit::Int(n) => n.base10_parse().ok(),
                Lit::Float(n) => n.base10_parse().ok(),
                _ => None,
            },
            Expr::Paren(p) => number(&p.expr),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Neg(_)) => number(&u.expr).map(|n| -n),
            Expr::Binary(b) => {
                let (left, right) = (number(&b.left)?, number(&b.right)?);
                match b.op {
                    syn::BinOp::Add(_) => Some(left + right),
                    syn::BinOp::Sub(_) => Some(left - right),
                    syn::BinOp::Mul(_) => Some(left * right),
                    syn::BinOp::Div(_) => Some(left / right),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    let computed = || syn::parse_str::<Expr>(text).ok().as_ref().and_then(number);
    text.parse()
        .ok()
        .or_else(computed)
        .filter(|n: &f64| n.is_finite())
}

fn is_one_of(ty: &Type, names: &[&str]) -> bool {
    names.iter().any(|name| is_prim_ident(ty, name))
}

/// The text of a string value, without the quotes of a SysML literal.
fn unquoted(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(text)
}

fn is_str_ref(ty: &Type) -> bool {
    matches!(ty, Type::Reference(r) if is_prim_ident(&r.elem, "str"))
}

pub fn is_quantity_type(ty: &Type) -> bool {
    if let Type::Path(tp) = ty {
        if let Some(last) = tp.path.segments.last() {
            return last.ident == "Quantity";
        }
    }
    false
}

fn is_prim_ident(ty: &Type, name: &str) -> bool {
    if let Type::Path(tp) = ty {
        if let Some(last) = tp.path.segments.last() {
            return last.ident == name;
        }
    }
    false
}

/// `CoastDown` as `coastDown`.
pub fn lower_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_ascii_lowercase().to_string() + chars.as_str(),
    }
}

/// `#[sysml::comment(...)]`, as the comments of the model.
pub fn comment_tokens(attrs: &[Attribute]) -> syn::Result<Vec<TokenStream>> {
    let comments = extract_comments(attrs)?;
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

/// `#[sysml::refines(...)]`, as the dependencies of the model.
pub fn refinement_tokens(attrs: &[Attribute], client: &str) -> syn::Result<Vec<TokenStream>> {
    let refinements = extract_refinements(attrs, client)?;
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

/// The types in `#[sysml::specializes(A, B)]`.
pub fn specialized(attrs: &[Attribute]) -> syn::Result<Vec<Path>> {
    let mut out = Vec::new();
    for attr in attrs {
        if is_sysml_attr(attr, "specializes") {
            out.extend(attr.parse_args::<PathList>()?.paths);
        }
    }
    Ok(out)
}
