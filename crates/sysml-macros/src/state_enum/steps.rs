//! The methods that move a state by hand: `step`, `step_on`, `step_event` / `step_with` and
//! `dispatch_event` / `dispatch_with`. They change the state only; `Machine` also runs the
//! actions and the timed transitions.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Ident, Path};

/// The arms of the generated methods, one or more for each transition that an event can cause.
#[derive(Default)]
pub struct Arms {
    allowed: Vec<TokenStream>,
    by_name: Vec<TokenStream>,
    by_event: Vec<TokenStream>,
}

impl Arms {
    pub fn allowed(&mut self, ident: &Ident, state: &Ident, triggers: &[String]) {
        self.allowed.push(quote! {
            #ident::#state => ::std::vec![#(::std::string::String::from(#triggers)),*],
        });
    }

    /// An unguarded transition can be taken by the name of its trigger.
    pub fn by_name(&mut self, ident: &Ident, from: &Ident, to: &Ident, trigger: &str) {
        self.by_name.push(quote! {
            (#ident::#from, #trigger) => {
                *self = #ident::#to;
                ::core::result::Result::Ok(*self)
            }
        });
    }

    /// The transition for an event object, with its guard.
    pub fn by_event(
        &mut self,
        ident: &Ident,
        from: &Ident,
        to: &Ident,
        event: &Path,
        guard: Option<&TokenStream>,
    ) {
        self.by_event.push(match guard {
            Some(guard) => quote! {
                if *self == #ident::#from {
                    if let ::core::option::Option::Some(__sysml_event) =
                        (__any_event as &dyn ::core::any::Any).downcast_ref::<#event>()
                    {
                        if #guard {
                            *self = #ident::#to;
                            return ::core::result::Result::Ok(*self);
                        }
                    }
                }
            },
            None => quote! {
                if *self == #ident::#from {
                    if (__any_event as &dyn ::core::any::Any).is::<#event>() {
                        *self = #ident::#to;
                        return ::core::result::Result::Ok(*self);
                    }
                }
            },
        });
    }
}

/// How a refused step is reported: with owned text, or without memory allocation (`no_std`).
struct Refusal {
    is_no_std: bool,
    error: TokenStream,
}

impl Refusal {
    fn new(is_no_std: bool) -> Self {
        let error = match is_no_std {
            true => quote!(::sysml_dsl::core_contracts::NoStdTransitionError),
            false => quote!(::sysml_dsl::ir::TransitionError),
        };
        Self { is_no_std, error }
    }

    fn of(&self, sysml_name: &str, trigger: TokenStream) -> TokenStream {
        let error = &self.error;
        let fields = match self.is_no_std {
            true => quote! {
                state_machine: #sysml_name,
                from: self.sysml_state_name(),
                event: #trigger,
            },
            false => quote! {
                state_machine: ::std::string::String::from(#sysml_name),
                from: ::std::string::String::from(self.sysml_state_name()),
                trigger: ::std::string::String::from(#trigger),
                allowed_triggers: self.allowed_triggers(),
            },
        };
        quote!(::core::result::Result::Err(#error { #fields }))
    }
}

/// `rcfg` is the condition under which the model, and with it the names, is compiled.
pub fn methods(
    arms: &Arms,
    sysml_name: &str,
    subject: Option<&Path>,
    is_no_std: bool,
    rcfg: &TokenStream,
) -> TokenStream {
    let refusal = Refusal::new(is_no_std);
    let error = &refusal.error;
    let refuse = refusal.of(sysml_name, quote!(trigger));
    let name = match is_no_std {
        true => quote!(&'static str),
        false => quote!(&str),
    };
    let (allowed, by_name) = (&arms.allowed, &arms.by_name);
    let by_event = event_methods(arms, sysml_name, subject, &refusal);
    quote! {
        /// Returns the list of legal trigger names from the current state.
        #rcfg
        pub fn allowed_triggers(&self) -> ::std::vec::Vec<::std::string::String> {
            match self {
                #(#allowed)*
            }
        }

        /// Executes an unguarded transition by trigger name (or `"auto"` for unconditional
        /// transitions), returning `Err` if the transition is illegal.
        pub fn step(&mut self, trigger: #name) -> ::core::result::Result<Self, #error> {
            match (*self, trigger) {
                #(#by_name)*
                _ => #refuse,
            }
        }

        /// Executes an unguarded strongly typed transition using a `SysmlItemCore` trigger type.
        pub fn step_on<T: ::sysml_dsl::core_contracts::SysmlItemCore>(&mut self) -> ::core::result::Result<Self, #error> {
            self.step(<T as ::sysml_dsl::core_contracts::SysmlItemCore>::SYSML_NAME)
        }

        #by_event
    }
}

fn event_methods(
    arms: &Arms,
    sysml_name: &str,
    subject: Option<&Path>,
    refusal: &Refusal,
) -> TokenStream {
    let error = &refusal.error;
    let event_name = quote!(<E as ::sysml_dsl::core_contracts::SysmlItemCore>::SYSML_NAME);
    let refuse = refusal.of(sysml_name, event_name);
    let by_event = &arms.by_event;
    let Some(subject) = subject else {
        return quote! {
            /// Evaluates typed trigger payload and compiled SysML v2 transition guards,
            /// advancing the state machine atomically.
            pub fn step_event<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
                &mut self,
                __any_event: &E,
            ) -> ::core::result::Result<Self, #error> {
                #(#by_event)*
                #refuse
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
        };
    };
    quote! {
        /// Evaluates typed trigger payload and compiled SysML v2 transition guards
        /// against both `event` and `subject`, advancing the state machine atomically.
        /// Moves the state only: `Machine` also runs the actions and the timed transitions.
        pub fn step_with<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
            &mut self,
            __any_event: &E,
            __sysml_subject: &#subject,
        ) -> ::core::result::Result<Self, #error> {
            let _ = __sysml_subject;
            #(#by_event)*
            #refuse
        }

        /// Like `step_with`, but an event that matches no transition (wrong trigger, or
        /// every guard false) is the normal SysML no-op `StepOutcome::Ignored`, not an error.
        pub fn dispatch_with<E: ::sysml_dsl::core_contracts::SysmlItemCore + 'static>(
            &mut self,
            event: &E,
            subject: &#subject,
        ) -> ::sysml_dsl::core_contracts::StepOutcome<Self> {
            match self.step_with(event, subject) {
                ::core::result::Result::Ok(s) => ::sysml_dsl::core_contracts::StepOutcome::Moved(s),
                ::core::result::Result::Err(_) => ::sysml_dsl::core_contracts::StepOutcome::Ignored,
            }
        }
    }
}
