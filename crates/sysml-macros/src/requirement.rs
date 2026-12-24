//! Proc-macro expansions for `#[sysml::requirement]`, `#[sysml::specification]`,
//! and `#[sysml::verification]`.

use proc_macro2::TokenStream;
use quote::quote;
use std::collections::BTreeMap;
use syn::{Attribute, Expr, ExprLit, Fields, Ident, ItemStruct, Lit, LitStr, Meta, Path};

use crate::expr_transpile::{transpile_expr, ExprContext};
use crate::part::ReqLinkArgs;
use crate::units_check::check_requirement_dims;
use crate::util::{
    analyze_rust_type, build_attr_usage_tokens, build_auto_default_impl, ensure_default_derives,
    extract_doc, extract_sysml_name_override, has_no_std_mode, is_sysml_attr, lower_first,
    path_to_sysml_string, quote_opt_str, quote_vec_str, refinement_tokens, reflect_cfg,
    snake_to_camel, strip_sysml_attrs, KvArgs, PathList,
};

/// The fields of a requirement, by their Rust names.
#[derive(Default)]
struct ReqFields {
    /// The names in SysML, for the constraints.
    names: BTreeMap<String, String>,
    /// The declared units, to check the constraints.
    units: BTreeMap<String, String>,
    /// Fields marked `#[sysml::attr(..., evidence)]`.
    evidence: Vec<Ident>,
    /// Scalar fields, with their SysML names, that the IR-agreement probe can assign.
    settable: Vec<(Ident, String)>,
}

impl ReqFields {
    fn read(fields: &Fields) -> syn::Result<Self> {
        let mut out = Self::default();
        let Fields::Named(fields) = fields else {
            return Ok(out);
        };
        for field in &fields.named {
            let ident = field.ident.as_ref().unwrap();
            let rust_name = ident.to_string();
            let mut args = KvArgs::default();
            for a in &field.attrs {
                if is_sysml_attr(a, "attr") && matches!(a.meta, Meta::List(_)) {
                    args = a.parse_args()?;
                }
            }
            if args.has_flag("evidence") {
                out.evidence.push(ident.clone());
            }
            let sysml_name = extract_sysml_name_override(&field.attrs)?
                .or_else(|| args.get_str("name"))
                .unwrap_or_else(|| snake_to_camel(&rust_name));
            let unit = crate::units_check::checked_unit(&args);
            out.units.insert(rust_name.clone(), unit);
            if is_settable_scalar(&field.ty) {
                out.settable.push((ident.clone(), sysml_name.clone()));
            }
            out.names.insert(rust_name, sysml_name);
        }
        Ok(out)
    }
}

/// `require_constraint` or `assume_constraint`, all of one kind.
#[derive(Default)]
struct Constraints {
    sysml: Vec<String>,
    /// Those written in Rust: the text, and the code that runs.
    compiled: Vec<String>,
    rust: Vec<TokenStream>,
}

impl Constraints {
    fn read(&mut self, attr: &Attribute, fields: &ReqFields) -> syn::Result<()> {
        let expr: Expr = attr.parse_args()?;
        if let Expr::Lit(ExprLit {
            lit: Lit::Str(text),
            ..
        }) = expr
        {
            self.sysml.push(text.value());
            return Ok(());
        }
        let context = ExprContext::Requirement {
            fields: &fields.names,
        };
        let read = transpile_expr(&expr, &context)?;
        check_requirement_dims(&expr, &fields.units)?;
        self.compiled.push(read.sysml.clone());
        self.sysml.push(read.sysml);
        self.rust.push(read.rust);
        Ok(())
    }
}

/// `#[sysml::safety_goal(asil = AsilD, safe_state = "...", ftti_ms = 20)]`.
struct SafetyGoal {
    asil: Path,
    safe_state: String,
    ftti_ms: Option<u32>,
}

impl SafetyGoal {
    fn read(attr: &Attribute) -> syn::Result<Self> {
        let args: KvArgs = attr.parse_args()?;
        let error = |what: &str| {
            let message = format!("{what} in #[sysml::safety_goal(...)]");
            syn::Error::new_spanned(attr, message)
        };
        let asil = args
            .get_path("asil")
            .ok_or_else(|| error("expected `asil = AsilD` (or AsilC/AsilB/AsilA/Qm)"))?;
        let safe_state = args
            .get_str("safe_state")
            .ok_or_else(|| error("expected `safe_state = \"...\"`"))?;
        let ftti_ms = args.get_str("ftti_ms").map(|s| s.parse::<u32>());
        let ftti_ms = ftti_ms
            .transpose()
            .map_err(|_| error("`ftti_ms` must be a non-negative integer"))?;
        Ok(Self {
            asil,
            safe_state,
            ftti_ms,
        })
    }

    fn ftti(&self) -> TokenStream {
        match self.ftti_ms {
            Some(ms) => quote!(::core::option::Option::Some(#ms)),
            None => quote!(::core::option::Option::None),
        }
    }

    /// The trait that a part with this goal is checked against.
    fn implement(&self, ident: &Ident) -> TokenStream {
        let (asil, safe_state, ftti) = (&self.asil, &self.safe_state, self.ftti());
        quote! {
            impl ::sysml_dsl::core_contracts::SafetyGoal for #ident {
                type Asil = #asil;
                const SAFE_STATE: &'static str = #safe_state;
                const FTTI_MS: ::core::option::Option<u32> = #ftti;
            }
        }
    }

    fn model(&self) -> TokenStream {
        let (asil, safe_state, ftti) = (&self.asil, &self.safe_state, self.ftti());
        quote! {
            ::std::option::Option::Some(::sysml_dsl::ir::SafetyGoalMeta {
                asil: ::std::string::String::from(<#asil as ::sysml_dsl::core_contracts::AsilLevel>::LABEL),
                safe_state: ::std::string::String::from(#safe_state),
                ftti_ms: #ftti,
            })
        }
    }
}

/// `#[sysml::subject(name = "vehicle", ty = Vehicle)]`.
struct Subject {
    name: String,
    type_name: String,
    /// The type, when it is given in Rust.
    path: Option<Path>,
}

impl Subject {
    fn read(attr: &Attribute) -> syn::Result<Option<Self>> {
        let args: KvArgs = attr.parse_args()?;
        let name = args.get_str("name");
        let path = args.get_path("ty");
        let type_name = path.as_ref().map(path_to_sysml_string);
        Ok(type_name
            .or_else(|| args.get_str("ty"))
            .map(|type_name| Self {
                name: name.unwrap_or_else(|| "subject".to_string()),
                type_name,
                path,
            }))
    }

    fn model(&self) -> TokenStream {
        let (name, type_name) = (&self.name, &self.type_name);
        quote! {
            ::std::option::Option::Some(::sysml_dsl::ir::SubjectDecl {
                name: ::std::string::String::from(#name),
                type_name: ::std::string::String::from(#type_name),
            })
        }
    }
}

/// The `#[sysml::...]` attributes on the struct of a requirement.
#[derive(Default)]
struct ReqAttrs {
    specializes: Vec<Path>,
    rationale: Option<String>,
    require: Constraints,
    assume: Constraints,
    subject: Option<Subject>,
    safety_goal: Option<SafetyGoal>,
}

impl ReqAttrs {
    fn read(attrs: &[Attribute], fields: &ReqFields) -> syn::Result<Self> {
        let mut out = Self::default();
        for attr in attrs {
            if is_sysml_attr(attr, "specializes") {
                out.specializes.extend(attr.parse_args::<PathList>()?.paths);
            } else if is_sysml_attr(attr, "rationale") {
                out.rationale = Some(attr.parse_args::<LitStr>()?.value());
            } else if is_sysml_attr(attr, "safety_goal") {
                out.safety_goal = Some(SafetyGoal::read(attr)?);
            } else if is_sysml_attr(attr, "require_constraint") {
                out.require.read(attr, fields)?;
            } else if is_sysml_attr(attr, "assume_constraint") {
                out.assume.read(attr, fields)?;
            } else if is_sysml_attr(attr, "subject") {
                out.subject = Subject::read(attr)?.or(out.subject);
            }
        }
        Ok(out)
    }

    /// `#[sysml::tbd]`, and the fault tolerant time interval when the goal does not give it.
    fn tbd(&self, attrs: &[Attribute]) -> syn::Result<TokenStream> {
        let mut marks = crate::tbd::extract_tbd_marks(attrs)?;
        if self
            .safety_goal
            .as_ref()
            .is_some_and(|g| g.ftti_ms.is_none())
        {
            let reason = "FTTI not given in the source";
            let span = proc_macro2::Span::call_site();
            marks.push(crate::tbd::mark_tokens("Value", reason, None, None, span)?);
        }
        Ok(crate::tbd::quote_marks(&marks))
    }
}

/// The code that evaluates the constraints written in Rust.
fn evaluable(
    ident: &Ident,
    sysml_name: &str,
    fields: &ReqFields,
    attrs: &ReqAttrs,
    rcfg: &TokenStream,
) -> TokenStream {
    let (constraints, require) = (&attrs.require.compiled, &attrs.require.rust);
    if require.is_empty() {
        return quote!();
    }
    let assume = &attrs.assume.rust;
    let assumptions_met = (!assume.is_empty()).then(|| {
        quote! {
            fn assumptions_met(&self) -> bool {
                true #(&& (#assume))*
            }
        }
    });
    let evidence = &fields.evidence;
    let (settable, names): (Vec<_>, Vec<_>) = fields.settable.iter().cloned().unzip();
    quote! {
        #rcfg
        impl #ident {
            /// IR-agreement probe (tests only): evaluate the compiled constraints on
            /// attribute values chosen by SysML name.
            #[doc(hidden)]
            pub fn __sysml_requirement_probe() -> ::sysml_dsl::ir::RequirementProbe {
                fn __eval(lookup: &dyn Fn(&str) -> ::core::option::Option<f64>) -> bool {
                    #[allow(unused_mut)]
                    let mut __s: #ident = ::core::default::Default::default();
                    #(
                        if let ::core::option::Option::Some(v) = lookup(#names) {
                            ::sysml_dsl::core_contracts::SetScalar::set_scalar(&mut __s.#settable, v);
                        }
                    )*
                    ::sysml_dsl::core_contracts::EvaluableRequirement::evaluate(&__s)
                }
                ::sysml_dsl::ir::RequirementProbe {
                    name: #sysml_name,
                    constraints: &[#(#constraints),*],
                    eval: __eval,
                }
            }
        }

        impl ::sysml_dsl::core_contracts::EvaluableRequirement for #ident {
            fn evaluate(&self) -> bool {
                true #(&& (#require))*
            }

            #assumptions_met

            fn evidence_populated(&self) -> bool {
                true #(&& (::sysml_dsl::core_contracts::ToScalar::to_scalar(self.#evidence).is_finite()))*
            }
        }
    }
}

pub fn expand_requirement(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
    let kv: KvArgs = if args.is_empty() {
        KvArgs::default()
    } else {
        syn::parse2(args)?
    };
    let rcfg = reflect_cfg(has_no_std_mode(&kv, &item.attrs));
    let (strength, strength_line) = requirement_strength(&kv, &item)?;
    let doc = with_logic_lines(extract_doc(&item.attrs), &item.attrs)?;
    let doc = quote_opt_str(&with_line(doc, strength_line));
    let short_name = kv.get_str("id").or_else(|| kv.get_str("short_name"));
    let sysml_name = extract_sysml_name_override(&item.attrs)?
        .or_else(|| kv.get_str("name"))
        .unwrap_or_else(|| item.ident.to_string());
    let default_impl = build_auto_default_impl(&item)?;
    ensure_default_derives(&mut item, false);
    let field_table = crate::units_check::sysml_fields_impl(&item.ident, &item.fields)?;

    let ident = item.ident.clone();
    let fields = ReqFields::read(&item.fields)?;
    let attrs = ReqAttrs::read(&item.attrs, &fields)?;
    let bases = &attrs.specializes;
    let id = short_name.clone().unwrap_or_else(|| sysml_name.clone());
    let subject_path = attrs.subject.as_ref().and_then(|s| s.path.as_ref());
    let subject_type = match subject_path {
        Some(path) => quote!(#path),
        None => quote!(::sysml_dsl::core_contracts::AnySubject),
    };
    let subject_check = subject_path.map(|path| {
        quote! { const _: fn() = || { ::sysml_dsl::core_contracts::assert_part_core::<#path>(); }; }
    });
    let safety_goal = attrs.safety_goal.as_ref().map(|g| g.implement(&ident));
    let evaluable = evaluable(&ident, &sysml_name, &fields, &attrs, &rcfg);
    let model = requirement_def(&kv, &item, &sysml_name, short_name, doc, &attrs)?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }
    Ok(quote! {
        #item

        #default_impl
        #field_table

        impl ::sysml_dsl::core_contracts::SysmlRequirementCore for #ident {
            type Subject = #subject_type;
            const REQ_ID: &'static str = #id;
            const SYSML_NAME: &'static str = #sysml_name;
            const STRENGTH: &'static str = #strength;
        }

        #rcfg
        #model

        #safety_goal
        #evaluable
        #subject_check
        #(
            impl ::sysml_dsl::core_contracts::Specializes<#bases> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_requirement_core::<#bases>(); };
        )*
    })
}

/// The function that gives the requirement's definition in the model.
fn requirement_def(
    kv: &KvArgs,
    item: &ItemStruct,
    sysml_name: &str,
    short_name: Option<String>,
    doc: TokenStream,
    attrs: &ReqAttrs,
) -> syn::Result<TokenStream> {
    let none = || quote!(::std::option::Option::None);
    let ident = &item.ident;
    let is_abstract = kv.has_flag("abstract");
    let client = short_name.as_deref().unwrap_or(sysml_name);
    let refinements = refinement_tokens(&item.attrs, client)?;
    let short_name = quote_opt_str(&short_name);
    let rationale = attrs.rationale.clone().or_else(|| kv.get_str("rationale"));
    let rationale = quote_opt_str(&rationale);
    let bases: Vec<String> = attrs.specializes.iter().map(path_to_sysml_string).collect();
    let bases = quote_vec_str(&bases);
    let mut attributes = Vec::new();
    for field in &item.fields {
        if let Some(name) = &field.ident {
            let usage = build_attr_usage_tokens(&name.to_string(), &field.ty, &field.attrs)?;
            attributes.push(usage);
        }
    }
    let require = quote_vec_str(&attrs.require.sysml);
    let assume = quote_vec_str(&attrs.assume.sysml);
    let subject = attrs.subject.as_ref().map_or_else(none, Subject::model);
    let goal = attrs.safety_goal.as_ref();
    let safety_goal = goal.map_or_else(none, SafetyGoal::model);
    let tbd = attrs.tbd(&item.attrs)?;
    Ok(quote! {
        impl ::sysml_dsl::ir::SysmlRequirement for #ident {
            fn requirement_def() -> ::sysml_dsl::ir::RequirementDef {
                ::sysml_dsl::ir::RequirementDef {
                    short_name: #short_name,
                    name: ::std::string::String::from(#sysml_name),
                    is_abstract: #is_abstract,
                    doc: #doc,
                    rationale: #rationale,
                    safety_goal: #safety_goal,
                    specializes: #bases,
                    subject: #subject,
                    attributes: ::std::vec![#(#attributes),*],
                    require_constraints: #require,
                    assume_constraints: #assume,
                    refinements: ::std::vec![#(#refinements),*],
                    nested_requirements: ::std::vec![],
                    tbd: #tbd,
                }
            }
        }
    })
}

/// Expands `#[sysml::specification]` (a SysML v2 `requirement <name> { subject ...; requirement ...; satisfy ... by ...; }` usage).
pub fn expand_specification(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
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
        .unwrap_or_else(|| lower_first(&item.ident.to_string()));

    let mut subject: Option<(String, String)> = None;
    let mut subject_check = quote!();
    let mut satisfies = Vec::new();
    let mut verifies = Vec::new();

    for attr in &item.attrs {
        if is_sysml_attr(attr, "subject") {
            let skv: KvArgs = attr.parse_args()?;
            let sname = skv.get_str("name").unwrap_or_else(|| "subject".to_string());
            if let Some(sp) = skv.get_path("ty") {
                let stype = path_to_sysml_string(&sp);
                subject_check = quote! { const _: fn() = || { ::sysml_dsl::core_contracts::assert_part_core::<#sp>(); }; };
                subject = Some((sname, stype));
            } else if let Some(st) = skv.get_str("ty") {
                subject = Some((sname, st));
            }
        } else if is_sysml_attr(attr, "satisfy") {
            let s: ReqLinkArgs = attr.parse_args()?;
            satisfies.push(s);
        } else if is_sysml_attr(attr, "verify") {
            let v: ReqLinkArgs = attr.parse_args()?;
            verifies.push(v);
        }
    }

    let mut nested_tokens = Vec::new();
    let mut field_checks = Vec::new();
    if let Fields::Named(fields) = &mut item.fields {
        for field in &mut fields.named {
            let fname_rust = field.ident.as_ref().unwrap().to_string();
            let fdoc = extract_doc(&field.attrs);
            let fdoc_tok = quote_opt_str(&fdoc);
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
            let (ty_name, _, _) = analyze_rust_type(&field.ty);
            let fty = &field.ty;
            field_checks
                .push(quote! { ::sysml_dsl::core_contracts::assert_requirement_core::<#fty>(); });
            nested_tokens.push(quote! {
                ::sysml_dsl::ir::RequirementUsage {
                    short_name: ::std::option::Option::None,
                    name: ::std::string::String::from(#fname_sysml),
                    type_name: ::std::option::Option::Some(::std::string::String::from(#ty_name)),
                    multiplicity: ::std::option::Option::None,
                    subsets: ::std::vec![],
                    doc: #fdoc_tok,
                    subject: ::std::option::Option::None,
                    nested_requirements: ::std::vec![],
                    satisfies: ::std::vec![],
                    verifies: ::std::vec![],
                    attributes: ::std::vec![],
                }
            });
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
    }

    let mut sat_tokens = Vec::new();
    let mut sat_checks = Vec::new();
    for s in &satisfies {
        let rpath = &s.req_path;
        let by_tok = quote_opt_str(&s.by);
        let asserted = s.asserted;
        let req_expr = if let Some(raw) = &s.raw_req_name {
            quote!(::std::string::String::from(#raw))
        } else {
            quote!(::std::string::String::from(<#rpath as ::sysml_dsl::core_contracts::SysmlRequirementCore>::SYSML_NAME))
        };
        if let Some(b) = s.bindings.first() {
            return Err(syn::Error::new_spanned(
                &b.req_field,
                "bind(...) is only supported in #[sysml::satisfy] on a #[sysml::part] (the satisfying design)",
            ));
        }
        let is_typed = s.raw_req_name.is_none();
        sat_tokens.push(quote! {
            ::sysml_dsl::ir::SatisfyStmt {
                asserted: #asserted,
                is_typed: #is_typed,
                name: ::std::option::Option::None,
                requirement: #req_expr,
                by: #by_tok,
                bindings: ::std::vec![],
            }
        });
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
        sat_checks.push(quote! {
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_requirement_core::<#rpath>(); };
            #id_check
        });
    }

    let mut ver_tokens = Vec::new();
    let mut ver_checks = Vec::new();
    for v in &verifies {
        let rpath = &v.req_path;
        let by_tok = quote_opt_str(&v.by);
        ver_tokens.push(quote! {
            ::sysml_dsl::ir::VerifyStmt {
                requirement: ::std::string::String::from(<#rpath as ::sysml_dsl::core_contracts::SysmlRequirementCore>::SYSML_NAME),
                by: #by_tok,
            }
        });
        ver_checks.push(quote! {
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_requirement_core::<#rpath>(); };
        });
    }

    crate::tbd::reject_tbd(&item.attrs, "specification")?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let ident = &item.ident;
    let doc_tok = quote_opt_str(&doc);
    let subj_tok = match subject {
        Some((sn, st)) => quote! {
            ::std::option::Option::Some(::sysml_dsl::ir::SubjectDecl {
                name: ::std::string::String::from(#sn),
                type_name: ::std::string::String::from(#st),
            })
        },
        None => quote!(::std::option::Option::None),
    };

    Ok(quote! {
        #item

        impl ::sysml_dsl::core_contracts::SysmlRequirementCore for #ident {
            type Subject = ::sysml_dsl::core_contracts::AnySubject;
            const REQ_ID: &'static str = "";
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl #ident {
            pub fn requirement_usage() -> ::sysml_dsl::ir::RequirementUsage {
                ::sysml_dsl::ir::RequirementUsage {
                    short_name: ::std::option::Option::None,
                    name: ::std::string::String::from(#sysml_name),
                    type_name: ::std::option::Option::None,
                    multiplicity: ::std::option::Option::None,
                    subsets: ::std::vec![],
                    doc: #doc_tok,
                    subject: #subj_tok,
                    nested_requirements: ::std::vec![#(#nested_tokens),*],
                    satisfies: ::std::vec![#(#sat_tokens),*],
                    verifies: ::std::vec![#(#ver_tokens),*],
                    attributes: ::std::vec![],
                }
            }
        }

        const _: fn() = || {
            #(#field_checks)*
        };
        #subject_check
        #(#sat_checks)*
        #(#ver_checks)*
    })
}

pub fn expand_verification(args: TokenStream, mut item: ItemStruct) -> syn::Result<TokenStream> {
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

    let mut verifies = Vec::new();
    let mut subject: Option<(String, String)> = None;
    for attr in &item.attrs {
        if is_sysml_attr(attr, "verify") {
            let v: ReqLinkArgs = attr.parse_args()?;
            verifies.push(v);
        } else if is_sysml_attr(attr, "subject") {
            let skv: KvArgs = attr.parse_args()?;
            let sname = skv.get_str("name").unwrap_or_else(|| "subject".to_string());
            let stype = skv
                .get_path("ty")
                .map(|p| path_to_sysml_string(&p))
                .or_else(|| skv.get_str("ty"))
                .unwrap_or_default();
            subject = Some((sname, stype));
        }
    }

    let ident = &item.ident;
    let mut ver_tokens = Vec::new();
    let mut ver_impls = Vec::new();
    for v in &verifies {
        let rpath = &v.req_path;
        let by_tok = quote_opt_str(&v.by);
        ver_tokens.push(quote! {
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
        ver_impls.push(quote! {
            impl ::sysml_dsl::core_contracts::Verifies<#rpath> for #ident {}
            const _: fn() = || { ::sysml_dsl::core_contracts::assert_requirement_core::<#rpath>(); };
            #id_check
        });
    }

    crate::tbd::reject_tbd(&item.attrs, "verification")?;
    item.attrs = strip_sysml_attrs(std::mem::take(&mut item.attrs));
    let doc_tok = quote_opt_str(&doc);
    let subj_tok = match subject {
        Some((sn, st)) => quote! {
            ::std::option::Option::Some(::sysml_dsl::ir::SubjectDecl {
                name: ::std::string::String::from(#sn),
                type_name: ::std::string::String::from(#st),
            })
        },
        None => quote!(::std::option::Option::None),
    };

    Ok(quote! {
        #item

        impl ::sysml_dsl::core_contracts::SysmlVerificationCore for #ident {
            const SYSML_NAME: &'static str = #sysml_name;
        }

        #rcfg
        impl #ident {
            pub fn verification_def() -> ::sysml_dsl::ir::VerificationDef {
                ::sysml_dsl::ir::VerificationDef {
                    name: ::std::string::String::from(#sysml_name),
                    doc: #doc_tok,
                    subject: #subj_tok,
                    verifies: ::std::vec![#(#ver_tokens),*],
                }
            }
        }

        #(#ver_impls)*
    })
}

/// Field types the IR-agreement probe can assign through `SetScalar`.
fn is_settable_scalar(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Path(tp) => tp.path.segments.last().is_some_and(|seg| {
            matches!(
                seg.ident.to_string().as_str(),
                "f64" | "f32" | "i64" | "i32" | "u64" | "u32" | "usize" | "bool" | "Quantity"
            )
        }),
        _ => false,
    }
}

/// `true` when `#[sysml::requirement]` attributes carry at least one compiled (non-string)
/// `#[sysml::require_constraint]`, i.e. the expansion generates `__sysml_requirement_probe`.
pub fn has_compiled_constraint(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        is_sysml_attr(a, "require_constraint")
            && !matches!(
                a.parse_args::<Expr>(),
                Ok(Expr::Lit(ExprLit {
                    lit: Lit::Str(_),
                    ..
                })) | Err(_)
            )
    })
}

/// `strength = "required|goal|option|assumption|info"` (default `required`) and the optional
/// `strength_evidence = "..."` (what the strength was read from: a priority field, the page's
/// definition of its keywords, the verb). A non-default strength or any evidence is kept in the
/// doc as a `Strength: ...` line so the emitted SysML and the modeling tools see it.
fn requirement_strength(kv: &KvArgs, item: &ItemStruct) -> syn::Result<(String, Option<String>)> {
    use crate::logic::Strength;
    let raw = kv.get_str("strength");
    let strength = match raw.as_deref() {
        None => Strength::Required,
        Some(v) => Strength::parse(v).ok_or_else(|| {
            syn::Error::new_spanned(
                &item.ident,
                format!(
                    "unknown requirement strength `{v}`\nhelp: one of {}",
                    Strength::NAMES
                ),
            )
        })?,
    };
    let evidence = kv.get_str("strength_evidence");
    let line = match (&raw, &evidence) {
        (None, None) => None,
        (_, Some(e)) => Some(format!("Strength: {} ({e})", strength.name())),
        (Some(_), None) => Some(format!("Strength: {}", strength.name())),
    };
    Ok((strength.name().to_string(), line))
}

fn with_line(doc: Option<String>, line: Option<String>) -> Option<String> {
    match (doc, line) {
        (d, None) => d,
        (Some(d), Some(l)) => Some(format!("{d}\n{l}")),
        (None, Some(l)) => Some(l),
    }
}

/// `#[sysml::require_logic("...")]` statements, shown in the requirement's doc as `Logic: ...`
/// lines so the emitted SysML still says what was checked (the check itself runs in
/// `#[sysml::package]`, see `logic.rs`).
fn with_logic_lines(doc: Option<String>, attrs: &[syn::Attribute]) -> syn::Result<Option<String>> {
    let mut lines = Vec::new();
    for a in attrs.iter().filter(|a| is_sysml_attr(a, "require_logic")) {
        lines.push(format!("Logic: {}", a.parse_args::<LitStr>()?.value()));
    }
    if lines.is_empty() {
        return Ok(doc);
    }
    let extra = lines.join("\n");
    Ok(Some(match doc {
        Some(d) => format!("{d}\n{extra}"),
        None => extra,
    }))
}
