//! `#[sysml::attr(..)] pub const LIMIT: f64 = 5.0;` in a package: an attribute of the package,
//! and the same value in Rust.

use proc_macro2::TokenStream;
use syn::{Expr, ExprLit, ItemConst, Lit};

use crate::attr_usage::build_attr_usage_tokens;
use crate::util::{is_sysml_attr, KvArgs};

pub fn attribute_usage(c: &ItemConst) -> syn::Result<TokenStream> {
    let name = c.ident.to_string().to_lowercase();
    let mut attrs = c.attrs.clone();
    for a in attrs.iter_mut().filter(|a| is_sysml_attr(a, "attr")) {
        let kv: KvArgs = match &a.meta {
            syn::Meta::List(_) => a.parse_args()?,
            _ => KvArgs::default(),
        };
        let stated = ["value", "default"].iter().any(|k| kv.get_str(k).is_some());
        if stated || kv.get_str("tbd_value").is_some() || is_unit(&c.expr) {
            continue;
        }
        let value = literal(&c.expr)?;
        let rest = match &a.meta {
            syn::Meta::List(l) => l.tokens.clone(),
            _ => TokenStream::new(),
        };
        *a = syn::parse_quote!(#[sysml::attr(value = #value, #rest)]);
    }
    build_attr_usage_tokens(&name, &c.ty, &attrs)
}

fn is_unit(e: &Expr) -> bool {
    matches!(e, Expr::Tuple(t) if t.elems.is_empty())
}

/// The constant's value as text, so that it is written once.
fn literal(e: &Expr) -> syn::Result<String> {
    match e {
        Expr::Lit(ExprLit { lit, .. }) => Ok(match lit {
            Lit::Str(s) => s.value(),
            Lit::Int(i) => i.base10_digits().to_string(),
            Lit::Float(f) => f.base10_digits().to_string(),
            other => quote::quote!(#other).to_string(),
        }),
        Expr::Unary(u) if matches!(u.op, syn::UnOp::Neg(_)) => {
            Ok(format!("-{}", literal(&u.expr)?))
        }
        other => Err(syn::Error::new_spanned(
            other,
            "the value of a modeled constant is a literal\nhelp: give SysML's expression as `#[sysml::attr(value = \"..\")]`",
        )),
    }
}
