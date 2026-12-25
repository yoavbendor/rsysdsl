//! `values`: a Rust type whose objects are SysML values too.
//!
//! `#[sysml::part(values)]`, `#[sysml::port(values)]`, `#[sysml::interface(values)]`,
//! `#[sysml::flow]` and `#[sysml::data]` (an `attribute def`) make one struct the only place a
//! setting is defined. From its fields the macro writes the SysML definition (defaults
//! included), and how an object is written as SysML, read back, and written as Rust source
//! (`sysml_ir::values`).
//!
//! Every field needs one of
//! - `#[sysml::attr(..)]`, `#[sysml::part]`, `#[sysml::port]`,
//! - `#[sysml::reference(ty = "..")]`: a `ref` to parts defined elsewhere, by their paths,
//! - `#[sysml::base]`: the features of a part this one specializes,
//! - `#[sysml::usage_name]`: the usage's own name,
//! - `#[sysml::skip = "why"]`: not part of the model, for the stated reason.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Attribute, Expr, ExprLit, Fields, Ident, ItemEnum, ItemStruct, Lit, Meta, Token, Type};

use crate::util::{
    extract_doc, extract_sysml_name_override, has_derive_default, inner_type, is_sysml_attr,
    snake_to_camel, type_text_check, KvArgs,
};

/// `key`, `key = expr`, ... of one `#[sysml::attr(..)]`.
struct Args(Vec<(Ident, Option<Expr>)>);

impl Parse for Args {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = Vec::new();
        while !input.is_empty() {
            let key: Ident = input.call(syn::ext::IdentExt::parse_any)?;
            let value = if input.peek(Token![=]) {
                input.parse::<Token![=]>()?;
                Some(input.parse()?)
            } else {
                None
            };
            out.push((key, value));
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(Self(out))
    }
}

impl Args {
    fn get(&self, key: &str) -> Option<&Expr> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| v.as_ref())
    }
    fn text(&self, key: &str) -> syn::Result<Option<String>> {
        match self.get(key) {
            None => Ok(None),
            Some(Expr::Lit(ExprLit {
                lit: Lit::Str(s), ..
            })) => Ok(Some(s.value())),
            Some(e) => Err(syn::Error::new_spanned(
                e,
                format!("`{key}` takes a string"),
            )),
        }
    }
    fn reject_unknown(&self, allowed: &[&str]) -> syn::Result<()> {
        for (k, _) in &self.0 {
            if !allowed.iter().any(|a| k == a) {
                return Err(syn::Error::new_spanned(
                    k,
                    format!(
                        "unknown key `{k}`\nhelp: allowed keys: {}",
                        allowed.join(", ")
                    ),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Attribute,
    Part,
    Port,
    Reference,
    Base,
    Name,
    Skip,
}

struct Field {
    ident: Ident,
    ty: Type,
    role: Role,
    sysml: String,
    /// `Option<&'static str>`: the type in SysML, when it is not that of the field.
    sysml_ty: TokenStream,
    unit: Option<String>,
    upper: Option<String>,
    doc: Option<String>,
    init: Option<Expr>,
    with: Option<Expr>,
    /// Range check: `min`/`max` of a number.
    min: Option<Expr>,
    max: Option<Expr>,
}

const ATTR_KEYS: &[&str] = &[
    "name",
    "ty",
    "unit",
    "dimensionless",
    "default",
    "with",
    "mult",
    "min",
    "max",
    "budget",
    "custom_unit",
];

fn role_of(attrs: &[Attribute], what: &dyn quote::ToTokens) -> syn::Result<(Role, Args, Span)> {
    let roles = [
        ("attr", Role::Attribute),
        ("part", Role::Part),
        ("port", Role::Port),
        ("reference", Role::Reference),
        ("base", Role::Base),
        ("usage_name", Role::Name),
        ("skip", Role::Skip),
    ];
    for a in attrs {
        for (name, role) in roles {
            if !is_sysml_attr(a, name) {
                continue;
            }
            let args =
                match &a.meta {
                    Meta::List(_) => a.parse_args()?,
                    Meta::NameValue(nv) if role == Role::Skip => {
                        let why = matches!(&nv.value, Expr::Lit(ExprLit { lit: Lit::Str(s), .. })
                        if !s.value().trim().is_empty());
                        if !why {
                            return Err(syn::Error::new_spanned(a, "`skip` needs a reason"));
                        }
                        Args(Vec::new())
                    }
                    Meta::Path(_) if role == Role::Skip => return Err(syn::Error::new_spanned(
                        a,
                        "`skip` needs a reason: `#[sysml::skip = \"why SysML does not show it\"]`",
                    )),
                    _ => Args(Vec::new()),
                };
            return Ok((role, args, a.span()));
        }
    }
    Err(syn::Error::new_spanned(
        what,
        "this field has no SysML form, so a model would lose its value\n\
         help: add `#[sysml::attr(..)]`, `#[sysml::part]` or `#[sysml::port]`, \
         or `#[sysml::skip = \"why\"]` if it is not part of the model",
    ))
}

fn field(f: &syn::Field, name: Ident) -> syn::Result<Field> {
    let (role, args, span) = role_of(&f.attrs, &name)?;
    let allowed: &[&str] = match role {
        Role::Attribute => ATTR_KEYS,
        Role::Part | Role::Port | Role::Reference => &["name", "ty", "default", "with", "mult"],
        _ => &["default"],
    };
    args.reject_unknown(allowed)?;
    let sysml = match extract_sysml_name_override(&f.attrs)? {
        Some(n) => n,
        None => args
            .text("name")?
            .unwrap_or_else(|| snake_to_camel(&name.to_string())),
    };
    let unit = args.text("unit")?;
    if role == Role::Attribute {
        // The same unit rules as for any other attribute.
        let mut kv = KvArgs::default();
        for (k, v) in &args.0 {
            match v {
                Some(Expr::Lit(ExprLit {
                    lit: Lit::Str(s), ..
                })) => {
                    kv.str_spans.push((k.to_string(), s.span()));
                    kv.strings.push((k.to_string(), s.value()));
                }
                None => kv.flags.push(k.to_string()),
                _ => {}
            }
        }
        crate::units_check::require_unit_decl(&kv, &name.to_string(), &f.ty, span)?;
        crate::units_check::validate_unit_kv(&kv)?;
        crate::units_check::budget_role(&kv, &name.to_string(), span)?;
    }
    Ok(Field {
        sysml,
        role,
        sysml_ty: sysml_ty(role, &args, &f.ty)?,
        unit,
        upper: args.text("mult")?,
        doc: extract_doc(&f.attrs),
        init: args.get("default").cloned(),
        with: args.get("with").cloned(),
        min: args.get("min").cloned(),
        max: args.get("max").cloned(),
        ty: f.ty.clone(),
        ident: name,
    })
}

/// What `ty` says. A reference holds only a name, so `ty = Rule` says what it is the name of.
fn sysml_ty(role: Role, args: &Args, field: &Type) -> syn::Result<TokenStream> {
    let some = |text: TokenStream| Ok(quote!(::std::option::Option::Some(#text)));
    match (role, args.get("ty")) {
        (_, None) => Ok(opt(&None)),
        (Role::Reference, Some(Expr::Path(of))) => some(quote!(const {
            use ::sysml_dsl::ir::rust_names::{short, Defined};
            short(<#of as Defined>::PATH)
        })),
        (Role::Reference, Some(e)) => Err(syn::Error::new_spanned(
            e,
            "`ty` of a reference is the Rust type it names: `ty = Rule`",
        )),
        (_, Some(_)) => {
            let text = args.text("ty")?.unwrap_or_default();
            let check = type_text_check(&text, &inner_type(field));
            some(quote!({ #check #text }))
        }
    }
}

fn opt(v: &Option<String>) -> TokenStream {
    match v {
        Some(s) => quote!(::std::option::Option::Some(#s)),
        None => quote!(::std::option::Option::None),
    }
}

impl Field {
    /// The unit that the field's type has or the field declares.
    fn unit(&self) -> TokenStream {
        let (ty, declared) = (&self.ty, opt(&self.unit));
        match (self.role, &self.with) {
            (Role::Attribute, None) => {
                quote!(const { ::sysml_dsl::ir::values::unit_of::<#ty>(#declared) })
            }
            _ => declared,
        }
    }

    fn decl(&self) -> TokenStream {
        let (name, ty, unit, doc, upper) = (
            &self.sysml,
            &self.sysml_ty,
            self.unit(),
            opt(&self.doc),
            opt(&self.upper),
        );
        let kind = match self.role {
            Role::Part => quote!(Part),
            Role::Port => quote!(Port),
            Role::Reference => quote!(Reference),
            _ => quote!(Attribute),
        };
        quote!(::sysml_dsl::ir::values::Decl {
            name: #name,
            kind: ::sysml_dsl::ir::values::FeatureKind::#kind,
            ty: #ty,
            unit: #unit,
            doc: #doc,
            upper: #upper,
        })
    }

    fn is_modelled(&self) -> bool {
        matches!(
            self.role,
            Role::Attribute | Role::Part | Role::Port | Role::Reference
        )
    }

    /// The value as SysML sees it: the field, or what `with` makes of it.
    fn seen(&self, owner: TokenStream) -> TokenStream {
        let f = &self.ident;
        match &self.with {
            Some(w) => quote!(&#w::to_sysml(&#owner.#f)),
            None => quote!(&#owner.#f),
        }
    }

    /// Statements that read the field from `node` into `target`.
    fn read(&self, target: TokenStream) -> TokenStream {
        let d = self.decl();
        let name = &self.sysml;
        let range = self.range(&quote!(__v));
        let assign = match &self.with {
            Some(w) => quote! {
                #target = #w::from_sysml(__v, &mut |why: &str| r.warn(#name, why));
            },
            None => quote!(#target = __v;),
        };
        let start = match &self.with {
            Some(w) => quote!(#w::to_sysml(&#target)),
            None => quote!(::std::clone::Clone::clone(&#target)),
        };
        let read = match self.role {
            Role::Reference => {
                quote!(::sysml_dsl::ir::values::reference::read(&mut __v, node, &#d);)
            }
            _ => {
                quote!(::sysml_dsl::ir::values::SysmlValue::read(&mut __v, node, &#d, SIBLINGS, r);)
            }
        };
        quote! {{
            let __before = #start;
            let mut __v = ::std::clone::Clone::clone(&__before);
            #read
            #range
            if __v != __before { #assign }
        }}
    }

    /// A value outside `min..=max` is reported and brought to the nearer limit.
    fn range(&self, v: &TokenStream) -> TokenStream {
        let name = &self.sysml;
        let side = |limit: &Expr, op: TokenStream, word: &str| {
            quote! {
                ::sysml_dsl::ir::values::Limited::limit(
                    &mut #v,
                    |x| *x #op #limit,
                    #limit,
                    |x| r.warn(#name, &format!("{} is {} {}; using {}", x, #word, #limit, #limit)),
                );
            }
        };
        let lo = self.min.as_ref().map(|m| side(m, quote!(<), "below"));
        let hi = self.max.as_ref().map(|m| side(m, quote!(>), "above"));
        quote!(#lo #hi)
    }
}

pub struct Expanded {
    /// `impl`s to place beside the type.
    pub impls: TokenStream,
    /// The types of its `#[sysml::base]` fields.
    pub bases: Vec<syn::Path>,
}

fn sysml_name(attrs: &[Attribute], kv: &KvArgs, ident: &Ident) -> syn::Result<String> {
    Ok(extract_sysml_name_override(attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| ident.to_string()))
}

/// The `values` implementations of a struct. Leaves the helper attributes in place.
pub fn expand_struct(item: &ItemStruct, kv: &KvArgs) -> syn::Result<Expanded> {
    let Fields::Named(named) = &item.fields else {
        return Err(syn::Error::new_spanned(
            &item.ident,
            "`values` needs a struct with named fields",
        ));
    };
    let ident = &item.ident;
    let type_name = sysml_name(&item.attrs, kv, ident)?;
    let mut errors: Option<syn::Error> = None;
    let mut fields = Vec::new();
    for f in &named.named {
        match field(f, f.ident.clone().unwrap()) {
            Ok(x) => fields.push(x),
            Err(e) => match &mut errors {
                Some(all) => all.combine(e),
                None => errors = Some(e),
            },
        }
    }
    if let Some(e) = errors {
        return Err(e);
    }

    let mut bases = Vec::new();
    let (mut declares, mut writes, mut reads, mut rusts, mut inits) =
        (vec![], vec![], vec![], vec![], vec![]);
    let mut usage = quote!();
    let siblings: Vec<&String> = fields
        .iter()
        .filter(|f| f.is_modelled())
        .map(|f| &f.sysml)
        .collect();
    for f in &fields {
        let (id, ty) = (&f.ident, &f.ty);
        inits.push(match &f.init {
            Some(e) => quote!(#id: #e),
            None => quote!(#id: ::std::default::Default::default()),
        });
        if f.role != Role::Skip {
            let name = id.to_string();
            rusts.push(quote! {
                if self.#id != __d.#id {
                    out.push((#name, ::sysml_dsl::ir::values::RustLiteral::rust(&self.#id)));
                }
            });
        }
        match f.role {
            Role::Skip => {}
            Role::Name => {
                usage = quote! {
                    fn usage_name(&self) -> ::std::option::Option<&str> {
                        ::std::option::Option::Some(&self.#id)
                    }
                    fn set_usage_name(&mut self, name: &str) {
                        self.#id = ::std::string::String::from(name);
                    }
                }
            }
            Role::Base => {
                let Type::Path(p) = ty else {
                    return Err(syn::Error::new_spanned(ty, "`base` needs a named type"));
                };
                bases.push(p.path.clone());
                writes.push(quote! {
                    ::sysml_dsl::ir::values::SysmlStruct::write_features(&self.#id, &base.#id, out);
                });
                reads.push(quote! {
                    ::sysml_dsl::ir::values::SysmlStruct::read_features(&mut self.#id, node, r);
                });
            }
            Role::Reference => {
                let d = f.decl();
                let (own, base) = (f.seen(quote!(self)), f.seen(quote!(base)));
                let dflt = f.seen(quote!(__d));
                declares.push(quote! {{
                    fn declare<T: ::sysml_dsl::ir::values::Referenced>(
                        _: &T,
                        d: &::sysml_dsl::ir::values::Decl,
                        out: &mut ::sysml_dsl::ir::values::Body,
                    ) {
                        ::sysml_dsl::ir::values::reference::declare::<T>(d, out)
                    }
                    declare(#dflt, &#d, out);
                }});
                writes.push(quote! {
                    ::sysml_dsl::ir::values::reference::write(#own, #base, &#d, out);
                });
                reads.push(f.read(quote!(self.#id)));
            }
            Role::Attribute | Role::Part | Role::Port => {
                let d = f.decl();
                let (own, base) = (f.seen(quote!(self)), f.seen(quote!(base)));
                let dflt = f.seen(quote!(__d));
                declares.push(quote! {
                    ::sysml_dsl::ir::values::SysmlValue::declare(
                        ::std::option::Option::Some(#dflt), &#d, out);
                });
                writes.push(quote! {
                    ::sysml_dsl::ir::values::SysmlValue::write(
                        #own, ::std::option::Option::Some(#base), &#d, out);
                });
                reads.push(f.read(quote!(self.#id)));
            }
        }
    }
    let default = if has_derive_default(&item.attrs) {
        if let Some(f) = fields.iter().find(|f| f.init.is_some()) {
            return Err(syn::Error::new_spanned(
                &f.ident,
                "a `default` here and `#[derive(Default)]` disagree: remove the derive",
            ));
        }
        quote!()
    } else {
        quote! {
            impl ::std::default::Default for #ident {
                fn default() -> Self {
                    Self { #(#inits),* }
                }
            }
        }
    };
    let rust_name = ident.to_string();
    let impls = quote! {
        #default

        impl ::sysml_dsl::ir::values::SysmlStruct for #ident {
            const TYPE: &'static str = #type_name;
            #[allow(unused_variables)]
            fn declare_features(out: &mut ::sysml_dsl::ir::values::Body) {
                let __d = <Self as ::std::default::Default>::default();
                #(#declares)*
            }
            #[allow(unused_variables)]
            fn write_features(&self, base: &Self, out: &mut ::sysml_dsl::ir::values::Body) {
                #(#writes)*
            }
            #[allow(unused_variables)]
            fn read_features(
                &mut self,
                node: &::sysml_dsl::ir::values::Feature,
                r: &mut ::sysml_dsl::ir::values::Reader,
            ) {
                const SIBLINGS: &[&str] = &[#(#siblings),*];
                #(#reads)*
            }
            #usage
        }
        ::sysml_dsl::ir::sysml_struct_value!(#ident);

        impl ::sysml_dsl::ir::values::RustFields for #ident {
            #[allow(unused_variables, unused_mut)]
            fn rust_fields(&self) -> ::std::vec::Vec<(&'static str, ::std::string::String)> {
                let __d = <Self as ::std::default::Default>::default();
                let mut out = ::std::vec::Vec::new();
                #(#rusts)*
                out
            }
        }
        impl ::sysml_dsl::ir::values::RustLiteral for #ident {
            fn rust(&self) -> ::std::string::String {
                ::sysml_dsl::ir::values::rust_struct(
                    #rust_name, &::sysml_dsl::ir::values::RustFields::rust_fields(self))
            }
        }
    };
    Ok(Expanded { impls, bases })
}

/// The fields as the ordinary expansion of a `values` type must see them: none of them, since
/// [`expand_struct`] declares them.
fn hide_fields(item: &mut ItemStruct) {
    if let Fields::Named(named) = &mut item.fields {
        for f in &mut named.named {
            f.attrs = crate::util::strip_sysml_attrs(std::mem::take(&mut f.attrs));
        }
    }
}

/// `ident`'s declared features as statements on a definition `d`.
pub fn fill_part(ident: &Ident) -> TokenStream {
    quote! {
        let mut __b = ::sysml_dsl::ir::values::Body::default();
        <#ident as ::sysml_dsl::ir::values::SysmlStruct>::declare_features(&mut __b);
        __b.extend_part_def(&mut d);
    }
}

pub fn fill_attributes(ident: &Ident) -> TokenStream {
    quote! {
        let mut __b = ::sysml_dsl::ir::values::Body::default();
        <#ident as ::sysml_dsl::ir::values::SysmlStruct>::declare_features(&mut __b);
        d.attributes.extend(__b.attributes);
    }
}

fn args(args: TokenStream) -> syn::Result<KvArgs> {
    if args.is_empty() {
        Ok(KvArgs::default())
    } else {
        syn::parse2(args)
    }
}

/// `#[sysml::data]` on a struct: an `attribute def`; `#[sysml::flow]`: a `flow def`;
/// `#[sysml::interface(values, a = T, b = T)]`: an `interface def` with these ends.
pub fn expand_def(kind: &str, a: TokenStream, item: ItemStruct) -> syn::Result<TokenStream> {
    let kv = args(a)?;
    let expanded = expand_struct(&item, &kv)?;
    let ident = item.ident.clone();
    let name = sysml_name(&item.attrs, &kv, &ident)?;
    let doc = crate::util::quote_opt_str(&extract_doc(&item.attrs));
    let is_abstract = kv.has_flag("abstract");
    let mut bases = crate::util::quote_vec_str(
        &expanded
            .bases
            .iter()
            .map(crate::util::RefName::of)
            .collect::<Vec<_>>(),
    );
    if let Some(s) = kv.get_str("specializes") {
        bases = quote!(::std::vec![::std::string::String::from(#s)]);
    }
    let fill = fill_attributes(&ident);
    let member = match kind {
        "data" => quote! {
            let mut d = ::sysml_dsl::ir::AttributeDef {
                name: ::std::string::String::from(#name),
                is_abstract: #is_abstract,
                doc: #doc,
                specializes: #bases,
                attributes: ::std::vec::Vec::new(),
            };
            #fill
            ::sysml_dsl::ir::PackageMember::AttributeDef(d)
        },
        "flow" => quote! {
            let mut d = ::sysml_dsl::ir::FlowDef {
                name: ::std::string::String::from(#name),
                is_abstract: #is_abstract,
                doc: #doc,
                specializes: #bases,
                attributes: ::std::vec::Vec::new(),
            };
            #fill
            ::sysml_dsl::ir::PackageMember::FlowDef(d)
        },
        _ => {
            let ends: Vec<TokenStream> = kv
                .paths
                .iter()
                .map(|(end, ty)| {
                    let ty_name = crate::util::RefName::of(ty);
                    quote!(::sysml_dsl::ir::InterfaceEnd {
                        name: ::std::string::String::from(#end),
                        type_name: ::std::string::String::from(#ty_name),
                        conjugated: false,
                        multiplicity: ::std::option::Option::None,
                    })
                })
                .collect();
            if ends.len() != 2 {
                return Err(syn::Error::new_spanned(
                    &ident,
                    "an interface with `values` names its two ends: `#[sysml::interface(values, a = PortType, b = PortType)]`",
                ));
            }
            let checks = kv.paths.iter().map(|(_, ty)| {
                quote!(const _: fn() = || ::sysml_dsl::core_contracts::assert_port_core::<#ty>();)
            });
            let checks = quote!(#(#checks)*);
            let member = quote! {
                let mut d = ::sysml_dsl::ir::InterfaceDef {
                    name: ::std::string::String::from(#name),
                    is_abstract: #is_abstract,
                    doc: #doc,
                    specializes: #bases,
                    attributes: ::std::vec::Vec::new(),
                    ends: ::std::vec![#(#ends),*],
                    tbd: ::std::vec::Vec::new(),
                };
                #fill
                ::sysml_dsl::ir::PackageMember::InterfaceDef(d)
            };
            return finish(item, expanded, quote!(::std::vec![{ #member }]), checks);
        }
    };
    finish(item, expanded, quote!(::std::vec![{ #member }]), quote!())
}

/// `__sysml_has_field` of the attributes, so that a usage can only set what is there.
fn has_field(item: &ItemStruct, bases: &[syn::Path]) -> syn::Result<TokenStream> {
    let mut names = Vec::new();
    for field in item.fields.iter().filter(|f| f.ident.is_some()) {
        let (rust, sysml) = crate::def::field_names(field)?;
        names.extend([rust, sysml]);
        names.extend(field.attrs.iter().find_map(crate::field_names::name_in));
    }
    Ok(crate::def::has_field_fn(&item.ident, &names, bases, false))
}

fn finish(
    mut item: ItemStruct,
    expanded: Expanded,
    members: TokenStream,
    extra: TokenStream,
) -> syn::Result<TokenStream> {
    let has_field = has_field(&item, &expanded.bases)?;
    let impls = expanded.impls;
    hide_fields(&mut item);
    item.attrs = crate::util::strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let ident = &item.ident;
    Ok(quote! {
        #item
        #impls
        #has_field
        #extra
        impl #ident {
            /// The definitions this type stands for.
            #[doc(hidden)]
            pub fn __sysml_members() -> ::std::vec::Vec<::sysml_dsl::ir::PackageMember> {
                #members
            }
        }
        impl ::sysml_dsl::ir::SysmlNested for #ident {
            fn nest(part: &mut ::sysml_dsl::ir::PartDef) {
                for m in Self::__sysml_members() {
                    ::sysml_dsl::ir::nest_member(part, m);
                }
            }
        }
    })
}

/// `StoreAndForward` -> `storeAndForward`.
fn literal_name(v: &syn::Variant) -> syn::Result<String> {
    if let Some(n) = extract_sysml_name_override(&v.attrs)? {
        return Ok(n);
    }
    let s = v.ident.to_string();
    let mut c = s.chars();
    Ok(c.next()
        .map(|f| f.to_ascii_lowercase().to_string() + c.as_str())
        .unwrap_or_default())
}

/// `#[sysml::enum_def(values)]`: `(name, literal)` of each variant and the `impl`s.
pub fn expand_enum(item: &ItemEnum, kv: &KvArgs) -> syn::Result<(Vec<String>, TokenStream)> {
    let ident = &item.ident;
    let name = sysml_name(&item.attrs, kv, ident)?;
    let mut names = Vec::new();
    for v in &item.variants {
        if !matches!(v.fields, Fields::Unit) {
            return Err(syn::Error::new_spanned(
                v,
                "an enumeration's literals hold no values\nhelp: use `#[sysml::data]` on an enum with values",
            ));
        }
        names.push(literal_name(v)?);
    }
    let vs: Vec<&Ident> = item.variants.iter().map(|v| &v.ident).collect();
    let rust: Vec<String> = vs.iter().map(|v| format!("{ident}::{v}")).collect();
    let known = names.join(", ");
    let first = vs.first();
    let impls = quote! {
        impl #ident {
            /// The variant with this SysML literal.
            pub fn parse(literal: &str) -> ::std::option::Option<Self> {
                match literal {
                    #(#names => ::std::option::Option::Some(Self::#vs),)*
                    _ => ::std::option::Option::None,
                }
            }
            /// The SysML literal.
            pub fn as_str(self) -> &'static str {
                match self { #(Self::#vs => #names),* }
            }
        }
        impl ::sysml_dsl::ir::values::SysmlLiteral for #ident {
            const TYPE: &'static str = #name;
            fn blank() -> Self {
                Self::#first
            }
            fn literal(&self) -> ::std::result::Result<::std::string::String, ::std::string::String> {
                ::std::result::Result::Ok(::std::format!("{}::{}", #name, self.as_str()))
            }
            fn parse_literal(
                raw: &str,
                _: ::std::option::Option<&str>,
                _: ::std::option::Option<&str>,
            ) -> ::std::result::Result<Self, ::std::string::String> {
                let l = raw.rsplit("::").next().unwrap_or(raw).trim();
                Self::parse(l).ok_or_else(|| {
                    ::std::format!("`{l}` is not one of the {} literals ({})", #name, #known)
                })
            }
        }
        ::sysml_dsl::ir::sysml_literal_value!(#ident);
        impl ::sysml_dsl::ir::values::RustLiteral for #ident {
            fn rust(&self) -> ::std::string::String {
                ::std::string::String::from(match self { #(Self::#vs => #rust),* })
            }
        }
    };
    Ok((names, impls))
}

/// `#[sysml::data]` on an enum whose variants hold values: `enum def XKind` and
/// `attribute def X { attribute kind : XKind; ... }` with every variant's values, each optional.
pub fn expand_choice(a: TokenStream, mut item: ItemEnum) -> syn::Result<TokenStream> {
    let kv = args(a)?;
    let ident = item.ident.clone();
    let name = sysml_name(&item.attrs, &kv, &ident)?;
    let kind_name = format!("{name}Kind");
    let doc = crate::util::quote_opt_str(&extract_doc(&item.attrs));
    let mut literals = Vec::new();
    let (mut kinds, mut writes, mut reads, mut rusts) = (vec![], vec![], vec![], vec![]);
    // SysML name -> its declaration (the same value may belong to several variants)
    let mut declared: Vec<(String, String, TokenStream)> = Vec::new();
    for v in &item.variants {
        let (vi, lit) = (&v.ident, literal_name(v)?);
        literals.push(lit.clone());
        let mut fields = Vec::new();
        for (i, f) in v.fields.iter().enumerate() {
            let id = f.ident.clone().unwrap_or_else(|| format_ident!("__{i}"));
            let f = field(f, id)?;
            if f.role != Role::Attribute || f.sysml.starts_with("__") {
                return Err(syn::Error::new_spanned(
                    &v.ident,
                    "each value of a variant needs `#[sysml::attr(..)]`, and a `name` if it has none in Rust",
                ));
            }
            fields.push(f);
        }
        let ids: Vec<&Ident> = fields.iter().map(|f| &f.ident).collect();
        let pat = match &v.fields {
            Fields::Unit => quote!(Self::#vi),
            Fields::Named(_) => quote!(Self::#vi { #(#ids),* }),
            Fields::Unnamed(_) => quote!(Self::#vi(#(#ids),*)),
        };
        kinds.push(quote!(#pat => #lit));
        let body = fields.iter().map(|f| {
            let (id, d) = (&f.ident, f.decl());
            let seen = match &f.with {
                Some(w) => quote!(&#w::to_sysml(#id)),
                None => quote!(#id),
            };
            quote!(::sysml_dsl::ir::values::SysmlValue::write(
                #seen, ::std::option::Option::None, &#d, out);)
        });
        writes.push(quote!(#pat => { #(#body)* }));
        let lets = fields.iter().map(|f| {
            let (id, ty) = (&f.ident, &f.ty);
            let read = f.read(quote!(#id));
            quote! {
                let mut #id: #ty = ::std::default::Default::default();
                #read
            }
        });
        reads.push(quote!(#lit => { #(#lets)* *self = #pat; }));
        let path = format!("{ident}::{vi}");
        let texts: Vec<TokenStream> = fields
            .iter()
            .map(|f| {
                let id = &f.ident;
                let label = id.to_string();
                match &v.fields {
                    Fields::Named(_) => quote!(::std::format!("{}: {}", #label,
                        ::sysml_dsl::ir::values::RustLiteral::rust(#id))),
                    _ => quote!(::sysml_dsl::ir::values::RustLiteral::rust(#id)),
                }
            })
            .collect();
        rusts.push(match &v.fields {
            Fields::Unit => quote!(#pat => ::std::string::String::from(#path)),
            Fields::Named(_) => quote!(#pat => {
                let items: ::std::vec::Vec<::std::string::String> = ::std::vec![#(#texts),*];
                ::std::format!("{} {{\n    {},\n}}", #path,
                    ::sysml_dsl::ir::values::nest(&items.join(",\n")))
            }),
            Fields::Unnamed(_) => quote!(#pat => {
                let items: ::std::vec::Vec<::std::string::String> = ::std::vec![#(#texts),*];
                ::std::format!("{}({})", #path, items.join(", "))
            }),
        });
        for f in &fields {
            let (d, ty) = (f.decl(), &f.ty);
            let ty = match &f.with {
                Some(w) => quote!(#w::Sysml),
                None => quote!(#ty),
            };
            let shape = format!("{ty} {:?} {:?}", f.unit, f.sysml_ty);
            match declared.iter().find(|(n, ..)| *n == f.sysml) {
                Some((_, s, _)) if inner_of(s) != inner_of(&shape) => {
                    return Err(syn::Error::new_spanned(
                        &f.ident,
                        format!(
                            "two variants give `{}` different types: name one of them otherwise",
                            f.sysml
                        ),
                    ))
                }
                Some(_) => {}
                None => declared.push((
                    f.sysml.clone(),
                    shape,
                    quote!(<#ty as ::sysml_dsl::ir::values::SysmlValue>::declare(
                        ::std::option::Option::None, &#d, out);),
                )),
            }
        }
    }
    let declares = declared.iter().map(|(_, _, d)| d);
    let names = declared.iter().map(|(n, ..)| n);
    let known = literals.join(", ");
    let rust_match = quote!(match self { #(#rusts),* });
    for v in &mut item.variants {
        v.attrs = crate::util::strip_sysml_attrs(std::mem::take(&mut v.attrs));
        for f in &mut v.fields {
            f.attrs = crate::util::strip_sysml_attrs(std::mem::take(&mut f.attrs));
        }
    }
    item.attrs = crate::util::strip_sysml_attrs(std::mem::take(&mut item.attrs));
    Ok(quote! {
        #item

        impl #ident {
            /// The SysML literal of the variant.
            fn kind_literal(&self) -> &'static str {
                #[allow(unused_variables)]
                match self { #(#kinds),* }
            }
            /// The definitions this type stands for.
            #[doc(hidden)]
            pub fn __sysml_members() -> ::std::vec::Vec<::sysml_dsl::ir::PackageMember> {
                let mut __b = ::sysml_dsl::ir::values::Body::default();
                <Self as ::sysml_dsl::ir::values::SysmlStruct>::declare_features(&mut __b);
                ::std::vec![
                    ::sysml_dsl::ir::PackageMember::EnumDef(::sysml_dsl::ir::EnumDef {
                        name: ::std::string::String::from(#kind_name),
                        doc: ::std::option::Option::None,
                        variants: ::std::vec![#(::std::string::String::from(#literals)),*],
                    }),
                    ::sysml_dsl::ir::PackageMember::AttributeDef(::sysml_dsl::ir::AttributeDef {
                        name: ::std::string::String::from(#name),
                        is_abstract: false,
                        doc: #doc,
                        specializes: ::std::vec::Vec::new(),
                        attributes: __b.attributes,
                    }),
                ]
            }
        }

        impl ::sysml_dsl::ir::values::SysmlStruct for #ident {
            const TYPE: &'static str = #name;
            fn declare_features(out: &mut ::sysml_dsl::ir::values::Body) {
                out.attributes.push(::sysml_dsl::ir::AttributeUsage {
                    name: ::std::option::Option::Some("kind".into()),
                    type_name: ::std::option::Option::Some(#kind_name.into()),
                    value_kind: ::sysml_dsl::ir::ValueKind::Default,
                    value: ::std::option::Option::Some(::std::format!("{}::{}", #kind_name,
                        <Self as ::std::default::Default>::default().kind_literal()).into()),
                    ..::std::default::Default::default()
                });
                #(#declares)*
            }
            fn write_features(&self, base: &Self, out: &mut ::sysml_dsl::ir::values::Body) {
                if self == base {
                    return;
                }
                out.set("kind", ::std::format!("{}::{}", #kind_name, self.kind_literal()),
                    ::std::option::Option::None);
                match self { #(#writes),* }
            }
            fn read_features(
                &mut self,
                node: &::sysml_dsl::ir::values::Feature,
                r: &mut ::sysml_dsl::ir::values::Reader,
            ) {
                const SIBLINGS: &[&str] = &[#(#names),*];
                let Some(raw) = node.raw("kind") else { return };
                match raw.rsplit("::").next().unwrap_or(raw).trim() {
                    #(#reads)*
                    other => r.warn("kind", &::std::format!(
                        "`{other}` is not one of the {} literals ({})", #kind_name, #known)),
                }
            }
        }
        ::sysml_dsl::ir::sysml_struct_value!(#ident);
        impl ::sysml_dsl::ir::values::RustLiteral for #ident {
            fn rust(&self) -> ::std::string::String {
                #rust_match
            }
        }
    })
}

/// `Option < u8 >` and `u8` are the same optional value of a choice.
fn inner_of(shape: &str) -> String {
    let s: String = shape.chars().filter(|c| !c.is_whitespace()).collect();
    match s.strip_prefix("Option<").and_then(|r| r.split_once('>')) {
        Some((inner, rest)) => format!("{inner}{rest}"),
        None => s,
    }
}
