//! `#[sysml::attr(...)]` on a field: an `AttributeUsage`.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{Attribute, Ident, Meta, Path, Type};

use crate::def::{args_with_body, redefined};
use crate::util::{
    analyze_rust_type, extract_doc, extract_sysml_name_override, is_sysml_attr,
    normalize_redefines_name, parse_multiplicity_str, quote_opt_direction, quote_opt_formula,
    quote_opt_mult, quote_opt_str, quote_vec_str, snake_to_camel, KvArgs, RefName, WithBody,
};

/// One field with its `#[sysml::attr]`.
struct Attr<'a> {
    field: &'a str,
    ty: &'a Type,
    args: &'a KvArgs,
    span: Span,
}

/// Parse `#[sysml::attr(...)]` on a struct field into an IR builder token stream.
pub fn build_attr_usage_tokens(
    field: &str,
    ty: &Type,
    attrs: &[Attribute],
) -> syn::Result<TokenStream> {
    let marked = attrs.iter().rfind(|a| is_sysml_attr(a, "attr"));
    let args = args_with_body(attrs, "attr")?;
    let attr = Attr {
        field,
        ty,
        args: &args,
        span: marked.map_or(ty.span(), |a| a.span()),
    };
    attr.check_value()?;
    let name = extract_sysml_name_override(attrs)?;
    let marks = crate::tbd::extract_tbd_marks(attrs)?;
    usage(&attr, name, extract_doc(attrs), marks)
}

/// What `attr(..)`, or `in_param(..)` and the like, say of the parameter `field`.
pub fn param_args(field: &str, attrs: &[Attribute]) -> syn::Result<Option<(KvArgs, Span)>> {
    let kinds = ["attr", "in_param", "out_param", "inout_param"];
    let has_args = |a: &&Attribute| {
        kinds.iter().any(|k| is_sysml_attr(a, k)) && matches!(a.meta, Meta::List(_))
    };
    let mut marked = attrs.iter().filter(has_args);
    let first = marked.next();
    if let Some(second) = marked.next() {
        let text = format!("two attributes describe the parameter `{field}`");
        return fail(second.span(), text + "\nhelp: write it all in one of them");
    }
    let args = first.map(|a| Ok((a.parse_args::<WithBody>()?.0, a.span())));
    args.transpose()
}

/// A parameter of an action: an attribute with a direction. It needs a unit only if something is
/// said of it.
pub fn param(
    field: &str,
    ty: &Type,
    attrs: &[Attribute],
    direction: &str,
) -> syn::Result<TokenStream> {
    let given = param_args(field, attrs)?;
    let is_plain = given.is_none();
    let (args, span) = given.unwrap_or_else(|| (KvArgs::default(), ty.span()));
    let attr = Attr {
        field,
        ty,
        args: &args,
        span,
    };
    if !is_plain {
        attr.check_value()?;
    }
    let name = extract_sysml_name_override(attrs)?;
    let marks = crate::tbd::extract_tbd_marks(attrs)?;
    let usage = usage(&attr, name, extract_doc(attrs), marks)?;
    let direction = format_ident!("{direction}");
    Ok(quote! {
        ::sysml_dsl::ir::AttributeUsage {
            direction: ::std::option::Option::Some(::sysml_dsl::ir::Direction::#direction),
            ..#usage
        }
    })
}

/// `peak(ty = "Real", unit = "W")` of `attrs(..)`: an attribute that Rust has no field for.
pub fn in_place(name: &Ident, args: &KvArgs) -> syn::Result<TokenStream> {
    let field = name.unraw().to_string();
    let is_number = |t: &str| matches!(t, "Real" | "Integer" | "Natural");
    let ty = args.get_str("ty").unwrap_or_default();
    let attr = Attr {
        field: &field,
        ty: &match is_number(ty.trim_start_matches("ScalarValues::")) {
            true => syn::parse_quote!(f64),
            false => syn::parse_quote!(()),
        },
        args,
        span: name.span(),
    };
    attr.check_value()?;
    let mark = crate::tbd::element_mark(args, attr.span)?;
    usage(&attr, None, args.get_str("doc"), Vec::from_iter(mark))
}

/// `marks` are its `#[sysml::tbd(..)]`.
fn usage(
    attr: &Attr,
    given_name: Option<String>,
    doc: Option<String>,
    marks: Vec<TokenStream>,
) -> syn::Result<TokenStream> {
    let mut tbd = crate::tbd::attr_marks(attr.args, attr.span)?;
    tbd.extend(marks);
    let tbd = crate::tbd::quote_marks(&tbd);
    let typing = attr.typing(given_name);
    crate::units_check::validate_unit_kv(attr.args)?;
    attr.check_conversions()?;
    let budget_role = attr.budget_role()?;

    let args = attr.args;
    let doc = quote_opt_str(&doc);
    let nested = args.body.attributes()?;
    let (value_kind, value) = (attr.value_kind(), attr.value());
    let unit = quote_opt_str(&args.get_str("unit"));
    let short_name = quote_opt_str(&args.get_str("short_name"));
    let (private, nonunique) = (args.has_flag("private"), args.has_flag("nonunique"));
    let (keywordless, evidence) = (args.has_flag("keywordless"), args.has_flag("evidence"));
    let ordered = args.has_flag("ordered");
    let aggregate = args.has_flag("budget_aggregate");
    let direction = quote_opt_direction(args, attr.span)?;
    let Typing {
        name,
        type_name,
        subsets,
        redefines,
        multiplicity,
    } = typing;
    Ok(quote! {
        ::sysml_dsl::ir::AttributeUsage {
            short_name: #short_name,
            name: #name,
            is_private: #private,
            direction: #direction,
            is_nonunique: #nonunique,
            is_ordered: #ordered,
            type_name: #type_name,
            subsets: #subsets,
            redefines: #redefines,
            multiplicity: #multiplicity,
            value_kind: #value_kind,
            value: #value,
            unit: #unit,
            doc: #doc,
            is_keywordless: #keywordless,
            nested_attributes: #nested,
            is_evidence: #evidence,
            tbd: #tbd,
            budget_role: #budget_role,
            budget_aggregate: #aggregate,
        }
    })
}

fn fail<T>(span: Span, text: String) -> syn::Result<T> {
    Err(syn::Error::new(span, text))
}

/// What stands before the value: `name : Type[mult] :> subsets :>> redefines`.
struct Typing {
    name: TokenStream,
    type_name: TokenStream,
    subsets: TokenStream,
    redefines: TokenStream,
    multiplicity: TokenStream,
}

impl Attr<'_> {
    /// The value is a literal, has a unit where one is due, and is not also said to be missing.
    fn check_value(&self) -> syn::Result<()> {
        let (field, args) = (self.field, self.args);
        if let Some((key, e)) = args.exprs.first() {
            return Err(syn::Error::new_spanned(
                e,
                format!(
                    "`{key}` of attribute `{field}` is not a literal\n\
                     help: write a number, text or `Enum::Variant`; an expression needs a `values` type (`#[sysml::part(values)]`)"
                ),
            ));
        }
        crate::units_check::require_unit_decl(args, field, self.ty, self.span)?;
        let given = |k: &&str| args.get_str(k).is_some();
        let value = ["default", "value", "expr"].into_iter().find(given);
        match value.filter(|_| given(&"tbd_value")) {
            Some(key) => fail(
                args.get_str_span(key).unwrap_or(self.span),
                format!(
                    "attribute `{field}` has both `tbd_value` and `{key}`\n\
                     help: `tbd_value = \"reason\"` means the value is not in the source yet: remove `{key} = ...`, \
                     or remove `tbd_value` if the source states the value"
                ),
            ),
            None => Ok(()),
        }
    }

    fn typing(&self, given_name: Option<String>) -> Typing {
        let args = self.args;
        let own_name = snake_to_camel(self.field);
        let given_name = given_name.or_else(|| args.get_str("name"));
        let redefines: Vec<String> = redefined(args, &own_name)
            .into_iter()
            .map(normalize_redefines_name)
            .collect();
        let subsets = args.get_all_str("subsets");
        let keywordless = args.has_flag("keywordless");
        // `:>> dryMass = 2100` and `:> influenceLevel = 3` name nothing new.
        let refers = !redefines.is_empty() || (keywordless && !subsets.is_empty());
        let named = given_name.is_some() || args.get_str("keep_name").is_some();
        let anonymous = args.has_flag("anonymous") || (refers && !named);
        let name = (!anonymous).then(|| given_name.unwrap_or(own_name));

        let (rust_type, _, rust_mult) = analyze_rust_type(self.ty);
        // `attribute mass :> ISQ::mass` does not also say `: Real`.
        let typed_by_other = !subsets.is_empty() || !redefines.is_empty() || keywordless;
        let type_name = match self.explicit_type() {
            Some(t) => Some(t.into()).filter(|t: &RefName| !t.is_empty()),
            None => (!typed_by_other && self.has_field()).then_some(rust_type),
        };
        let mult = args.get_str("mult").map(|m| parse_multiplicity_str(&m));
        Typing {
            name: quote_opt_str(&name),
            type_name: quote_opt_str(&type_name),
            subsets: quote_vec_str(&subsets),
            redefines: quote_vec_str(&redefines),
            multiplicity: quote_opt_mult(&mult.or(rust_mult)),
        }
    }

    /// `false` for an attribute that is written in place.
    fn has_field(&self) -> bool {
        !matches!(self.ty, Type::Tuple(_))
    }

    fn explicit_type(&self) -> Option<String> {
        self.args
            .get_str("ty")
            .or_else(|| self.args.get_str("type"))
    }

    fn is_text(&self) -> bool {
        match self.explicit_type() {
            Some(t) => matches!(t.as_str(), "String" | "ScalarValues::String"),
            None => &*analyze_rust_type(self.ty).0 == "String",
        }
    }

    fn value_kind(&self) -> TokenStream {
        let args = self.args;
        let has_default = args.get_str("default").is_some() || args.get_path("default").is_some();
        let kind = match args.get_str("value_kind").as_deref() {
            Some("initial") => "Initial",
            Some("default") => "Default",
            Some("default_initial") => "DefaultInitial",
            _ if has_default => "Default",
            _ => "Bound",
        };
        let kind = format_ident!("{kind}");
        quote!(::sysml_dsl::ir::ValueKind::#kind)
    }

    fn value(&self) -> TokenStream {
        let text = |v: String| match self.is_text() {
            true => string_literal(&v),
            false => v,
        };
        let literal = ["value", "default", "expr"]
            .into_iter()
            .find_map(|k| self.args.get_str(k));
        if literal.is_some() {
            return quote_opt_formula(&literal.map(text));
        }
        let args = self.args;
        let path = args.get_path("value").or_else(|| args.get_path("default"));
        let Some((path, v)) = path.and_then(|p| enum_literal_value(&p).map(|v| (p, text(v))))
        else {
            return quote!(::std::option::Option::None);
        };
        // An enum variant with `#[sysml::name("802.11b")]` is referred to by that name: `enum_def`
        // gives the label through an inherent method; any other type falls back to the trait, and
        // to the name derived here.
        let mut ty = path.clone();
        ty.segments.pop();
        ty.segments.pop_punct();
        let ty = RefName::of(&ty);
        quote!(::std::option::Option::Some({
            #[allow(unused_imports)]
            use ::sysml_dsl::core_contracts::SysmlEnumLabelFallback as _;
            ::sysml_dsl::ir::__enum_value(&::std::string::String::from(#ty), (#path).__sysml_label(), #v).into()
        }))
    }

    /// `80.0 * MPH` is a value in the SI unit: the attribute must declare that one.
    fn check_conversions(&self) -> syn::Result<()> {
        let field = self.field;
        let unit = self.args.get_str("unit");
        for (key, si, constant, span) in &self.args.conv_units {
            if (key != "default" && key != "value") || unit.as_deref() == Some(*si) {
                continue;
            }
            let start = format!("conversion constant `{constant}` produces SI unit `{si}`, ");
            let rest = match &unit {
                Some(u) => format!(
                    "but attribute `{field}` declares `unit = \"{u}\"`\n\
                     help: change to `unit = \"{si}\"` or use a constant matching `{u}`"
                ),
                None => format!("so attribute `{field}` must declare `unit = \"{si}\"`"),
            };
            return fail(*span, start + &rest);
        }
        Ok(())
    }

    fn budget_role(&self) -> syn::Result<TokenStream> {
        let role = crate::units_check::budget_role(self.args, self.field, self.span)?;
        let given = self.args.get_str("budget");
        let additive = matches!(
            given.as_deref().map(str::trim),
            Some("mass" | "power" | "waste_heat" | "cost")
        );
        if self.args.has_flag("budget_aggregate") && !additive {
            return fail(
                self.span,
                format!(
                    "`budget_aggregate` on attribute `{}` needs an additive budget role\n\
                     help: add budget = \"mass\" | \"power\" | \"waste_heat\" | \"cost\" (the value then replaces the subtree's contributions of that role)",
                    self.field
                ),
            );
        }
        Ok(match role.map(|r| format_ident!("{r}")) {
            Some(r) => quote!(::std::option::Option::Some(::sysml_dsl::ir::BudgetRole::#r)),
            None => quote!(::std::option::Option::None),
        })
    }
}

/// A `String` attribute's value as a SysML string literal: `"Flight 7"` -> `"\"Flight 7\""`.
/// A value already in double quotes is kept, so `default = "\"x\""` still works.
fn string_literal(v: &str) -> String {
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        return v.to_string();
    }
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

/// `default = Destination::EarthOrbit` (an `#[sysml::enum_def]` variant) as the SysML literal
/// `Destination::earthorbit`, named the way `#[sysml::enum_def]` names its literals.
pub fn enum_literal_value(path: &Path) -> Option<String> {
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
