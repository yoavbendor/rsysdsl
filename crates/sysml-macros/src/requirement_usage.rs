//! Requirements that are used, not defined: `#[sysml::specification]`, a struct for
//! `requirement name : Type { .. }`, and `#[sysml::requirement_ref]`, a field for one in a part,
//! in a requirement or in another specification.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Field, Fields, Ident, ItemStruct, Path};

use crate::def::{args_with_body, strip};
use crate::part::{satisfy, verify, Expanded, ReqLinkArgs};
use crate::util::{
    analyze_rust_type, extract_doc, extract_sysml_name_override, has_no_std_mode, is_sysml_attr,
    lower_first, multiplicity, quote_opt_mult, quote_opt_str, quote_vec_str, reflect_cfg,
    snake_to_camel, unwrap_container_type, KvArgs, RefName, WithBody,
};

/// What a requirement says before its own subject and requirements, for a `RequirementUsage`.
fn head(
    args: &KvArgs,
    name: &str,
    ty: Option<RefName>,
    mult: TokenStream,
    doc: &TokenStream,
) -> syn::Result<TokenStream> {
    let short_name = quote_opt_str(&args.get_str("id"));
    let type_name = match ty {
        Some(ty) => quote!(::std::option::Option::Some(::std::string::String::from(#ty))),
        None => quote!(::std::option::Option::None),
    };
    let subsets = quote_vec_str(&args.get_all_str("subsets"));
    let attributes = args.body.attributes()?;
    let is_ref = args.has_flag("ref");
    Ok(quote! {
        is_ref: #is_ref,
        short_name: #short_name,
        name: ::std::string::String::from(#name),
        type_name: #type_name,
        multiplicity: #mult,
        subsets: #subsets,
        doc: #doc,
        attributes: #attributes,
    })
}

/// The requirement that a field is, and the checks of its type.
pub fn field(field: &Field) -> syn::Result<Expanded> {
    let args = args_with_body(&field.attrs, "requirement_ref")?;
    let rust_name = field.ident.as_ref().unwrap().to_string();
    let name = extract_sysml_name_override(&field.attrs)?
        .or_else(|| args.get_str("name"))
        .unwrap_or_else(|| snake_to_camel(&rust_name));
    let doc = extract_doc(&field.attrs);
    let mut out = Expanded::default();
    let ty = unwrap_container_type(&field.ty);
    if args.has_flag("body") {
        let doc = doc.map(|d| quote!(usage.doc = ::std::option::Option::Some(#d.into());));
        out.model.push(quote!({
            let mut usage = <#ty>::requirement_usage();
            usage.name = ::std::string::String::from(#name);
            #doc
            usage
        }));
        return Ok(out);
    }
    let (type_name, _, rust_mult) = analyze_rust_type(&field.ty);
    let mult = quote_opt_mult(&multiplicity(&args, rust_mult));
    let head = head(&args, &name, Some(type_name), mult, &quote_opt_str(&doc))?;
    out.model.push(quote! {
        ::sysml_dsl::ir::RequirementUsage { #head ..::std::default::Default::default() }
    });
    if let Some(ty) = ty {
        let check = args.body.check(&ty, true);
        out.checks.push(quote! {
            ::sysml_dsl::core_contracts::assert_requirement_core::<#ty>();
            #check
        });
    }
    Ok(out)
}

/// `#[sysml::subject(name = "car", ty = Car)]`: the subject, and the check that it is a part.
fn subject(item: &ItemStruct) -> syn::Result<(TokenStream, TokenStream)> {
    let Some(attr) = item.attrs.iter().find(|a| is_sysml_attr(a, "subject")) else {
        return Ok((quote!(::std::option::Option::None), quote!()));
    };
    let args: KvArgs = attr.parse_args()?;
    let name = args.get_str("name").unwrap_or_else(|| "subject".into());
    let ty = args.get_type("ty");
    let ty = ty.unwrap_or_else(|| RefName::from(String::new()));
    let model = quote! {
        ::std::option::Option::Some(::sysml_dsl::ir::SubjectDecl {
            name: ::std::string::String::from(#name),
            type_name: ::std::string::String::from(#ty),
        })
    };
    let check = args
        .get_path("ty")
        .map(|ty| quote!(::sysml_dsl::core_contracts::assert_part_core::<#ty>();));
    Ok((model, quote!(#check)))
}

/// `satisfy` and `verify` of a specification.
fn links(item: &ItemStruct, kind: &str) -> syn::Result<Vec<ReqLinkArgs>> {
    let attrs = item.attrs.iter().filter(|a| is_sysml_attr(a, kind));
    attrs.map(|a| a.parse_args()).collect()
}

/// The implementation of the requirement's own trait. What it is about is what its type is about,
/// unless it says so itself.
fn core_impl(ident: &Ident, name: &str, ty: Option<&Path>, has_subject: bool) -> TokenStream {
    let core = quote!(::sysml_dsl::core_contracts::SysmlRequirementCore);
    let subject = match ty.filter(|_| !has_subject) {
        Some(ty) => quote!(<#ty as #core>::Subject),
        None => quote!(::sysml_dsl::core_contracts::AnySubject),
    };
    quote! {
        impl #core for #ident {
            type Subject = #subject;
            const REQ_ID: &'static str = "";
            const SYSML_NAME: &'static str = #name;
            const IS_USAGE: bool = true;
        }
    }
}

/// `#[sysml::specification]`: `requirement name : Type { subject ..; requirement ..; satisfy ..; }`.
pub fn expand_specification(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let args = syn::parse2::<WithBody>(args)?.0;
    let rcfg = reflect_cfg(has_no_std_mode(&args, &item.attrs));
    let name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| args.get_str("name"))
        .unwrap_or_else(|| lower_first(&item.ident.to_string()));
    crate::tbd::reject_tbd(&item.attrs, "specification")?;
    let doc = quote_opt_str(&extract_doc(&item.attrs));
    let mult = quote_opt_mult(&multiplicity(&args, None));
    let head = head(&args, &name, args.get_type("ty"), mult, &doc)?;
    let ty = args.get_path("ty");
    let type_check = ty.as_ref().map(|ty| {
        let check = args.body.check(ty, true);
        quote!(::sysml_dsl::core_contracts::assert_requirement_core::<#ty>(); #check)
    });
    let has_subject = item.attrs.iter().any(|a| is_sysml_attr(a, "subject"));
    let (subject, subject_check) = subject(&item)?;
    let ident = item.ident.clone();
    let [mut satisfies, mut verifies, mut nested] = <[Expanded; 3]>::default();
    for s in &links(&item, "satisfy")? {
        satisfies.add(satisfy(&ident, s)?);
    }
    links(&item, "verify")?
        .iter()
        .for_each(|v| verifies.add(verify(v)));
    if let Fields::Named(fields) = &mut item.fields {
        for f in &mut fields.named {
            nested.add(field(f)?);
            strip(&mut f.attrs);
        }
    }
    strip(&mut item.attrs);
    let core_impl = core_impl(&ident, &name, ty.as_ref(), has_subject);
    let (nested, nested_checks) = (nested.model, nested.checks);
    let (satisfy, satisfy_checks) = (satisfies.model, satisfies.checks);
    let (verify, verify_checks) = (verifies.model, verifies.checks);
    Ok(quote! {
        #item

        #core_impl

        #rcfg
        impl #ident {
            pub fn requirement_usage() -> ::sysml_dsl::ir::RequirementUsage {
                ::sysml_dsl::ir::RequirementUsage {
                    #head
                    subject: #subject,
                    nested_requirements: ::std::vec![#(#nested),*],
                    satisfies: ::std::vec![#(#satisfy),*],
                    verifies: ::std::vec![#(#verify),*],
                }
            }
        }

        const _: fn() = || {
            #type_check
            #subject_check
            #(#nested_checks)*
        };
        #(#satisfy_checks)*
        #(#verify_checks)*
    })
}
