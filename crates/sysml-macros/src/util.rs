//! Shared parsing, naming, and attribute helpers for `sysml-macros`.

use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{
    Attribute, Expr, ExprLit, GenericArgument, Ident, Lit, Meta, Path, PathArguments, Token, Type,
};
use sysml_core::units::CONVERSIONS;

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

/// Inspect a Rust field type to extract `(sysml_type_name, is_conjugated, implicit_multiplicity)`.
pub fn analyze_rust_type(ty: &Type) -> (String, bool, Option<Multiplicity>) {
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
            if ident == "Quantity" {
                return ("Real".to_string(), false, None);
            }
            let mapped = match ident.as_str() {
                "f64" | "f32" => "Real".to_string(),
                "i64" | "i32" | "i16" | "i8" | "isize" | "u64" | "u32" | "u16" | "u8" | "usize" => {
                    "Integer".to_string()
                }
                "bool" => "Boolean".to_string(),
                "String" => "String".to_string(),
                _ => path_to_sysml_string(&tp.path),
            };
            return (mapped, false, None);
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
            return ("String".to_string(), false, None);
        }
    }
    (quote!(#ty).to_string(), false, None)
}

/// Quote an `Option<String>`.
pub fn quote_opt_str(opt: &Option<String>) -> TokenStream {
    match opt {
        Some(s) => quote!(::std::option::Option::Some(::std::string::String::from(#s))),
        None => quote!(::std::option::Option::None),
    }
}

/// Quote a `Vec<String>`.
pub fn quote_vec_str(v: &[String]) -> TokenStream {
    quote!(::std::vec![#(::std::string::String::from(#v)),*])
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
    let mut has_debug = false;
    let mut has_clone = false;
    let mut has_default = false;
    for attr in &item.attrs {
        if attr.path().is_ident("derive") {
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("Debug") {
                    has_debug = true;
                } else if meta.path.is_ident("Clone") {
                    has_clone = true;
                } else if meta.path.is_ident("Default") {
                    has_default = true;
                }
                Ok(())
            });
        }
    }
    let mut missing: Vec<TokenStream> = Vec::new();
    if !has_debug {
        missing.push(quote!(::core::fmt::Debug));
    }
    if !has_clone {
        missing.push(quote!(::core::clone::Clone));
    }
    if include_default && !has_default {
        missing.push(quote!(::core::default::Default));
    }
    if !missing.is_empty() {
        let attr: Attribute = syn::parse_quote!(#[derive(#(#missing),*)]);
        item.attrs.push(attr);
    }
}

impl Parse for KvArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = KvArgs::default();
        while !input.is_empty() {
            let key: Ident = if input.peek(Token![abstract]) {
                let tok: Token![abstract] = input.parse()?;
                Ident::new("abstract", tok.span)
            } else if input.peek(Token![ref]) {
                let tok: Token![ref] = input.parse()?;
                Ident::new("ref", tok.span)
            } else if input.peek(Token![type]) {
                let tok: Token![type] = input.parse()?;
                Ident::new("type", tok.span)
            } else {
                input.parse()?
            };
            let key_str = key.to_string();
            if input.peek(Token![=]) {
                let _eq: Token![=] = input.parse()?;
                if !is_simple_value(input) {
                    out.exprs.push((key_str, input.parse()?));
                    if input.peek(Token![,]) {
                        let _comma: Token![,] = input.parse()?;
                    }
                    continue;
                }
                if input.peek(syn::LitStr) {
                    let s: syn::LitStr = input.parse()?;
                    out.str_spans.push((key_str.clone(), s.span()));
                    out.strings.push((key_str, s.value()));
                } else if input.peek(syn::LitBool) {
                    let b: syn::LitBool = input.parse()?;
                    out.strings.push((key_str, b.value.to_string()));
                } else if input.peek(syn::LitInt) || input.peek(syn::LitFloat) {
                    let (raw_s, num_val) = if input.peek(syn::LitFloat) {
                        let n: syn::LitFloat = input.parse()?;
                        (n.to_string(), n.base10_parse::<f64>()?)
                    } else {
                        let n: syn::LitInt = input.parse()?;
                        (n.to_string(), n.base10_parse::<f64>()?)
                    };
                    if input.peek(Token![*]) {
                        let _star: Token![*] = input.parse()?;
                        let unit_id: Ident = input.parse()?;
                        let cname = unit_id.to_string();
                        let known = CONVERSIONS.iter().find(|(name, ..)| *name == cname);
                        let Some((_, factor, si_unit)) = known else {
                            let names: Vec<&str> = CONVERSIONS.iter().map(|c| c.0).collect();
                            return Err(syn::Error::new(
                                unit_id.span(),
                                format!(
                                    "unknown compile-time unit conversion constant `{cname}`\n\
                                     help: supported constants: {}",
                                    names.join(", ")
                                ),
                            ));
                        };
                        out.conv_units
                            .push((key_str.clone(), si_unit, cname, unit_id.span()));
                        out.strings
                            .push((key_str, format_si_value(num_val * factor)));
                    } else {
                        out.strings.push((key_str, raw_s));
                    }
                } else {
                    let p: Path = input.parse()?;
                    out.paths.push((key_str, p));
                }
            } else {
                out.flags.push(key_str);
            }
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            }
        }
        Ok(out)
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
pub fn strip_sysml_attrs(attrs: Vec<Attribute>) -> Vec<Attribute> {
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
        "specializes",
        "perform",
        "satisfy",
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
        "subaction",
        "requirement_ref",
        "comment",
        "assert_constraint",
        "local",
        "return_expr",
        "safety_goal",
        "fmea",
        "independent",
        "asil_decompose",
        "no_std_reflect",
        "tbd",
        "base",
        "reference",
        "usage_name",
        "skip",
    ];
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

/// Parse `#[sysml::attr(...)]` on a struct field into an IR builder token stream.
pub fn build_attr_usage_tokens(
    field_name_rust: &str,
    field_ty: &Type,
    attrs: &[Attribute],
) -> syn::Result<TokenStream> {
    let doc = extract_doc(attrs);
    let doc_tok = quote_opt_str(&doc);
    let mut kv = KvArgs::default();
    let mut attr_span = syn::spanned::Spanned::span(field_ty);
    for attr in attrs {
        if is_sysml_attr(attr, "attr") {
            attr_span = syn::spanned::Spanned::span(attr);
            if let Meta::List(_) = &attr.meta {
                kv = attr.parse_args()?;
            }
        }
    }
    if let Some((key, e)) = kv.exprs.first() {
        return Err(syn::Error::new_spanned(
            e,
            format!(
                "`{key}` of attribute `{field_name_rust}` is not a literal\n\
                 help: write a number, text or `Enum::Variant`; an expression needs a `values` type (`#[sysml::part(values)]`)"
            ),
        ));
    }
    crate::units_check::require_unit_decl(&kv, field_name_rust, field_ty, attr_span)?;
    if kv.get_str("tbd_value").is_some() {
        if let Some(key) = ["default", "value", "expr"]
            .into_iter()
            .find(|k| kv.get_str(k).is_some())
        {
            return Err(syn::Error::new(
                kv.get_str_span(key).unwrap_or(attr_span),
                format!(
                    "attribute `{field_name_rust}` has both `tbd_value` and `{key}`\n\
                     help: `tbd_value = \"reason\"` means the value is not in the source yet: remove `{key} = ...`, \
                     or remove `tbd_value` if the source states the value"
                ),
            ));
        }
    }
    let mut tbd_marks = crate::tbd::attr_marks(&kv, attr_span)?;
    tbd_marks.extend(crate::tbd::extract_tbd_marks(attrs)?);
    let tbd_tok = crate::tbd::quote_marks(&tbd_marks);
    let name_override = extract_sysml_name_override(attrs)?.or_else(|| kv.get_str("name"));
    let mut redefines: Vec<String> = kv
        .get_all_str("redefines")
        .into_iter()
        .map(normalize_redefines_name)
        .collect();
    if redefines.is_empty() && kv.has_flag("redefines") {
        redefines.push(snake_to_camel(field_name_rust));
    }
    let subsets = kv.get_all_str("subsets");
    let is_keywordless = kv.has_flag("keywordless");
    let is_evidence = kv.has_flag("evidence");
    let is_anonymous_redef = kv.has_flag("anonymous")
        || (!redefines.is_empty() && name_override.is_none() && kv.get_str("keep_name").is_none())
        || (is_keywordless
            && !subsets.is_empty()
            && name_override.is_none()
            && kv.get_str("keep_name").is_none());

    let attr_name: Option<String> = if is_anonymous_redef {
        None
    } else {
        Some(name_override.unwrap_or_else(|| snake_to_camel(field_name_rust)))
    };

    let (rust_ty_name, _, rust_mult) = analyze_rust_type(field_ty);
    let explicit_ty = kv.get_str("ty").or_else(|| kv.get_str("type"));
    let is_text = matches!(
        explicit_ty.as_deref(),
        Some("String" | "ScalarValues::String")
    ) || (explicit_ty.is_none() && rust_ty_name == "String");
    let type_name: Option<String> = if let Some(t) = explicit_ty {
        if t.is_empty() {
            None
        } else {
            Some(t)
        }
    } else if !subsets.is_empty() || !redefines.is_empty() || is_keywordless {
        // In SysML v2, `attribute mass :> ISQ::mass`, `attribute :>> dryMass = 2100 [kg]`,
        // or `:> influenceLevel = ...` does not also emit `: Real`.
        None
    } else {
        Some(rust_ty_name)
    };

    let mult = kv
        .get_str("mult")
        .map(|m| parse_multiplicity_str(&m))
        .or(rust_mult);

    let value_kind = match kv.get_str("value_kind").as_deref() {
        Some("initial") => quote!(::sysml_dsl::ir::ValueKind::Initial),
        Some("default") => quote!(::sysml_dsl::ir::ValueKind::Default),
        Some("default_initial") => quote!(::sysml_dsl::ir::ValueKind::DefaultInitial),
        _ => {
            if kv.get_str("default").is_some() || kv.get_path("default").is_some() {
                quote!(::sysml_dsl::ir::ValueKind::Default)
            } else {
                quote!(::sysml_dsl::ir::ValueKind::Bound)
            }
        }
    };

    let value = kv
        .get_str("value")
        .or_else(|| kv.get_str("default"))
        .or_else(|| kv.get_str("expr"))
        .or_else(|| enum_literal_value(kv.get_path("value").or_else(|| kv.get_path("default"))))
        .map(|v| if is_text { string_literal(&v) } else { v });
    let unit = kv.get_str("unit");
    crate::units_check::validate_unit_kv(&kv)?;
    for (k, expected_si, cname, sp) in &kv.conv_units {
        if k == "default" || k == "value" {
            match unit.as_deref() {
                Some(u) if u == *expected_si => {}
                Some(u) => {
                    return Err(syn::Error::new(
                        *sp,
                        format!(
                            "conversion constant `{cname}` produces SI unit `{expected_si}`, \
                             but attribute `{field_name_rust}` declares `unit = \"{u}\"`\n\
                             help: change to `unit = \"{expected_si}\"` or use a constant matching `{u}`"
                        ),
                    ));
                }
                None => {
                    return Err(syn::Error::new(
                        *sp,
                        format!(
                            "conversion constant `{cname}` produces SI unit `{expected_si}`, \
                             so attribute `{field_name_rust}` must declare `unit = \"{expected_si}\"`"
                        ),
                    ));
                }
            }
        }
    }
    let budget_tok = match crate::units_check::budget_role(&kv, field_name_rust, attr_span)? {
        Some(v) => {
            let id = syn::Ident::new(v, proc_macro2::Span::call_site());
            quote!(::std::option::Option::Some(::sysml_dsl::ir::BudgetRole::#id))
        }
        None => quote!(::std::option::Option::None),
    };

    let budget_aggregate = kv.has_flag("budget_aggregate");
    if budget_aggregate
        && !matches!(
            kv.get_str("budget").as_deref().map(str::trim),
            Some("mass" | "power" | "waste_heat" | "cost")
        )
    {
        return Err(syn::Error::new(
            attr_span,
            format!(
                "`budget_aggregate` on attribute `{field_name_rust}` needs an additive budget role\n\
                 help: add budget = \"mass\" | \"power\" | \"waste_heat\" | \"cost\" (the value then replaces the subtree's contributions of that role)"
            ),
        ));
    }
    let name_tok = quote_opt_str(&attr_name);
    let ty_tok = quote_opt_str(&type_name);
    let subsets_tok = quote_vec_str(&subsets);
    let redefines_tok = quote_vec_str(&redefines);
    let mult_tok = quote_opt_mult(&mult);
    let enum_path = if kv
        .get_str("value")
        .or_else(|| kv.get_str("default"))
        .or_else(|| kv.get_str("expr"))
        .is_none()
    {
        kv.get_path("value")
            .or_else(|| kv.get_path("default"))
            .filter(|p| enum_literal_value(Some(p.clone())).is_some())
    } else {
        None
    };
    let val_tok = match (&enum_path, &value) {
        // an enum variant with `#[sysml::name("802.11b")]` is referred to by that name: `enum_def` gives the label
        // through an inherent method; any other type falls back to the trait, and to the name derived here
        (Some(path), Some(v)) => {
            let ty = path.segments[path.segments.len() - 2].ident.to_string();
            quote!(::std::option::Option::Some({
                #[allow(unused_imports)]
                use ::sysml_dsl::core_contracts::SysmlEnumLabelFallback as _;
                ::sysml_dsl::ir::__enum_value(#ty, (#path).__sysml_label(), #v)
            }))
        }
        _ => quote_opt_str(&value),
    };
    let unit_tok = quote_opt_str(&unit);
    let short_name = quote_opt_str(&kv.get_str("short_name"));
    let (is_private, is_nonunique) = (kv.has_flag("private"), kv.has_flag("nonunique"));

    Ok(quote! {
        ::sysml_dsl::ir::AttributeUsage {
            short_name: #short_name,
            name: #name_tok,
            is_private: #is_private,
            is_nonunique: #is_nonunique,
            type_name: #ty_tok,
            subsets: #subsets_tok,
            redefines: #redefines_tok,
            multiplicity: #mult_tok,
            value_kind: #value_kind,
            value: #val_tok,
            unit: #unit_tok,
            doc: #doc_tok,
            is_keywordless: #is_keywordless,
            nested_attributes: ::std::vec![],
            is_evidence: #is_evidence,
            tbd: #tbd_tok,
            budget_role: #budget_tok,
            budget_aggregate: #budget_aggregate,
        }
    })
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

/// Auto-generates `impl Default for #ident` from `#[sysml::attr(value = "...", default = "...", unit = "...")]`
/// metadata whenever `#[derive(Default)]` is NOT explicitly present on a named-field struct.
///
/// Works in both `std` and `#![no_std]` crates.
pub fn build_auto_default_impl(item: &syn::ItemStruct) -> syn::Result<TokenStream> {
    if has_derive_default(&item.attrs) {
        return Ok(quote!());
    }
    let syn::Fields::Named(fields) = &item.fields else {
        return Ok(quote!());
    };

    let mut has_any_literal_default = false;
    let mut field_inits = Vec::new();
    for field in &fields.named {
        let fname = field.ident.as_ref().unwrap();
        let mut kv = KvArgs::default();
        for attr in &field.attrs {
            if is_sysml_attr(attr, "attr") {
                if let Meta::List(_) = &attr.meta {
                    kv = attr.parse_args()?;
                }
            }
        }
        let raw_val = kv.get_str("value").or_else(|| kv.get_str("default"));
        let unit = kv.get_str("unit").unwrap_or_default();
        // `default = Mode::CutThrough`: that variant
        let variant = kv.get_path("value").or_else(|| kv.get_path("default"));
        if let Some(path) =
            variant.filter(|p| raw_val.is_none() && enum_literal_value(Some(p.clone())).is_some())
        {
            field_inits.push(quote!(#fname: #path));
            continue;
        }
        let is_float = is_quantity_type(&field.ty)
            || is_prim_ident(&field.ty, "f64")
            || is_prim_ident(&field.ty, "f32");

        let unknown_value = kv.has_flag("evidence") || kv.get_str("tbd_value").is_some();
        let init_expr = if raw_val.is_none() && unknown_value && is_float {
            // Unmeasured evidence and `tbd_value` parameters are NaN: every comparison is
            // false, so `evaluate()` cannot pass until a real value is supplied.
            has_any_literal_default = true;
            if is_quantity_type(&field.ty) {
                quote!(::sysml_dsl::core_contracts::Quantity::new(f64::NAN, #unit))
            } else {
                quote!(f64::NAN as _)
            }
        } else if let Some(val_str) = raw_val {
            let trimmed = val_str.trim();
            if is_quantity_type(&field.ty) {
                if let Ok(num) = trimmed.parse::<f64>() {
                    has_any_literal_default = true;
                    quote!(::sysml_dsl::core_contracts::Quantity::new(#num, #unit))
                } else {
                    quote!(::core::default::Default::default())
                }
            } else if is_prim_ident(&field.ty, "f64") || is_prim_ident(&field.ty, "f32") {
                if let Ok(num) = trimmed.parse::<f64>() {
                    has_any_literal_default = true;
                    quote!(#num as _)
                } else {
                    quote!(::core::default::Default::default())
                }
            } else if ["i8", "i16", "u8", "u16"]
                .iter()
                .any(|t| is_prim_ident(&field.ty, t))
                || is_prim_ident(&field.ty, "i64")
                || is_prim_ident(&field.ty, "i32")
                || is_prim_ident(&field.ty, "u32")
                || is_prim_ident(&field.ty, "u64")
                || is_prim_ident(&field.ty, "usize")
            {
                if let Ok(num) = trimmed.parse::<i64>() {
                    has_any_literal_default = true;
                    quote!(#num as _)
                } else {
                    quote!(::core::default::Default::default())
                }
            } else if is_prim_ident(&field.ty, "bool") {
                if let Ok(b) = trimmed.parse::<bool>() {
                    has_any_literal_default = true;
                    quote!(#b)
                } else {
                    quote!(::core::default::Default::default())
                }
            } else if is_prim_ident(&field.ty, "String") {
                has_any_literal_default = true;
                let unquoted = trimmed
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(trimmed);
                quote!(::std::string::String::from(#unquoted))
            } else {
                quote!(::core::default::Default::default())
            }
        } else if is_quantity_type(&field.ty) && !unit.is_empty() {
            has_any_literal_default = true;
            quote!(::sysml_dsl::core_contracts::Quantity::new(0.0, #unit))
        } else {
            quote!(::core::default::Default::default())
        };

        field_inits.push(quote!(#fname: #init_expr));
    }

    let _ = has_any_literal_default;
    let ident = &item.ident;
    Ok(quote! {
        impl ::core::default::Default for #ident {
            fn default() -> Self {
                Self {
                    #(#field_inits),*
                }
            }
        }
    })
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

/// `default = Destination::EarthOrbit` (an `#[sysml::enum_def]` variant) as the SysML literal
/// `Destination::earthorbit`, named the way `#[sysml::enum_def]` names its literals.
/// A `String` attribute's value as a SysML string literal: `"Flight 7"` -> `"\"Flight 7\""`.
/// A value already in double quotes is kept, so `default = "\"x\""` still works.
fn string_literal(v: &str) -> String {
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        return v.to_string();
    }
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

fn enum_literal_value(path: Option<Path>) -> Option<String> {
    let path = path?;
    let n = path.segments.len();
    if n < 2 {
        return None;
    }
    let ty = path.segments[n - 2].ident.to_string();
    let var = path.segments[n - 1].ident.to_string();
    let upper = |x: &str| x.chars().next().is_some_and(|c| c.is_ascii_uppercase());
    // `Type::Variant` only: not a `module::CONST` path, nor an associated `Type::MAX_X` constant (a
    // single capital letter, `MissionType::C`, is a variant).
    let is_const = var.len() > 1
        && var
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if !upper(&ty) || !upper(&var) || is_const {
        return None;
    }
    let lit = snake_to_camel(&path.segments[n - 1].ident.to_string().to_lowercase());
    Some(format!("{ty}::{lit}"))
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
