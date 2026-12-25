//! What is said of an action where it is used: `#[sysml::perform(..)]` in a part and
//! `#[sysml::subaction(..)]` in an action.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Ident, LitStr, Path, Token};

use crate::in_place::Setting;
use crate::util::{
    element_name, parse_multiplicity_str, quote_opt_mult, quote_opt_str, quote_vec_str,
    snake_to_camel,
};

const KEYS: &str = "the use of an action has `name`, `action`, `redefines`, `subsets`, `mult`, `doc`, `steps` and `with(parameter = value)`";

#[derive(Default)]
pub struct UsageArgs {
    pub name: Option<String>,
    pub action: Option<Path>,
    pub redefines: Vec<String>,
    subsets: Vec<String>,
    mult: Option<String>,
    doc: Option<String>,
    /// `with(limit = 5.0, level = "tank.level", out done = "flag")`: what its parameters are
    /// bound to.
    with: Vec<(&'static str, Setting)>,
    /// `steps = blink`: the `#[sysml::action(inline)]` that has the steps written in place.
    steps: Option<Path>,
}

impl Parse for UsageArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = Self::default();
        while !input.is_empty() {
            out.argument(input)?;
            if input.parse::<Option<Token![,]>>()?.is_none() {
                break;
            }
        }
        Ok(out)
    }
}

impl UsageArgs {
    fn argument(&mut self, input: ParseStream) -> syn::Result<()> {
        let key: Ident = input.parse()?;
        if key == "with" {
            let list;
            syn::parenthesized!(list in input);
            let list = Punctuated::<_, Token![,]>::parse_terminated_with(&list, bound)?;
            self.with = list.into_iter().collect();
            return Ok(());
        }
        input.parse::<Token![=]>()?;
        let text = || input.parse::<LitStr>().map(|s| s.value());
        match key.to_string().as_str() {
            "action" => self.action = Some(input.parse()?),
            "steps" => self.steps = Some(input.parse()?),
            "name" => self.name = Some(text()?),
            "redefines" => self.redefines.push(text()?),
            "subsets" => self.subsets.push(text()?),
            "mult" => self.mult = Some(text()?),
            "doc" => self.doc = Some(text()?),
            _ => return Err(syn::Error::new(key.span(), KEYS)),
        }
        Ok(())
    }

    /// Whether it says more than a name, a type and what it redefines.
    pub fn has_detail(&self) -> bool {
        self.mult.is_some()
            || self.doc.is_some()
            || self.steps.is_some()
            || !(self.with.is_empty() && self.subsets.is_empty())
    }

    /// The `ActionUsage`.
    pub fn model(&self) -> TokenStream {
        let name = self.name.as_deref().unwrap_or_default();
        // The type's own name, which may differ from the Rust one.
        let ty = match self
            .action
            .as_ref()
            .map(|p| element_name(p, "SysmlActionCore"))
        {
            Some(name) => quote!(::std::option::Option::Some(#name)),
            None => quote!(::std::option::Option::None),
        };
        let mult = quote_opt_mult(&self.mult.as_deref().map(parse_multiplicity_str));
        let doc = quote_opt_str(&self.doc);
        let (redefines, subsets) = (quote_vec_str(&self.redefines), quote_vec_str(&self.subsets));
        let arguments = self.with.iter().map(|(direction, bound)| {
            let direction = format_ident!("{direction}");
            let name = snake_to_camel(&bound.field.to_string());
            let value = bound.formula();
            quote!(::sysml_dsl::ir::Argument {
                direction: ::sysml_dsl::ir::Direction::#direction,
                name: ::std::string::String::from(#name),
                value: ::sysml_dsl::ir::Formula::from(#value),
            })
        });
        let steps = match &self.steps {
            Some(path) => {
                let action = action_type(path);
                quote!(<#action as ::sysml_dsl::ir::SysmlAction>::action_def())
            }
            None => quote!(::sysml_dsl::ir::ActionDef::default()),
        };
        quote!({
            let steps = #steps;
            ::sysml_dsl::ir::ActionUsage {
                name: ::std::string::String::from(#name),
                references: ::std::option::Option::None,
                type_name: #ty,
                multiplicity: #mult,
                redefines: #redefines,
                subsets: #subsets,
                doc: #doc.or(steps.doc),
                arguments: ::std::vec![#(#arguments),*],
                has_initial_start: steps.has_initial_start,
                steps: steps.steps,
                has_done: steps.has_done,
                body: steps.body,
            }
        })
    }
}

/// An action is a struct, or a function with a type that stands for it.
fn action_type(path: &Path) -> Path {
    let name = path.segments.last().map(|s| s.ident.to_string());
    match name.is_some_and(|n| n.starts_with(char::is_lowercase)) {
        true => crate::action_fn::action_marker_path(path),
        false => path.clone(),
    }
}

/// `limit = 5.0` or `out done = "flag"`: the `Direction`, and what is bound.
fn bound(input: ParseStream) -> syn::Result<(&'static str, Setting)> {
    let direction = match input.peek2(Token![=]) {
        true => "In",
        false if input.parse::<Option<Token![in]>>()?.is_some() => "In",
        false => match input.parse::<Ident>()? {
            word if word == "out" => "Out",
            word if word == "inout" => "InOut",
            word => {
                return Err(syn::Error::new(
                    word.span(),
                    "expected `in`, `out` or `inout`",
                ))
            }
        },
    };
    Ok((direction, input.parse()?))
}
