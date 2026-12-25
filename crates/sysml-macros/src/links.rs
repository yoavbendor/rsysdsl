//! `#[sysml::flows(..)]` and `#[sysml::bind(..)]`: what moves between features, and which
//! features are one and the same.
//!
//! An end is a field path, which rustc checks, or a string with a SysML path, which it does not
//! (for features that only SysML inherits).

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, ExprLit, Ident, Lit, LitStr, Member, Path, Token};

use crate::part::expr_chain_to_sysml;
use crate::util::{path_to_sysml_string, quote_opt_str, snake_to_camel, RefName};

/// `flow = Stream` (a Rust type) or `flow = "Stream"` (a name only).
struct TypeRef {
    path: Option<Path>,
    name: RefName,
}

impl Parse for TypeRef {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.peek(LitStr) {
            let name = input.parse::<LitStr>()?.value();
            return Ok(Self {
                path: None,
                name: name.into(),
            });
        }
        let path: Path = input.parse()?;
        let name = RefName::of(&path);
        Ok(Self {
            path: Some(path),
            name,
        })
    }
}

/// `field = value` of `set(..)`.
struct Setting {
    field: Ident,
    value: String,
    unit: Option<String>,
}

impl Parse for Setting {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let field = input.parse()?;
        input.parse::<Token![=]>()?;
        let (value, unit) = value_and_unit(input.parse()?);
        Ok(Self { field, value, unit })
    }
}

/// `10.0`, `10.0 [ms]`, `"any SysML expression"`, `("expression", "unit")`.
fn value_and_unit(e: Expr) -> (String, Option<String>) {
    let text = |e: &Expr| match e {
        Expr::Lit(ExprLit {
            lit: Lit::Str(s), ..
        }) => s.value(),
        Expr::Path(p) => path_to_sysml_string(&p.path),
        other => quote!(#other).to_string().replace(' ', ""),
    };
    match &e {
        Expr::Index(i) => (text(&i.expr), Some(text(&i.index))),
        Expr::Tuple(t) if t.elems.len() == 2 => (text(&t.elems[0]), Some(text(&t.elems[1]))),
        _ => (text(&e), None),
    }
}

#[derive(Default)]
pub struct FlowArgs {
    name: Option<String>,
    flow: Option<TypeRef>,
    of: Option<TypeRef>,
    from: Option<Expr>,
    to: Option<Expr>,
    from_sysml: Option<String>,
    to_sysml: Option<String>,
    set: Vec<Setting>,
}

impl Parse for FlowArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = Self::default();
        while !input.is_empty() {
            let key = input.call(Ident::parse_any)?;
            if key == "set" {
                let inner;
                syn::parenthesized!(inner in input);
                let all = Punctuated::<Setting, Token![,]>::parse_terminated(&inner)?;
                out.set.extend(all);
            } else {
                input.parse::<Token![=]>()?;
                out.key(&key, input)?;
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        if out.from.is_some() != out.to.is_some() {
            return Err(input.error("a flow has both ends, `from = ..` and `to = ..`, or none"));
        }
        Ok(out)
    }
}

impl FlowArgs {
    fn key(&mut self, key: &Ident, input: ParseStream) -> syn::Result<()> {
        let text = || input.parse::<LitStr>().map(|s| Some(s.value()));
        match key.to_string().as_str() {
            "name" => self.name = text()?,
            "flow" => self.flow = Some(input.parse()?),
            "of" => self.of = Some(input.parse()?),
            "from" => self.from = Some(input.parse()?),
            "to" => self.to = Some(input.parse()?),
            "from_sysml" => self.from_sysml = text()?,
            "to_sysml" => self.to_sysml = text()?,
            _ => {
                return Err(syn::Error::new_spanned(
                    key,
                    "unknown key\nhelp: a flow has `name`, `flow` (its flow definition), `of` (what flows), `from`, `to` and `set(field = value)`",
                ))
            }
        }
        Ok(())
    }

    /// The flow usage, and its checks for the part `owner` (none in a package).
    pub fn expand(&self, owner: Option<&Ident>) -> (TokenStream, TokenStream) {
        let name = quote_opt_str(&self.name);
        let of = quote_opt_str(&self.of.as_ref().map(|t| t.name.clone()));
        let flow = quote_opt_str(&self.flow.as_ref().map(|t| t.name.clone()));
        let from = quote_opt_str(&self.from.as_ref().map(|e| end_name(e, &self.from_sysml)));
        let to = quote_opt_str(&self.to.as_ref().map(|e| end_name(e, &self.to_sysml)));
        let set = self.set.iter().map(|s| {
            let field = snake_to_camel(&s.field.unraw().to_string());
            let (value, unit) = (&s.value, quote_opt_str(&s.unit));
            quote!(::sysml_dsl::ir::AttributeUsage {
                redefines: ::std::vec![::std::string::String::from(#field)],
                value: ::std::option::Option::Some(::sysml_dsl::ir::Formula::from(#value)),
                unit: #unit,
                ..::std::default::Default::default()
            })
        });
        let usage = quote!(::sysml_dsl::ir::FlowUsage {
            name: #name,
            item_type: #of,
            from: #from,
            to: #to,
            type_name: #flow,
            attributes: ::std::vec![#(#set),*],
            ..::std::default::Default::default()
        });
        (usage, self.checks(owner))
    }

    fn checks(&self, owner: Option<&Ident>) -> TokenStream {
        let fields = self.flow.as_ref().and_then(|t| t.path.as_ref()).map(|ty| {
            let set = self.set.iter().map(|s| &s.field);
            quote!(const _: fn(&#ty) = |f| { let _ = f; #(let _ = &f.#set;)* };)
        });
        let ends = owner.zip(self.from.as_ref().zip(self.to.as_ref()));
        let ends = ends.map(|(owner, (from, to))| {
            let of = self.of.as_ref().and_then(|t| t.path.as_ref());
            match (walk(from), walk(to), of) {
                (Some(a), Some(b), Some(ty)) => check(
                    owner,
                    {
                        let span = syn::spanned::Spanned::span(ty);
                        quote_spanned!(span=> ::sysml_dsl::core_contracts::assert_flow::<#ty, _, _>(#a, #b))
                    },
                ),
                (a, b, _) => {
                    let ends = [a, b].into_iter().flatten();
                    check(owner, quote!(#(let _ = #ends;)*))
                }
            }
        });
        quote!(#fields #ends)
    }
}

/// `a.b = c.d`, as in `#[sysml::bind(motor.speed = gauge.reading)]`.
pub struct BindFeatures {
    name: Option<String>,
    one: Expr,
    other: Expr,
    one_sysml: Option<String>,
    other_sysml: Option<String>,
}

impl Parse for BindFeatures {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let Expr::Assign(pair) = input.parse()? else {
            return Err(input.error("expected `one.feature = other.feature`"));
        };
        let mut out = Self {
            name: None,
            one: *pair.left,
            other: *pair.right,
            one_sysml: None,
            other_sysml: None,
        };
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            let key: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            let text = Some(input.parse::<LitStr>()?.value());
            match key.to_string().as_str() {
                "name" => out.name = text,
                "one_sysml" => out.one_sysml = text,
                "other_sysml" => out.other_sysml = text,
                _ => return Err(syn::Error::new_spanned(key, "a binding has only a `name`")),
            }
        }
        Ok(out)
    }
}

impl BindFeatures {
    pub fn expand(&self, owner: &Ident) -> (TokenStream, TokenStream) {
        let name = quote_opt_str(&self.name);
        let lhs = end_name(&self.one, &self.one_sysml);
        let rhs = end_name(&self.other, &self.other_sysml);
        let usage = quote!(::sysml_dsl::ir::BindingUsage {
            name: #name,
            lhs: ::sysml_dsl::ir::Formula::from(#lhs),
            rhs: ::sysml_dsl::ir::Formula::from(#rhs),
        });
        let checks = match (walk(&self.one), walk(&self.other)) {
            (Some(a), Some(b)) => check(owner, {
                let span = syn::spanned::Spanned::span(&self.one);
                quote_spanned!(span=> ::sysml_dsl::core_contracts::assert_bound(#a, #b))
            }),
            (a, b) => {
                let ends = [a, b].into_iter().flatten();
                check(owner, quote!(#(let _ = #ends;)*))
            }
        };
        (usage, checks)
    }
}

fn check(owner: &Ident, body: TokenStream) -> TokenStream {
    quote! {
        const _: fn(&#owner) = |s| {
            #[allow(unused_imports)]
            use ::sysml_dsl::core_contracts::{Step, StepAny as _, StepConjugated as _};
            let _ = s;
            #body
        };
    }
}

fn end_name(e: &Expr, sysml: &Option<String>) -> String {
    sysml.clone().unwrap_or_else(|| expr_chain_to_sysml(e))
}

/// A path end as a reference into `s`; nothing for a string, which is not checked.
fn walk(e: &Expr) -> Option<TokenStream> {
    Some(match e {
        Expr::Lit(_) => return None,
        Expr::Field(f) => {
            let base = walk(&f.base)?;
            let Member::Named(name) = &f.member else {
                return Some(quote!(&#e));
            };
            quote!((&Step(&(#base).#name)).step())
        }
        Expr::Index(i) => {
            let (base, index) = (walk(&i.expr)?, &i.index);
            quote!(&(#base)[#index])
        }
        Expr::Path(p) => quote!((&Step(&s.#p)).step()),
        other => quote!(&#other),
    })
}
