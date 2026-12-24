//! Proc-macro expansion for `#[sysml::part]`.
//!
//! Enforces at `rustc` compile time:
//! - Every `#[sysml::specializes(Base1, Base2)]` target implements `SysmlPart`.
//! - Every `#[sysml::perform(name: ActionTy)]` target implements `SysmlAction`.
//! - Every `#[sysml::satisfy(req = ReqTy, ...)]` target implements `SysmlRequirement`,
//!   and any explicit `id = "..."` matches `ReqTy::REQ_ID` at compile time.
//! - Every `#[sysml::verify(req = ReqTy, ...)]` target implements `SysmlRequirement`.
//! - Every `#[sysml::connect(from = a.p1, to = b.p2)]` (with optional `interface = Iface`)
//!   references real Rust fields on `Self` whose port types satisfy `PortConnectable`
//!   (and match `Iface::EndA` / `Iface::EndB` when an interface is given).

use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr, Fields, Ident, ItemStruct, LitStr, Meta, Path, Token, Type};

use crate::util::{
    analyze_rust_type, build_attr_usage_tokens, build_auto_default_impl, ensure_default_derives,
    extract_comments, extract_doc, extract_refinements, extract_sysml_name_override,
    has_no_std_mode, is_sysml_attr, normalize_redefines_name, parse_multiplicity_str,
    path_to_sysml_string, quote_opt_mult, quote_opt_str, quote_vec_str, reflect_cfg,
    snake_to_camel, strip_sysml_attrs, KvArgs, PathList,
};

/// Parses `#[sysml::perform(execute_descent_burn: ExecuteDescentBurn)]`
/// or `#[sysml::perform(execute_descent_burn: ExecuteDescentBurn, name = "executeDescentBurn")]`.
pub struct PerformArgs {
    pub local_name: Ident,
    pub action_path: Path,
    pub sysml_name: Option<String>,
}

impl Parse for PerformArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let local_name: Ident = input.parse()?;
        let _colon: Token![:] = input.parse()?;
        let action_path: Path = input.parse()?;
        let mut sysml_name = None;
        if input.peek(Token![,]) {
            let _comma: Token![,] = input.parse()?;
            let kv: KvArgs = input.parse()?;
            sysml_name = kv.get_str("name");
        }
        Ok(Self {
            local_name,
            action_path,
            sysml_name,
        })
    }
}

/// `#[sysml::perform("Crew::land", redefines = "land")]`: an action declared somewhere else.
struct PerformRef {
    path: String,
    redefines: TokenStream,
}

impl Parse for PerformRef {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let path = input.parse::<LitStr>()?.value();
        let mut redefines = Vec::new();
        while input.parse::<Option<Token![,]>>()?.is_some() && !input.is_empty() {
            let key: Ident = input.parse()?;
            if key != "redefines" {
                return Err(syn::Error::new(key.span(), "only `redefines` can follow"));
            }
            input.parse::<Token![=]>()?;
            redefines.push(input.parse::<LitStr>()?.value());
        }
        let redefines = quote_vec_str(&redefines);
        Ok(PerformRef { path, redefines })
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

/// IR tokens and compile-time checks of a `bind(...)` list (C3 / D6): the requirement field
/// and every design path segment must exist (field access in a never-called closure), and the
/// two sides must have the same dimension and unit symbol (`const` assertion over the generated
/// `SysmlFields` tables).
fn bind_tokens(
    ident: &Ident,
    rpath: &Path,
    binds: &[BindArg],
) -> syn::Result<(Vec<TokenStream>, TokenStream)> {
    let mut tokens = Vec::new();
    let mut checks = Vec::new();
    let cc = quote!(::sysml_dsl::core_contracts);
    for b in binds {
        let rf = &b.req_field;
        let rf_str = rf.to_string();
        let req_entry =
            quote!(#cc::field_entry(<#rpath as #cc::SysmlFields>::SYSML_FIELDS, #rf_str));
        checks.push(quote! {
            const _: fn(&#rpath) = |r: &#rpath| { let _ = &r.#rf; };
        });
        match &b.target {
            BindTarget::Path(segs) => {
                let src = format!(
                    "self.{}",
                    segs.iter()
                        .map(|i| i.to_string())
                        .collect::<Vec<_>>()
                        .join(".")
                );
                checks.push(quote! {
                    const _: fn(&#ident) = |s: &#ident| { let _ = &s.#(#segs).*; };
                });
                // SysML name of each segment, read from the owner's field table.
                let mut name_parts = Vec::new();
                let mut leaf_entry = quote!();
                for k in 0..segs.len() {
                    let owner = &segs[..k];
                    let seg = segs[k].to_string();
                    let proj = if owner.is_empty() {
                        quote!(|s: &#ident| s)
                    } else {
                        quote!(|s: &#ident| &s.#(#owner).*)
                    };
                    let entry = quote!(#cc::field_entry(#cc::fields_of(#proj), #seg));
                    name_parts.push(quote!(#entry.1));
                    leaf_entry = entry;
                }
                let span = rf.span();
                checks.push(quote::quote_spanned! {span=>
                    const _: () = #cc::units::assert_bind_units(#rf_str, #req_entry.2, #src, #leaf_entry.2);
                });
                tokens.push(quote! {
                    ::sysml_dsl::ir::RequirementBinding {
                        attribute: ::std::string::String::from(#req_entry.1),
                        value: ::std::option::Option::Some([#(#name_parts),*].join(".")),
                        total: ::std::option::Option::None,
                    }
                });
            }
            BindTarget::Budget(role) => {
                let (variant, unit) = match role.to_string().as_str() {
                    "mass" => ("Mass", "kg"),
                    "power" => ("Power", "W"),
                    "waste_heat" => ("WasteHeat", "W"),
                    "cost" => ("Cost", "*"),
                    other => {
                        return Err(syn::Error::new_spanned(
                            role,
                            format!(
                                "unknown budget total `budget({other})` in bind(...)\n\
                                 help: use budget(mass), budget(power), budget(waste_heat) or budget(cost)"
                            ),
                        ))
                    }
                };
                let src = format!("budget({role})");
                let v = Ident::new(variant, role.span());
                let span = rf.span();
                checks.push(quote::quote_spanned! {span=>
                    const _: () = #cc::units::assert_bind_units(#rf_str, #req_entry.2, #src, #unit);
                });
                tokens.push(quote! {
                    ::sysml_dsl::ir::RequirementBinding {
                        attribute: ::std::string::String::from(#req_entry.1),
                        value: ::std::option::Option::None,
                        total: ::std::option::Option::Some(::sysml_dsl::ir::BudgetRole::#v),
                    }
                });
            }
        }
    }
    Ok((tokens, quote!(#(#checks)*)))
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
    pub bindings: Vec<BindArg>,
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
        if !is_kv {
            let req_path: Path = input.parse()?;
            let mut expected_id = None;
            let mut by = None;
            let mut asserted = false;
            let mut raw_req_name = None;
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
                let kv: KvArgs = input.parse()?;
                expected_id = kv.get_str("id");
                by = kv.get_str("by");
                asserted = kv.has_flag("assert");
                raw_req_name = kv.get_str("requirement");
            }
            return Ok(Self(ReqLinkArgs {
                req_path,
                expected_id,
                by,
                asserted,
                raw_req_name,
                bindings: Vec::new(),
            }));
        }
        let kv: KvArgs = input.parse()?;
        let req_path = kv.get_path("req").ok_or_else(|| {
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
            bindings: Vec::new(),
        }))
    }
}

/// Parses `#[sysml::connect(from = a.p1, to = b.p2)]` or
/// `#[sysml::connect(interface = IfaceTy, name = "lmInterstage", from = a.p1, to = b.p2)]`.
pub struct ConnectArgs {
    pub interface_path: Option<Path>,
    pub connection_type: Option<String>,
    pub name: Option<String>,
    pub from_expr: Expr,
    pub to_expr: Expr,
    pub from_sysml: Option<String>,
    pub to_sysml: Option<String>,
    /// `untyped = "interface"`: an `interface` without a definition.
    pub untyped_interface: bool,
    /// `tbd = "reason"`: without `interface = ...` an untyped placeholder channel (port
    /// compatibility unchecked, protocol TBD); with an interface a typed connection marked TBD.
    pub tbd: Option<(String, proc_macro2::Span)>,
}

impl Parse for ConnectArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut interface_path = None;
        let mut connection_type = None;
        let mut name = None;
        let mut from_expr = None;
        let mut to_expr = None;
        let mut from_sysml = None;
        let mut to_sysml = None;
        let mut tbd = None;
        let mut untyped_interface = false;

        while !input.is_empty() {
            let key: Ident = input.parse()?;
            let _eq: Token![=] = input.parse()?;
            match key.to_string().as_str() {
                "untyped" => {
                    let s: LitStr = input.parse()?;
                    if s.value() != "interface" {
                        return Err(syn::Error::new(s.span(), "only `untyped = \"interface\"`"));
                    }
                    untyped_interface = true;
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
                    tbd = Some((s.value(), s.span()));
                }
                "interface" => {
                    interface_path = Some(input.parse::<Path>()?);
                }
                "connection" => {
                    let s: LitStr = input.parse()?;
                    connection_type = Some(s.value());
                }
                "name" => {
                    let s: LitStr = input.parse()?;
                    name = Some(s.value());
                }
                "from" => {
                    from_expr = Some(input.parse::<Expr>()?);
                }
                "to" => {
                    to_expr = Some(input.parse::<Expr>()?);
                }
                "from_sysml" => {
                    let s: LitStr = input.parse()?;
                    from_sysml = Some(s.value());
                }
                "to_sysml" => {
                    let s: LitStr = input.parse()?;
                    to_sysml = Some(s.value());
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown key `{other}` in #[sysml::connect(...)]"),
                    ));
                }
            }
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            }
        }

        Ok(Self {
            interface_path,
            connection_type,
            name,
            from_expr: from_expr.ok_or_else(|| {
                syn::Error::new(
                    input.span(),
                    "missing `from = ...` in #[sysml::connect(...)]",
                )
            })?,
            to_expr: to_expr.ok_or_else(|| {
                syn::Error::new(input.span(), "missing `to = ...` in #[sysml::connect(...)]")
            })?,
            from_sysml,
            to_sysml,
            untyped_interface,
            tbd,
        })
    }
}

/// Parses `#[sysml::allocate(from = logical_part, to = physical_part)]` or
/// `#[sysml::allocate(name = "ctrlToMcu", from = logical_ctrl, to = mcu_hw)]`.
pub struct AllocateArgs {
    pub name: Option<String>,
    pub from_expr: Expr,
    pub to_expr: Expr,
    /// The SysML paths, where they are not the Rust names in camelCase.
    pub from_sysml: Option<String>,
    pub to_sysml: Option<String>,
}

impl Parse for AllocateArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut name = None;
        let mut from_expr = None;
        let mut to_expr = None;
        let (mut from_sysml, mut to_sysml) = (None, None);

        while !input.is_empty() {
            let key: Ident = input.parse()?;
            let _eq: Token![=] = input.parse()?;
            match key.to_string().as_str() {
                "name" => {
                    let s: LitStr = input.parse()?;
                    name = Some(s.value());
                }
                "from" => {
                    from_expr = Some(input.parse::<Expr>()?);
                }
                "from_sysml" => from_sysml = Some(input.parse::<LitStr>()?.value()),
                "to_sysml" => to_sysml = Some(input.parse::<LitStr>()?.value()),
                "to" => {
                    to_expr = Some(input.parse::<Expr>()?);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown key `{other}` in #[sysml::allocate(...)]"),
                    ));
                }
            }
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            }
        }

        Ok(Self {
            name,
            from_sysml,
            to_sysml,
            from_expr: from_expr.ok_or_else(|| {
                syn::Error::new(
                    input.span(),
                    "missing `from = ...` in #[sysml::allocate(...)]",
                )
            })?,
            to_expr: to_expr.ok_or_else(|| {
                syn::Error::new(
                    input.span(),
                    "missing `to = ...` in #[sysml::allocate(...)]",
                )
            })?,
        })
    }
}

/// Convert a Rust field-access chain like `lunar_module_descent_stage.upper_stage_port`
/// into SysML camelCase chain `lunarModuleDescentStage.upperStagePort`.
pub(crate) fn expr_chain_to_sysml(expr: &Expr) -> String {
    match expr {
        Expr::Field(ef) => {
            let base = expr_chain_to_sysml(&ef.base);
            let member = match &ef.member {
                syn::Member::Named(id) => snake_to_camel(&id.to_string()),
                syn::Member::Unnamed(idx) => idx.index.to_string(),
            };
            format!("{base}.{member}")
        }
        Expr::Path(ep) => {
            if let Some(id) = ep.path.get_ident() {
                snake_to_camel(&id.to_string())
            } else {
                path_to_sysml_string(&ep.path)
            }
        }
        // `engines[0].air_in`: an element of a multiplicity usage (`[T; n]`).
        // SysML addresses the usage itself, so the index is dropped.
        Expr::Index(ei) => expr_chain_to_sysml(&ei.expr),
        // A SysML path as text: a feature Rust does not see (inherited from another usage).
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(s),
            ..
        }) => s.value(),
        other => quote!(#other).to_string(),
    }
}

/// Prefix a field-access expression `a.b.c` with `s.` -> `s.a.b.c` for compile-time checking.
fn prefix_with_self_param(expr: &Expr) -> TokenStream {
    quote::quote_spanned!(expr.span()=> s.#expr)
}

pub fn expand_part(args: TokenStream, item: ItemStruct) -> syn::Result<TokenStream> {
    expand_part_with(args, item, None)
}

/// [`expand_part`] with a product-line role (`#[sysml::module]`, `#[sysml::product_core]`,
/// `#[sysml::feature]`, `#[sysml::product]`, see [`crate::product_line`]).
pub fn expand_part_with(
    args: TokenStream,
    mut item: ItemStruct,
    pl: Option<crate::product_line::PlContext>,
) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let is_abstract = kv.has_flag("abstract");
    let is_individual = kv.has_flag("individual");
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    // Collect `#[sysml::specializes(...)]`
    let mut specializes_paths = Vec::new();
    // Collect `#[sysml::perform(...)]`
    let mut performs: Vec<PerformArgs> = Vec::new();
    // Collect `#[sysml::satisfy(...)]`
    let mut satisfies = Vec::new();
    // Collect `#[sysml::verify(...)]`
    let mut verifies = Vec::new();
    // Collect `#[sysml::connect(...)]`
    let mut connects = Vec::new();
    // Collect `#[sysml::allocate(...)]`
    let mut allocates = Vec::new();
    // Collect `#[sysml::exhibit(name = "phases", state = StateType)]`
    let mut exhibits = Vec::new();
    // Collect ISO 26262 `#[sysml::fmea(...)]`, `#[sysml::independent(...)]`, `#[sysml::asil_decompose(...)]`
    let mut fmea_tokens = Vec::new();
    let mut flow_tokens = Vec::new();
    let mut perform_refs = Vec::new();
    let mut binding_tokens = Vec::new();
    let mut link_checks = Vec::new();
    let mut nested_defs = Vec::new();
    let mut independent_paths = Vec::new();
    let mut asil_decomp_tokens = Vec::new();
    let mut asil_decomp_checks = Vec::new();

    for attr in &item.attrs {
        if is_sysml_attr(attr, "specializes") {
            let list: PathList = attr.parse_args()?;
            specializes_paths.extend(list.paths.into_iter());
        } else if is_sysml_attr(attr, "perform") {
            if let Ok(PerformRef { path, redefines }) = attr.parse_args() {
                perform_refs
                    .push(quote!(::sysml_dsl::ir::PerformAction::of_reference(#path, #redefines)));
            } else {
                performs.push(attr.parse_args()?);
            }
        } else if is_sysml_attr(attr, "satisfy") {
            let s: ReqLinkArgs = attr.parse_args()?;
            satisfies.push(s);
        } else if is_sysml_attr(attr, "verify") {
            let v: ReqLinkArgs = attr.parse_args()?;
            verifies.push(v);
        } else if is_sysml_attr(attr, "connect") {
            let c: ConnectArgs = attr.parse_args()?;
            connects.push(c);
        } else if is_sysml_attr(attr, "flows") {
            let (usage, check) = attr
                .parse_args::<crate::links::FlowArgs>()?
                .expand(Some(&item.ident));
            flow_tokens.push(usage);
            link_checks.push(check);
        } else if is_sysml_attr(attr, "bind") {
            let (usage, check) = attr
                .parse_args::<crate::links::BindFeatures>()?
                .expand(&item.ident);
            binding_tokens.push(usage);
            link_checks.push(check);
        } else if is_sysml_attr(attr, "nested") {
            nested_defs.extend(attr.parse_args::<PathList>()?.paths);
        } else if is_sysml_attr(attr, "allocate") {
            let a: AllocateArgs = attr.parse_args()?;
            allocates.push(a);
        } else if is_sysml_attr(attr, "exhibit") {
            let ekv: KvArgs = attr.parse_args()?;
            let ename = ekv
                .get_str("name")
                .unwrap_or_else(|| "stateMachine".to_string());
            let estate = ekv.get_path("state").ok_or_else(|| {
                syn::Error::new_spanned(
                    attr,
                    "expected `state = StateType` in #[sysml::exhibit(...)]",
                )
            })?;
            let inline = ekv.has_flag("inline");
            exhibits.push((ename, estate, inline));
        } else if is_sysml_attr(attr, "fmea") {
            let fkv: KvArgs = attr.parse_args()?;
            let failure_mode = fkv.get_str("failure_mode").ok_or_else(|| {
                syn::Error::new_spanned(
                    attr,
                    "missing `failure_mode = \"...\"` in #[sysml::fmea(...)]",
                )
            })?;
            let effect = fkv.get_str("effect").ok_or_else(|| {
                syn::Error::new_spanned(attr, "missing `effect = \"...\"` in #[sysml::fmea(...)]")
            })?;
            let parse_1_10 = |key: &str| -> syn::Result<u8> {
                let raw = fkv.get_str(key).ok_or_else(|| {
                    syn::Error::new_spanned(
                        attr,
                        format!("missing `{key} = 1..=10` in #[sysml::fmea(...)]"),
                    )
                })?;
                let val: u8 = raw.parse().map_err(|_| {
                    syn::Error::new_spanned(
                        attr,
                        format!("`{key}` must be an integer 1..=10 in #[sysml::fmea(...)]"),
                    )
                })?;
                if !(1..=10).contains(&val) {
                    return Err(syn::Error::new_spanned(
                        attr,
                        format!("`{key}` must be in 1..=10 (got {val}) in #[sysml::fmea(...)]"),
                    ));
                }
                Ok(val)
            };
            let severity = parse_1_10("severity")?;
            let occurrence = parse_1_10("occurrence")?;
            let detection = parse_1_10("detection")?;
            let asil_tok = if let Some(asil_str) = fkv.get_str("asil") {
                quote!(::std::option::Option::Some(::std::string::String::from(#asil_str)))
            } else if let Some(asil_path) = fkv.get_path("asil") {
                quote!(::std::option::Option::Some(::std::string::String::from(
                    <#asil_path as ::sysml_dsl::core_contracts::AsilLevel>::LABEL
                )))
            } else {
                quote!(::std::option::Option::None)
            };
            fmea_tokens.push(quote! {
                ::sysml_dsl::ir::FmeaEntry {
                    failure_mode: ::std::string::String::from(#failure_mode),
                    effect: ::std::string::String::from(#effect),
                    severity: #severity,
                    occurrence: #occurrence,
                    detection: #detection,
                    asil: #asil_tok,
                }
            });
        } else if is_sysml_attr(attr, "independent") {
            let list: PathList = attr.parse_args()?;
            independent_paths.extend(list.paths.into_iter());
        } else if is_sysml_attr(attr, "asil_decompose") {
            let dkv: KvArgs = attr.parse_args()?;
            let goal = dkv.get_path("goal").ok_or_else(|| {
                syn::Error::new_spanned(
                    attr,
                    "expected `goal = SafetyGoalReq` in #[sysml::asil_decompose(...)]",
                )
            })?;
            let left = dkv.get_path("left").ok_or_else(|| {
                syn::Error::new_spanned(
                    attr,
                    "expected `left = LeftPart` in #[sysml::asil_decompose(...)]",
                )
            })?;
            let left_asil = dkv.get_path("left_asil").ok_or_else(|| {
                syn::Error::new_spanned(
                    attr,
                    "expected `left_asil = AsilB` in #[sysml::asil_decompose(...)]",
                )
            })?;
            let right = dkv.get_path("right").ok_or_else(|| {
                syn::Error::new_spanned(
                    attr,
                    "expected `right = RightPart` in #[sysml::asil_decompose(...)]",
                )
            })?;
            let right_asil = dkv.get_path("right_asil").ok_or_else(|| {
                syn::Error::new_spanned(
                    attr,
                    "expected `right_asil = AsilB` in #[sysml::asil_decompose(...)]",
                )
            })?;
            asil_decomp_checks.push(quote! {
                const _: fn() = || {
                    ::sysml_dsl::core_contracts::assert_asil_decomposition::<
                        #goal, #left, #left_asil, #right, #right_asil
                    >();
                };
            });
            asil_decomp_tokens.push(quote! {
                ::sysml_dsl::ir::AsilDecompositionMeta {
                    goal: ::std::string::String::from(<#goal as ::sysml_dsl::core_contracts::SysmlRequirementCore>::REQ_ID),
                    left_part: ::std::string::String::from(<#left as ::sysml_dsl::core_contracts::SysmlPartCore>::SYSML_NAME),
                    left_asil: ::std::string::String::from(<#left_asil as ::sysml_dsl::core_contracts::AsilLevel>::LABEL),
                    right_part: ::std::string::String::from(<#right as ::sysml_dsl::core_contracts::SysmlPartCore>::SYSML_NAME),
                    right_asil: ::std::string::String::from(<#right_asil as ::sysml_dsl::core_contracts::AsilLevel>::LABEL),
                }
            });
        }
    }

    // `values`: the fields are declared, written and read by `crate::values`
    let values = match kv.has_flag("values") {
        true => Some(crate::values::expand_struct(&item, &kv)?),
        false => None,
    };
    let has_values = values.is_some();
    let mut values_impls = quote!();
    if let Some(v) = values {
        specializes_paths.extend(v.bases);
        values_impls = v.impls;
    }
    let spec_names: Vec<String> = specializes_paths.iter().map(path_to_sysml_string).collect();

    let auto_default_impl = if has_values {
        quote!()
    } else {
        build_auto_default_impl(&item)?
    };
    ensure_default_derives(&mut item, false);
    let sysml_fields_impl = crate::units_check::sysml_fields_impl(&item.ident, &item.fields)?;

    // Parse fields into attributes, nested parts, ports, items, requirement usages
    let mut attr_tokens = Vec::new();
    let mut part_tokens = Vec::new();
    // Rust does not see what a usage inherits from the usages it subsets or redefines.
    let inherits_from_usage = kv.get_str("subsets").is_some() || kv.get_str("redefines").is_some();
    let mut port_tokens = Vec::new();
    let mut item_tokens = Vec::new();
    let mut req_tokens = Vec::new();
    let mut field_type_checks = Vec::new();
    let mut redef_checks = Vec::new();
    let mut declared_field_names: Vec<String> = Vec::new();
    // (Rust name, SysML name, type) of each field: a `connect` end `rover.core.x.y` reaches into a product field
    let mut declared_fields: Vec<(String, String, Type)> = Vec::new();

    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            let fname_rust = field.ident.as_ref().unwrap().to_string();
            let given_name = field.attrs.iter().find_map(crate::field_names::name_in);
            let fname_sysml_default = given_name.unwrap_or_else(|| snake_to_camel(&fname_rust));
            declared_field_names.push(fname_rust.clone());
            declared_field_names.push(fname_sysml_default.clone());
            declared_fields.push((
                fname_rust.clone(),
                fname_sysml_default.clone(),
                field.ty.clone(),
            ));
            if has_values {
                field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
                continue;
            }
            let fdoc = extract_doc(&field.attrs);
            let fdoc_tok = quote_opt_str(&fdoc);

            let is_part = field.attrs.iter().any(|a| is_sysml_attr(a, "part"));
            let is_port = field.attrs.iter().any(|a| is_sysml_attr(a, "port"));
            let is_item = field.attrs.iter().any(|a| is_sysml_attr(a, "item"));
            let is_req = field
                .attrs
                .iter()
                .any(|a| is_sysml_attr(a, "requirement_ref"));

            if is_part {
                let mut fkv = KvArgs::default();
                for a in &field.attrs {
                    if is_sysml_attr(a, "part") {
                        if let Meta::List(_) = &a.meta {
                            fkv = a.parse_args()?;
                            fkv.reject_unknown_keys(
                                syn::spanned::Spanned::span(a),
                                "#[sysml::part(...)]",
                                &[
                                    "anonymous",
                                    "ordered",
                                    "individual",
                                    "ref",
                                    "redefines",
                                    "untyped",
                                    "bound",
                                    "bare_ref",
                                    "body",
                                    "sysml_only",
                                ],
                                &["name", "ty", "mult", "subsets", "redefines", "default"],
                                &["variation"],
                            )?;
                        }
                    }
                }
                let is_anonymous = fkv.has_flag("anonymous");
                let fname_sysml_opt = if is_anonymous {
                    None
                } else {
                    Some(
                        extract_sysml_name_override(&field.attrs)?
                            .or_else(|| fkv.get_str("name"))
                            .unwrap_or_else(|| snake_to_camel(&fname_rust)),
                    )
                };
                let fname_tok = quote_opt_str(&fname_sysml_opt);
                let (ty_name, _, rust_mult) = analyze_rust_type(&field.ty);
                let explicit_ty = fkv.get_str("ty");
                // C3: `#[sysml::part(variation = V)] pub f: Base` — a usage typed by the
                // variation `V` (a product-line choice). The Rust field keeps the variation's
                // common base so ports / connect paths type-check; rustc checks `V :> Base`.
                let variation_ty = fkv.get_path("variation");
                if let Some(vpath) = &variation_ty {
                    let fty = unwrap_container_type(&field.ty).unwrap_or_else(|| field.ty.clone());
                    field_type_checks.push(quote! {
                        ::sysml_dsl::core_contracts::assert_specializes::<#vpath, #fty>();
                    });
                }
                let ty_vec = if let Some(vpath) = &variation_ty {
                    vec![path_to_sysml_string(vpath)]
                } else if let Some(et) = explicit_ty {
                    if et.is_empty() {
                        vec![]
                    } else {
                        et.split(',').map(|s| s.trim().to_string()).collect()
                    }
                } else {
                    vec![ty_name]
                };
                let mult = fkv
                    .get_str("mult")
                    .map(|m| parse_multiplicity_str(&m))
                    .or(rust_mult);
                let is_ordered = fkv.has_flag("ordered");
                let is_ind = fkv.has_flag("individual");
                let is_ref = fkv.has_flag("ref");
                // `bare_ref`: emitted as `ref <name>` rather than `ref part <name>`.
                let is_bare_ref = is_ref && fkv.has_flag("bare_ref");
                let subsets = fkv.get_all_str("subsets");
                let mut redefines: Vec<String> = fkv
                    .get_all_str("redefines")
                    .into_iter()
                    .map(normalize_redefines_name)
                    .collect();
                if redefines.is_empty() && fkv.has_flag("redefines") {
                    redefines.push(snake_to_camel(&fname_rust));
                }
                let default_val = fkv.get_str("default");

                // Compile-time check: verify `redefines` target exists on some specialized ancestor
                // (walking the full multi-level inheritance chain across crates).
                if !specializes_paths.is_empty()
                    && !inherits_from_usage
                    && !fkv.has_flag("sysml_only")
                {
                    for r in &redefines {
                        if !r.contains("::") && !r.contains('.') {
                            let r_str = r.as_str();
                            let ancestor_checks = specializes_paths
                                .iter()
                                .map(|base_path| quote!(#base_path::__sysml_has_field(#r_str)));
                            redef_checks.push(quote! {
                                const _: () = assert!(
                                    #(#ancestor_checks)||*,
                                    concat!("`redefines` target field `", #r_str, "` does not exist on any specialized ancestor part")
                                );
                            });
                        }
                    }
                }

                // Compile-time check: inner type of a #[sysml::part] field must implement SysmlPartCore
                if let Some(inner_ty) = unwrap_container_type(&field.ty) {
                    if !fkv.has_flag("untyped") {
                        field_type_checks.push(quote! { ::sysml_dsl::core_contracts::assert_part_core::<#inner_ty>(); });
                        // Product line (R1): the parts of a product core / product feature are modules.
                        if pl.as_ref().is_some_and(|c| c.parts_are_modules) && !is_ref {
                            field_type_checks.push(quote::quote_spanned! { field.ty.span()=>
                                ::sysml_dsl::core_contracts::assert_pl_module::<#inner_ty>();
                            });
                        }
                    }
                }

                let ty_tok = quote_vec_str(&ty_vec);
                let subsets_tok = quote_vec_str(&subsets);
                let redefines_tok = quote_vec_str(&redefines);
                let mult_tok = quote_opt_mult(&mult);
                let def_tok = quote_opt_str(&default_val);
                // `#[sysml::part(default = "...", bound)]`: the value was written with `=`.
                let value_bound_tok = fkv.has_flag("bound") && default_val.is_some();
                let field_tbd_tok = crate::tbd::tbd_vec_tokens(&field.attrs)?;

                let inner_ty = unwrap_container_type(&field.ty).unwrap_or_else(|| field.ty.clone());
                let with_body = fkv
                    .has_flag("body")
                    .then(|| quote!(.with_body(<#inner_ty>::__sysml_usage())));
                part_tokens.push(quote! {
                    ::sysml_dsl::ir::PartUsage {
                        name: #fname_tok,
                        is_individual: #is_ind,
                        is_ref: #is_ref,
                        type_names: #ty_tok,
                        subsets: #subsets_tok,
                        redefines: #redefines_tok,
                        multiplicity: #mult_tok,
                        is_ordered: #is_ordered,
                        default_value: #def_tok,
                        doc: #fdoc_tok,
                        attributes: ::std::vec![],
                        nested_parts: ::std::vec![],
                        ports: ::std::vec![],
                        items: ::std::vec![],
                        performs: ::std::vec![],
                        connections: ::std::vec![],
                        requirements: ::std::vec![],
                        portions: ::std::vec![],
                        tbd: #field_tbd_tok,
                        flows: ::std::vec![],
                        bindings: ::std::vec![],
                        comments: ::std::vec![],
                        allocations: ::std::vec![],
                        satisfies: ::std::vec![],
                        is_bare_ref: #is_bare_ref,
                        value_is_bound: #value_bound_tok,
                    }
                    #with_body
                });
            } else if is_port {
                let mut fkv = KvArgs::default();
                for a in &field.attrs {
                    if is_sysml_attr(a, "port") {
                        if let Meta::List(_) = &a.meta {
                            fkv = a.parse_args()?;
                        }
                    }
                }
                let fname_sysml = extract_sysml_name_override(&field.attrs)?
                    .or_else(|| fkv.get_str("name"))
                    .unwrap_or_else(|| snake_to_camel(&fname_rust));
                let (ty_name, conjugated, rust_mult) = analyze_rust_type(&field.ty);
                let mult = fkv
                    .get_str("mult")
                    .map(|m| parse_multiplicity_str(&m))
                    .or(rust_mult);
                let mult_tok = quote_opt_mult(&mult);
                let mut port_redefs: Vec<String> = fkv
                    .get_all_str("redefines")
                    .into_iter()
                    .map(normalize_redefines_name)
                    .collect();
                if port_redefs.is_empty() && fkv.has_flag("redefines") {
                    port_redefs.push(fname_sysml.clone());
                }
                if !specializes_paths.is_empty() && !inherits_from_usage {
                    for r in &port_redefs {
                        if !r.contains("::") && !r.contains('.') {
                            let r_str = r.as_str();
                            let ancestor_checks = specializes_paths
                                .iter()
                                .map(|base_path| quote!(#base_path::__sysml_has_field(#r_str)));
                            redef_checks.push(quote! {
                                const _: () = assert!(
                                    #(#ancestor_checks)||*,
                                    concat!("`redefines` target port `", #r_str, "` does not exist on any specialized ancestor part")
                                );
                            });
                        }
                    }
                }
                let port_redefs_tok = quote_vec_str(&port_redefs);
                let port_subsets_tok = quote_vec_str(&fkv.get_all_str("subsets"));
                let port_tbd_tok = crate::tbd::tbd_vec_tokens(&field.attrs)?;
                let is_untyped = fkv.has_flag("untyped");
                if !is_untyped {
                    let fty = unwrap_container_type(&field.ty).unwrap_or_else(|| field.ty.clone());
                    field_type_checks
                        .push(quote! { ::sysml_dsl::core_contracts::assert_port_core::<#fty>(); });
                }
                let final_ty_name = if is_untyped { String::new() } else { ty_name };
                port_tokens.push(quote! {
                    ::sysml_dsl::ir::PortUsage {
                        name: ::std::string::String::from(#fname_sysml),
                        type_name: ::std::string::String::from(#final_ty_name),
                        conjugated: #conjugated,
                        multiplicity: #mult_tok,
                        redefines: #port_redefs_tok,
                        doc: #fdoc_tok,
                        tbd: #port_tbd_tok,
                        attributes: ::std::vec![],
                        subsets: #port_subsets_tok,
                    }
                });
            } else if is_item {
                let mut fkv = KvArgs::default();
                for a in &field.attrs {
                    if is_sysml_attr(a, "item") {
                        if let Meta::List(_) = &a.meta {
                            fkv = a.parse_args()?;
                        }
                    }
                }
                let fname_sysml = extract_sysml_name_override(&field.attrs)?
                    .or_else(|| fkv.get_str("name"))
                    .unwrap_or_else(|| snake_to_camel(&fname_rust));
                let (ty_name, _, rust_mult) = analyze_rust_type(&field.ty);
                let mult_tok = quote_opt_mult(&rust_mult);
                let subsets = fkv.get_all_str("subsets");
                let subsets_tok = quote_vec_str(&subsets);
                let is_untyped = fkv.has_flag("untyped");
                if !is_untyped {
                    if let Some(inner_ty) = unwrap_container_type(&field.ty) {
                        field_type_checks.push(quote! { ::sysml_dsl::core_contracts::assert_item_core::<#inner_ty>(); });
                    }
                }
                let final_ty_name = if is_untyped { String::new() } else { ty_name };
                item_tokens.push(quote! {
                    ::sysml_dsl::ir::DirectedItem {
                        direction: ::std::option::Option::None,
                        name: ::std::string::String::from(#fname_sysml),
                        type_name: ::std::string::String::from(#final_ty_name),
                        multiplicity: #mult_tok,
                        subsets: #subsets_tok,
                        redefines: ::std::vec![],
                        doc: #fdoc_tok,
                    }
                });
            } else if is_req {
                let mut fkv = KvArgs::default();
                for a in &field.attrs {
                    if is_sysml_attr(a, "requirement_ref") {
                        if let Meta::List(_) = &a.meta {
                            fkv = a.parse_args()?;
                        }
                    }
                }
                let fname_sysml = extract_sysml_name_override(&field.attrs)?
                    .or_else(|| fkv.get_str("name"))
                    .unwrap_or_else(|| snake_to_camel(&fname_rust));
                let (ty_name, _, rust_mult) = analyze_rust_type(&field.ty);
                let mult = fkv
                    .get_str("mult")
                    .map(|m| parse_multiplicity_str(&m))
                    .or(rust_mult);
                let mult_tok = quote_opt_mult(&mult);
                let subsets = fkv.get_all_str("subsets");
                let subsets_tok = quote_vec_str(&subsets);
                if let Some(inner_ty) = unwrap_container_type(&field.ty) {
                    field_type_checks.push(quote! { ::sysml_dsl::core_contracts::assert_requirement_core::<#inner_ty>(); });
                }
                req_tokens.push(quote! {
                    ::sysml_dsl::ir::RequirementUsage {
                        short_name: ::std::option::Option::None,
                        name: ::std::string::String::from(#fname_sysml),
                        type_name: ::std::option::Option::Some(::std::string::String::from(#ty_name)),
                        multiplicity: #mult_tok,
                        subsets: #subsets_tok,
                        doc: #fdoc_tok,
                        subject: ::std::option::Option::None,
                        nested_requirements: ::std::vec![],
                        satisfies: ::std::vec![],
                        verifies: ::std::vec![],
                        attributes: ::std::vec![],
                    }
                });
            } else {
                // Default: typed attribute usage
                if !specializes_paths.is_empty() {
                    let mut akv = KvArgs::default();
                    for a in &field.attrs {
                        if is_sysml_attr(a, "attr") {
                            if let Meta::List(_) = &a.meta {
                                akv = a.parse_args()?;
                            }
                        }
                    }
                    let mut redefs: Vec<String> = akv
                        .get_all_str("redefines")
                        .into_iter()
                        .map(normalize_redefines_name)
                        .collect();
                    if redefs.is_empty() && akv.has_flag("redefines") {
                        redefs.push(fname_sysml_default.clone());
                    }
                    for r in redefs
                        .iter()
                        .filter(|_| !inherits_from_usage && !akv.has_flag("sysml_only"))
                    {
                        if !r.contains("::") && !r.contains('.') {
                            let r_str = r.as_str();
                            let ancestor_checks = specializes_paths
                                .iter()
                                .map(|base_path| quote!(#base_path::__sysml_has_field(#r_str)));
                            redef_checks.push(quote! {
                                const _: () = assert!(
                                    #(#ancestor_checks)||*,
                                    concat!("`redefines` target field `", #r_str, "` does not exist on any specialized ancestor part")
                                );
                            });
                        }
                    }
                }
                attr_tokens.push(build_attr_usage_tokens(
                    &fname_rust,
                    &field.ty,
                    &field.attrs,
                )?);
            }

            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    // Build IR & compile-time checks for `perform action`
    let mut perform_tokens = Vec::new();
    let mut perform_impls = Vec::new();
    let ident = &item.ident;
    for p in &performs {
        let pname = p
            .sysml_name
            .clone()
            .unwrap_or_else(|| snake_to_camel(&p.local_name.to_string()));
        let apath = &p.action_path;
        let aname = path_to_sysml_string(apath);
        perform_tokens.push(quote! {
            ::sysml_dsl::ir::PerformAction {
                name: ::std::option::Option::Some(::std::string::String::from(#pname)),
                action_type: ::std::option::Option::Some(::std::string::String::from(#aname)),
                references: ::std::option::Option::None,
                redefines: ::std::vec![],
                detail: ::std::option::Option::None,
            }
        });
        perform_impls.push(quote! {
            impl ::sysml_dsl::core_contracts::Performs<#apath> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_action_core::<#apath>(); };
        });
    }

    // Build IR & compile-time checks for `satisfy`
    let mut satisfy_tokens = Vec::new();
    let mut satisfy_impls = Vec::new();
    for s in &satisfies {
        let rpath = &s.req_path;
        let by_tok = quote_opt_str(&s.by);
        let asserted = s.asserted;
        let req_expr = if let Some(raw) = &s.raw_req_name {
            quote!(::std::string::String::from(#raw))
        } else {
            quote!(::std::string::String::from(<#rpath as ::sysml_dsl::core_contracts::SysmlRequirementCore>::SYSML_NAME))
        };
        // A binding needs the typed form: its redefinitions resolve against the requirement def.
        let is_typed = s.raw_req_name.is_none() || !s.bindings.is_empty();
        let (binding_tokens, binding_checks) = bind_tokens(ident, rpath, &s.bindings)?;
        satisfy_tokens.push(quote! {
            ::sysml_dsl::ir::SatisfyStmt {
                asserted: #asserted,
                is_typed: #is_typed,
                name: ::std::option::Option::None,
                requirement: #req_expr,
                by: #by_tok,
                bindings: ::std::vec![#(#binding_tokens),*],
            }
        });
        satisfy_impls.push(binding_checks);
        let id_check = if let Some(exp_id) = &s.expected_id {
            quote! {
                const _: () = {
                    if !::sysml_dsl::core_contracts::const_str_eq(<#rpath as ::sysml_dsl::core_contracts::SysmlRequirementCore>::REQ_ID, #exp_id) {
                        panic!("SysML requirement ID mismatch in #[sysml::satisfy]");
                    }
                };
            }
        } else {
            quote!()
        };
        let subject_check = if s.raw_req_name.is_none() && s.by.is_none() {
            let span = rpath.span();
            quote::quote_spanned! {span=>
                const _: fn() = || {
                    ::sysml_dsl::core_contracts::assert_satisfies_subject::<
                        #ident,
                        <#rpath as ::sysml_dsl::core_contracts::SysmlRequirementCore>::Subject,
                    >();
                };
            }
        } else {
            quote!()
        };
        satisfy_impls.push(quote! {
            impl ::sysml_dsl::core_contracts::Satisfies<#rpath> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_requirement_core::<#rpath>(); };
            #id_check
            #subject_check
        });
    }

    // Build IR & compile-time checks for `verify`
    let mut verify_tokens = Vec::new();
    let mut verify_impls = Vec::new();
    for v in &verifies {
        let rpath = &v.req_path;
        let by_tok = quote_opt_str(&v.by);
        verify_tokens.push(quote! {
            ::sysml_dsl::ir::VerifyStmt {
                requirement: ::std::string::String::from(<#rpath as ::sysml_dsl::core_contracts::SysmlRequirementCore>::SYSML_NAME),
                by: #by_tok,
            }
        });
        let id_check = if let Some(exp_id) = &v.expected_id {
            quote! {
                const _: () = {
                    if !::sysml_dsl::core_contracts::const_str_eq(<#rpath as ::sysml_dsl::core_contracts::SysmlRequirementCore>::REQ_ID, #exp_id) {
                        panic!("SysML requirement ID mismatch in #[sysml::verify]");
                    }
                };
            }
        } else {
            quote!()
        };
        verify_impls.push(quote! {
            impl ::sysml_dsl::core_contracts::Verifies<#rpath> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_requirement_core::<#rpath>(); };
            #id_check
        });
    }

    // Build IR & compile-time checks for `connect` / `interface ... connect`
    let mut conn_tokens = Vec::new();
    let mut conn_checks = Vec::new();
    for c in &connects {
        let aliases = pl.as_ref().map(|c| c.aliases.as_slice()).unwrap_or(&[]);
        let from_inh = inherited_access(&c.from_expr, aliases, &declared_field_names)
            .or_else(|| product_core_access(&c.from_expr, &declared_fields));
        let to_inh = inherited_access(&c.to_expr, aliases, &declared_field_names)
            .or_else(|| product_core_access(&c.to_expr, &declared_fields));
        let from_str = c.from_sysml.clone().unwrap_or_else(|| match &from_inh {
            Some((_, s)) => s.clone(),
            None => expr_chain_to_sysml(&c.from_expr),
        });
        let to_str = c.to_sysml.clone().unwrap_or_else(|| match &to_inh {
            Some((_, s)) => s.clone(),
            None => expr_chain_to_sysml(&c.to_expr),
        });
        let cname_tok = quote_opt_str(&c.name);
        let from_access = match from_inh {
            Some((t, _)) => t,
            None => prefix_with_self_param(&c.from_expr),
        };
        let to_access = match to_inh {
            Some((t, _)) => t,
            None => prefix_with_self_param(&c.to_expr),
        };

        let conn_tbd_tok = match &c.tbd {
            Some((reason, span)) => {
                let kind = if c.interface_path.is_some() {
                    "Element"
                } else {
                    "Channel"
                };
                crate::tbd::quote_marks(&[crate::tbd::mark_tokens(
                    kind, reason, None, None, *span,
                )?])
            }
            None => quote!(::std::vec![]),
        };
        if let Some(iface) = &c.interface_path {
            let iface_name = path_to_sysml_string(iface);
            conn_tokens.push(quote! {
                ::sysml_dsl::ir::ConnectionUsage {
                    kind: ::sysml_dsl::ir::ConnectionKind::Interface,
                    is_abstract: false,
                    name: #cname_tok,
                    type_name: ::std::option::Option::Some(::std::string::String::from(#iface_name)),
                    multiplicity: ::std::option::Option::None,
                    subsets: ::std::vec![],
                    from: ::std::option::Option::Some(::std::string::String::from(#from_str)),
                    to: ::std::option::Option::Some(::std::string::String::from(#to_str)),
                    doc: ::std::option::Option::None,
                    tbd: #conn_tbd_tok,
                    attributes: ::std::vec![],
                }
            });
            if is_text(&c.from_expr) || is_text(&c.to_expr) {
                continue;
            }
            let from_spanned = quote::quote_spanned!(c.from_expr.span()=> &#from_access);
            let to_spanned = quote::quote_spanned!(c.to_expr.span()=> &#to_access);
            let call = quote::quote_spanned!(c.to_expr.span()=>
                ::sysml_dsl::core_contracts::assert_interface_connect_core::<#iface>(#from_spanned, #to_spanned)
            );
            conn_checks.push(quote! {
                const _: fn(&#ident) = |s: &#ident| {
                    #call;
                };
            });
        } else {
            let ctype_tok = quote_opt_str(&c.connection_type);
            let kind = match c.untyped_interface {
                true => quote!(Interface),
                false => quote!(Connection),
            };
            conn_tokens.push(quote! {
                ::sysml_dsl::ir::ConnectionUsage {
                    kind: ::sysml_dsl::ir::ConnectionKind::#kind,
                    is_abstract: false,
                    name: #cname_tok,
                    type_name: #ctype_tok,
                    multiplicity: ::std::option::Option::None,
                    subsets: ::std::vec![],
                    from: ::std::option::Option::Some(::std::string::String::from(#from_str)),
                    to: ::std::option::Option::Some(::std::string::String::from(#to_str)),
                    doc: ::std::option::Option::None,
                    tbd: #conn_tbd_tok,
                    attributes: ::std::vec![],
                }
            });
            if is_text(&c.from_expr) || is_text(&c.to_expr) {
                continue;
            }
            let from_spanned = quote::quote_spanned!(c.from_expr.span()=> &#from_access);
            let to_spanned = quote::quote_spanned!(c.to_expr.span()=> &#to_access);
            if c.tbd.is_some() || c.connection_type.is_some() {
                // TBD channel or typed SysML `connection`: field paths are checked, port type equality is not.
                conn_checks.push(quote! {
                    const _: fn(&#ident) = |s: &#ident| {
                        let _ = (#from_spanned, #to_spanned);
                    };
                });
            } else {
                let call = quote::quote_spanned!(c.to_expr.span()=>
                    ::sysml_dsl::core_contracts::assert_ports_connect_core(#from_spanned, #to_spanned)
                );
                conn_checks.push(quote! {
                    const _: fn(&#ident) = |s: &#ident| {
                        #call;
                    };
                });
            }
        }
    }

    // Build IR & compile-time checks for `exhibit state`
    let mut exhibit_tokens = Vec::new();
    let mut exhibit_checks = Vec::new();
    for (ename, estate, inline) in &exhibits {
        let state_ty_name = path_to_sysml_string(estate);
        exhibit_checks.push(quote! {
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_state_core::<#estate>(); };
        });
        if *inline {
            exhibit_tokens.push(quote! {
                {
                    let sd = <#estate as ::sysml_dsl::ir::SysmlState>::state_def();
                    ::sysml_dsl::ir::StateUsage {
                        name: ::std::string::String::from(#ename),
                        type_name: ::std::option::Option::None,
                        is_exhibit: true,
                        doc: sd.doc,
                        entry_action: sd.entry_action,
                        do_action: sd.do_action,
                        exit_action: sd.exit_action,
                        states: sd.states,
                        transitions: sd.transitions,
                        initial_state: sd.initial_state,
                        is_parallel: sd.is_parallel,
                        tbd: sd.tbd,
                    }
                }
            });
        } else {
            exhibit_tokens.push(quote! {
                ::sysml_dsl::ir::StateUsage {
                    name: ::std::string::String::from(#ename),
                    type_name: ::std::option::Option::Some(::std::string::String::from(#state_ty_name)),
                    is_exhibit: true,
                    doc: ::std::option::Option::None,
                    entry_action: ::std::option::Option::None,
                    do_action: ::std::option::Option::None,
                    exit_action: ::std::option::Option::None,
                    states: ::std::vec![],
                    transitions: ::std::vec![],
                    tbd: ::std::vec![],
                    ..::std::default::Default::default()
                }
            });
        }
    }

    let comments = extract_comments(&item.attrs)?;
    let comment_tokens: Vec<TokenStream> = comments
        .iter()
        .map(|(cname, body)| {
            let cname_tok = quote_opt_str(cname);
            quote! {
                ::sysml_dsl::ir::Comment {
                    name: #cname_tok,
                    body: ::std::string::String::from(#body),
                }
            }
        })
        .collect();

    let refinements = extract_refinements(&item.attrs, &sysml_name)?;
    let ref_tokens: Vec<TokenStream> = refinements
        .iter()
        .map(|(c, s)| {
            quote! {
                ::sysml_dsl::ir::RefinementDependency {
                    client: ::std::string::String::from(#c),
                    supplier: ::std::string::String::from(#s),
                }
            }
        })
        .collect();

    let spec_impls = specializes_paths.iter().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_part_core::<#base>(); };
        }
    });

    let mut seen_subject_bases = std::collections::BTreeSet::new();
    seen_subject_bases.insert(ident.to_string());
    let mut satisfies_subject_impls = vec![quote! {
        impl ::sysml_dsl::core_contracts::SatisfiesSubject<#ident> for #ident {}
    }];
    for base in &specializes_paths {
        if seen_subject_bases.insert(path_to_sysml_string(base)) {
            satisfies_subject_impls.push(quote! {
                impl ::sysml_dsl::core_contracts::SatisfiesSubject<#base> for #ident {}
            });
        }
    }

    let independent_impls = independent_paths.iter().map(|other| {
        quote! {
            impl ::sysml_dsl::core_contracts::IndependentFrom<#other> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_part_core::<#other>(); };
        }
    });

    let mut alloc_tokens = Vec::new();
    let mut alloc_checks = Vec::new();
    for a in &allocates {
        let aname_tok = quote_opt_str(&a.name);
        let from_s = a
            .from_sysml
            .clone()
            .unwrap_or_else(|| expr_chain_to_sysml(&a.from_expr));
        let to_s = a
            .to_sysml
            .clone()
            .unwrap_or_else(|| expr_chain_to_sysml(&a.to_expr));
        let from_acc = prefix_with_self_param(&a.from_expr);
        let to_acc = prefix_with_self_param(&a.to_expr);
        alloc_tokens.push(quote! {
            ::sysml_dsl::ir::AllocationUsage {
                name: #aname_tok,
                from: ::std::string::String::from(#from_s),
                to: ::std::string::String::from(#to_s),
                doc: ::std::option::Option::None,
            }
        });
        if !is_text(&a.from_expr) && !is_text(&a.to_expr) {
            alloc_checks.push(quote! {
                const _: fn(&#ident) = |s| {
                    let _ = &#from_acc;
                    let _ = &#to_acc;
                };
            });
        }
    }

    let fill_values = has_values.then(|| crate::values::fill_part(&item.ident));

    let own_field_checks = declared_field_names
        .iter()
        .map(|n| quote!(::sysml_dsl::core_contracts::const_str_eq(name, #n)));
    let parent_field_checks = specializes_paths
        .iter()
        .map(|base| quote!(#base::__sysml_has_field(name)));
    let has_field_expr = quote!(false #(|| #own_field_checks)* #(|| #parent_field_checks)*);

    let def_tbd_tok = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    let usage_attrs = item.attrs.clone();
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);
    let usage_fn = as_usage(&kv, &usage_attrs, &item.ident, &rcfg)?;
    let (pl_tok, pl_extra) = match pl {
        Some(c) => (c.mark, c.extra),
        None => (quote!(::std::option::Option::None), quote!()),
    };

    Ok(quote! {
        #item

        #auto_default_impl
        #values_impls

        #sysml_fields_impl

        impl #ident {
            #[doc(hidden)]
            #[allow(dead_code)]
            pub const fn __sysml_has_field(name: &str) -> bool {
                #has_field_expr
            }
        }

        impl ::sysml_dsl::core_contracts::SysmlPartCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl ::sysml_dsl::ir::SysmlPart for #ident {
            fn part_def() -> ::sysml_dsl::ir::PartDef {
                #[allow(unused_mut)]
                let mut d = ::sysml_dsl::ir::PartDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    is_individual: #is_individual,
                    is_variation: false,
                    doc: #doc_tok,
                    comments: ::std::vec![#(#comment_tokens),*],
                    specializes: #spec_tok,
                    attributes: ::std::vec![#(#attr_tokens),*],
                    parts: ::std::vec![#(#part_tokens),*],
                    variants: ::std::vec![],
                    ports: ::std::vec![#(#port_tokens),*],
                    items: ::std::vec![#(#item_tokens),*],
                    performs: ::std::vec![#(#perform_tokens,)* #(#perform_refs),*],
                    connections: ::std::vec![#(#conn_tokens),*],
                    allocations: ::std::vec![#(#alloc_tokens),*],
                    exhibit_states: ::std::vec![#(#exhibit_tokens),*],
                    requirements: ::std::vec![#(#req_tokens),*],
                    satisfies: ::std::vec![#(#satisfy_tokens),*],
                    verifies: ::std::vec![#(#verify_tokens),*],
                    refinements: ::std::vec![#(#ref_tokens),*],
                    fmea: ::std::vec![#(#fmea_tokens),*],
                    asil_decompositions: ::std::vec![#(#asil_decomp_tokens),*],
                    tbd: #def_tbd_tok,
                    attribute_defs: ::std::vec![],
                    enum_defs: ::std::vec![],
                    flows: ::std::vec![#(#flow_tokens),*],
                    bindings: ::std::vec![#(#binding_tokens),*],
                    pl: #pl_tok,
                };
                #(<#nested_defs as ::sysml_dsl::ir::SysmlNested>::nest(&mut d);)*
                #fill_values
                d
            }
        }

        const _: fn() = || {
            #(#field_type_checks)*
        };

        #(#spec_impls)*
        #(#satisfies_subject_impls)*
        #(#redef_checks)*
        #(#independent_impls)*
        #(#asil_decomp_checks)*
        #(#perform_impls)*
        #(#satisfy_impls)*
        #(#verify_impls)*
        #(#conn_checks)*
        #(#alloc_checks)*
        #(#exhibit_checks)*
        #(#link_checks)*
        #usage_fn
        #pl_extra
    })
}

/// A `connect` end `rover.core.x.y` where `rover` is a field typed by a product: the product's Rust struct
/// has no fields for its core's parts, so the access tokens type-check `x.y` against the product's core
/// (`PlProduct::Core`), and the SysML path is `rover.x.y` (the product specializes its core).
fn product_core_access(
    expr: &Expr,
    fields: &[(String, String, Type)],
) -> Option<(TokenStream, String)> {
    let mut members = Vec::new();
    let mut cur = expr;
    while let Expr::Field(ef) = cur {
        members.push(ef.member.clone());
        cur = &ef.base;
    }
    let Expr::Path(ep) = cur else { return None };
    let root = ep.path.get_ident()?.to_string();
    members.reverse();
    let named = |m: &syn::Member| match m {
        syn::Member::Named(id) => Some(id.to_string()),
        syn::Member::Unnamed(_) => None,
    };
    if members.len() < 2 || named(&members[0]).as_deref() != Some("core") {
        return None;
    }
    let (_, sysml_root, ty) = fields.iter().find(|(r, _, _)| *r == root)?;
    let rest = &members[1..];
    let mut sysml = vec![sysml_root.clone()];
    sysml.extend(rest.iter().map(|m| match m {
        syn::Member::Named(id) => snake_to_camel(&id.to_string()),
        syn::Member::Unnamed(i) => i.index.to_string(),
    }));
    let tokens = quote::quote_spanned!(expr.span()=>
        ::sysml_dsl::core_contracts::pl_inherited::<
            <#ty as ::sysml_dsl::core_contracts::PlProduct>::Core
        >() #(.#rest)*
    );
    Some((tokens, sysml.join(".")))
}

/// A `connect` end rooted at a product-line alias (`core.base_a.aux_in`, `feat_a.mod_a.out`)
/// that is not a field of this struct: the access tokens type-check it against the inherited
/// type, and the SysML path drops the alias (`baseA.auxIn`: the element is inherited).
fn inherited_access(
    expr: &Expr,
    aliases: &[(String, TokenStream)],
    own_fields: &[String],
) -> Option<(TokenStream, String)> {
    let mut members = Vec::new();
    let mut cur = expr;
    while let Expr::Field(ef) = cur {
        members.push(ef.member.clone());
        cur = &ef.base;
    }
    let Expr::Path(ep) = cur else { return None };
    let root = ep.path.get_ident()?.to_string();
    if members.is_empty() || own_fields.iter().any(|f| *f == root) {
        return None;
    }
    let (_, ty) = aliases.iter().find(|(n, _)| *n == root)?;
    members.reverse();
    let sysml = members
        .iter()
        .map(|m| match m {
            syn::Member::Named(id) => snake_to_camel(&id.to_string()),
            syn::Member::Unnamed(i) => i.index.to_string(),
        })
        .collect::<Vec<_>>()
        .join(".");
    let tokens = quote::quote_spanned!(expr.span()=>
        ::sysml_dsl::core_contracts::pl_inherited::<#ty>() #(.#members)*
    );
    Some((tokens, sysml))
}

/// Expands `#[sysml::variation(of = BasePart)]` on a Rust `enum` whose tuple variants
/// name concrete product-line variants specializing `BasePart`.
pub fn expand_variation(args: TokenStream, mut item: syn::ItemEnum) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let is_no_std = has_no_std_mode(&kv, &item.attrs);
    let rcfg = reflect_cfg(is_no_std);
    let doc = extract_doc(&item.attrs);
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());

    let base_path = kv.get_path("of");
    let spec_names: Vec<String> = base_path.iter().map(path_to_sysml_string).collect();

    let mut variant_tokens = Vec::new();
    let mut variant_checks = Vec::new();

    for v in &mut item.variants {
        let vdoc = extract_doc(&v.attrs);
        let vdoc_tok = quote_opt_str(&vdoc);
        let vname_rust = v.ident.to_string();
        let vname_sysml = extract_sysml_name_override(&v.attrs)?
            .unwrap_or_else(|| snake_to_camel(&crate::util::camel_to_snake(&vname_rust)));

        let payload_ty = match &v.fields {
            Fields::Unnamed(u) if u.unnamed.len() == 1 => u.unnamed[0].ty.clone(),
            _ => {
                return Err(syn::Error::new_spanned(
                    v,
                    "#[sysml::variation] variants must be single-field tuple variants like `Compact(Battery2Ah)`",
                ));
            }
        };

        let (ty_name, _, _) = analyze_rust_type(&payload_ty);
        variant_checks.push(quote! {
            ::sysml_dsl::core_contracts::assert_part_core::<#payload_ty>();
        });
        if let Some(base) = &base_path {
            variant_checks.push(quote! {
                ::sysml_dsl::core_contracts::assert_specializes::<#payload_ty, #base>();
            });
        }
        variant_tokens.push(quote! {
            ::sysml_dsl::ir::VariantPart {
                name: ::std::string::String::from(#vname_sysml),
                type_name: ::std::string::String::from(#ty_name),
                doc: #vdoc_tok,
            }
        });
        v.attrs = strip_sysml_attrs(std::mem::take(&mut v.attrs));
    }

    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);
    let spec_tok = quote_vec_str(&spec_names);
    let base_impl = base_path.as_ref().map(|base| {
        quote! {
            impl ::sysml_dsl::core_contracts::Specializes<#base> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_part_core::<#base>(); };
        }
    });

    let def_tbd_tok = crate::tbd::tbd_vec_tokens(&item.attrs)?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));

    Ok(quote! {
        #item

        impl ::sysml_dsl::core_contracts::SysmlPartCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #base_impl

        #rcfg
        impl ::sysml_dsl::ir::SysmlPart for #ident {
            fn part_def() -> ::sysml_dsl::ir::PartDef {
                ::sysml_dsl::ir::PartDef {
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: false,
                    is_individual: false,
                    is_variation: true,
                    doc: #doc_tok,
                    comments: ::std::vec![],
                    specializes: #spec_tok,
                    attributes: ::std::vec![],
                    parts: ::std::vec![],
                    variants: ::std::vec![#(#variant_tokens),*],
                    ports: ::std::vec![],
                    items: ::std::vec![],
                    performs: ::std::vec![],
                    connections: ::std::vec![],
                    allocations: ::std::vec![],
                    exhibit_states: ::std::vec![],
                    requirements: ::std::vec![],
                    satisfies: ::std::vec![],
                    verifies: ::std::vec![],
                    refinements: ::std::vec![],
                    fmea: ::std::vec![],
                    asil_decompositions: ::std::vec![],
                    tbd: #def_tbd_tok,
                    attribute_defs: ::std::vec![],
                    enum_defs: ::std::vec![],
                    flows: ::std::vec![],
                    bindings: ::std::vec![],
                    pl: ::std::option::Option::None,
                }
            }
        }

        const _: fn() = || {
            #(#variant_checks)*
        };
    })
}

/// Unwrap `Vec<T>`, `Option<T>`, or `[T; N]` to inspect `T` for compile-time trait checks.
fn unwrap_container_type(ty: &syn::Type) -> Option<syn::Type> {
    if let syn::Type::Path(tp) = ty {
        if let Some(last) = tp.path.segments.last() {
            let id = last.ident.to_string();
            if id == "Vec" || id == "Option" {
                if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        return Some(inner.clone());
                    }
                }
            }
            if id == "Box" {
                if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        return Some(inner.clone());
                    }
                }
            }
        }
        return Some(ty.clone());
    }
    if let syn::Type::Array(arr) = ty {
        return Some((*arr.elem).clone());
    }
    None
}

// Keep unused import warning away if Punctuated isn't directly referenced
#[allow(dead_code)]
type _UnusedPunctuated = Punctuated<Path, Token![,]>;

/// `#[sysml::part(usage)]` / `#[sysml::part(inline)]`: this struct as a part usage.
fn as_usage(
    kv: &KvArgs,
    attrs: &[syn::Attribute],
    ident: &Ident,
    rcfg: &TokenStream,
) -> syn::Result<TokenStream> {
    let kind = match (kv.has_flag("snapshot"), kv.has_flag("timeslice")) {
        (true, _) => Some(quote!(Snapshot)),
        (_, true) => Some(quote!(Timeslice)),
        _ => None,
    };
    if !kv.has_flag("usage") && !kv.has_flag("inline") && kind.is_none() {
        return Ok(quote!());
    }
    let mut portions = Vec::new();
    let mut conditions = Vec::new();
    for attr in attrs {
        if is_sysml_attr(attr, "portions") {
            portions.extend(attr.parse_args::<PathList>()?.paths);
        } else if is_sysml_attr(attr, "assert_constraint") {
            conditions.push(attr.parse_args::<LitStr>()?.value());
        }
    }
    let conditions = quote_vec_str(&conditions);
    let is_then = kv.has_flag("then");
    let as_portion = kind.map(|kind| {
        quote! {
            /// This struct as a snapshot or time slice of the part that lists it.
            #[doc(hidden)]
            pub fn __sysml_portion() -> ::sysml_dsl::ir::PortionUsage {
                let kind = ::sysml_dsl::ir::PortionKind::#kind;
                ::sysml_dsl::ir::PortionUsage::of_body(kind, #is_then, #conditions, Self::__sysml_usage())
            }
        }
    });
    let subsets = quote_vec_str(&kv.get_all_str("subsets"));
    let redefines = quote_vec_str(&kv.get_all_str("redefines"));
    let mult = quote_opt_mult(&kv.get_str("mult").map(|m| parse_multiplicity_str(&m)));
    let value = quote_opt_str(&kv.get_str("default"));
    let (is_ref, is_bare_ref) = (kv.has_flag("ref"), kv.has_flag("bare_ref"));
    let (is_ordered, bound) = (kv.has_flag("ordered"), kv.has_flag("bound"));
    let anonymous = kv
        .has_flag("anonymous")
        .then(|| quote!(u.name = ::std::option::Option::None;));
    Ok(quote! {
        #rcfg
        impl #ident {
            #[doc(hidden)]
            pub fn __sysml_usage() -> ::sysml_dsl::ir::PartUsage {
                let mut u = <Self as ::sysml_dsl::ir::SysmlPart>::part_def().into_usage();
                #anonymous
                u.subsets = #subsets;
                u.redefines = #redefines;
                u.multiplicity = #mult;
                u.default_value = #value;
                u.value_is_bound = #bound;
                u.is_ref = #is_ref;
                u.is_bare_ref = #is_bare_ref;
                u.is_ordered = #is_ordered;
                u.portions = ::std::vec![#(#portions::__sysml_portion()),*];
                u
            }
            #as_portion
        }
    })
}

/// An end given as text is a SysML path that rustc cannot check.
fn is_text(e: &Expr) -> bool {
    matches!(e, Expr::Lit(_))
}
