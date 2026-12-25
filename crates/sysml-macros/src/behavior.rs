//! Proc-macro expansions for `#[sysml::action]` and `#[sysml::state]`.
//!
//! `#[sysml::state]` supports two idiomatic forms:
//! 1. On a `struct` — defines a SysML `state def` (such as CoSMA mission phases
//!    with `#[sysml::specializes(Phase)]` and `#[sysml::do_action(...)]`).
//! 2. On an `enum` — defines an **executable state machine** that BOTH emits
//!    valid SysML v2 `state def` with `state` usages + `transition`s AND
//!    generates compile-time checked transitions (`to = Variant` must exist,
//!    `on = Trigger` must implement `SysmlItem`) plus an executable `step()` API!

use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{bracketed, Fields, Ident, Item, ItemStruct, LitStr, Path, Token};

use crate::action_usage::UsageArgs;
use crate::util::{
    analyze_rust_type, extract_doc, extract_sysml_name_override, has_no_std_mode, is_sysml_attr,
    quote_opt_str, quote_vec_str, refinement_tokens, reflect_cfg, snake_to_camel,
    strip_sysml_attrs, KvArgs, PathList, RefName,
};

mod kw {
    syn::custom_keyword!(unordered);
}

/// Step declaration `step_name: ActionType` inside `#[sysml::do_action(...)]` or `#[sysml::step(...)]`.
struct StepDecl {
    name: Ident,
    action_type: Option<Path>,
    /// `#[sysml::step(blink, unordered)]`: it does not wait for the step before it.
    is_unordered: bool,
}

impl Parse for StepDecl {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name: Ident = input.parse()?;
        let action_type = if input.peek(Token![:]) {
            let _colon: Token![:] = input.parse()?;
            Some(input.parse::<Path>()?)
        } else {
            None
        };
        // In `steps = [a, b]` the comma belongs to the list.
        let is_unordered = input.peek(Token![,]) && input.peek2(kw::unordered);
        if is_unordered {
            input.parse::<Token![,]>()?;
            input.parse::<kw::unordered>()?;
        }
        Ok(Self {
            name,
            action_type,
            is_unordered,
        })
    }
}

/// Parses `#[sysml::do_action(name = "poweredDescentOperations", steps = [step1: Op1, step2: Op2])]`.
struct DoActionArgs {
    name: String,
    steps: Vec<StepDecl>,
}

impl Parse for DoActionArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut name = None;
        let mut steps = Vec::new();
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            let _eq: Token![=] = input.parse()?;
            match key.to_string().as_str() {
                "name" => {
                    let s: LitStr = input.parse()?;
                    name = Some(s.value());
                }
                "steps" => {
                    let content;
                    bracketed!(content in input);
                    let list: Punctuated<StepDecl, Token![,]> =
                        Punctuated::parse_terminated(&content)?;
                    steps.extend(list);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown key `{other}` in #[sysml::do_action(...)]"),
                    ));
                }
            }
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            }
        }
        Ok(Self {
            name: name.ok_or_else(|| {
                syn::Error::new(
                    input.span(),
                    "missing `name = \"...\"` in #[sysml::do_action(...)]",
                )
            })?,
            steps,
        })
    }
}

pub fn expand_action(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = syn::parse2(args)?;
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let is_abstract = kv.has_flag("abstract");
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    let mut specializes_paths = Vec::new();
    let mut step_decls = Vec::new();
    // `#[sysml::subaction(name = "burn", action = Burn)]`: a part of the action, in no order.
    let mut subactions = Vec::new();
    for attr in &item.attrs {
        if is_sysml_attr(attr, "specializes") {
            let list: PathList = attr.parse_args()?;
            specializes_paths.extend(list.paths);
        } else if is_sysml_attr(attr, "step") {
            let s: StepDecl = attr.parse_args()?;
            step_decls.push(s);
        } else if is_sysml_attr(attr, "subaction") {
            subactions.push(attr.parse_args::<UsageArgs>()?);
        }
    }
    let ref_tokens = refinement_tokens(&item.attrs, &sysml_name)?;
    let spec_names: Vec<RefName> = specializes_paths.iter().map(RefName::of).collect();

    let mut param_tokens = Vec::new();
    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            let fname_rust = field.ident.as_ref().unwrap().to_string();
            let fname_sysml = extract_sysml_name_override(&field.attrs)?
                .unwrap_or_else(|| snake_to_camel(&fname_rust));
            let is_out = field
                .attrs
                .iter()
                .any(|a| is_sysml_attr(a, "out") || is_sysml_attr(a, "out_param"));
            let is_inout = field
                .attrs
                .iter()
                .any(|a| is_sysml_attr(a, "inout") || is_sysml_attr(a, "inout_param"));
            let dir_tok = if is_out {
                quote!(::sysml_dsl::ir::Direction::Out)
            } else if is_inout {
                quote!(::sysml_dsl::ir::Direction::InOut)
            } else {
                quote!(::sysml_dsl::ir::Direction::In)
            };
            let (ty_name, _, _) = analyze_rust_type(&field.ty);
            param_tokens.push(quote! {
                ::sysml_dsl::ir::ActionParam {
                    direction: #dir_tok,
                    name: ::std::string::String::from(#fname_sysml),
                    type_name: ::std::string::String::from(#ty_name),
                }
            });
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    let mut step_tokens = Vec::new();
    let mut step_checks = Vec::new();
    for s in &step_decls {
        let sname = s.name.to_string();
        let stype = s.action_type.as_ref().map(RefName::of);
        let stype_tok = quote_opt_str(&stype);
        let is_unordered = s.is_unordered;
        if let Some(p) = &s.action_type {
            step_checks.push(quote! { ::sysml_dsl::core_contracts::assert_action_core::<#p>(); });
        }
        step_tokens.push(quote! {
            ::sysml_dsl::ir::ActionStep {
                name: ::std::string::String::from(#sname),
                type_name: #stype_tok,
                is_then: !#is_unordered,
            }
        });
    }

    let mut subaction_tokens = Vec::new();
    for sub in &subactions {
        if let Some(p) = &sub.action {
            step_checks.push(quote! { ::sysml_dsl::core_contracts::assert_action_core::<#p>(); });
        }
        subaction_tokens.push(sub.model());
    }

    // `no_start`, `no_done`: the steps say nothing of the start or the end.
    let has_start = !step_decls.is_empty() && !kv.has_flag("no_start");
    let has_done = !step_decls.is_empty() && !kv.has_flag("no_done");
    let ident = &item.ident;
    let spec_impls = specializes_paths.iter().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_action_core::<#base>(); };
        }
    });

    crate::tbd::reject_tbd(&item.attrs, "action")?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);

    Ok(quote! {
        #item

        impl ::sysml_dsl::core_contracts::SysmlActionCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlAction for #ident {
            fn action_def() -> ::sysml_dsl::ir::ActionDef {
                ::sysml_dsl::ir::ActionDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    doc: #doc_tok,
                    specializes: #spec_tok,
                    params: ::std::vec![#(#param_tokens),*],
                    subactions: ::std::vec![#(#subaction_tokens),*],
                    has_initial_start: #has_start,
                    steps: ::std::vec![#(#step_tokens),*],
                    has_done: #has_done,
                    body: ::std::vec![],
                    refinements: ::std::vec![#(#ref_tokens),*],
                }
            }
        }

        const _: fn() = || {
            #(#step_checks)*
        };

        #(#spec_impls)*
    })
}

pub fn expand_state(args: TokenStream, item: Item) -> syn::Result<TokenStream> {
    match item {
        Item::Struct(s) => expand_state_struct(args, s),
        Item::Enum(e) => crate::state_enum::expand(args, e),
        other => Err(syn::Error::new_spanned(
            other,
            "#[sysml::state] can only be applied to a `struct` or `enum`",
        )),
    }
}

fn expand_state_struct(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = syn::parse2(args)?;
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let tbd_tok = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    let is_abstract = kv.has_flag("abstract");
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    let mut specializes_paths = Vec::new();
    let mut do_action_args: Option<DoActionArgs> = None;

    for attr in &item.attrs {
        if is_sysml_attr(attr, "specializes") {
            let list: PathList = attr.parse_args()?;
            specializes_paths.extend(list.paths);
        } else if is_sysml_attr(attr, "do_action") {
            do_action_args = Some(attr.parse_args()?);
        }
    }

    let mut action_checks = Vec::new();
    let do_action_tok = if let Some(da) = &do_action_args {
        let daname = &da.name;
        let step_toks: Vec<TokenStream> = da
            .steps
            .iter()
            .map(|s| {
                let sname = s.name.to_string();
                let stype = s.action_type.as_ref().map(RefName::of);
                let stype_tok = quote_opt_str(&stype);
                let is_unordered = s.is_unordered;
                if let Some(p) = &s.action_type {
                    action_checks
                        .push(quote! { ::sysml_dsl::core_contracts::assert_action_core::<#p>(); });
                }
                quote! {
                    ::sysml_dsl::ir::ActionStep {
                        name: ::std::string::String::from(#sname),
                        type_name: #stype_tok,
                        is_then: !#is_unordered,
                    }
                }
            })
            .collect();
        let has_steps = !da.steps.is_empty();
        quote! {
            ::std::option::Option::Some(::sysml_dsl::ir::ActionUsage {
                name: ::std::string::String::from(#daname),
                type_name: ::std::option::Option::None,
                multiplicity: ::std::option::Option::None,
                redefines: ::std::vec![],
                has_initial_start: #has_steps,
                steps: ::std::vec![#(#step_toks),*],
                has_done: #has_steps,
                doc: ::std::option::Option::None,
                ..::std::default::Default::default()
            })
        }
    } else {
        quote!(::std::option::Option::None)
    };

    let spec_names: Vec<RefName> = specializes_paths.iter().map(RefName::of).collect();
    let ident = &item.ident;
    let spec_impls = specializes_paths.iter().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_state_core::<#base>(); };
        }
    });

    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);

    Ok(quote! {
        #item

        impl ::sysml_dsl::core_contracts::SysmlStateCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlState for #ident {
            fn state_def() -> ::sysml_dsl::ir::StateDef {
                ::sysml_dsl::ir::StateDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    doc: #doc_tok,
                    specializes: #spec_tok,
                    is_parallel: false,
                    subject_type: ::std::option::Option::None,
                    initial_state: ::std::option::Option::None,
                    entry_action: ::std::option::Option::None,
                    do_action: #do_action_tok,
                    exit_action: ::std::option::Option::None,
                    states: ::std::vec![],
                    transitions: ::std::vec![],
                    tbd: #tbd_tok,
                }
            }
        }

        const _: fn() = || {
            #(#action_checks)*
        };

        #(#spec_impls)*
    })
}
