//! What the attributes of a part say: one type for each, with its parser.

use proc_macro2::TokenStream;
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, Ident, LitStr, Path, Token};

use crate::action_usage::UsageArgs;
use crate::in_place::InPlace;
use crate::links::TypeRef;
use crate::util::WithBody;

/// `#[sysml::perform(burn: ExecuteBurn, name = "descentBurn")]`, `#[sysml::perform(burn)]` without
/// a type, or `#[sysml::perform("Crew::land")]`: an action that is declared somewhere else.
pub struct PerformArgs {
    pub what: Performed,
    pub usage: UsageArgs,
}

pub enum Performed {
    Own(Ident, Option<Path>),
    Elsewhere(String),
}

impl Parse for PerformArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let what = if input.peek(LitStr) {
            Performed::Elsewhere(text(input)?)
        } else {
            let name = input.parse()?;
            let colon: Option<Token![:]> = input.parse()?;
            Performed::Own(name, colon.map(|_| input.parse()).transpose()?)
        };
        input.parse::<Option<Token![,]>>()?;
        let usage: UsageArgs = input.parse()?;
        if let Some(action) = &usage.action {
            let help = "the action stands with the name: `#[sysml::perform(burn: ExecuteBurn)]`";
            return Err(syn::Error::new_spanned(action, help));
        }
        Ok(Self { what, usage })
    }
}

/// Right-hand side of one `bind(req_attr = ...)` entry of `#[sysml::satisfy]` (C3 / D6).
pub enum BindTarget {
    /// `self.motor.rated_power` (or `motor.rated_power`): Rust field path on the satisfying part.
    Path(Vec<Ident>),
    /// `budget(mass)`: the budget rollup total of the satisfying part's subtree for that role.
    Budget(Ident),
}

/// One `req_attr = target` entry of `bind(...)`.
pub struct BindArg {
    pub req_field: Ident,
    pub target: BindTarget,
}

impl Parse for BindArg {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let req_field: Ident = input.parse()?;
        let _eq: Token![=] = input.parse()?;
        if input.peek(Ident) && input.peek2(syn::token::Paren) {
            let fork = input.fork();
            let f: Ident = fork.parse()?;
            if f == "budget" {
                let _: Ident = input.parse()?;
                let inner;
                syn::parenthesized!(inner in input);
                let role: Ident = inner.parse()?;
                if !inner.is_empty() {
                    return Err(inner.error("expected a single role: `budget(mass)`"));
                }
                return Ok(Self {
                    req_field,
                    target: BindTarget::Budget(role),
                });
            }
        }
        let expr: Expr = input.parse()?;
        let mut segs = Vec::new();
        fn walk(e: &Expr, out: &mut Vec<Ident>) -> bool {
            match e {
                Expr::Field(f) => {
                    if !walk(&f.base, out) {
                        return false;
                    }
                    match &f.member {
                        syn::Member::Named(id) => {
                            out.push(id.clone());
                            true
                        }
                        syn::Member::Unnamed(_) => false,
                    }
                }
                Expr::Path(p) if p.path.is_ident("self") => true,
                Expr::Path(p) => match p.path.get_ident() {
                    Some(id) => {
                        out.push(id.clone());
                        true
                    }
                    None => false,
                },
                _ => false,
            }
        }
        if !walk(&expr, &mut segs) || segs.is_empty() {
            return Err(syn::Error::new_spanned(
                &expr,
                "expected a field path of the satisfying part (`self.motor.rated_power`) or `budget(<role>)` in bind(...)",
            ));
        }
        Ok(Self {
            req_field,
            target: BindTarget::Path(segs),
        })
    }
}

/// Parses `#[sysml::satisfy(req = ReqPath, id = "HLR-R002", by = "path")]`
/// or shorthand `#[sysml::satisfy(ReqPath)]`, plus an optional
/// `bind(req_attr = self.design.path, total_mass = budget(mass))` list (C3 / D6).
pub struct ReqLinkArgs {
    pub req_path: Path,
    pub expected_id: Option<String>,
    pub by: Option<String>,
    pub asserted: bool,
    pub raw_req_name: Option<String>,
    /// `heavy` of `satisfy requirement heavy : MaxMass;`.
    pub name: Option<String>,
    pub bindings: Vec<BindArg>,
    /// `set(limit = 4.0)` of `satisfy`: values for the requirement's attributes.
    pub values: InPlace,
}

/// Split a `bind(...)` group (and its separating comma) out of an argument token stream.
fn extract_bind_group(input: TokenStream) -> syn::Result<(TokenStream, Vec<BindArg>)> {
    use proc_macro2::TokenTree;
    let toks: Vec<TokenTree> = input.into_iter().collect();
    let mut rest: Vec<TokenTree> = Vec::new();
    let mut binds = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if let (TokenTree::Ident(id), Some(TokenTree::Group(g))) = (&toks[i], toks.get(i + 1)) {
            if id == "bind" && g.delimiter() == proc_macro2::Delimiter::Parenthesis {
                let list = syn::parse::Parser::parse2(
                    Punctuated::<BindArg, Token![,]>::parse_terminated,
                    g.stream(),
                )?;
                binds.extend(list);
                i += 2;
                // drop the comma that followed the group
                if let Some(TokenTree::Punct(p)) = toks.get(i) {
                    if p.as_char() == ',' {
                        i += 1;
                    }
                }
                continue;
            }
        }
        rest.push(toks[i].clone());
        i += 1;
    }
    // A trailing comma left before a removed group is harmless for the parsers below.
    while matches!(rest.last(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
        rest.pop();
    }
    Ok((rest.into_iter().collect(), binds))
}

impl Parse for ReqLinkArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let all: TokenStream = input.parse()?;
        let (rest, bindings) = extract_bind_group(all)?;
        let mut out: ReqLinkArgs = syn::parse2(rest).map(|ReqLinkCore(c)| c)?;
        out.bindings = bindings;
        Ok(out)
    }
}

struct ReqLinkCore(ReqLinkArgs);

impl Parse for ReqLinkCore {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        // Support shorthand `#[sysml::satisfy(MyReq)]` or key-value `#[sysml::satisfy(req = MyReq, ...)]`
        let lookahead = input.fork();
        let is_kv = lookahead.parse::<Ident>().is_ok() && lookahead.peek(Token![=]);
        let mut path = None;
        if !is_kv {
            path = Some(input.parse::<Path>()?);
            input.parse::<Option<Token![,]>>()?;
        }
        let kv = input.parse::<WithBody>()?.0;
        let req_path = path.or_else(|| kv.get_path("req")).ok_or_else(|| {
            syn::Error::new(
                input.span(),
                "expected `req = RequirementType` in #[sysml::satisfy(...)] / #[sysml::verify(...)]",
            )
        })?;
        Ok(Self(ReqLinkArgs {
            req_path,
            expected_id: kv.get_str("id"),
            by: kv.get_str("by"),
            asserted: kv.has_flag("assert"),
            raw_req_name: kv.get_str("requirement"),
            name: kv.get_str("name"),
            bindings: Vec::new(),
            values: kv.body,
        }))
    }
}

/// Parses `#[sysml::connect(from = a.p1, to = b.p2)]` or
/// `#[sysml::connect(interface = IfaceTy, name = "lmInterstage", from = a.p1, to = b.p2)]`.
#[derive(Default)]
pub struct ConnectArgs {
    pub interface_path: Option<Path>,
    pub connection: Option<TypeRef>,
    pub name: Option<String>,
    /// Both ends; none with `no_ends`, for a connection that leaves them open
    /// (`abstract connection links : Link[0..*];`).
    pub ends: Option<(End, End)>,
    /// `from_end = "cause"`: which end of the definition `from` is.
    pub from_end: Option<String>,
    pub to_end: Option<String>,
    /// `end(goal2 = flag)`: the third end and those after it, by name when it has one.
    pub more_ends: Vec<(Option<String>, Expr)>,
    /// `untyped = "interface"`: an `interface` without a definition.
    pub untyped_interface: bool,
    /// `tbd = "reason"`: without `interface = ...` an untyped placeholder channel (port
    /// compatibility unchecked, protocol TBD); with an interface a typed connection marked TBD.
    pub tbd: Option<(String, proc_macro2::Span)>,
    pub tbd_owner: Option<String>,
    pub tbd_resolve_by: Option<String>,
    pub is_abstract: bool,
    pub is_nonunique: bool,
    pub mult: Option<String>,
    pub subsets: Vec<String>,
    pub doc: Option<String>,
    /// The attributes in its `{ ... }`.
    pub body: InPlace,
}

/// One end of a `connect` or an `allocate`.
pub struct End {
    pub expr: Expr,
    /// The SysML path, where it is not the Rust names in camelCase.
    pub sysml: Option<String>,
}

impl End {
    fn new(
        expr: Option<Expr>,
        sysml: Option<String>,
        input: ParseStream,
        missing: &str,
    ) -> syn::Result<Self> {
        let expr =
            expr.ok_or_else(|| syn::Error::new(input.span(), format!("missing {missing}")))?;
        Ok(Self { expr, sysml })
    }
}

/// The text after `key =`.
fn text(input: ParseStream) -> syn::Result<String> {
    Ok(input.parse::<LitStr>()?.value())
}

impl Parse for ConnectArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = Self::default();
        let (mut from, mut to, mut from_sysml, mut to_sysml) = (None, None, None, None);
        let mut no_ends = false;
        while !input.is_empty() {
            let key = input.call(Ident::parse_any)?;
            if key == "abstract" {
                out.is_abstract = true;
            } else if key == "nonunique" {
                out.is_nonunique = true;
            } else if key == "no_ends" {
                no_ends = true;
            } else if key == "end" {
                out.more_ends.push(one_more_end(input)?);
            } else if !out.body.read(&key, input)? {
                input.parse::<Token![=]>()?;
                match key.to_string().as_str() {
                    "from" => from = Some(input.parse::<Expr>()?),
                    "to" => to = Some(input.parse::<Expr>()?),
                    "from_sysml" => from_sysml = Some(text(input)?),
                    "to_sysml" => to_sysml = Some(text(input)?),
                    _ => out.key(&key, input)?,
                }
            }
            input.parse::<Option<Token![,]>>()?;
        }
        if from.is_some() || to.is_some() || !no_ends {
            let from = End::new(
                from,
                from_sysml,
                input,
                "`from = ...` in #[sysml::connect(...)]\nhelp: a connection that only says there may be some has `no_ends`",
            )?;
            let to = End::new(to, to_sysml, input, "`to = ...` in #[sysml::connect(...)]")?;
            out.ends = Some((from, to));
        }
        Ok(out)
    }
}

/// `(goal2 = flag)`, `("goal 2" = "flag")` or `(flag)`
fn one_more_end(input: ParseStream) -> syn::Result<(Option<String>, Expr)> {
    let content;
    syn::parenthesized!(content in input);
    let mut name = None;
    if content.peek2(Token![=]) {
        name = Some(match content.peek(LitStr) {
            true => text(&content)?,
            false => content.call(Ident::parse_any)?.unraw().to_string(),
        });
        content.parse::<Token![=]>()?;
    }
    Ok((name, content.parse()?))
}

impl ConnectArgs {
    fn key(&mut self, key: &Ident, input: ParseStream) -> syn::Result<()> {
        match key.to_string().as_str() {
            "untyped" => {
                let s: LitStr = input.parse()?;
                if s.value() != "interface" {
                    return Err(syn::Error::new(s.span(), "only `untyped = \"interface\"`"));
                }
                self.untyped_interface = true;
            }
            "tbd" => {
                let s: LitStr = input.parse()?;
                if s.value().trim().is_empty() {
                    return Err(syn::Error::new(
                        s.span(),
                        "`tbd` needs a non-empty reason\n\
                         help: say what is open, e.g. `tbd = \"protocol between A and B not in the ICD\"`",
                    ));
                }
                self.tbd = Some((s.value(), s.span()));
            }
            "interface" => self.interface_path = Some(input.parse::<Path>()?),
            "connection" => self.connection = Some(input.parse()?),
            "name" => self.name = Some(text(input)?),
            "from_end" => self.from_end = Some(text(input)?),
            "to_end" => self.to_end = Some(text(input)?),
            "mult" => self.mult = Some(text(input)?),
            "subsets" => self.subsets.push(text(input)?),
            "doc" => self.doc = Some(text(input)?),
            "tbd_owner" => self.tbd_owner = Some(text(input)?),
            "tbd_resolve_by" => self.tbd_resolve_by = Some(text(input)?),
            other => {
                let what = format!("unknown key `{other}` in #[sysml::connect(...)]");
                return Err(syn::Error::new(key.span(), what));
            }
        }
        Ok(())
    }
}

/// Parses `#[sysml::allocate(from = logical_part, to = physical_part)]` or
/// `#[sysml::allocate(name = "ctrlToMcu", from = logical_ctrl, to = mcu_hw)]`.
pub struct AllocateArgs {
    pub name: Option<String>,
    pub doc: Option<String>,
    pub from: End,
    pub to: End,
}

impl Parse for AllocateArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let (mut name, mut doc) = (None, None);
        let (mut from, mut to, mut from_sysml, mut to_sysml) = (None, None, None, None);

        while !input.is_empty() {
            let key: Ident = input.parse()?;
            let _eq: Token![=] = input.parse()?;
            match key.to_string().as_str() {
                "name" => name = Some(text(input)?),
                "doc" => doc = Some(text(input)?),
                "from" => from = Some(input.parse::<Expr>()?),
                "to" => to = Some(input.parse::<Expr>()?),
                "from_sysml" => from_sysml = Some(text(input)?),
                "to_sysml" => to_sysml = Some(text(input)?),
                other => {
                    let what = format!("unknown key `{other}` in #[sysml::allocate(...)]");
                    return Err(syn::Error::new(key.span(), what));
                }
            }
            input.parse::<Option<Token![,]>>()?;
        }

        Ok(Self {
            name,
            doc,
            from: End::new(
                from,
                from_sysml,
                input,
                "`from = ...` in #[sysml::allocate(...)]",
            )?,
            to: End::new(to, to_sysml, input, "`to = ...` in #[sysml::allocate(...)]")?,
        })
    }
}
