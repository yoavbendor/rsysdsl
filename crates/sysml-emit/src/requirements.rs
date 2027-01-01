//! Requirements, what satisfies and verifies them, and the calculations and analyses behind.

use std::collections::BTreeSet;

use sysml_ir::names::{escape_path, escape_qualified, escape_sysml_name, last};
use sysml_ir::*;

use crate::attributes::{attribute_usage, direction};
use crate::metadata::{rationale, safety_goal, tbd};
use crate::text::*;
use crate::units::with_unit;

/// `keyword`: `requirement` or `concern`.
pub(crate) fn requirement_def(keyword: &str, r: &RequirementDef, t: &mut Text) {
    let head = format!(
        "{}{keyword} def{} {}{}",
        when(r.is_abstract, "abstract "),
        short_name(&r.short_name),
        escape_sysml_name(&r.name),
        types(":>", &r.specializes)
    );
    t.element(head, |t| {
        t.doc(&r.doc);
        tbd(&r.tbd, t);
        rationale(&r.rationale, t);
        safety_goal(&r.safety_goal, t);
        t.subject(&r.subject);
        involved(&r.involved, t);
        r.attributes.iter().for_each(|a| attribute_usage(a, t));
        for c in &r.assume_constraints {
            t.line(format!("assume constraint {{ {c} }}"));
        }
        for c in &r.require_constraints {
            t.line(format!("require constraint {{ {c} }}"));
        }
        let nested = r.nested_requirements.iter();
        nested.for_each(|r| requirement_usage(r, t));
        t.refinements(&r.refinements);
    });
}

fn involved(i: &Involved, t: &mut Text) {
    for (word, s) in i.all() {
        let word = if word == "concern" {
            "frame concern"
        } else {
            word
        };
        let (name, ty) = (with_name(&s.name), escape_qualified(&s.type_name));
        t.line(format!("{word}{name} : {ty};"));
    }
}

/// `#derivation connection` between requirements.
pub(crate) fn derivation(d: &Derivation, t: &mut Text) {
    let name = with_name(d.name.as_deref().unwrap_or_default());
    t.block(format!("#derivation connection{name}"), |t| {
        t.line(format!("end #original ::> {};", escape_path(&d.original)));
        for derived in &d.derived {
            t.line(format!("end #derive ::> {};", escape_path(derived)));
        }
    });
}

pub(crate) fn requirement_usage(r: &RequirementUsage, t: &mut Text) {
    let head = format!(
        "{}requirement{} {}{}{}{}",
        when(r.is_ref, "ref "),
        short_name(&r.short_name),
        escape_sysml_name(&r.name),
        mult(&r.multiplicity),
        of_type(&r.type_name),
        types(":>", &r.subsets)
    );
    t.element(head, |t| {
        t.doc(&r.doc);
        r.attributes.iter().for_each(|a| attribute_usage(a, t));
        t.subject(&r.subject);
        let nested = r.nested_requirements.iter();
        nested.for_each(|r| requirement_usage(r, t));
        r.satisfies.iter().for_each(|s| satisfy(s, None, t));
        r.verifies.iter().for_each(|v| verify(v, t));
    });
}

/// ` by part.of.it`
fn by(part: &Option<String>) -> String {
    with(" by ", &part.as_deref().map(escape_path))
}

/// `owner` is the part that satisfies, whose features the bindings name. The body has the
/// requirement's features, so `mass` alone would mean the requirement's.
pub(crate) fn satisfy(s: &SatisfyStmt, owner: Option<&str>, t: &mut Text) {
    satisfaction("satisfy", s, owner, t);
}

/// `not satisfy`: the same but for the word.
pub(crate) fn not_satisfy(s: &SatisfyStmt, owner: Option<&str>, t: &mut Text) {
    satisfaction("not satisfy", s, owner, t);
}

fn satisfaction(word: &str, s: &SatisfyStmt, owner: Option<&str>, t: &mut Text) {
    let requirement = escape_qualified(&s.requirement);
    let requirement = match s.is_typed {
        true => {
            let name = with_name(s.name.as_deref().unwrap_or_default());
            format!("requirement{name} : {requirement}")
        }
        false => requirement,
    };
    let (assert, by) = (when(s.asserted, "assert "), by(&s.by));
    // C3 / D6: the satisfy usage redefines the requirement's attributes, binding each to a
    // design feature of the satisfying part (or marking it as a budget rollup total).
    t.element(format!("{assert}{word} {requirement}{by}"), |t| {
        for b in &s.bindings {
            let value = match (&b.value, b.total) {
                (_, Some(role)) => format!(
                    " {{ @{BUDGET_METADATA_PACKAGE}::{BUDGET_TOTAL_DEF} {{ role = {}; }} }}",
                    string(role.as_str())
                ),
                (Some(value), None) => {
                    let mut value = value.clone();
                    if let Some(owner) = owner {
                        value.name_owner(&escape_sysml_name(owner));
                    }
                    format!(" = {value};")
                }
                (None, None) => ";".to_string(),
            };
            t.line(format!(
                "attribute :>> {}{value}",
                escape_path(&b.attribute)
            ));
        }
    });
}

pub(crate) fn verify(v: &VerifyStmt, t: &mut Text) {
    let requirement = escape_qualified(&v.requirement);
    t.line(format!("verify {requirement};{}", verified_by(v)));
}

/// SysML has no word for what shows that a requirement holds: in a part it stands in a note.
fn verified_by(v: &VerifyStmt) -> String {
    with(" // by ", &v.by.as_deref().map(escape_path))
}

/// The text of a verification, which also says by what its requirements are verified.
fn with_verified_by(v: &VerificationDef) -> Option<String> {
    let said = v.verifies.iter().filter_map(|v| {
        let by = v.by.as_ref()?;
        Some(format!("`{}` is verified by `{by}`.", v.requirement))
    });
    let lines: Vec<_> = v.doc.iter().cloned().chain(said).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// `requirement_usages`: the names of those in the package; anything else is a definition.
pub(crate) fn verification_def(
    v: &VerificationDef,
    requirement_usages: &BTreeSet<&str>,
    t: &mut Text,
) {
    t.block(definition(false, "verification", &v.name, &[]), |t| {
        t.doc(&with_verified_by(v));
        t.subject(&v.subject);
        if !v.verifies.is_empty() {
            t.block("objective", |t| {
                for v in &v.verifies {
                    let is_usage = requirement_usages.contains(last(&v.requirement));
                    let typed = when(!is_usage, "requirement : ");
                    let requirement = escape_qualified(&v.requirement);
                    t.line(format!("verify {typed}{requirement};"));
                }
            });
        }
        if let Some(passes) = &v.pass_if {
            t.line(format!("return :>> verdict = {PASS_IF}({passes});"));
        }
    });
}

const PASS_IF: &str = "VerificationCases::PassIf";

fn value_sign(is_default: bool) -> &'static str {
    match is_default {
        true => " default ",
        false => " = ",
    }
}

fn calc_param(p: &CalcParam, t: &mut Text) {
    let name = escape_sysml_name(&p.name);
    let typing = typing(&p.type_name, &p.multiplicity, p.subsets.as_slice());
    let value = with(value_sign(p.is_default), &p.value);
    t.element(format!("in {name}{typing}{value}"), |t| t.doc(&p.doc));
}

/// ` total : Real = a + b` of `return total : Real = a + b;`
fn calc_result(c: &CalcDef) -> String {
    let typing = typing(
        &c.return_type,
        &c.return_multiplicity,
        c.return_subsets.as_slice(),
    );
    let value = (!c.result_expr.is_empty()).then_some(&c.result_expr);
    with_name(&c.return_name) + &typing + &with(" = ", &value)
}

pub(crate) fn calc(keyword: &str, c: &CalcDef, t: &mut Text) {
    let (short, name) = (short_name(&c.short_name), escape_sysml_name(&c.name));
    let head = format!("{keyword}{short} {name}{}", of_type(&c.type_name));
    t.block(head, |t| {
        t.doc(&c.doc);
        if let Some(feature) = &c.rate_of {
            let feature = string(feature);
            t.line(format!(
                "@{LAWS_PACKAGE}::{RATE_OF_DEF} {{ feature = {feature}; }}"
            ));
        }
        c.params.iter().for_each(|p| calc_param(p, t));
        for local in &c.locals {
            let name = escape_sysml_name(&local.name);
            t.line(format!("attribute {name} = {};", local.expr));
        }
        let result = calc_result(c);
        if !result.is_empty() {
            t.line(format!("return{result};"));
        }
    });
}

fn analysis_param(p: &AnalysisParam, t: &mut Text) {
    let ty = p.type_name.as_deref().unwrap_or_default();
    let typing = typing(ty, &p.multiplicity, &p.subsets);
    let redefines = refs(":>>", &p.redefines);
    let declaration = match p.name.is_empty() && !redefines.is_empty() {
        true => format!("{}{typing}", redefines.trim_start()),
        false => format!("{}{typing}{redefines}", escape_sysml_name(&p.name)),
    };
    let value = p.value.as_ref().map(|v| with_unit(v, &p.unit));
    let value = with(value_sign(p.is_default), &value);
    let head = format!("{}{declaration}{value}", direction(p.direction));
    t.element(head, |t| t.doc(&p.doc));
}

pub(crate) fn analysis_def(a: &AnalysisDef, t: &mut Text) {
    t.element(
        definition(false, "analysis", &a.name, &a.specializes),
        |t| {
            t.doc(&a.doc);
            t.subject(&a.subject);
            analysis_body(&a.params, &a.assert_constraints, t);
        },
    );
}

pub(crate) fn analysis_usage(a: &AnalysisUsage, t: &mut Text) {
    let name = escape_sysml_name(&a.name);
    t.element(format!("analysis {name}{}", of_type(&a.type_name)), |t| {
        t.doc(&a.doc);
        t.subject(&a.subject);
        analysis_body(&a.params, &a.assert_constraints, t);
    });
}

fn analysis_body(params: &[AnalysisParam], constraints: &[Formula], t: &mut Text) {
    params.iter().for_each(|p| analysis_param(p, t));
    for c in constraints {
        t.line(format!("assert constraint {{ {c} }}"));
    }
}
