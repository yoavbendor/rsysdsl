//! `#[sysml::transition(...)]`: what it can say.

use syn::parse::{Parse, ParseStream};
use syn::{Expr, ExprLit, Ident, Lit, LitStr, Path, Token};

pub enum GuardSpec {
    RawString(String),
    NativeExpr(Expr),
}

/// The value of `effect = ...`.
pub enum EffectSpec {
    /// The name of an action, for the SysML only.
    Name(String),
    /// `log_fault(subject, event.level)`: a call of a `#[sysml::action] fn`.
    Call(Expr),
}

/// Parses `#[sysml::transition(on = TriggerItem, guard = event.v <= subject.max_v, to = TargetVariant)]`
/// or `#[sysml::transition(to = TargetVariant)]`.
pub struct TransitionArgs {
    pub name: Option<String>,
    pub trigger: Option<Path>,
    pub to: Ident,
    /// `after = 1.5`: seconds after the state was entered.
    pub after: Option<Expr>,
    /// `when = subject.temperature > 200.0`.
    pub when: Option<Expr>,
    pub guard: Option<GuardSpec>,
    pub effect: Option<EffectSpec>,
    pub doc: Option<String>,
    /// `tbd = "reason"`: the transition is a placeholder (emitted as @TBD).
    pub tbd: Option<(String, proc_macro2::Span)>,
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
                "on" | "accept" => trigger = Some(input.parse::<Path>()?),
                "name" => name = Some(input.parse::<LitStr>()?.value()),
                "after" => after = Some(input.parse()?),
                "when" => when = Some(input.parse()?),
                "to" | "then" => to = Some(input.parse::<Ident>()?),
                "guard" | "if_guard" => {
                    guard = Some(match text_or_code(input)? {
                        Ok(text) => GuardSpec::RawString(text),
                        Err(code) => GuardSpec::NativeExpr(code),
                    })
                }
                "effect" => {
                    effect = Some(match text_or_code(input)? {
                        Ok(text) => EffectSpec::Name(text),
                        Err(code) => EffectSpec::Call(code),
                    })
                }
                "doc" => doc = Some(input.parse::<LitStr>()?.value()),
                "tbd" => tbd = Some(tbd_reason(input)?),
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown key `{other}` in #[sysml::transition(...)]"),
                    ));
                }
            }
            input.parse::<Option<Token![,]>>()?;
        }
        let out = Self {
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
        };
        out.check_one_trigger()?;
        Ok(out)
    }
}

impl TransitionArgs {
    fn check_one_trigger(&self) -> syn::Result<()> {
        let given = [
            self.trigger.is_some(),
            self.after.is_some(),
            self.when.is_some(),
        ];
        match given.iter().filter(|g| **g).count() {
            0 | 1 => Ok(()),
            _ => Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "a transition has one trigger: `on = Item`, `after = seconds` or `when = condition`",
            )),
        }
    }
}

/// A SysML text in quotes, or else Rust code.
fn text_or_code(input: ParseStream) -> syn::Result<Result<String, Expr>> {
    Ok(match input.parse()? {
        Expr::Lit(ExprLit {
            lit: Lit::Str(s), ..
        }) => Ok(s.value()),
        code => Err(code),
    })
}

fn tbd_reason(input: ParseStream) -> syn::Result<(String, proc_macro2::Span)> {
    let s: LitStr = input.parse()?;
    if s.value().trim().is_empty() {
        return Err(syn::Error::new(
            s.span(),
            "`tbd` needs a non-empty reason\nhelp: say why the transition is a placeholder, e.g. `tbd = \"trigger not specified in <source>\"`",
        ));
    }
    Ok((s.value(), s.span()))
}
