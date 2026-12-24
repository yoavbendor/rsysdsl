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
use syn::{
    bracketed, Expr, ExprLit, Fields, Ident, Item, ItemEnum, ItemStruct, Lit, LitStr, Path, Token,
};

use crate::expr_transpile::{transpile_expr, ExprContext};
use crate::field_names::Roots;
use crate::machine::{self, ActionCall, Actions, RunTransition, Trigger};
use crate::util::{
    analyze_rust_type, extract_doc, extract_refinements, extract_sysml_name_override,
    has_no_std_mode, is_sysml_attr, path_to_sysml_string, quote_opt_str, quote_vec_str,
    reflect_cfg, snake_to_camel, strip_sysml_attrs, KvArgs, PathList,
};

/// Step declaration `step_name: ActionType` inside `#[sysml::do_action(...)]` or `#[sysml::step(...)]`.
struct StepDecl {
    name: Ident,
    action_type: Option<Path>,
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
        Ok(Self { name, action_type })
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
                    steps.extend(list.into_iter());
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

enum GuardSpec {
    RawString(String),
    NativeExpr(Expr),
}

/// The value of `effect = ...`.
enum EffectSpec {
    /// The name of an action, for the SysML only.
    Name(String),
    /// `log_fault(subject, event.level)`: a call of a `#[sysml::action] fn`.
    Call(Expr),
}

/// Parses `#[sysml::transition(on = TriggerItem, guard = event.v <= subject.max_v, to = TargetVariant)]`
/// or `#[sysml::transition(to = TargetVariant)]`.
struct TransitionArgs {
    name: Option<String>,
    trigger: Option<Path>,
    to: Ident,
    /// `after = 1.5`: seconds after the state was entered.
    after: Option<Expr>,
    /// `when = subject.temperature > 200.0`.
    when: Option<Expr>,
    guard: Option<GuardSpec>,
    effect: Option<EffectSpec>,
    doc: Option<String>,
    /// `tbd = "reason"`: the transition is a placeholder (emitted as @TBD).
    tbd: Option<(String, proc_macro2::Span)>,
}

impl Parse for TransitionArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let (mut name, mut trigger) = (None, None);
        let (mut after, mut when) = (None, None);
        let mut to = None;
        let mut guard = None;
        let mut effect = None;
        let mut doc = None;
        let mut tbd = None;
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            let _eq: Token![=] = input.parse()?;
            match key.to_string().as_str() {
                "on" | "accept" => {
                    trigger = Some(input.parse::<Path>()?);
                }
                "name" => name = Some(input.parse::<LitStr>()?.value()),
                "after" => after = Some(input.parse()?),
                "when" => when = Some(input.parse()?),
                "to" | "then" => {
                    to = Some(input.parse::<Ident>()?);
                }
                "guard" | "if_guard" => {
                    let expr: Expr = input.parse()?;
                    if let Expr::Lit(ExprLit {
                        lit: Lit::Str(s), ..
                    }) = expr
                    {
                        guard = Some(GuardSpec::RawString(s.value()));
                    } else {
                        guard = Some(GuardSpec::NativeExpr(expr));
                    }
                }
                "effect" => {
                    effect = Some(match input.parse()? {
                        Expr::Lit(ExprLit {
                            lit: Lit::Str(s), ..
                        }) => EffectSpec::Name(s.value()),
                        call => EffectSpec::Call(call),
                    });
                }
                "doc" => {
                    let s: LitStr = input.parse()?;
                    doc = Some(s.value());
                }
                "tbd" => {
                    let s: LitStr = input.parse()?;
                    if s.value().trim().is_empty() {
                        return Err(syn::Error::new(
                            s.span(),
                            "`tbd` needs a non-empty reason\nhelp: say why the transition is a placeholder, e.g. `tbd = \"trigger not specified in <source>\"`",
                        ));
                    }
                    tbd = Some((s.value(), s.span()));
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown key `{other}` in #[sysml::transition(...)]"),
                    ));
                }
            }
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            }
        }
        if [trigger.is_some(), after.is_some(), when.is_some()]
            .iter()
            .filter(|b| **b)
            .count()
            > 1
        {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "a transition has one trigger: `on = Item`, `after = seconds` or `when = condition`",
            ));
        }
        Ok(Self {
            name,
            trigger,
            after,
            when,
            to: to.ok_or_else(|| {
                syn::Error::new(
                    input.span(),
                    "missing `to = TargetVariant` in #[sysml::transition(...)]",
                )
            })?,
            guard,
            effect,
            doc,
            tbd,
        })
    }
}

pub fn expand_action(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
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
            specializes_paths.extend(list.paths.into_iter());
        } else if is_sysml_attr(attr, "step") {
            let s: StepDecl = attr.parse_args()?;
            step_decls.push(s);
        } else if is_sysml_attr(attr, "subaction") {
            subactions.push(attr.parse_args::<KvArgs>()?);
        }
    }
    let refinements = extract_refinements(&item.attrs, &sysml_name)?;
    let spec_names: Vec<String> = specializes_paths.iter().map(path_to_sysml_string).collect();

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
        let stype = s.action_type.as_ref().map(path_to_sysml_string);
        let stype_tok = quote_opt_str(&stype);
        if let Some(p) = &s.action_type {
            step_checks.push(quote! { ::sysml_dsl::core_contracts::assert_action_core::<#p>(); });
        }
        step_tokens.push(quote! {
            ::sysml_dsl::ir::ActionStep {
                name: ::std::string::String::from(#sname),
                type_name: #stype_tok,
                is_then: true,
            }
        });
    }

    let mut subaction_tokens = Vec::new();
    for sub in &subactions {
        let name = sub.get_str("name").unwrap_or_default();
        let ty = sub.get_path("action");
        if let Some(p) = &ty {
            step_checks.push(quote! { ::sysml_dsl::core_contracts::assert_action_core::<#p>(); });
        }
        // The type's own name, which may differ from the Rust one.
        let ty = match &ty {
            Some(p) => quote!(::std::option::Option::Some(::std::string::String::from(
                <#p as ::sysml_dsl::core_contracts::SysmlActionCore>::SYSML_NAME
            ))),
            None => quote!(::std::option::Option::None),
        };
        let mult = crate::util::quote_opt_mult(
            &sub.get_str("mult")
                .map(|m| crate::util::parse_multiplicity_str(&m)),
        );
        let redefines = quote_vec_str(&sub.get_all_str("redefines"));
        subaction_tokens.push(quote! {
            ::sysml_dsl::ir::ActionUsage {
                name: ::std::string::String::from(#name),
                type_name: #ty,
                multiplicity: #mult,
                redefines: #redefines,
                ..::std::default::Default::default()
            }
        });
    }

    let has_steps = !step_decls.is_empty();
    let ref_tokens = refinements.iter().map(|(c, s)| {
        quote! {
            ::sysml_dsl::ir::RefinementDependency {
                client: ::std::string::String::from(#c),
                supplier: ::std::string::String::from(#s),
            }
        }
    });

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
                    has_initial_start: #has_steps,
                    steps: ::std::vec![#(#step_tokens),*],
                    has_done: #has_steps,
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
        Item::Enum(e) => expand_state_enum(args, e),
        other => Err(syn::Error::new_spanned(
            other,
            "#[sysml::state] can only be applied to a `struct` or `enum`",
        )),
    }
}

fn expand_state_struct(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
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
            specializes_paths.extend(list.paths.into_iter());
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
                let stype = s.action_type.as_ref().map(path_to_sysml_string);
                let stype_tok = quote_opt_str(&stype);
                if let Some(p) = &s.action_type {
                    action_checks
                        .push(quote! { ::sysml_dsl::core_contracts::assert_action_core::<#p>(); });
                }
                quote! {
                    ::sysml_dsl::ir::ActionStep {
                        name: ::std::string::String::from(#sname),
                        type_name: #stype_tok,
                        is_then: true,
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

    let spec_names: Vec<String> = specializes_paths.iter().map(path_to_sysml_string).collect();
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

fn expand_state_enum(args: TokenStream, mut item: ItemEnum) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let tbd_tok = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());
    let subject_ty: Option<Path> = kv.get_path("subject");
    let has_subject = subject_ty.is_some();
    let mut roots = Roots::default();
    roots.add("target", subject_ty.as_ref());

    let mut specializes_paths = Vec::new();
    for attr in &item.attrs {
        if is_sysml_attr(attr, "specializes") {
            let list: PathList = attr.parse_args()?;
            specializes_paths.extend(list.paths.into_iter());
        }
    }
    let spec_names: Vec<String> = specializes_paths.iter().map(path_to_sysml_string).collect();

    let ident = &item.ident;
    let mut state_usage_tokens = Vec::new();
    let mut transition_tokens = Vec::new();
    let mut compile_checks = Vec::new();
    let mut step_match_arms = Vec::new();
    let mut guarded_event_checks = Vec::new();
    let mut dim_checks: Vec<TokenStream> = Vec::new();
    let mut allowed_match_arms = Vec::new();
    let mut name_match_arms = Vec::new();
    let mut initial_variant: Option<Ident> = None;
    let mut initial_sysml_name: Option<String> = None;
    let mut first_sysml_name: Option<String> = None;
    let mut actions = Actions::default();
    let mut runs = Vec::new();
    // The names in the SysML text, which a `#[sysml::name]` can change.
    let mut names = std::collections::BTreeMap::new();
    for v in &item.variants {
        let name = extract_sysml_name_override(&v.attrs)?;
        let name = name.unwrap_or_else(|| lower_first(&v.ident.to_string()));
        names.insert(v.ident.to_string(), name);
    }

    if let Some(subj) = &subject_ty {
        compile_checks.push(quote! { ::sysml_dsl::core_contracts::assert_part_core::<#subj>(); });
    }

    for variant in &mut item.variants {
        let v_ident = variant.ident.clone();
        let v_doc = extract_doc(&variant.attrs);
        let v_doc_tok = quote_opt_str(&v_doc);
        let v_sysml_name = extract_sysml_name_override(&variant.attrs)?
            .unwrap_or_else(|| lower_first(&v_ident.to_string()));

        let mut state_ty: Option<Path> = None;
        let none = quote!(::std::option::Option::None);
        let (mut entry_tok, mut do_tok, mut exit_tok) = (none.clone(), none.clone(), none);
        let mut variant_transitions = Vec::new();
        let v_tbd_tok = crate::tbd::tbd_vec_tokens(&variant.attrs)?;
        if first_sysml_name.is_none() {
            first_sysml_name = Some(v_sysml_name.clone());
        }

        for attr in &variant.attrs {
            if is_sysml_attr(attr, "initial") {
                initial_variant = Some(v_ident.clone());
                initial_sysml_name = Some(v_sysml_name.clone());
            } else if is_sysml_attr(attr, "transition") {
                let t: TransitionArgs = attr.parse_args()?;
                variant_transitions.push(t);
            } else if ["entry", "during", "exit"]
                .iter()
                .any(|n| is_sysml_attr(attr, n))
            {
                let call = ActionCall::parse(
                    &attr.parse_args::<Expr>()?,
                    has_subject,
                    &sysml_name,
                    &roots,
                )?;
                let marker = &call.marker;
                compile_checks.push(quote! {
                    ::sysml_dsl::core_contracts::assert_action_core::<#marker>();
                });
                let (list, usage) = if is_sysml_attr(attr, "entry") {
                    (&mut actions.entry, &mut entry_tok)
                } else if is_sysml_attr(attr, "during") {
                    (&mut actions.during, &mut do_tok)
                } else {
                    (&mut actions.exit, &mut exit_tok)
                };
                if list.iter().any(|(v, _)| *v == v_ident) {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "a state has one action of each kind; call the others from it",
                    ));
                }
                list.push((v_ident.clone(), call.rust));
                let built = call.usage;
                *usage = quote!(::std::option::Option::Some(#built));
            } else if is_sysml_attr(attr, "state_type") {
                let p: Path = attr.parse_args()?;
                state_ty = Some(p);
            }
        }

        let state_ty_str = state_ty.as_ref().map(path_to_sysml_string);
        if let Some(st) = &state_ty {
            compile_checks
                .push(quote! { ::sysml_dsl::core_contracts::assert_state_core::<#st>(); });
        }
        let state_ty_tok = quote_opt_str(&state_ty_str);
        state_usage_tokens.push(quote! {
            ::sysml_dsl::ir::StateUsage {
                name: ::std::string::String::from(#v_sysml_name),
                type_name: #state_ty_tok,
                is_exhibit: false,
                doc: #v_doc_tok,
                entry_action: #entry_tok,
                do_action: #do_tok,
                exit_action: #exit_tok,
                states: ::std::vec![],
                transitions: ::std::vec![],
                tbd: #v_tbd_tok,
                ..::std::default::Default::default()
            }
        });

        name_match_arms.push(quote! {
            #ident::#v_ident => #v_sysml_name,
        });

        let mut allowed_triggers = Vec::new();
        for t in &variant_transitions {
            let mut roots = roots.clone();
            roots.add("payload", t.trigger.as_ref());
            let target_ident = &t.to;
            let target_name = target_ident.to_string();
            let target_sysml = names.get(&target_name).cloned();
            let target_sysml = target_sysml.unwrap_or_else(|| lower_first(&target_name));
            let trigger_str = t.trigger.as_ref().map(path_to_sysml_string);
            let trigger_tok = quote_opt_str(&trigger_str);
            let none = quote!(::std::option::Option::None);
            let (effect_tok, effect_action_tok, effect_rust) = match &t.effect {
                None => (none.clone(), none, None),
                Some(EffectSpec::Name(n)) => (quote_opt_str(&Some(n.clone())), none, None),
                Some(EffectSpec::Call(call)) => {
                    let call = ActionCall::parse(call, has_subject, &sysml_name, &roots)?;
                    let marker = &call.marker;
                    compile_checks.push(quote! {
                        ::sysml_dsl::core_contracts::assert_action_core::<#marker>();
                    });
                    let usage = call.usage;
                    let usage = quote!(::std::option::Option::Some(#usage));
                    (none, usage, Some(call.rust))
                }
            };
            let subject_or_unit = subject_ty.as_ref().map_or(quote!(()), |s| quote!(#s));
            let (timing_tok, timed) = match (&t.after, &t.when) {
                (Some(time), _) => {
                    let ctx = ExprContext::TransitionGuard { has_subject };
                    let time_t = transpile_expr(time, &ctx)?;
                    let (sysml, rust) = (time_t.sysml, time_t.rust);
                    // `1.5 [s]`, `target.bootTime`, `(target.a + target.b) [s]`
                    let sysml = match time {
                        Expr::Lit(ExprLit {
                            lit: Lit::Int(i), ..
                        }) => format!("{i}.0"),
                        Expr::Binary(_) => format!("({sysml})"),
                        _ => sysml,
                    };
                    roots.check_seconds(time, &mut compile_checks);
                    let unit = quote!(::sysml_dsl::core_contracts::seconds_unit(
                        |__sysml_subject: &#subject_or_unit| #rust
                    ));
                    let text = roots.after_text(&sysml, &unit);
                    let tok = quote! {
                        ::std::option::Option::Some(::sysml_dsl::ir::TimedTrigger::new(
                            ::sysml_dsl::ir::TriggerKind::After,
                            #text,
                        ))
                    };
                    (tok, Some(Trigger::After(rust)))
                }
                (_, Some(condition)) => {
                    let ctx = ExprContext::TransitionGuard { has_subject };
                    let c = transpile_expr(condition, &ctx)?;
                    dim_checks.push(crate::units_check::guard_unit_asserts(
                        condition,
                        None,
                        subject_ty.as_ref(),
                    )?);
                    let sysml = roots.text(&c.sysml);
                    let tok = quote! {
                        ::std::option::Option::Some(::sysml_dsl::ir::TimedTrigger::new(
                            ::sysml_dsl::ir::TriggerKind::When,
                            #sysml,
                        ))
                    };
                    (tok, Some(Trigger::When(c.rust)))
                }
                _ => (quote!(::std::option::Option::None), None),
            };
            let is_timed = timed.is_some();
            let tdoc_tok = quote_opt_str(&t.doc);
            let t_tbd_tok = match &t.tbd {
                Some((reason, span)) => crate::tbd::quote_marks(&[crate::tbd::mark_tokens(
                    "Element", reason, None, None, *span,
                )?]),
                None => quote!(::std::vec![]),
            };

            // Compile-time check 1: Target variant MUST exist on `Self`!
            compile_checks.push(quote! {
                let _target_check: #ident = #ident::#target_ident;
            });
            // Compile-time check 2: Trigger type MUST implement `SysmlItemCore`!
            if let Some(trig_path) = &t.trigger {
                compile_checks.push(quote! {
                    ::sysml_dsl::core_contracts::assert_item_core::<#trig_path>();
                });
            }

            let (guard_sysml, guard_rust_opt) = match &t.guard {
                None => (None, None),
                Some(GuardSpec::RawString(s)) => (Some(s.clone()), None),
                Some(GuardSpec::NativeExpr(expr)) => {
                    let ctx = ExprContext::TransitionGuard { has_subject };
                    let transpiled = transpile_expr(expr, &ctx)?;
                    dim_checks.push(crate::units_check::guard_unit_asserts(
                        expr,
                        t.trigger.as_ref(),
                        subject_ty.as_ref(),
                    )?);
                    (Some(transpiled.sysml), Some(transpiled.rust))
                }
            };
            let guard_tok = match &guard_sysml {
                Some(guard) => {
                    let guard = roots.text(guard);
                    quote!(::std::option::Option::Some(#guard))
                }
                None => quote!(::std::option::Option::None),
            };

            runs.push(RunTransition {
                from: v_ident.clone(),
                to: target_ident.clone(),
                trigger: match (timed, &t.trigger) {
                    (Some(timed), _) => timed,
                    (None, Some(item)) => Trigger::Event(item.clone()),
                    (None, None) => Trigger::When(quote!(true)),
                },
                guard: guard_rust_opt.clone(),
                effect: effect_rust.clone(),
            });

            // `payload` is what guards and effects call the event.
            let reads_event = guard_rust_opt.is_some() || effect_rust.is_some();
            let payload_name_tok = if reads_event && t.trigger.is_some() {
                quote!(::std::option::Option::Some(::std::string::String::from(
                    "payload"
                )))
            } else {
                quote!(::std::option::Option::None)
            };

            let name_tok = quote_opt_str(&t.name);
            transition_tokens.push(quote! {
                ::sysml_dsl::ir::Transition {
                    name: #name_tok,
                    source: ::std::string::String::from(#v_sysml_name),
                    trigger: #trigger_tok,
                    trigger_payload_name: #payload_name_tok,
                    guard: #guard_tok,
                    timing: #timing_tok,
                    effect: #effect_tok,
                    effect_action: #effect_action_tok,
                    target: ::std::string::String::from(#target_sysml),
                    doc: #tdoc_tok,
                    tbd: #t_tbd_tok,
                }
            });

            if is_timed {
                continue; // no event: only `Machine::advance` takes it
            }
            let trig_key = trigger_str.unwrap_or_else(|| "auto".to_string());
            if !allowed_triggers.contains(&trig_key) {
                allowed_triggers.push(trig_key.clone());
            }

            if guard_rust_opt.is_none() {
                step_match_arms.push(quote! {
                    (#ident::#v_ident, #trig_key) => {
                        *self = #ident::#target_ident;
                        ::core::result::Result::Ok(*self)
                    }
                });
            }

            // Generate typed payload + guard dispatch arm for `step_event` / `step_with`
            if let Some(trig_path) = &t.trigger {
                if let Some(guard_expr) = &guard_rust_opt {
                    guarded_event_checks.push(quote! {
                        if *self == #ident::#v_ident {
                            if let ::core::option::Option::Some(__sysml_event) =
                                (__any_event as &dyn ::core::any::Any).downcast_ref::<#trig_path>()
                            {
                                if #guard_expr {
                                    *self = #ident::#target_ident;
                                    return ::core::result::Result::Ok(*self);
                                }
                            }
                        }
                    });
                } else {
                    guarded_event_checks.push(quote! {
                        if *self == #ident::#v_ident {
                            if (__any_event as &dyn ::core::any::Any).is::<#trig_path>() {
                                *self = #ident::#target_ident;
                                return ::core::result::Result::Ok(*self);
                            }
                        }
                    });
                }
            }
        }

        allowed_match_arms.push(quote! {
            #ident::#v_ident => ::std::vec![#(::std::string::String::from(#allowed_triggers)),*],
        });

        variant.attrs = strip_sysml_attrs(std::mem::take(&mut variant.attrs));
        variant.attrs.retain(|a| !is_sysml_attr(a, "state_type"));
    }

    let initial_variant =
        initial_variant.or_else(|| item.variants.first().map(|v| v.ident.clone()));
    let machine_impl = initial_variant
        .as_ref()
        .map(|init| machine::implement(&item.ident, subject_ty.as_ref(), init, &actions, &runs));
    let initial_fn = if let Some(init) = initial_variant {
        quote! {
            pub fn initial_state() -> Self {
                Self::#init
            }
        }
    } else {
        quote!()
    };

    let (step_methods, typed_step_fn) = if is_no_std {
        let step_methods = quote! {
            /// Returns the list of legal trigger names from the current state (host reflection only).
            #rcfg
            pub fn allowed_triggers(&self) -> ::std::vec::Vec<::std::string::String> {
                match self {
                    #(#allowed_match_arms)*
                }
            }

            /// Executes an unguarded transition by static trigger name (`#![no_std]` zero-alloc).
            pub fn step(&mut self, trigger: &'static str) -> ::core::result::Result<Self, ::sysml_dsl::core_contracts::NoStdTransitionError> {
                match (*self, trigger) {
                    #(#step_match_arms)*
                    _ => ::core::result::Result::Err(::sysml_dsl::core_contracts::NoStdTransitionError {
                        state_machine: #sysml_name,
                        from: self.sysml_state_name(),
                        event: trigger,
                    }),
                }
            }

            /// Executes an unguarded strongly typed transition using a `SysmlItemCore` trigger type.
            pub fn step_on<T: ::sysml_dsl::core_contracts::SysmlItemCore>(&mut self) -> ::core::result::Result<Self, ::sysml_dsl::core_contracts::NoStdTransitionError> {
                self.step(<T as ::sysml_dsl::core_contracts::SysmlItemCore>::SYSML_NAME)
            }
        };
        let typed_step_fn = if let Some(subj) = &subject_ty {
            quote! {
                /// Evaluates typed trigger payload and compiled SysML v2 transition guards
                /// against both `event` and `subject` (`#![no_std]` zero-alloc).
                pub fn step_with<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                    &mut self,
                    __any_event: &E,
                    __sysml_subject: &#subj,
                ) -> ::core::result::Result<Self, ::sysml_dsl::core_contracts::NoStdTransitionError> {
                    let _ = __sysml_subject;
                    #(#guarded_event_checks)*
                    ::core::result::Result::Err(::sysml_dsl::core_contracts::NoStdTransitionError {
                        state_machine: #sysml_name,
                        from: self.sysml_state_name(),
                        event: <E as ::sysml_dsl::core_contracts::SysmlItemCore>::SYSML_NAME,
                    })
                }

                /// Like `step_with`, but an event that matches no transition (wrong trigger, or
                /// every guard false) is the normal SysML no-op `StepOutcome::Ignored`, not an error.
                pub fn dispatch_with<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                    &mut self,
                    event: &E,
                    subject: &#subj,
                ) -> ::sysml_dsl::core_contracts::StepOutcome<Self> {
                    match self.step_with(event, subject) {
                        ::core::result::Result::Ok(s) => ::sysml_dsl::core_contracts::StepOutcome::Moved(s),
                        ::core::result::Result::Err(_) => ::sysml_dsl::core_contracts::StepOutcome::Ignored,
                    }
                }
            }
        } else {
            quote! {
                /// Evaluates typed trigger payload and compiled SysML v2 transition guards (`#![no_std]` zero-alloc).
                pub fn step_event<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                    &mut self,
                    __any_event: &E,
                ) -> ::core::result::Result<Self, ::sysml_dsl::core_contracts::NoStdTransitionError> {
                    #(#guarded_event_checks)*
                    ::core::result::Result::Err(::sysml_dsl::core_contracts::NoStdTransitionError {
                        state_machine: #sysml_name,
                        from: self.sysml_state_name(),
                        event: <E as ::sysml_dsl::core_contracts::SysmlItemCore>::SYSML_NAME,
                    })
                }

                /// Like `step_event`, but an event that matches no transition (wrong trigger, or
                /// every guard false) is the normal SysML no-op `StepOutcome::Ignored`, not an error.
                pub fn dispatch_event<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                    &mut self,
                    event: &E,
                ) -> ::sysml_dsl::core_contracts::StepOutcome<Self> {
                    match self.step_event(event) {
                        ::core::result::Result::Ok(s) => ::sysml_dsl::core_contracts::StepOutcome::Moved(s),
                        ::core::result::Result::Err(_) => ::sysml_dsl::core_contracts::StepOutcome::Ignored,
                    }
                }
            }
        };
        (step_methods, typed_step_fn)
    } else {
        let step_methods = quote! {
            /// Returns the list of legal trigger names from the current state.
            pub fn allowed_triggers(&self) -> ::std::vec::Vec<::std::string::String> {
                match self {
                    #(#allowed_match_arms)*
                }
            }

            /// Executes an unguarded transition by trigger name (or `"auto"` for unconditional
            /// transitions), returning `Err(TransitionError)` if the transition is illegal.
            pub fn step(&mut self, trigger: &str) -> ::std::result::Result<Self, ::sysml_dsl::ir::TransitionError> {
                match (*self, trigger) {
                    #(#step_match_arms)*
                    _ => ::std::result::Result::Err(::sysml_dsl::ir::TransitionError {
                        state_machine: ::std::string::String::from(#sysml_name),
                        from: ::std::string::String::from(self.sysml_state_name()),
                        trigger: ::std::string::String::from(trigger),
                        allowed_triggers: self.allowed_triggers(),
                    }),
                }
            }

            /// Executes an unguarded strongly typed transition using a `SysmlItemCore` trigger type.
            pub fn step_on<T: ::sysml_dsl::core_contracts::SysmlItemCore>(&mut self) -> ::std::result::Result<Self, ::sysml_dsl::ir::TransitionError> {
                self.step(<T as ::sysml_dsl::core_contracts::SysmlItemCore>::SYSML_NAME)
            }
        };
        let typed_step_fn = if let Some(subj) = &subject_ty {
            quote! {
                /// Evaluates typed trigger payload and compiled SysML v2 transition guards
                /// against both `event` and `subject`, advancing the state machine atomically.
                /// Moves the state only: `Machine` also runs the actions and the timed transitions.
                pub fn step_with<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                    &mut self,
                    __any_event: &E,
                    __sysml_subject: &#subj,
                ) -> ::std::result::Result<Self, ::sysml_dsl::ir::TransitionError> {
                    let _ = __sysml_subject;
                    #(#guarded_event_checks)*
                    ::std::result::Result::Err(::sysml_dsl::ir::TransitionError {
                        state_machine: ::std::string::String::from(#sysml_name),
                        from: ::std::string::String::from(self.sysml_state_name()),
                        trigger: ::std::string::String::from(<E as ::sysml_dsl::core_contracts::SysmlItemCore>::SYSML_NAME),
                        allowed_triggers: self.allowed_triggers(),
                    })
                }

                /// Like `step_with`, but an event that matches no transition (wrong trigger, or
                /// every guard false) is the normal SysML no-op `StepOutcome::Ignored`, not an error.
                pub fn dispatch_with<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                    &mut self,
                    event: &E,
                    subject: &#subj,
                ) -> ::sysml_dsl::core_contracts::StepOutcome<Self> {
                    match self.step_with(event, subject) {
                        ::std::result::Result::Ok(s) => ::sysml_dsl::core_contracts::StepOutcome::Moved(s),
                        ::std::result::Result::Err(_) => ::sysml_dsl::core_contracts::StepOutcome::Ignored,
                    }
                }
            }
        } else {
            quote! {
                /// Evaluates typed trigger payload and compiled SysML v2 transition guards,
                /// advancing the state machine atomically.
                pub fn step_event<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                    &mut self,
                    __any_event: &E,
                ) -> ::std::result::Result<Self, ::sysml_dsl::ir::TransitionError> {
                    #(#guarded_event_checks)*
                    ::std::result::Result::Err(::sysml_dsl::ir::TransitionError {
                        state_machine: ::std::string::String::from(#sysml_name),
                        from: ::std::string::String::from(self.sysml_state_name()),
                        trigger: ::std::string::String::from(<E as ::sysml_dsl::core_contracts::SysmlItemCore>::SYSML_NAME),
                        allowed_triggers: self.allowed_triggers(),
                    })
                }

                /// Like `step_event`, but an event that matches no transition (wrong trigger, or
                /// every guard false) is the normal SysML no-op `StepOutcome::Ignored`, not an error.
                pub fn dispatch_event<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                    &mut self,
                    event: &E,
                ) -> ::sysml_dsl::core_contracts::StepOutcome<Self> {
                    match self.step_event(event) {
                        ::std::result::Result::Ok(s) => ::sysml_dsl::core_contracts::StepOutcome::Moved(s),
                        ::std::result::Result::Err(_) => ::sysml_dsl::core_contracts::StepOutcome::Ignored,
                    }
                }
            }
        };
        (step_methods, typed_step_fn)
    };

    let spec_impls = specializes_paths.iter().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_state_core::<#base>(); };
        }
    });

    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);
    // Same rule as `initial_state()`: the `#[sysml::initial]` variant, else the first one.
    let stated = !kv.has_flag("unstated_start");
    let initial_state_tok =
        quote_opt_str(&initial_sysml_name.or(first_sysml_name).filter(|_| stated));
    let subject_type_str = subject_ty.as_ref().map(path_to_sysml_string);
    let subject_type_tok = quote_opt_str(&subject_type_str);

    Ok(quote! {
        #item

        impl #ident {
            #initial_fn

            /// Returns the SysML v2 state name of the current variant.
            pub fn sysml_state_name(&self) -> &'static str {
                match self {
                    #(#name_match_arms)*
                }
            }

            #step_methods

            #typed_step_fn
        }

        #machine_impl

        impl ::sysml_dsl::core_contracts::SysmlStateCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlState for #ident {
            fn state_def() -> ::sysml_dsl::ir::StateDef {
                ::sysml_dsl::ir::StateDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: false,
                    doc: #doc_tok,
                    specializes: #spec_tok,
                    is_parallel: false,
                    subject_type: #subject_type_tok,
                    initial_state: #initial_state_tok,
                    entry_action: ::std::option::Option::None,
                    do_action: ::std::option::Option::None,
                    exit_action: ::std::option::Option::None,
                    states: ::std::vec![#(#state_usage_tokens),*],
                    transitions: ::std::vec![#(#transition_tokens),*],
                    tbd: #tbd_tok,
                }
            }
        }

        const _: fn() = || {
            #(#compile_checks)*
        };

        #(#dim_checks)*

        #(#spec_impls)*
    })
}

fn lower_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_ascii_lowercase().to_string() + chars.as_str(),
    }
}
