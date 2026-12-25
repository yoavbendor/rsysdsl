//! A field may have another name in SysML: `#[sysml::attr(name = "bootTime")] boot_time_s: f64`.
//! Expressions in guards, actions and calcs are written with the names that follow from the Rust
//! ones (`target.bootTimeS`); the types they name tell, when the model is built, the real ones.

use proc_macro2::{TokenStream, TokenTree};
use quote::{quote, quote_spanned, ToTokens};
use syn::spanned::Spanned;
use syn::{
    Attribute, BinOp, Expr, ExprLit, Fields, ItemStruct, Lit, LitStr, Member, Meta, Path, Type,
};

use crate::units_check::field_units;
use crate::util::{element_name, is_quantity_type, is_sysml_attr, snake_to_camel, RefName};

/// `event` is a word of SysML: in an expression it is `'event'`.
pub fn quoted(name: &str) -> String {
    match sysml_core::is_plain_name(name) {
        true => name.to_string(),
        false => format!("'{name}'"),
    }
}

/// `impl FieldNames` of a modeled struct. `quantities`: SysML has its numbers as quantities.
fn implement(item: &ItemStruct, quantities: bool) -> syn::Result<TokenStream> {
    let mut renamed = Vec::new();
    let mut units = Vec::new();
    let known = field_units(&item.fields)?;
    if let Fields::Named(fields) = &item.fields {
        for f in &fields.named {
            let written = quoted(&snake_to_camel(&f.ident.as_ref().unwrap().to_string()));
            let name = f.attrs.iter().find_map(name_in).map(|n| quoted(&n));
            let sysml = name.as_ref().unwrap_or(&written);
            let field = f.ident.as_ref().unwrap().to_string();
            let unit = known
                .iter()
                .find(|(n, unit)| *n == field && !unit.is_empty());
            if let Some((_, unit)) = unit {
                let is_plain = !is_quantity_type(&f.ty);
                units.push(quote!(::sysml_dsl::core_contracts::UnitOfField {
                    field: #field,
                    sysml: #sysml,
                    unit: #unit,
                    is_quantity: #quantities,
                    is_plain: #is_plain,
                }));
            }
            if let Some(name) = name.filter(|n| *n != written) {
                renamed.push(quote!((#written, #name)));
            }
        }
    }
    let ident = &item.ident;
    let (generics, args, bounds) = item.generics.split_for_impl();
    Ok(quote! {
        impl #generics ::sysml_dsl::core_contracts::FieldNames for #ident #args #bounds {
            const RENAMED: &'static [(&'static str, &'static str)] = &[#(#renamed),*];
            const UNITS: &'static [::sysml_dsl::core_contracts::UnitOfField] = &[#(#units),*];
        }
    })
}

/// The `name = "..."` of a `#[sysml::..]` attribute of a field.
pub(crate) fn name_in(attr: &Attribute) -> Option<String> {
    match &attr.meta {
        Meta::NameValue(nv) if is_sysml_attr(attr, "name") => match &nv.value {
            Expr::Lit(ExprLit {
                lit: Lit::Str(s), ..
            }) => Some(s.value()),
            _ => None,
        },
        Meta::List(list) if list.path.segments.first()?.ident == "sysml" => {
            let tokens: Vec<TokenTree> = list.tokens.clone().into_iter().collect();
            tokens.windows(3).find_map(|w| match w {
                [TokenTree::Ident(key), TokenTree::Punct(eq), TokenTree::Literal(value)]
                    if *key == "name" && eq.as_char() == '=' =>
                {
                    let text: LitStr = syn::parse2(quote!(#value)).ok()?;
                    Some(text.value())
                }
                _ => None,
            })
        }
        _ => None,
    }
}

/// Around a Rust path in a SysML expression, until [`Roots::text`] looks its name up.
const PATH: char = '\u{1}';
/// Before a path that is an item or a calc, and not a value of an enum.
const ITEM: char = '+';
const CALC: char = '=';

/// `Mode::Boost`, a value of a `#[sysml::enum_def]`.
pub fn enum_value(path: &Path) -> String {
    format!("{PATH}{}{PATH}", quote!(#path))
}

/// The name of the item `path`.
pub fn item_name(path: &Path) -> String {
    format!("{PATH}{ITEM}{}{PATH}", quote!(#path))
}

/// The name of the calc with the marker `path`.
pub fn calc_name(path: &Path) -> String {
    format!("{PATH}{CALC}{}{PATH}", quote!(#path))
}

/// The types of the names in scope of an expression.
#[derive(Default, Clone)]
pub struct Roots {
    types: Vec<(String, Path)>,
    /// Paths that expressions name, with their place in the source for the errors of `rustc`.
    named: Vec<Path>,
}

impl Roots {
    pub fn name(&mut self, path: Path) {
        self.named.push(path);
    }

    fn parse(&self, path: &str) -> Path {
        let named = self.named.iter().find(|p| quote!(#p).to_string() == path);
        let parsed = || syn::parse_str(path).expect("written by the functions above");
        named.cloned().unwrap_or_else(parsed)
    }

    pub fn add(&mut self, sysml: &str, ty: Option<&Path>) {
        self.types
            .extend(ty.map(|ty| (sysml.to_string(), ty.clone())));
    }

    /// A parameter, if its type is a modeled one.
    pub fn add_param(&mut self, sysml: &str, ty: &Type) {
        let ty = match ty {
            Type::Reference(r) => &*r.elem,
            ty => ty,
        };
        if let Type::Path(p) = ty {
            self.add(sysml, Some(&p.path));
        }
    }

    /// `sysml` after `accept after`: `unit` is what the number needs behind it.
    pub fn after_text(&self, sysml: &str, unit: &TokenStream) -> TokenStream {
        let text = self.text(sysml);
        let roots = self.types.iter().map(
            |(root, ty)| quote!((#root, <#ty as ::sysml_dsl::core_contracts::FieldNames>::UNITS)),
        );
        quote!(::sysml_dsl::ir::after_text(#text, #unit, &[#(#roots),*]))
    }

    /// Checks that the fields `time` is a sum of are in seconds.
    pub fn check_seconds(&self, time: &Expr, checks: &mut Vec<TokenStream>) {
        match time {
            Expr::Binary(b) if matches!(b.op, BinOp::Add(_) | BinOp::Sub(_)) => {
                self.check_seconds(&b.left, checks);
                self.check_seconds(&b.right, checks);
            }
            Expr::Paren(p) => self.check_seconds(&p.expr, checks),
            Expr::Field(f) => {
                let (Expr::Path(root), Member::Named(field)) = (&*f.base, &f.member) else {
                    return;
                };
                let root = match root.path.is_ident("subject") {
                    true => "target",
                    false => "payload",
                };
                let name = field.to_string();
                let known = self.types.iter().find(|(r, _)| r == root);
                checks.extend(known.map(|(_, ty)| {
                    quote_spanned! {f.span()=>
                        const _: () = ::sysml_dsl::core_contracts::assert_in_seconds(
                            <#ty as ::sysml_dsl::core_contracts::FieldNames>::UNITS,
                            #name,
                        );
                    }
                }));
            }
            _ => {}
        }
    }

    /// Code for the SysML of a path between two [`PATH`].
    fn path_text(&self, path: &str) -> TokenStream {
        let escaped = |name| quote!(::sysml_dsl::ir::names::escape_qualified(&::std::string::String::from(#name)));
        if let Some(item) = path.strip_prefix(ITEM) {
            return escaped(RefName::of(&self.parse(item)).to_token_stream());
        }
        if let Some(calc) = path.strip_prefix(CALC) {
            return escaped(element_name(&self.parse(calc), "SysmlCalcCore"));
        }
        let path = self.parse(path);
        let mut ty = path.clone();
        ty.segments.pop();
        ty.segments.pop_punct();
        let name = element_name(&ty, "SysmlEnumCore");
        quote!(::std::format!("{}::{}", #name, #path.__sysml_literal()))
    }

    /// A SysML expression, as code for a formula of the model.
    pub fn formula(&self, sysml: &str) -> TokenStream {
        crate::util::quote_formula(self.text(sysml))
    }

    /// A SysML expression, as code for its text (a `String`).
    pub fn text(&self, sysml: &str) -> TokenStream {
        let used = |root: &str| sysml.contains(&format!("{root}."));
        let roots = self.types.iter().filter(|(root, _)| used(root));
        let roots: Vec<TokenStream> = roots
            .map(|(root, ty)| {
                quote!((#root, <#ty as ::sysml_dsl::core_contracts::FieldNames>::RENAMED))
            })
            .collect();
        let text = match roots.is_empty() {
            true => quote!(::std::string::String::from(#sysml)),
            false => quote!(::sysml_dsl::ir::with_field_names(#sysml, &[#(#roots),*])),
        };
        let paths = sysml.split(PATH).skip(1).step_by(2);
        let values = paths.map(|path| {
            let marked = format!("{PATH}{path}{PATH}");
            let text = self.path_text(path);
            quote!(.replace(#marked, &#text))
        });
        quote!(#text #(#values)*)
    }
}

/// `expanded` with the names of the fields of `item`.
pub fn with_names(
    item: &ItemStruct,
    quantities: bool,
    expanded: TokenStream,
) -> syn::Result<TokenStream> {
    let names = implement(item, quantities)?;
    Ok(quote!(#expanded #names))
}

/// Do the arguments of the macro have `values`, so that the objects themselves become SysML?
pub fn has_values(args: &proc_macro::TokenStream) -> bool {
    TokenStream::from(args.clone())
        .into_iter()
        .any(|t| matches!(t, TokenTree::Ident(i) if i == "values"))
}
