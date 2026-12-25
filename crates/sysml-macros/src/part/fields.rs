//! The fields of a part: attributes, nested parts, ports, items and requirement usages.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{Field, Fields, Meta, Path, Type};

use crate::attr_usage::build_attr_usage_tokens;
use crate::def::args_with_body;
use crate::util::{
    analyze_rust_type, extract_doc, extract_sysml_name_override, inner_type, is_sysml_attr,
    normalize_redefines_name, parse_multiplicity_str, quote_opt_formula, quote_opt_mult,
    quote_opt_str, quote_vec_str, snake_to_camel, strip_sysml_attrs, type_text_check,
    unwrap_container_type, KvArgs, Multiplicity, RefName,
};

/// What the fields need to know about their part.
pub struct Scope<'a> {
    /// The parts it specializes.
    pub bases: &'a [Path],
    /// Rust does not see what a usage inherits from the usages it subsets or redefines.
    pub inherits_from_usage: bool,
    /// Product line (R1): the parts of a product core or feature are modules.
    pub parts_are_modules: bool,
    /// `values`: `crate::values` declares, writes and reads the fields.
    pub has_values: bool,
}

/// The pieces of the model that come from the fields, and the checks `rustc` makes of them.
#[derive(Default)]
pub struct FieldsOut {
    pub attributes: Vec<TokenStream>,
    pub parts: Vec<TokenStream>,
    pub ports: Vec<TokenStream>,
    pub items: Vec<TokenStream>,
    pub requirements: Vec<TokenStream>,
    pub type_checks: Vec<TokenStream>,
    pub redefinition_checks: Vec<TokenStream>,
    /// Rust and SysML name of each field, in one list.
    pub names: Vec<String>,
    /// Rust name, SysML name and type of each field: a `connect` end `rover.core.x.y` reaches
    /// into a product field.
    pub types: Vec<(String, String, Type)>,
}

/// One field while it is read.
struct Entry<'a> {
    field: &'a Field,
    rust_name: String,
    /// The name in SysML when no argument gives another.
    sysml_name: String,
    doc: TokenStream,
}

impl Entry<'_> {
    fn is(&self, kind: &str) -> bool {
        self.field.attrs.iter().any(|a| is_sysml_attr(a, kind))
    }

    /// The arguments of `#[sysml::<kind>(...)]` on this field.
    fn args(&self, kind: &str) -> syn::Result<KvArgs> {
        if ["attr", "port"].contains(&kind) {
            return args_with_body(&self.field.attrs, kind);
        }
        let mut args = KvArgs::default();
        for a in &self.field.attrs {
            if is_sysml_attr(a, kind) && matches!(a.meta, Meta::List(_)) {
                args = a.parse_args()?;
                if kind == "part" {
                    reject_unknown_part_keys(&args, a.span())?;
                }
            }
        }
        Ok(args)
    }

    fn name(&self, args: &KvArgs) -> syn::Result<String> {
        Ok(extract_sysml_name_override(&self.field.attrs)?
            .or_else(|| args.get_str("name"))
            .unwrap_or_else(|| snake_to_camel(&self.rust_name)))
    }
}

fn reject_unknown_part_keys(args: &KvArgs, span: proc_macro2::Span) -> syn::Result<()> {
    args.reject_unknown_keys(
        span,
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
    )
}

/// What a usage redefines; the bare flag `redefines` means the one of its own name.
fn redefines(args: &KvArgs, own_name: &str) -> Vec<String> {
    let names = args.get_all_str("redefines");
    let mut names: Vec<String> = names.into_iter().map(normalize_redefines_name).collect();
    if names.is_empty() && args.has_flag("redefines") {
        names.push(own_name.to_string());
    }
    names
}

/// The multiplicity given as an argument, or else that of the Rust type.
fn multiplicity(args: &KvArgs, rust: Option<Multiplicity>) -> Option<Multiplicity> {
    args.get_str("mult")
        .map(|m| parse_multiplicity_str(&m))
        .or(rust)
}

impl Scope<'_> {
    /// Reads the fields and takes the `#[sysml::...]` attributes off them.
    pub fn read(&self, fields: &mut Fields) -> syn::Result<FieldsOut> {
        let mut out = FieldsOut::default();
        let Fields::Named(fields) = fields else {
            return Ok(out);
        };
        for field in &mut fields.named {
            let rust_name = field.ident.as_ref().unwrap().to_string();
            let given_name = field.attrs.iter().find_map(crate::field_names::name_in);
            let sysml_name = given_name.unwrap_or_else(|| snake_to_camel(&rust_name));
            out.names.push(rust_name.clone());
            out.names.push(sysml_name.clone());
            out.types
                .push((rust_name.clone(), sysml_name.clone(), field.ty.clone()));
            if !self.has_values {
                let doc = quote_opt_str(&extract_doc(&field.attrs));
                let entry = Entry {
                    field,
                    rust_name,
                    sysml_name,
                    doc,
                };
                self.read_field(&entry, &mut out)?;
            }
            field.attrs = strip_sysml_attrs(std::mem::take(&mut field.attrs));
        }
        Ok(out)
    }

    fn read_field(&self, entry: &Entry, out: &mut FieldsOut) -> syn::Result<()> {
        if entry.is("part") {
            self.part(entry, out)
        } else if entry.is("port") {
            self.port(entry, out)
        } else if entry.is("item") {
            item(entry, out)
        } else if entry.is("requirement_ref") {
            requirement(entry, out)
        } else {
            self.attribute(entry, out)
        }
    }

    /// Each redefined name must exist in a part this one specializes, however far up and in
    /// whatever crate.
    fn check_redefinitions(&self, kind: &str, names: &[String], out: &mut FieldsOut) {
        if self.bases.is_empty() || self.inherits_from_usage {
            return;
        }
        let start = format!("`redefines` target {kind} `");
        for name in names {
            if name.contains("::") || name.contains('.') {
                continue;
            }
            let in_base = self
                .bases
                .iter()
                .map(|base| quote!(#base::__sysml_has_field(#name)));
            out.redefinition_checks.push(quote! {
                const _: () = assert!(
                    #(#in_base)||*,
                    concat!(#start, #name, "` does not exist on any specialized ancestor part")
                );
            });
        }
    }

    fn part(&self, entry: &Entry, out: &mut FieldsOut) -> syn::Result<()> {
        let args = entry.args("part")?;
        let name = match args.has_flag("anonymous") {
            true => None,
            false => Some(entry.name(&args)?),
        };
        let name = quote_opt_str(&name);
        let doc = &entry.doc;
        let (rust_type, _, rust_mult) = analyze_rust_type(&entry.field.ty);
        let types = quote_vec_str(&part_types(entry, &args, rust_type, out));
        let mult = quote_opt_mult(&multiplicity(&args, rust_mult));
        let is_ref = args.has_flag("ref");
        // `bare_ref`: emitted as `ref <name>` rather than `ref part <name>`.
        let is_bare_ref = is_ref && args.has_flag("bare_ref");
        let is_ordered = args.has_flag("ordered");
        let is_individual = args.has_flag("individual");
        let redefined = redefines(&args, &snake_to_camel(&entry.rust_name));
        if !args.has_flag("sysml_only") {
            self.check_redefinitions("field", &redefined, out);
        }
        self.check_part_type(entry, &args, out);
        let subsets = quote_vec_str(&args.get_all_str("subsets"));
        let redefined = quote_vec_str(&redefined);
        let default = args.get_str("default");
        // `#[sysml::part(default = "...", bound)]`: the value was written with `=`.
        let is_bound = args.has_flag("bound") && default.is_some();
        let default = quote_opt_formula(&default);
        let tbd = crate::tbd::tbd_vec_tokens(&entry.field.attrs)?;
        let with_body = args.has_flag("body").then(|| {
            let ty = inner_type(&entry.field.ty);
            quote!(.with_body(<#ty>::__sysml_usage()))
        });
        out.parts.push(quote! {
            ::sysml_dsl::ir::PartUsage {
                name: #name,
                is_individual: #is_individual,
                is_ref: #is_ref,
                type_names: #types,
                subsets: #subsets,
                redefines: #redefined,
                multiplicity: #mult,
                is_ordered: #is_ordered,
                default_value: #default,
                doc: #doc,
                attributes: ::std::vec![],
                nested_parts: ::std::vec![],
                ports: ::std::vec![],
                items: ::std::vec![],
                performs: ::std::vec![],
                connections: ::std::vec![],
                requirements: ::std::vec![],
                portions: ::std::vec![],
                tbd: #tbd,
                flows: ::std::vec![],
                bindings: ::std::vec![],
                comments: ::std::vec![],
                allocations: ::std::vec![],
                satisfies: ::std::vec![],
                metadata: ::std::vec![],
                is_bare_ref: #is_bare_ref,
                value_is_bound: #is_bound,
            }
            #with_body
        });
        Ok(())
    }

    /// The type of a `#[sysml::part]` field must be a part.
    fn check_part_type(&self, entry: &Entry, args: &KvArgs, out: &mut FieldsOut) {
        let Some(ty) = unwrap_container_type(&entry.field.ty) else {
            return;
        };
        if args.has_flag("untyped") {
            return;
        }
        out.type_checks
            .push(quote! { ::sysml_dsl::core_contracts::assert_part_core::<#ty>(); });
        if self.parts_are_modules && !args.has_flag("ref") {
            out.type_checks
                .push(quote_spanned! { entry.field.ty.span()=>
                    ::sysml_dsl::core_contracts::assert_pl_module::<#ty>();
                });
        }
    }

    fn port(&self, entry: &Entry, out: &mut FieldsOut) -> syn::Result<()> {
        let args = entry.args("port")?;
        let name = entry.name(&args)?;
        let doc = &entry.doc;
        let (rust_type, conjugated, rust_mult) = analyze_rust_type(&entry.field.ty);
        let mult = quote_opt_mult(&multiplicity(&args, rust_mult));
        let redefined = redefines(&args, &name);
        self.check_redefinitions("port", &redefined, out);
        let redefined_names = quote_vec_str(&redefined);
        let subsets = quote_vec_str(&args.get_all_str("subsets"));
        let tbd = crate::tbd::tbd_vec_tokens(&entry.field.attrs)?;
        let attributes = args.body.attributes()?;
        // `port :>> gate;` has the type of the port that it redefines; with `retyped` its own.
        // Under another name (`port p1 :> gates;`) it is `inherited_type`.
        let inherits = args.has_flag("inherited_type")
            || redefined == [name.as_str()] && !args.has_flag("retyped");
        let type_name = match args.has_flag("untyped") {
            true => "".into(),
            false => {
                let ty = inner_type(&entry.field.ty);
                out.type_checks
                    .push(quote! { ::sysml_dsl::core_contracts::assert_port_core::<#ty>(); });
                out.type_checks.push(args.body.check(&ty, true));
                rust_type
            }
        };
        out.ports.push(quote! {
            ::sysml_dsl::ir::PortUsage {
                name: ::std::string::String::from(#name),
                type_name: ::std::string::String::from(#type_name),
                type_is_inherited: #inherits,
                conjugated: #conjugated,
                multiplicity: #mult,
                redefines: #redefined_names,
                doc: #doc,
                tbd: #tbd,
                attributes: #attributes,
                subsets: #subsets,
            }
        });
        Ok(())
    }

    /// A field without another role is an attribute.
    fn attribute(&self, entry: &Entry, out: &mut FieldsOut) -> syn::Result<()> {
        if !self.bases.is_empty() {
            let args = entry.args("attr")?;
            if !args.has_flag("sysml_only") {
                let redefined = redefines(&args, &entry.sysml_name);
                self.check_redefinitions("field", &redefined, out);
            }
        }
        out.attributes.push(build_attr_usage_tokens(
            &entry.rust_name,
            &entry.field.ty,
            &entry.field.attrs,
        )?);
        Ok(())
    }
}

/// The SysML types of a part usage.
///
/// C3: `#[sysml::part(variation = V)] pub f: Base` is a usage typed by the variation `V` (a
/// product-line choice). The Rust field keeps the variation's common base so that ports and
/// connect paths type-check; rustc checks `V :> Base`.
fn part_types(
    entry: &Entry,
    args: &KvArgs,
    rust_type: RefName,
    out: &mut FieldsOut,
) -> Vec<RefName> {
    if let Some(variation) = args.get_path("variation") {
        let base = inner_type(&entry.field.ty);
        out.type_checks.push(quote! {
            ::sysml_dsl::core_contracts::assert_specializes::<#variation, #base>();
        });
        return vec![RefName::of(&variation)];
    }
    match args.get_str("ty") {
        Some(given) if given.is_empty() => vec![],
        Some(given) => {
            if !given.contains(',') {
                let check = type_text_check(&given, &inner_type(&entry.field.ty));
                out.type_checks.push(check);
            }
            given.split(',').map(|s| s.trim().into()).collect()
        }
        None => vec![rust_type],
    }
}

fn item(entry: &Entry, out: &mut FieldsOut) -> syn::Result<()> {
    let args = entry.args("item")?;
    let name = entry.name(&args)?;
    let doc = &entry.doc;
    let (rust_type, _, rust_mult) = analyze_rust_type(&entry.field.ty);
    let mult = quote_opt_mult(&rust_mult);
    let subsets = quote_vec_str(&args.get_all_str("subsets"));
    let type_name = match args.has_flag("untyped") {
        true => "".into(),
        false => {
            if let Some(ty) = unwrap_container_type(&entry.field.ty) {
                out.type_checks
                    .push(quote! { ::sysml_dsl::core_contracts::assert_item_core::<#ty>(); });
            }
            rust_type
        }
    };
    out.items.push(quote! {
        ::sysml_dsl::ir::DirectedItem {
            direction: ::std::option::Option::None,
            name: ::std::string::String::from(#name),
            type_name: ::std::string::String::from(#type_name),
            multiplicity: #mult,
            subsets: #subsets,
            redefines: ::std::vec![],
            doc: #doc,
        }
    });
    Ok(())
}

fn requirement(entry: &Entry, out: &mut FieldsOut) -> syn::Result<()> {
    let args = entry.args("requirement_ref")?;
    let name = entry.name(&args)?;
    let doc = &entry.doc;
    let (type_name, _, rust_mult) = analyze_rust_type(&entry.field.ty);
    let mult = quote_opt_mult(&multiplicity(&args, rust_mult));
    let subsets = quote_vec_str(&args.get_all_str("subsets"));
    if let Some(ty) = unwrap_container_type(&entry.field.ty) {
        out.type_checks
            .push(quote! { ::sysml_dsl::core_contracts::assert_requirement_core::<#ty>(); });
    }
    out.requirements.push(quote! {
        ::sysml_dsl::ir::RequirementUsage {
            short_name: ::std::option::Option::None,
            name: ::std::string::String::from(#name),
            type_name: ::std::option::Option::Some(::std::string::String::from(#type_name)),
            multiplicity: #mult,
            subsets: #subsets,
            doc: #doc,
            subject: ::std::option::Option::None,
            nested_requirements: ::std::vec![],
            satisfies: ::std::vec![],
            verifies: ::std::vec![],
            attributes: ::std::vec![],
        }
    });
    Ok(())
}
