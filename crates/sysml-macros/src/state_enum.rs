//! `#[sysml::state]` on an `enum`: a state machine that is both a SysML `state def` with its
//! transitions and Rust code that runs. `rustc` checks that each target is a state (`to = X`) and
//! that each trigger is an item.

mod args;
mod steps;

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Attribute, Expr, ExprLit, Ident, ItemEnum, Lit, Path, Variant};

use crate::expr_transpile::{transpile_expr, ExprContext};
use crate::field_names::Roots;
use crate::machine::{self, ActionCall, Actions, RunTransition, Trigger};
use crate::one_unit;
use crate::util::{
    ensure_derives, extract_doc, extract_sysml_name_override, has_no_std_mode, is_sysml_attr,
    lower_first, quote_opt_str, quote_vec_str, reflect_cfg, specialized, strip_sysml_attrs, KvArgs,
    RefName,
};
use args::{EffectSpec, GuardSpec, TransitionArgs};

/// What is known of the machine before its states are read.
struct Machine {
    ident: Ident,
    sysml_name: String,
    /// The part whose attributes the guards and actions use.
    subject: Option<Path>,
    roots: Roots,
    /// The state names in the SysML text, which a `#[sysml::name]` can change.
    names: BTreeMap<String, String>,
}

/// What the states and transitions turn into.
#[derive(Default)]
struct Out {
    states: Vec<TokenStream>,
    transitions: Vec<TokenStream>,
    checks: Vec<TokenStream>,
    actions: Actions,
    runs: Vec<RunTransition>,
    arms: steps::Arms,
}

/// Takes our own attributes off, so that `rustc` sees a plain `enum`.
fn strip(item: &mut ItemEnum) {
    for variant in &mut item.variants {
        variant.attrs = strip_sysml_attrs(std::mem::take(&mut variant.attrs));
        variant.attrs.retain(|a| !is_sysml_attr(a, "state_type"));
    }
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let of_a_state = [
        "fmt::Debug",
        "clone::Clone",
        "marker::Copy",
        "cmp::PartialEq",
        "cmp::Eq",
    ];
    ensure_derives(&mut item.attrs, &of_a_state);
}

pub fn expand(args: TokenStream, mut item: ItemEnum) -> syn::Result<TokenStream> {
    let kv: KvArgs = syn::parse2(args)?;
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let tbd = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    let machine = Machine::new(&kv, &item)?;
    let bases = specialized(&item.attrs)?;

    let mut out = Out::default();
    if let Some(subject) = &machine.subject {
        out.checks
            .push(quote! { ::sysml_dsl::core_contracts::assert_part_core::<#subject>(); });
    }
    for variant in &item.variants {
        machine.state(variant, &mut out)?;
    }

    let item_doc = quote_opt_str(&extract_doc(&item.attrs));
    let initial = initial_state(&item);
    strip(&mut item);

    let (ident, sysml_name) = (&machine.ident, &machine.sysml_name);
    let subject = machine.subject.as_ref();
    let start = initial.as_ref().map(|init| machine.start(init, &out));
    let states = item.variants.iter().map(|v| &v.ident);
    let state_names = states.clone().map(|s| machine.name_of(s));
    let steps = steps::methods(&out.arms, sysml_name, subject, is_no_std, &rcfg);
    let stated_start = initial.filter(|_| !kv.has_flag("unstated_start"));
    let stated_start = quote_opt_str(&stated_start.map(|init| machine.name_of(&init)));
    let state_def = machine.state_def(&out, item_doc, &bases, stated_start, tbd);
    let checks = &out.checks;
    Ok(quote! {
        #item

        impl #ident {
            /// Returns the SysML v2 state name of the current variant.
            pub fn sysml_state_name(&self) -> &'static str {
                match self {
                    #(#ident::#states => #state_names,)*
                }
            }

            #steps
        }

        #start

        impl ::sysml_dsl::core_contracts::SysmlStateCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        #state_def

        const _: fn() = || {
            #(#checks)*
        };

        #(
            impl ::sysml_dsl::core_contracts::Specializes<#bases> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_state_core::<#bases>(); };
        )*
    })
}

/// The `#[sysml::initial]` state, else the first one.
fn initial_state(item: &ItemEnum) -> Option<Ident> {
    let is_marked = |v: &&Variant| v.attrs.iter().any(|a| is_sysml_attr(a, "initial"));
    let marked = item.variants.iter().rev().find(is_marked);
    marked.or(item.variants.first()).map(|v| v.ident.clone())
}

/// The three actions of a state, as tokens of the model.
struct StateActions {
    entry: TokenStream,
    during: TokenStream,
    exit: TokenStream,
}

/// The effect of a transition, for the model and for the code that runs.
struct Effect {
    model: TokenStream,
    /// The effect in the model, by name.
    model_name: TokenStream,
    rust: Option<TokenStream>,
}

impl Machine {
    fn new(kv: &KvArgs, item: &ItemEnum) -> syn::Result<Self> {
        let sysml_name = extract_sysml_name_override(&item.attrs)?
            .or_else(|| kv.get_str("name"))
            .unwrap_or_else(|| item.ident.to_string());
        let subject = kv.get_path("subject");
        let mut roots = Roots::default();
        roots.add("target", subject.as_ref());
        let mut names = BTreeMap::new();
        for v in &item.variants {
            let name = extract_sysml_name_override(&v.attrs)?;
            let name = name.unwrap_or_else(|| lower_first(&v.ident.to_string()));
            names.insert(v.ident.to_string(), name);
        }
        Ok(Self {
            ident: item.ident.clone(),
            sysml_name,
            subject,
            roots,
            names,
        })
    }

    /// Where the machine starts, and how it runs from there.
    fn start(&self, init: &Ident, out: &Out) -> TokenStream {
        let (ident, subject) = (&self.ident, self.subject.as_ref());
        let runs = machine::implement(ident, subject, init, &out.actions, &out.runs);
        quote! {
            impl #ident {
                pub fn initial_state() -> Self {
                    Self::#init
                }
            }

            #runs
        }
    }

    fn name_of(&self, state: &Ident) -> String {
        let state = state.to_string();
        let name = self.names.get(&state).cloned();
        name.unwrap_or_else(|| lower_first(&state))
    }

    /// Guards and conditions are written over the subject and the event.
    fn context(&self) -> ExprContext<'static> {
        ExprContext::TransitionGuard {
            has_subject: self.subject.is_some(),
        }
    }

    /// A call of a `#[sysml::action] fn`; `rustc` checks that it is one.
    fn call(
        &self,
        call: &Expr,
        roots: &Roots,
        taken: &mut BTreeSet<String>,
        out: &mut Out,
    ) -> syn::Result<ActionCall> {
        let has_subject = self.subject.is_some();
        let call = ActionCall::parse(call, has_subject, &self.sysml_name, roots, taken)?;
        let marker = &call.marker;
        out.checks.push(quote! {
            ::sysml_dsl::core_contracts::assert_action_core::<#marker>();
        });
        Ok(call)
    }

    /// Reads one state with its transitions.
    fn state(&self, variant: &Variant, out: &mut Out) -> syn::Result<()> {
        let state = &variant.ident;
        let name = self.name_of(state);
        let doc = quote_opt_str(&extract_doc(&variant.attrs));
        let tbd = crate::tbd::tbd_vec_tokens(&variant.attrs)?;
        let mut state_type: Option<Path> = None;
        let mut transitions: Vec<TransitionArgs> = Vec::new();
        for attr in &variant.attrs {
            if is_sysml_attr(attr, "transition") {
                transitions.push(attr.parse_args()?);
            } else if is_sysml_attr(attr, "state_type") {
                state_type = Some(attr.parse_args()?);
            }
        }
        let StateActions {
            entry,
            during,
            exit,
        } = self.actions(state, &variant.attrs, out)?;
        if let Some(ty) = &state_type {
            out.checks
                .push(quote! { ::sysml_dsl::core_contracts::assert_state_core::<#ty>(); });
        }
        let type_name = quote_opt_str(&state_type.as_ref().map(RefName::of));
        out.states.push(quote! {
            ::sysml_dsl::ir::StateUsage {
                name: ::std::string::String::from(#name),
                type_name: #type_name,
                is_exhibit: false,
                doc: #doc,
                entry_action: #entry,
                do_action: #during,
                exit_action: #exit,
                states: ::std::vec![],
                transitions: ::std::vec![],
                tbd: #tbd,
                ..::std::default::Default::default()
            }
        });

        let mut triggers = Vec::new();
        for t in &transitions {
            self.transition(state, t, &mut triggers, out)?;
        }
        out.arms.allowed(&self.ident, state, &triggers);
        Ok(())
    }

    /// `#[sysml::entry(...)]`, `during` and `exit` of a state.
    fn actions(
        &self,
        state: &Ident,
        attrs: &[Attribute],
        out: &mut Out,
    ) -> syn::Result<StateActions> {
        let none = quote!(::std::option::Option::None);
        let mut usages = StateActions {
            entry: none.clone(),
            during: none.clone(),
            exit: none,
        };
        // In the order of the SysML, which numbers a second use of the same action.
        let mut taken = BTreeSet::new();
        let written = ["entry", "during", "exit"].into_iter().flat_map(|kind| {
            let of_kind = attrs.iter().filter(move |a| is_sysml_attr(a, kind));
            of_kind.map(move |attr| (kind, attr))
        });
        for (kind, attr) in written {
            let call = self.call(&attr.parse_args()?, &self.roots, &mut taken, out)?;
            let (list, usage) = match kind {
                "entry" => (&mut out.actions.entry, &mut usages.entry),
                "during" => (&mut out.actions.during, &mut usages.during),
                _ => (&mut out.actions.exit, &mut usages.exit),
            };
            if list.iter().any(|(s, _)| s == state) {
                return Err(syn::Error::new_spanned(
                    attr,
                    "a state has one action of each kind; call the others from it",
                ));
            }
            list.push((state.clone(), call.rust));
            let built = call.usage;
            *usage = quote!(::std::option::Option::Some(#built));
        }
        Ok(usages)
    }

    /// Reads one transition out of the state `from`. `triggers` are the names of the events that
    /// the state reacts to.
    fn transition(
        &self,
        from: &Ident,
        t: &TransitionArgs,
        triggers: &mut Vec<String>,
        out: &mut Out,
    ) -> syn::Result<()> {
        let mut roots = self.roots.clone();
        roots.add("payload", t.trigger.as_ref());
        let effect = self.effect(t, &roots, out)?;
        let (timing, timed) = self.timing(t, &roots)?;
        let (ident, to) = (&self.ident, &t.to);
        out.checks.push(quote! {
            let _target_check: #ident = #ident::#to;
        });
        if let Some(trigger) = &t.trigger {
            out.checks
                .push(quote! { ::sysml_dsl::core_contracts::assert_item_core::<#trigger>(); });
        }
        let (guard, guard_rust) = self.guard(t, &roots)?;
        // `payload` is what guards and effects call the event.
        let reads_event = guard_rust.is_some() || effect.rust.is_some();
        let payload_name = (reads_event && t.trigger.is_some()).then(|| "payload".to_string());
        let trigger_name = t.trigger.as_ref().map(crate::util::path_to_sysml_string);
        self.push_model(
            from,
            t,
            [guard, timing, effect.model_name, effect.model],
            &payload_name,
            out,
        )?;

        let is_timed = timed.is_some();
        out.runs.push(RunTransition {
            from: from.clone(),
            to: to.clone(),
            trigger: match (timed, &t.trigger) {
                (Some(timed), _) => timed,
                (None, Some(item)) => Trigger::Event(item.clone()),
                (None, None) => Trigger::When(quote!(true)),
            },
            guard: guard_rust.clone(),
            effect: effect.rust,
        });
        if is_timed {
            return Ok(()); // no event: only `Machine::advance` takes it
        }
        let key = trigger_name.unwrap_or_else(|| "auto".to_string());
        if guard_rust.is_none() {
            out.arms.by_name(ident, from, to, &key);
        }
        if let Some(event) = &t.trigger {
            out.arms
                .by_event(ident, from, to, event, guard_rust.as_ref());
        }
        if !triggers.contains(&key) {
            triggers.push(key);
        }
        Ok(())
    }

    fn push_model(
        &self,
        from: &Ident,
        t: &TransitionArgs,
        [guard, timing, effect, effect_action]: [TokenStream; 4],
        payload_name: &Option<String>,
        out: &mut Out,
    ) -> syn::Result<()> {
        let name = quote_opt_str(&t.name);
        let (source, target) = (self.name_of(from), self.name_of(&t.to));
        let trigger = quote_opt_str(&t.trigger.as_ref().map(RefName::of));
        let payload_name = quote_opt_str(payload_name);
        let doc = quote_opt_str(&t.doc);
        let tbd = match &t.tbd {
            Some((reason, span)) => {
                let mark = crate::tbd::mark_tokens("Element", reason, None, None, *span)?;
                crate::tbd::quote_marks(&[mark])
            }
            None => quote!(::std::vec![]),
        };
        out.transitions.push(quote! {
            ::sysml_dsl::ir::Transition {
                name: #name,
                source: ::std::string::String::from(#source),
                trigger: #trigger,
                trigger_payload_name: #payload_name,
                guard: #guard,
                timing: #timing,
                effect: #effect,
                effect_action: #effect_action,
                target: ::std::string::String::from(#target),
                doc: #doc,
                tbd: #tbd,
            }
        });
        Ok(())
    }

    fn effect(&self, t: &TransitionArgs, roots: &Roots, out: &mut Out) -> syn::Result<Effect> {
        let none = quote!(::std::option::Option::None);
        let mut effect = Effect {
            model: none.clone(),
            model_name: none,
            rust: None,
        };
        match &t.effect {
            None => {}
            Some(EffectSpec::Name(name)) => effect.model_name = quote_opt_str(&Some(name.clone())),
            Some(EffectSpec::Call(call)) => {
                let call = self.call(call, roots, &mut BTreeSet::new(), out)?;
                let usage = call.usage;
                effect.model = quote!(::std::option::Option::Some(#usage));
                effect.rust = Some(call.rust);
            }
        }
        Ok(effect)
    }

    /// `after = seconds` and `when = condition`: the text for the model, and what the machine
    /// waits for.
    fn timing(
        &self,
        t: &TransitionArgs,
        roots: &Roots,
    ) -> syn::Result<(TokenStream, Option<Trigger>)> {
        let trigger = |kind: TokenStream, text: TokenStream| {
            quote! {
                ::std::option::Option::Some(::sysml_dsl::ir::TimedTrigger::new(
                    ::sysml_dsl::ir::TriggerKind::#kind,
                    #text,
                ))
            }
        };
        if let Some(time) = &t.after {
            let (marked, unit) = one_unit::time(time, roots)?;
            let (inner, how) = one_unit::marked(&marked);
            let read = transpile_expr(inner, &self.context())?;
            let (sysml, rust) = (read.sysml, one_unit::in_unit(read.rust, how));
            // `1.5 [s]`, `target.bootTime`, `(target.a + target.b) [s]`
            let sysml = match time {
                Expr::Lit(ExprLit {
                    lit: Lit::Int(i), ..
                }) => format!("{i}.0"),
                Expr::Binary(_) => format!("({sysml})"),
                _ => sysml,
            };
            let subject = self.subject.as_ref().map_or(quote!(()), |s| quote!(#s));
            let unit = quote!(::sysml_dsl::core_contracts::time_unit(
                |__sysml_subject: &#subject| #rust,
                #unit,
            ));
            let text = roots.after_text(&sysml, &unit);
            return Ok((trigger(quote!(After), text), Some(Trigger::After(rust))));
        }
        if let Some(condition) = &t.when {
            let read = transpile_expr(&one_unit::formula(condition, roots)?, &self.context())?;
            let text = roots.text(&read.sysml);
            return Ok((trigger(quote!(When), text), Some(Trigger::When(read.rust))));
        }
        Ok((quote!(::std::option::Option::None), None))
    }

    /// The guard as SysML text, and as Rust if it was written in Rust.
    fn guard(
        &self,
        t: &TransitionArgs,
        roots: &Roots,
    ) -> syn::Result<(TokenStream, Option<TokenStream>)> {
        let (sysml, rust) = match &t.guard {
            None => return Ok((quote!(::std::option::Option::None), None)),
            Some(GuardSpec::RawString(s)) => (s.clone(), None),
            Some(GuardSpec::NativeExpr(expr)) => {
                let read = transpile_expr(&one_unit::formula(expr, roots)?, &self.context())?;
                (read.sysml, Some(read.rust))
            }
        };
        let guard = roots.formula(&sysml);
        Ok((quote!(::std::option::Option::Some(#guard)), rust))
    }

    fn state_def(
        &self,
        out: &Out,
        doc: TokenStream,
        bases: &[Path],
        initial: TokenStream,
        tbd: TokenStream,
    ) -> TokenStream {
        let (ident, sysml_name) = (&self.ident, &self.sysml_name);
        let bases: Vec<RefName> = bases.iter().map(RefName::of).collect();
        let bases = quote_vec_str(&bases);
        let subject = quote_opt_str(&self.subject.as_ref().map(RefName::of));
        let (states, transitions) = (&out.states, &out.transitions);
        quote! {
            impl ::sysml_dsl::ir::SysmlState for #ident {
                fn state_def() -> ::sysml_dsl::ir::StateDef {
                    ::sysml_dsl::ir::StateDef {
                        name: ::std::string::String::from(#sysml_name),
                        is_abstract: false,
                        doc: #doc,
                        specializes: #bases,
                        is_parallel: false,
                        subject_type: #subject,
                        initial_state: #initial,
                        entry_action: ::std::option::Option::None,
                        do_action: ::std::option::Option::None,
                        exit_action: ::std::option::Option::None,
                        states: ::std::vec![#(#states),*],
                        transitions: ::std::vec![#(#transitions),*],
                        tbd: #tbd,
                    }
                }
            }
        }
    }
}
