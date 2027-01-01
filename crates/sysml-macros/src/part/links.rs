//! What a part says about other elements: `perform`, `satisfy`, `verify`, `connect`, `allocate`
//! and `exhibit`. Each becomes a piece of the model and the checks `rustc` makes of it.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Expr, Ident, Path, Token, Type};

use super::args::{
    AllocateArgs, BindArg, BindTarget, ConnectArgs, End, PerformArgs, Performed, ReqLinkArgs,
};
use super::fields::FieldsOut;
use super::Expanded;
use crate::in_place::InPlace;
use crate::links::TypeRef;
use crate::util::{
    element_name, parse_multiplicity_str, path_to_sysml_string, quote_opt_mult, quote_opt_str,
    quote_vec_str, snake_to_camel, KvArgs, RefName,
};

/// `#[sysml::perform(name: Action)]`.
pub fn performs(ident: &Ident, list: &[PerformArgs]) -> Expanded {
    let mut out = Expanded::default();
    let mut seen = std::collections::BTreeSet::new();
    for PerformArgs { what, usage } in list {
        let (mut name, mut action, mut elsewhere) = (usage.name.clone(), None, None);
        match what {
            Performed::Own(local, path) => {
                name.get_or_insert_with(|| snake_to_camel(&local.to_string()));
                action = path.as_ref();
            }
            Performed::Elsewhere(path) => elsewhere = Some(path),
        }
        let detail = match usage.has_detail() {
            true => {
                let usage = usage.model();
                // The name and what it redefines stand in the `PerformAction`.
                quote!(::std::option::Option::Some(::sysml_dsl::ir::ActionUsage {
                    name: ::std::string::String::new(),
                    redefines: ::std::vec::Vec::new(),
                    ..#usage
                }))
            }
            false => quote!(::std::option::Option::None),
        };
        let (name, elsewhere) = (quote_opt_str(&name), quote_opt_str(&elsewhere));
        let action_name = quote_opt_str(&action.map(RefName::of));
        let redefines = quote_vec_str(&usage.redefines);
        out.model.push(quote! {
            ::sysml_dsl::ir::PerformAction {
                name: #name,
                action_type: #action_name,
                references: #elsewhere,
                redefines: #redefines,
                detail: #detail,
            }
        });
        // A part may perform one action several times.
        let action = action.filter(|path| seen.insert(quote!(#path).to_string()));
        out.checks.extend(action.map(|path| {
            quote! {
                impl ::sysml_dsl::core_contracts::Performs<#path> for #ident {}
                const _: fn() = || { ::sysml_dsl::core_contracts::assert_action_core::<#path>(); };
            }
        }));
    }
    out
}

/// The `id = "..."` written with a requirement must be the requirement's own.
fn id_check(req: &Path, expected: &Option<String>, attribute: &str) -> TokenStream {
    let Some(expected) = expected else {
        return quote!();
    };
    let message = format!("SysML requirement ID mismatch in #[sysml::{attribute}]");
    quote! {
        const _: () = {
            if !::sysml_dsl::core_contracts::const_str_eq(<#req as ::sysml_dsl::core_contracts::SysmlRequirementCore>::REQ_ID, #expected) {
                panic!(#message);
            }
        };
    }
}

/// `#[sysml::satisfy(Requirement, bind(...))]` of a part or a specification: the model, and the
/// checks of the requirement.
pub fn satisfy(owner: &Ident, s: &ReqLinkArgs) -> syn::Result<Expanded> {
    let req = &s.req_path;
    let by = quote_opt_str(&s.by);
    let asserted = s.asserted;
    let own_name = quote_opt_str(&s.name);
    let name = match &s.raw_req_name {
        Some(raw) => quote!(::std::string::String::from(#raw)),
        None => element_name(req, "SysmlRequirementCore"),
    };
    // A binding needs the typed form: its redefinitions resolve against the requirement def.
    // A requirement that is itself a usage is no type.
    let is_typed = s.raw_req_name.is_none() || !s.bindings.is_empty() || s.name.is_some();
    let bindings = binds(owner, req, &s.bindings)?;
    let mut bound = bindings.model;
    bound.extend(s.values.requirement_bindings());
    let model = quote! {
        ::sysml_dsl::ir::SatisfyStmt {
            asserted: #asserted,
            is_typed: #is_typed
                && !<#req as ::sysml_dsl::core_contracts::SysmlRequirementCore>::IS_USAGE,
            name: #own_name,
            requirement: #name,
            by: #by,
            bindings: ::std::vec![#(#bound),*],
        }
    };
    let mut checks = bindings.checks;
    checks.push(requirement_check(s, "satisfy"));
    checks.push(s.values.check(req, false));
    Ok(Expanded {
        model: vec![model],
        checks,
    })
}

/// What a part satisfies.
pub fn satisfies(ident: &Ident, list: &[ReqLinkArgs]) -> syn::Result<Expanded> {
    let mut out = Expanded::default();
    for s in list {
        out.add(satisfy(ident, s)?);
        if s.raw_req_name.is_none() && s.by.is_none() {
            out.checks.push(subject_check(ident, &s.req_path));
        }
    }
    out.checks.extend(markers(ident, list, "Satisfies"));
    Ok(out)
}

/// `impl Satisfies<Requirement> for Part {}`, once for each requirement.
fn markers(ident: &Ident, list: &[ReqLinkArgs], name: &str) -> Vec<TokenStream> {
    let name = quote::format_ident!("{name}");
    let mut seen = std::collections::BTreeSet::new();
    let paths = list.iter().map(|s| &s.req_path);
    let paths = paths.filter(|req| seen.insert(quote!(#req).to_string()));
    paths
        .map(|req| quote!(impl ::sysml_dsl::core_contracts::#name<#req> for #ident {}))
        .collect()
}

/// The path is a requirement, with the `id` that is written.
fn requirement_check(link: &ReqLinkArgs, attribute: &str) -> TokenStream {
    let req = &link.req_path;
    let id_check = id_check(req, &link.expected_id, attribute);
    quote! {
        const _: fn() = || { ::sysml_dsl::core_contracts::assert_requirement_core::<#req>(); };
        #id_check
    }
}

/// The part must be what the requirement is about.
fn subject_check(ident: &Ident, req: &Path) -> TokenStream {
    let span = req.span();
    quote_spanned! {span=>
        const _: fn() = || {
            ::sysml_dsl::core_contracts::assert_satisfies_subject::<
                #ident,
                <#req as ::sysml_dsl::core_contracts::SysmlRequirementCore>::Subject,
            >();
        };
    }
}

/// `#[sysml::verify(Requirement)]` of a part, a specification or a verification.
pub fn verify(v: &ReqLinkArgs) -> Expanded {
    let by = quote_opt_str(&v.by);
    let name = match &v.raw_req_name {
        Some(raw) => quote!(::std::string::String::from(#raw)),
        None => element_name(&v.req_path, "SysmlRequirementCore"),
    };
    let model = quote!(::sysml_dsl::ir::VerifyStmt { requirement: #name, by: #by });
    Expanded {
        model: vec![model],
        checks: vec![requirement_check(v, "verify")],
    }
}

/// What a part or a verification verifies.
pub fn verifies(ident: &Ident, list: &[ReqLinkArgs]) -> Expanded {
    let mut out = Expanded::default();
    list.iter().for_each(|v| out.add(verify(v)));
    out.checks.extend(markers(ident, list, "Verifies"));
    out
}

/// A `bind(...)` list (C3 / D6): the requirement field and every segment of the design path must
/// exist (field access in a never-called closure), and the two sides must have the same dimension
/// and unit symbol (`const` assertion over the generated `SysmlFields` tables).
fn binds(ident: &Ident, req: &Path, list: &[BindArg]) -> syn::Result<Expanded> {
    let mut out = Expanded::default();
    for b in list {
        let field = &b.req_field;
        out.checks.push(quote! {
            const _: fn(&#req) = |r: &#req| { let _ = &r.#field; };
        });
        match &b.target {
            BindTarget::Path(segs) => bind_path(ident, req, field, segs, &mut out),
            BindTarget::Budget(role) => bind_budget(req, field, role, &mut out)?,
        }
    }
    Ok(out)
}

/// The entry of the requirement's field in its table of names and units.
fn requirement_entry(req: &Path, field: &str) -> TokenStream {
    let cc = quote!(::sysml_dsl::core_contracts);
    quote!(#cc::field_entry(<#req as #cc::SysmlFields>::SYSML_FIELDS, #field))
}

fn bind_path(ident: &Ident, req: &Path, field: &Ident, segs: &[Ident], out: &mut Expanded) {
    let cc = quote!(::sysml_dsl::core_contracts);
    let names: Vec<String> = segs.iter().map(|i| i.to_string()).collect();
    let source = format!("self.{}", names.join("."));
    out.checks.push(quote! {
        const _: fn(&#ident) = |s: &#ident| { let _ = &s.#(#segs).*; };
    });
    // SysML name of each segment, read from the owner's field table.
    let mut name_parts = Vec::new();
    let mut leaf_entry = quote!();
    for (k, seg) in names.iter().enumerate() {
        let owner = &segs[..k];
        let owner = match owner.is_empty() {
            true => quote!(|s: &#ident| s),
            false => quote!(|s: &#ident| &s.#(#owner).*),
        };
        let entry = quote!(#cc::field_entry(#cc::fields_of(#owner), #seg));
        name_parts.push(quote!(::sysml_dsl::ir::names::escape_sysml_name(#entry.1)));
        leaf_entry = entry;
    }
    let (span, field) = (field.span(), field.to_string());
    let req_entry = requirement_entry(req, &field);
    out.checks.push(quote_spanned! {span=>
        const _: () = #cc::units::assert_bind_units(#field, #req_entry.2, #source, #leaf_entry.2);
    });
    out.model.push(quote! {
        ::sysml_dsl::ir::RequirementBinding {
            attribute: ::std::string::String::from(#req_entry.1),
            value: ::std::option::Option::Some([#(#name_parts),*].join(".").into()),
            total: ::std::option::Option::None,
        }
    });
}

fn bind_budget(req: &Path, field: &Ident, role: &Ident, out: &mut Expanded) -> syn::Result<()> {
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
    let cc = quote!(::sysml_dsl::core_contracts);
    let source = format!("budget({role})");
    let variant = Ident::new(variant, role.span());
    let (span, field) = (field.span(), field.to_string());
    let req_entry = requirement_entry(req, &field);
    out.checks.push(quote_spanned! {span=>
        const _: () = #cc::units::assert_bind_units(#field, #req_entry.2, #source, #unit);
    });
    out.model.push(quote! {
        ::sysml_dsl::ir::RequirementBinding {
            attribute: ::std::string::String::from(#req_entry.1),
            value: ::std::option::Option::None,
            total: ::std::option::Option::Some(::sysml_dsl::ir::BudgetRole::#variant),
        }
    });
    Ok(())
}

/// What the ends of a `connect` can start from, besides the part's own fields.
pub struct Reach<'a> {
    /// Product-line names of inherited elements (`core`, `feat_a`) and their types.
    pub aliases: &'a [(String, TokenStream)],
    pub fields: &'a FieldsOut,
}

impl Reach<'_> {
    /// The Rust expression that reads an end from `s`, and its SysML path.
    fn resolve(&self, end: &End) -> (TokenStream, String) {
        let (access, path) = self.resolve_expr(&end.expr);
        (access, end.sysml.clone().unwrap_or(path))
    }

    fn resolve_expr(&self, end: &Expr) -> (TokenStream, String) {
        let inherited = inherited_access(end, self.aliases, &self.fields.names)
            .or_else(|| product_core_access(end, &self.fields.types));
        let (access, path) = inherited.unwrap_or_else(|| own_access(end));
        (quote_spanned!(end.span()=> &#access), path)
    }
}

/// `a.b.c` as `s.a.b.c`, for a compile-time check, and its SysML path.
fn own_access(expr: &Expr) -> (TokenStream, String) {
    let access = quote_spanned!(expr.span()=> s.#expr);
    (access, expr_chain_to_sysml(expr))
}

/// `end(three = c)` of a connection, and the check that `c` is there.
fn more_end(
    owner: &Ident,
    (name, target): &(Option<String>, Expr),
    reach: &Reach,
) -> (TokenStream, TokenStream) {
    let (access, path) = reach.resolve_expr(target);
    let name = quote_opt_str(name);
    let end = quote!(::sysml_dsl::ir::ConnectionEnd {
        name: #name,
        target: ::std::string::String::from(#path),
    });
    let check = match is_text(target) {
        true => quote!(),
        false => quote!(const _: fn(&#owner) = |s| { let _ = #access; };),
    };
    (end, check)
}

/// `#[sysml::connect(from = a.p1, to = b.p2)]`, with or without an interface.
pub fn connects(ident: &Ident, list: &[ConnectArgs], reach: &Reach) -> syn::Result<Expanded> {
    let mut out = Expanded::default();
    for c in list {
        let ends = c.ends.as_ref();
        let resolved = ends.map(|(from, to)| (reach.resolve(from), reach.resolve(to)));
        let (from, to) = resolved.as_ref().map(|(a, b)| (&a.1, &b.1)).unzip();
        let (from, to) = (quote_opt_str(&from), quote_opt_str(&to));
        let name = quote_opt_str(&c.name);
        let tbd = connection_tbd(c)?;
        let is_interface = c.interface_path.is_some() || c.untyped_interface;
        let kind = match is_interface {
            true => quote!(Interface),
            false => quote!(Connection),
        };
        let interface = c.interface_path.as_ref().map(RefName::of);
        let type_name =
            quote_opt_str(&interface.or_else(|| c.connection.as_ref().map(|t| t.name.clone())));
        let (is_abstract, is_nonunique) = (c.is_abstract, c.is_nonunique);
        let mult = quote_opt_mult(&c.mult.as_deref().map(parse_multiplicity_str));
        let (subsets, doc) = (quote_vec_str(&c.subsets), quote_opt_str(&c.doc));
        let (from_end, to_end) = (quote_opt_str(&c.from_end), quote_opt_str(&c.to_end));
        let more_ends = c.more_ends.iter().map(|end| more_end(ident, end, reach));
        let (more_ends, checks): (Vec<_>, Vec<_>) = more_ends.unzip();
        out.checks.extend(checks);
        let attributes = c.body.attributes()?;
        out.model.push(quote! {
            ::sysml_dsl::ir::ConnectionUsage {
                kind: ::sysml_dsl::ir::ConnectionKind::#kind,
                is_abstract: #is_abstract,
                name: #name,
                type_name: #type_name,
                multiplicity: #mult,
                is_nonunique: #is_nonunique,
                subsets: #subsets,
                from: #from,
                to: #to,
                from_end: #from_end,
                to_end: #to_end,
                more_ends: ::std::vec![#(#more_ends),*],
                doc: #doc,
                tbd: #tbd,
                attributes: #attributes,
            }
        });
        let definition = c.connection.as_ref().and_then(|t| t.path.as_ref());
        if let Some(ty) = c.interface_path.as_ref().or(definition) {
            out.checks.push(c.body.check(ty, true));
        }
        if let (Some((a, b)), Some((from, to))) = (ends, &resolved) {
            if !is_text(&a.expr) && !is_text(&b.expr) {
                out.checks
                    .push(connection_check(ident, c, b.expr.span(), &from.0, &to.0));
            }
        }
    }
    Ok(out)
}

fn connection_tbd(c: &ConnectArgs) -> syn::Result<TokenStream> {
    let Some((reason, span)) = &c.tbd else {
        return Ok(quote!(::std::vec![]));
    };
    let kind = match c.interface_path.is_some() {
        true => "Element",
        false => "Channel",
    };
    let mark = crate::tbd::mark_tokens(
        kind,
        reason,
        c.tbd_owner.clone(),
        c.tbd_resolve_by.clone(),
        *span,
    )?;
    Ok(crate::tbd::quote_marks(&[mark]))
}

fn connection_check(
    ident: &Ident,
    c: &ConnectArgs,
    span: proc_macro2::Span,
    from: &TokenStream,
    to: &TokenStream,
) -> TokenStream {
    let check = if let Some(iface) = &c.interface_path {
        quote_spanned!(span=>
            ::sysml_dsl::core_contracts::assert_interface_connect_core::<#iface, _, _, _, _, _>(#from, #to)
        )
    } else if c.tbd.is_some() || c.connection.is_some() {
        // TBD channel or typed SysML `connection`: field paths are checked, port type equality is not.
        quote!(let _ = (#from, #to))
    } else {
        quote_spanned!(span=>
            ::sysml_dsl::core_contracts::assert_ports_connect_core(#from, #to)
        )
    };
    quote! {
        const _: fn(&#ident) = |s: &#ident| {
            #check;
        };
    }
}

/// `#[sysml::allocate(from = ..., to = ...)]`.
pub fn allocates(ident: &Ident, list: &[AllocateArgs]) -> Expanded {
    let mut out = Expanded::default();
    for a in list {
        let name = quote_opt_str(&a.name);
        let (from_access, from) = own_access(&a.from.expr);
        let (to_access, to) = own_access(&a.to.expr);
        let from = a.from.sysml.as_ref().unwrap_or(&from);
        let to = a.to.sysml.as_ref().unwrap_or(&to);
        let doc = quote_opt_str(&a.doc);
        out.model.push(quote! {
            ::sysml_dsl::ir::AllocationUsage {
                name: #name,
                from: ::std::string::String::from(#from),
                to: ::std::string::String::from(#to),
                doc: #doc,
            }
        });
        if !is_text(&a.from.expr) && !is_text(&a.to.expr) {
            out.checks.push(quote! {
                const _: fn(&#ident) = |s| {
                    let _ = &#from_access;
                    let _ = &#to_access;
                };
            });
        }
    }
    out
}

/// `#[sysml::exhibit(name = "phases", state = StateType)]`.
pub struct Exhibit {
    pub name: String,
    pub state: Path,
    /// `inline`: the states are written in the usage, with no state definition.
    pub inline: bool,
    doc: Option<String>,
}

impl Exhibit {
    pub fn read(attr: &syn::Attribute) -> syn::Result<Self> {
        let args: KvArgs = attr.parse_args()?;
        let name = args.get_str("name");
        let state = args.get_path("state").ok_or_else(|| {
            syn::Error::new_spanned(
                attr,
                "expected `state = StateType` in #[sysml::exhibit(...)]",
            )
        })?;
        Ok(Self {
            name: name.unwrap_or_else(|| "stateMachine".to_string()),
            state,
            inline: args.has_flag("inline"),
            doc: args.get_str("doc"),
        })
    }
}

pub fn exhibits(list: &[Exhibit]) -> Expanded {
    let mut out = Expanded::default();
    for Exhibit {
        name,
        state,
        inline,
        doc,
    } in list
    {
        out.checks.push(quote! {
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_state_core::<#state>(); };
        });
        out.model.push(match inline {
            true => inline_state(name, state),
            false => typed_state(name, state, doc),
        });
    }
    out
}

fn inline_state(name: &str, state: &Path) -> TokenStream {
    quote! {
        {
            let sd = <#state as ::sysml_dsl::ir::SysmlState>::state_def();
            ::sysml_dsl::ir::StateUsage {
                name: ::std::string::String::from(#name),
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
    }
}

fn typed_state(name: &str, state: &Path, doc: &Option<String>) -> TokenStream {
    let type_name = RefName::of(state);
    let doc = quote_opt_str(doc);
    quote! {
        ::sysml_dsl::ir::StateUsage {
            name: ::std::string::String::from(#name),
            type_name: ::std::option::Option::Some(::std::string::String::from(#type_name)),
            is_exhibit: true,
            doc: #doc,
            ..::std::default::Default::default()
        }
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
    if members.is_empty() || own_fields.contains(&root) {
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

/// An end given as text is a SysML path that rustc cannot check.
fn is_text(e: &Expr) -> bool {
    matches!(e, Expr::Lit(_))
}

/// `#[sysml::metadata(Risk, set(level = 2.0))]`; the name of a kind that a library defines stands
/// in quotes.
pub struct Metadata {
    kind: TypeRef,
    values: InPlace,
}

impl Parse for Metadata {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let kind = input.parse()?;
        let mut values = InPlace::default();
        while input.parse::<Option<Token![,]>>()?.is_some() && !input.is_empty() {
            let key: Ident = input.parse()?;
            if key != "set" || !values.read(&key, input)? {
                let help = "after the kind of metadata comes `set(attribute = value, ..)`";
                return Err(syn::Error::new(key.span(), help));
            }
        }
        Ok(Self { kind, values })
    }
}

impl Metadata {
    /// The `MetadataUsage`, and the check that the kind has the attributes.
    pub fn expand(&self) -> (TokenStream, TokenStream) {
        let name = &self.kind.name;
        let values = self.values.settings().map(|s| {
            let (field, value) = s.name_and_formula();
            quote!((::std::string::String::from(#field), ::sysml_dsl::ir::Formula::from(#value)))
        });
        let usage = quote!(::sysml_dsl::ir::MetadataUsage {
            type_name: ::std::string::String::from(#name),
            values: ::std::vec![#(#values),*],
        });
        let check = self.kind.path.as_ref().map(|p| self.values.check(p, false));
        (usage, check.unwrap_or_default())
    }
}
