//! `#[sysml::interface]`: what two ports are connected by.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Field, Fields, Ident, ItemStruct, Type};

use crate::attr_usage::build_attr_usage_tokens;
use crate::def::{args_of, args_with_body, field_names, has_field_fn, redefined, strip, Def};
use crate::util::{
    analyze_rust_type, ensure_default_derives, is_sysml_attr, parse_multiplicity_str,
    quote_opt_mult, KvArgs,
};

pub fn expand_interface(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    if syn::parse2::<KvArgs>(args.clone())?.has_flag("values") {
        return crate::values::expand_def("interface", args, item);
    }
    let def = Def::read(args, &item.attrs, &item.ident)?;
    let default_impl = crate::util::build_auto_default_impl(&mut item)?;
    ensure_default_derives(&mut item, false);
    let fields = InterfaceFields::read(&mut item.fields, &def)?;
    let Ends {
        a,
        b,
        link,
        declared,
        checks,
    } = Ends::of(&fields.end_types, &def, &item)?;
    let tbd = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    strip(&mut item.attrs);

    let ident = &item.ident;
    let name = &def.name;
    let has_field = has_field_fn(ident, &fields.names, &def.bases, false);
    let interface_def = interface_def(ident, &def, &fields, &tbd);
    let specializes = def.specializes(ident, &quote!(assert_interface_core));
    let redefinition_checks = &fields.redefinition_checks;
    Ok(quote! {
        #item

        #default_impl
        #has_field

        impl ::sysml_dsl::core_contracts::SysmlInterfaceCore for #ident {
            type EndA = #a;
            type EndB = #b;
            type Link = #link;
            const SYSML_NAME: &'static str = #name;
            const HAS_ENDS: bool = #declared;
        }

        #interface_def
        #checks
        #specializes
        #redefinition_checks
    })
}

/// The interface as data.
fn interface_def(
    ident: &Ident,
    def: &Def,
    fields: &InterfaceFields,
    tbd: &TokenStream,
) -> TokenStream {
    let InterfaceFields {
        attributes, ends, ..
    } = fields;
    let Def {
        reflect,
        doc,
        name,
        is_abstract,
        base_names,
        ..
    } = def;
    quote! {
        #reflect
        impl ::sysml_dsl::ir::SysmlInterface for #ident {
            fn interface_def() -> ::sysml_dsl::ir::InterfaceDef {
                ::sysml_dsl::ir::InterfaceDef {
                    name: ::std::string::String::from(#name),
                    is_abstract: #is_abstract,
                    doc: #doc,
                    specializes: #base_names,
                    attributes: ::std::vec![#(#attributes),*],
                    ends: ::std::vec![#(#ends),*],
                    tbd: #tbd,
                }
            }
        }
    }
}

/// What the fields of an interface say.
#[derive(Default)]
struct InterfaceFields {
    /// Every name a specializing interface may redefine.
    names: Vec<String>,
    attributes: Vec<TokenStream>,
    ends: Vec<TokenStream>,
    end_types: Vec<Type>,
    redefinition_checks: TokenStream,
}

impl InterfaceFields {
    fn read(fields: &mut Fields, def: &Def) -> syn::Result<Self> {
        let mut out = Self::default();
        for field in fields.iter_mut().filter(|f| f.ident.is_some()) {
            let (rust_name, name) = field_names(field)?;
            if field.attrs.iter().any(|a| is_sysml_attr(a, "attr")) {
                let redefines = redefined(&args_with_body(&field.attrs, "attr")?, &name);
                out.redefinition_checks.extend(def.check_redefined(
                    field,
                    &redefines,
                    ("field", "interface"),
                ));
                let usage = build_attr_usage_tokens(&rust_name, &field.ty, &field.attrs)?;
                out.attributes.push(usage);
            } else {
                out.end(field, &name)?;
            }
            out.names.extend([rust_name, name]);
            strip(&mut field.attrs);
        }
        Ok(out)
    }

    fn end(&mut self, field: &Field, name: &str) -> syn::Result<()> {
        let args = args_of(&field.attrs, &["end"])?;
        let (type_name, conjugated, rust_mult) = analyze_rust_type(&field.ty);
        let mult = args.get_str("mult").map(|m| parse_multiplicity_str(&m));
        let mult = quote_opt_mult(&mult.or(rust_mult));
        self.end_types.push(field.ty.clone());
        self.ends.push(quote! {
            ::sysml_dsl::ir::InterfaceEnd {
                name: ::std::string::String::from(#name),
                type_name: ::std::string::String::from(#type_name),
                conjugated: #conjugated,
                multiplicity: #mult,
            }
        });
        Ok(())
    }
}

/// The two port types an interface connects, as Rust types.
struct Ends {
    a: TokenStream,
    b: TokenStream,
    /// Whether its ports have to fit each other.
    link: TokenStream,
    /// Whether they are real ends, here or in a base.
    declared: TokenStream,
    checks: TokenStream,
}

impl Ends {
    fn of(types: &[Type], def: &Def, item: &ItemStruct) -> syn::Result<Self> {
        match (types, def.bases.first()) {
            ([a, b], _) => Ok(Self::declared(a, b, def.args.has_flag("adapts"))),
            ([], Some(base)) => Ok(Self::inherited(base, def, item)),
            // A pure taxonomy base (`#[sysml::interface(abstract)] pub struct EnergyChannel {}`):
            // `abstract interface def EnergyChannel;`. Its placeholder ends connect to nothing,
            // so only specializations that declare real ends can be connected.
            ([], None) if def.is_abstract => Ok(Self {
                a: quote!(::sysml_dsl::core_contracts::NoInterfaceEnds),
                b: quote!(::sysml_dsl::core_contracts::NoInterfaceEnds),
                link: quote!(::sysml_dsl::core_contracts::port_fit::Direct),
                declared: quote!(false),
                checks: quote!(),
            }),
            _ => Err(syn::Error::new_spanned(
                &item.ident,
                "#[sysml::interface] struct must declare two `end` port fields (or inherit them via #[sysml::specializes(BaseInterface)]); only an `#[sysml::interface(abstract)]` classification base may declare none",
            )),
        }
    }

    /// `adapts`: the interface itself says how two unlike ports fit.
    fn declared(a: &Type, b: &Type, adapts: bool) -> Self {
        let link = match adapts {
            true => quote!(::sysml_dsl::core_contracts::port_fit::Adapting),
            false => quote!(::sysml_dsl::core_contracts::port_fit::Direct),
        };
        let check = if adapts {
            quote! {
                ::sysml_dsl::core_contracts::assert_port_core::<#a>();
                ::sysml_dsl::core_contracts::assert_port_core::<#b>();
            }
        } else {
            quote!(::sysml_dsl::core_contracts::assert_interface_ends_core::<#a, #b, _>();)
        };
        Self {
            a: quote!(#a),
            b: quote!(#b),
            link,
            declared: quote!(true),
            checks: quote! {
                const _: fn() = || {
                    #check
                };
            },
        }
    }

    fn inherited(base: &syn::Path, def: &Def, item: &ItemStruct) -> Self {
        let of_base = quote!(<#base as ::sysml_dsl::core_contracts::SysmlInterfaceCore>);
        let checks = (!def.is_abstract).then(|| {
            let msg = format!(
                "concrete #[sysml::interface] `{}` inherits no `end` ports from its abstract base interface; declare two #[sysml::end] port fields",
                item.ident
            );
            quote! {
                const _: () = assert!(
                    #of_base::HAS_ENDS,
                    #msg
                );
            }
        });
        Self {
            a: quote!(#of_base::EndA),
            b: quote!(#of_base::EndB),
            link: quote!(#of_base::Link),
            declared: quote!(#of_base::HAS_ENDS),
            checks: checks.unwrap_or_default(),
        }
    }
}
