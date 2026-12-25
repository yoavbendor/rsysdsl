//! What makes a `#[sysml::state]` enum run: the generated `SysmlMachine` implementation, with the
//! timed and conditional transitions and the entry, do, exit and effect actions.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Expr, Ident, Path};

use crate::action_fn::action_marker_path;
use crate::expr_transpile::{transpile_expr, ExprContext};
use crate::field_names::Roots;
use crate::util::snake_to_camel;

/// `action(subject, event.level)` in a state or transition: a call of a `#[sysml::action] fn`.
pub struct ActionCall {
    /// The `ActionUsage`, as an expression that builds it.
    pub usage: TokenStream,
    pub rust: TokenStream,
    /// The type that stands for the action, to check that it is one.
    pub marker: Path,
}

impl ActionCall {
    pub fn parse(e: &Expr, has_subject: bool, owner: &str, roots: &Roots) -> syn::Result<Self> {
        let help = "expected a call of a #[sysml::action] function, for example `heat(subject)`";
        let Expr::Call(call) = e else {
            return Err(syn::Error::new_spanned(e, help));
        };
        let Expr::Path(action) = &*call.func else {
            return Err(syn::Error::new_spanned(&call.func, help));
        };
        let mut lets = Vec::new();
        let mut args = Vec::new();
        let mut values = Vec::new();
        for (i, arg) in call.args.iter().enumerate() {
            let (sysml, rust, borrows) = argument(arg, has_subject, roots)?;
            values.push(roots.text(&sysml));
            if borrows {
                args.push(rust);
            } else {
                // Read before the call borrows the subject.
                let name = format_ident!("__sysml_arg_{i}");
                lets.push(quote!(let #name = #rust;));
                args.push(quote!(#name));
            }
        }
        let (func, marker) = (&action.path, action_marker_path(&action.path));
        let type_name = crate::util::element_name(&marker, "SysmlActionCore");
        let last = func.segments.last().map(|s| s.ident.to_string());
        let name = snake_to_camel(&last.unwrap_or_default());
        Ok(Self {
            usage: quote! {
                ::sysml_dsl::ir::perform_usage::<#marker>(#type_name, #owner, #name, &[#(#values),*])
            },
            rust: quote!({ #(#lets)* #func(#(#args),*); }),
            marker,
        })
    }
}

/// The SysML text and the Rust code of an argument, and whether it is a reference.
fn argument(
    arg: &Expr,
    has_subject: bool,
    roots: &Roots,
) -> syn::Result<(String, TokenStream, bool)> {
    let (inner, reference) = match arg {
        Expr::Reference(r) => (&*r.expr, Some(r.mutability)),
        e => (e, None),
    };
    if let Expr::Path(p) = inner {
        if p.path.is_ident("subject") && has_subject {
            return Ok(("target".into(), quote!(&mut *__sysml_subject), true));
        }
        if p.path.is_ident("event") {
            return Err(syn::Error::new_spanned(
                arg,
                "SysML can hand the values of an event to an action, not the event itself\nhelp: pass what the action needs, for example `event.level`",
            ));
        }
    }
    let ctx = ExprContext::TransitionGuard { has_subject };
    let t = transpile_expr(&crate::one_unit::formula(inner, roots)?, &ctx)?;
    let rust = t.rust;
    Ok(match reference {
        Some(mutability) => (t.sysml, quote!(& #mutability #rust), true),
        None => (t.sysml, rust, false),
    })
}

/// What starts a transition, for the running machine.
pub enum Trigger {
    Event(Path),
    /// Seconds after entry, a value of an `InSeconds` type.
    After(TokenStream),
    /// A condition, or nothing (`true`).
    When(TokenStream),
}

pub struct RunTransition {
    pub from: Ident,
    pub to: Ident,
    pub trigger: Trigger,
    pub guard: Option<TokenStream>,
    pub effect: Option<TokenStream>,
}

#[derive(Default)]
pub struct Actions {
    pub entry: Vec<(Ident, TokenStream)>,
    pub during: Vec<(Ident, TokenStream)>,
    pub exit: Vec<(Ident, TokenStream)>,
}

/// `impl SysmlMachine for #ident`.
pub fn implement(
    ident: &Ident,
    subject: Option<&Path>,
    initial: &Ident,
    actions: &Actions,
    transitions: &[RunTransition],
) -> TokenStream {
    let subject_ty = subject.map_or(quote!(()), |p| quote!(#p));
    let run = |list: &[(Ident, TokenStream)]| {
        let arms = list.iter().map(|(state, call)| {
            quote! {
                if self == #ident::#state #call
            }
        });
        quote!(#(#arms)*)
    };
    let (enter, during, leave) = (
        run(&actions.entry),
        run(&actions.during),
        run(&actions.exit),
    );
    let mut deadlines = Vec::new();
    let mut elapse = Vec::new();
    let mut react = Vec::new();
    for t in transitions {
        let (from, to, effect) = (&t.from, &t.to, &t.effect);
        let guard = t.guard.clone().unwrap_or(quote!(true));
        let take = quote! {
            ::sysml_dsl::core_contracts::SysmlMachine::leave(self, __sysml_subject);
            #effect
            ::sysml_dsl::core_contracts::SysmlMachine::enter(#ident::#to, __sysml_subject);
            return ::core::option::Option::Some(#ident::#to);
        };
        match &t.trigger {
            Trigger::Event(item) => react.push(quote! {
                if self == #ident::#from {
                    if let ::core::option::Option::Some(__sysml_event) =
                        (__sysml_any as &dyn ::core::any::Any).downcast_ref::<#item>()
                    {
                        if #guard { #take }
                    }
                }
            }),
            Trigger::After(time) => {
                let seconds = quote!(::sysml_dsl::core_contracts::InSeconds::seconds(#time));
                deadlines.push(quote! {
                    if self == #ident::#from { #seconds } else { <f64>::INFINITY }
                });
                elapse.push(quote! {
                    if self == #ident::#from
                        && ::sysml_dsl::core_contracts::after_elapsed(__sysml_elapsed, #seconds)
                        && #guard
                    { #take }
                });
            }
            Trigger::When(condition) => elapse.push(quote! {
                if self == #ident::#from && #condition && #guard { #take }
            }),
        }
    }
    quote! {
        #[allow(unused_variables, clippy::all)]
        impl ::sysml_dsl::core_contracts::SysmlMachine for #ident {
            type Subject = #subject_ty;
            fn initial() -> Self {
                Self::#initial
            }
            fn enter(self, __sysml_subject: &mut Self::Subject) { #enter }
            fn during(self, __sysml_subject: &mut Self::Subject) { #during }
            fn leave(self, __sysml_subject: &mut Self::Subject) { #leave }
            fn after_s(self, __sysml_subject: &Self::Subject) -> ::core::option::Option<f64> {
                ::sysml_dsl::core_contracts::earliest(&[#(#deadlines),*])
                    .filter(|t| t.is_finite())
            }
            fn elapse(
                self,
                __sysml_elapsed: f64,
                __sysml_subject: &mut Self::Subject,
            ) -> ::core::option::Option<Self> {
                #(#elapse)*
                ::core::option::Option::None
            }
            fn react<E: ::sysml_dsl::core_contracts::SysmlItemCore>(
                self,
                __sysml_any: &E,
                __sysml_subject: &mut Self::Subject,
            ) -> ::core::option::Option<Self> {
                #(#react)*
                ::core::option::Option::None
            }
        }
    }
}
