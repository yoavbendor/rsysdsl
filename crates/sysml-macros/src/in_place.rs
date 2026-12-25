//! What stands in the `{ ... }` of a usage: `set(..)` and `attrs(..)` in the arguments of
//! `#[sysml::attr]`, `#[sysml::port]`, `#[sysml::connect]` and `#[sysml::flows]`.
//!
//! - `set(delay = 2.0, rate = ("5.0", "Hz"))` gives attributes of the type a value:
//!   `:>> delay = 2.0;`. Where the type is a Rust type, it must have them.
//! - `attrs(peak(ty = "Real", unit = "W", value = "7.0"))` adds attributes of its own. Each takes
//!   the arguments of `#[sysml::attr(..)]` and `doc = ".."`, so it can have `attrs(..)` as well.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned, ToTokens};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{token, Expr, ExprLit, Ident, Lit, Token};

use crate::util::{path_to_sysml_string, quote_opt_str, snake_to_camel, KvArgs, WithBody};

/// The attributes, in the order in which they are written.
#[derive(Default)]
pub struct InPlace(Vec<Inner>);

enum Inner {
    Set(Setting),
    Own(Ident, Box<KvArgs>),
}

/// `field = value` of `set(..)`.
pub struct Setting {
    pub field: Ident,
    value: String,
    unit: Option<String>,
}

impl Parse for Setting {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let field = input.call(Ident::parse_any)?;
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

/// `peak(ty = "Real", value = "7.0")` of `attrs(..)`.
struct Own(Ident, KvArgs);

impl Parse for Own {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name = input.call(Ident::parse_any)?;
        if !input.peek(token::Paren) {
            let help = format!("`{name}` needs its type: `{name}(ty = \"Real\", ..)`");
            return Err(syn::Error::new(name.span(), help));
        }
        let args;
        syn::parenthesized!(args in input);
        Ok(Self(name, args.parse::<WithBody>()?.0))
    }
}

impl InPlace {
    /// Reads `(..)` when `key` is `set` or `attrs`; `false` if it is another key.
    pub fn read(&mut self, key: &Ident, input: ParseStream) -> syn::Result<bool> {
        if !input.peek(token::Paren) || (key != "set" && key != "attrs") {
            return Ok(false);
        }
        let list;
        syn::parenthesized!(list in input);
        if key == "set" {
            let all = Punctuated::<Setting, Token![,]>::parse_terminated(&list)?;
            self.0.extend(all.into_iter().map(Inner::Set));
        } else {
            let all = Punctuated::<Own, Token![,]>::parse_terminated(&list)?;
            let all = all.into_iter().map(|Own(n, a)| Inner::Own(n, Box::new(a)));
            self.0.extend(all);
        }
        Ok(true)
    }

    /// The attributes as `Vec<AttributeUsage>`.
    pub fn attributes(&self) -> syn::Result<TokenStream> {
        let all = self.0.iter().map(|inner| match inner {
            Inner::Set(s) => Ok(s.attribute()),
            Inner::Own(name, args) => crate::attr_usage::in_place(name, args),
        });
        let all = all.collect::<syn::Result<Vec<_>>>()?;
        Ok(quote!(::std::vec![#(#all),*]))
    }

    /// The entries of `set(..)`.
    pub fn settings(&self) -> impl Iterator<Item = &Setting> {
        self.0.iter().filter_map(|inner| match inner {
            Inner::Set(s) => Some(s),
            Inner::Own(..) => None,
        })
    }

    /// The entries of `set(..)` in a `satisfy`: what they give the attributes of the requirement.
    pub fn requirement_bindings(&self) -> impl Iterator<Item = TokenStream> + '_ {
        self.settings().map(|setting| {
            let (name, value) = setting.name_and_formula();
            quote!(::sysml_dsl::ir::RequirementBinding {
                attribute: ::std::string::String::from(#name),
                value: ::std::option::Option::Some(::sysml_dsl::ir::Formula::from(#value)),
                total: ::std::option::Option::None,
            })
        })
    }

    /// Every attribute in `set(..)` must be one of `ty`, or of what `ty` specializes.
    /// `can_add`: an attribute of its own is possible there.
    pub fn check(&self, ty: &impl ToTokens, can_add: bool) -> TokenStream {
        let of = ty.to_token_stream().to_string().replace(' ', "");
        let checks = self.settings().map(|Setting { field, .. }| {
            let name = field.unraw().to_string();
            let mut message = format!("`{of}` has no attribute `{name}` to set");
            if can_add {
                let help = format!("\nhelp: `attrs({name}(ty = \"Real\", ..))` adds one");
                message.push_str(&help);
            }
            quote_spanned! {field.span()=>
                const _: () = assert!(<#ty>::__sysml_has_field(#name), #message);
            }
        });
        checks.collect()
    }
}

impl Setting {
    /// The name in SysML and the value with its unit, as one formula.
    pub fn name_and_formula(&self) -> (String, String) {
        let value = match &self.unit {
            Some(unit) => format!("{} [{unit}]", self.value),
            None => self.value.clone(),
        };
        (self.name(), value)
    }

    fn name(&self) -> String {
        snake_to_camel(&self.field.unraw().to_string())
    }

    fn attribute(&self) -> TokenStream {
        let field = self.name();
        let (value, unit) = (&self.value, quote_opt_str(&self.unit));
        quote!(::sysml_dsl::ir::AttributeUsage {
            is_keywordless: true,
            redefines: ::std::vec![::std::string::String::from(#field)],
            value: ::std::option::Option::Some(::sysml_dsl::ir::Formula::from(#value)),
            unit: #unit,
            ..::std::default::Default::default()
        })
    }
}
