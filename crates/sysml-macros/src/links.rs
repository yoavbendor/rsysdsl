//! `#[sysml::flows(..)]` and `#[sysml::bind(..)]`: what moves between features, and which
//! features are one and the same.
//!
//! An end is a field path, which rustc checks, or a string with a SysML path, which it does not
//! (for features that only SysML inherits).

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::{Expr, Ident, LitStr, Member, Path, Token};

use crate::in_place::InPlace;
use crate::part::expr_chain_to_sysml;
use crate::util::{parse_multiplicity_str, quote_opt_mult, quote_opt_str, quote_vec_str, RefName};

/// `flow = Stream` (a Rust type) or `flow = "Stream"` (a name only).
pub struct TypeRef {
    pub path: Option<Path>,
    pub name: RefName,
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

#[derive(Default)]
pub struct FlowArgs {
    name: Option<String>,
    flow: Option<TypeRef>,
    of: Option<TypeRef>,
    from: Option<Expr>,
    to: Option<Expr>,
    from_sysml: Option<String>,
    to_sysml: Option<String>,
    is_abstract: bool,
    is_nonunique: bool,
    subsets: Vec<String>,
    mult: Option<String>,
    /// `metadata = "stream"`: the word of a metadata definition, as in `#stream flow ..`.
    metadata: Vec<String>,
    doc: Option<String>,
    body: InPlace,
}

impl Parse for FlowArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = Self::default();
        while !input.is_empty() {
            let key = input.call(Ident::parse_any)?;
            if key == "abstract" {
                out.is_abstract = true;
            } else if key == "nonunique" {
                out.is_nonunique = true;
            } else if !out.body.read(&key, input)? {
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
            "mult" => self.mult = text()?,
            "subsets" => self.subsets.extend(text()?),
            "metadata" => self.metadata.extend(text()?),
            "doc" => self.doc = text()?,
            _ => {
                return Err(syn::Error::new_spanned(
                    key,
                    "unknown key\nhelp: a flow has `name`, `flow` (its flow definition), `of` (what flows), `from`, `to`, `mult`, `subsets`, `metadata`, `doc`, `abstract`, `nonunique`, `set(field = value)` and `attrs(field(ty = \"..\"))`",
                ))
            }
        }
        Ok(())
    }

    /// The flow usage, and its checks for the part `owner` (none in a package).
    pub fn expand(&self, owner: Option<&Ident>) -> syn::Result<(TokenStream, TokenStream)> {
        let name = quote_opt_str(&self.name);
        let of = quote_opt_str(&self.of.as_ref().map(|t| t.name.clone()));
        let flow = quote_opt_str(&self.flow.as_ref().map(|t| t.name.clone()));
        let from = quote_opt_str(&self.from.as_ref().map(|e| end_name(e, &self.from_sysml)));
        let to = quote_opt_str(&self.to.as_ref().map(|e| end_name(e, &self.to_sysml)));
        let (is_abstract, is_nonunique) = (self.is_abstract, self.is_nonunique);
        let mult = self.mult.as_deref().map(parse_multiplicity_str);
        let mult = quote_opt_mult(&mult);
        let (metadata, doc) = (quote_vec_str(&self.metadata), quote_opt_str(&self.doc));
        let (attributes, subsets) = (self.body.attributes()?, quote_vec_str(&self.subsets));
        let usage = quote!(::sysml_dsl::ir::FlowUsage {
            name: #name,
            item_type: #of,
            from: #from,
            to: #to,
            type_name: #flow,
            is_abstract: #is_abstract,
            is_nonunique: #is_nonunique,
            subsets: #subsets,
            multiplicity: #mult,
            metadata: #metadata,
            attributes: #attributes,
            doc: #doc,
        });
        Ok((usage, self.checks(owner)))
    }

    fn checks(&self, owner: Option<&Ident>) -> TokenStream {
        let fields = self.flow.as_ref().and_then(|t| t.path.as_ref()).map(|ty| {
            let set = self.body.check(ty, true);
            quote!(const _: fn(&#ty) = |_| {}; #set)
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
