//! What to do about a finding of the audit, in one line. `rsysdsl check` and the tests of
//! `sysml_checks!` show it.

use sysml_ir::Severity;

use crate::finding::AuditFinding;

/// What to do about one finding of the audit.
pub fn audit_fix(f: &AuditFinding) -> String {
    // The element is `<id> (<name>)`.
    let requirement = f.element.trim_end_matches(')').split_once(" (");
    if let ("orphan-requirement", Some((id, name))) = (f.rule.as_str(), requirement) {
        return format!(
            "add `#[sysml::satisfy(req = {name}, id = \"{id}\")]` on the realizing #[sysml::part]."
        );
    }
    if let Some((_, fix)) = audit_rule_fix(&f.rule) {
        return fix.to_string();
    }
    hint(&f.message).unwrap_or_else(|| match f.severity {
        Severity::Error => "check imports (`#[sysml::import(\"SI::*\")]`, `ScalarValues::*`) and package layer order.".into(),
        _ => "resolve OMG stdlib warning (use `#[sysml::port(redefines)]` when reusing inherited ports).".into(),
    })
}

/// Category and fix of an audit rule that has one fix.
pub fn audit_rule_fix(rule: &str) -> Option<(&'static str, &'static str)> {
    Some(match rule {
        "orphan-requirement" => ("traceability",
            "Add `#[sysml::satisfy(req = ReqType, id = \"...\")]` on a realizing `#[sysml::part]`.",
        ),
        "requirement-not-satisfied" => (
            "traceability",
            "Change the design until it meets the requirement and write `satisfy`, or agree with its stakeholder on what it can meet.",
        ),
        "tbd-overdue" | "overdue-tbd" => (
            "tbd",
            "Replace the overdue `tbd_value` / `#[sysml::tbd]` with the verified source value or update `resolve_by` if deferred.",
        ),
        "hollow-requirement" | "hollow-requirement-strict" => (
            "traceability",
            "Mark the measured attribute `#[sysml::attr(unit = \"...\", evidence)]` (with no default) instead of copying the limit value.",
        ),
        "uncoupled-requirement" => (
            "traceability",
            "Add `bind(req_attr = self.path)` / `bind(req_attr = budget(role))` on `#[sysml::satisfy]` or link a `#[sysml::verification]` case with `#[sysml::verify]`.",
        ),
        "prose-only-requirement" => (
            "traceability",
            "Add `#[sysml::require_constraint(...)]`, `#[sysml::require_logic(\"...\")]`, refine with child requirements, or mark `#[sysml::tbd(reason = \"...\")]`.",
        ),
        "no-requirements" => (
            "traceability",
            "Add `#[sysml::requirement(id = \"...\")]` definitions and `#[sysml::satisfy]` links on realizing parts.",
        ),
        "tautological-requirement" => (
            "traceability",
            "Mark measured attributes `#[sysml::attr(..., evidence)]` (without a default) or bind them via `#[sysml::satisfy(..., bind(...))]`.",
        ),
        "missing-safe-state" => (
            "safety",
            "Add a matching state variant to the relevant `#[sysml::state]` enum or align `safe_state = \"...\"` with the modeled safe state name.",
        ),
        "unverified-release-requirement" => (
            "traceability",
            "Supply a `VerificationReport` with passing verdicts covering every constrained requirement (`--verify`).",
        ),
        "duplicate-requirement-id" => (
            "traceability",
            "Assign a unique `id = \"...\"` to each `#[sysml::requirement(id = \"...\")]` across the model.",
        ),
        "requirement-evaluation-error" => (
            "validity",
            "Align attribute names and SI unit dimensions in `#[sysml::require_constraint(...)]`.",
        ),
        "requirement-not-judged" => (
            "validity",
            "Correct the value that the part supplies (`bind(...)`): name an attribute that the part has, in a unit of the same kind.",
        ),
        "requirement-fails" => (
            "traceability",
            "Compare both values with the source document. Correct the one that was copied wrongly; if both are right, report the conflict. Never adjust a value to make the requirement pass.",
        ),
        _ => return None,
    })
}

/// What to do about a message of the validator that we know.
pub(crate) fn hint(message: &str) -> Option<String> {
    snake_redefines_hint(message)
        .or_else(|| redefines_type_hint(message))
        .or_else(|| taken_name_hint(message))
        .or_else(|| private_hint(message))
}

/// `fix` for who writes `.msysml`: many of a `rule` are written for the Rust form.
pub fn in_msysml(rule: &str, fix: &str) -> String {
    let satisfy = fix
        .split_once("`#[sysml::satisfy(req = ")
        .and_then(|(_, rest)| {
            let (name, rest) = rest.split_once(", id = \"")?;
            Some((name, rest.split_once("\")]`")?.0))
        });
    if let Some((name, id)) = satisfy {
        return format!("write `satisfy {name} id: \"{id}\"` in the part that meets it");
    }
    let fix = without_rust_in_brackets(fix);
    match sysml_ir::codes::find(rule) {
        Some(code) if is_rust(&fix) => code.fix.to_string(),
        _ => fix,
    }
}

fn is_rust(text: &str) -> bool {
    let signs = ["#[", "`pub ", "unit = \"", "redefines = \""];
    signs.iter().any(|sign| text.contains(sign))
}

/// `check imports (#[sysml::import("SI::*")]) and layers` is `check imports and layers`.
fn without_rust_in_brackets(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(start) = rest.find(" (") {
        let mut depth = 0;
        let end = rest[start..].char_indices().find_map(|(i, c)| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            (c == ')' && depth == 0).then_some(start + i + 1)
        });
        let Some(end) = end else { break };
        let is_dropped = is_rust(&rest[start..end]);
        out.push_str(&rest[..if is_dropped { start } else { end }]);
        rest = &rest[end..];
    }
    out + rest
}

/// `redefines = "hull_thickness"` passes the compile-time ancestor check (which accepts both the
/// Rust and the SysML field name) but is emitted verbatim, so the strict audit reports an
/// unresolved reference. Point at the emitted camelCase name instead of imports.
fn snake_redefines_hint(message: &str) -> Option<String> {
    let rest = message.split("unresolved reference `").nth(1)?;
    let name = rest.split('`').next()?;
    if !name.contains('_') || name.contains("::") || name.contains('.') {
        return None;
    }
    let mut camel = String::new();
    let mut up = false;
    for ch in name.chars() {
        if ch == '_' {
            up = !camel.is_empty();
        } else if up {
            camel.extend(ch.to_uppercase());
            up = false;
        } else {
            camel.push(ch);
        }
    }
    Some(format!(
        "`{name}` looks like a Rust field name; if it is a `redefines = \"...\"` target, use the emitted SysML name `redefines = \"{camel}\"` (inherited features are emitted in camelCase)."
    ))
}

/// Hint for "`P::A::C` exists but is private".
fn private_hint(message: &str) -> Option<String> {
    let (before, _) = message.split_once("` exists but is private")?;
    let name = sysml_ir::names::last(before.rsplit('`').next()?);
    Some(format!(
        "nobody outside can see `{name}`: name the value of the port that shows it, or make `{name}` an output (`out attr {name}`; in Rust `direction = \"out\"` for `private`)."
    ))
}

/// Hint for "feature redefines `x` but none of its declared types conform to the target's type `T`":
/// the new type must specialize the old one.
fn redefines_type_hint(message: &str) -> Option<String> {
    let rest = message
        .split("none of its declared types conform to the target's type `")
        .nth(1)?;
    let target = rest.split('`').next()?;
    let feature = message
        .split("redefines `")
        .nth(1)
        .and_then(|r| r.split('`').next())
        .unwrap_or("it");
    Some(format!(
        "a redefinition of `{feature}` must keep its type or narrow it: make the new type specialize `{target}` \
         (`#[sysml::specializes({target})]`, or `#[sysml::module(variant_of = {target})]` in a product line), or type \
         the original usage by an abstract base both specialize; otherwise declare a new usage instead of redefining."
    ))
}

/// Hint for a name that the element inherits from the SysML library, such as a state called `Done`.
fn taken_name_hint(message: &str) -> Option<String> {
    let (before, after) = message.split_once("` duplicates the inherited member name from `")?;
    let name = before.rsplit('`').next()?;
    let owner = after.split('`').next()?;
    let example = match name {
        "done" => " (`Finished`)",
        "start" => " (`Starting`)",
        _ => "",
    };
    Some(format!(
        "`{name}` is taken: every element of this kind already has a `{name}` from the SysML library's `{owner}`. Give yours another name{example}."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_named_done_is_told_to_take_another_name() {
        let fix = audit_fix(&AuditFinding {
            rule: "openmbee:strict-warning:semantics".into(),
            severity: Severity::Error,
            element: "m.sysml:5:15".into(),
            message: "`done` duplicates the inherited member name from `StateAction` — redefine it (`:>>`) or rename it [validateNamespaceDistinguishibility]".into(),
        });
        assert!(
            fix.contains("`done` is taken") && fix.contains("`Finished`"),
            "{fix}"
        );
    }

    #[test]
    fn a_missing_satisfy_can_be_copied_from_the_advice() {
        let fix = audit_fix(&AuditFinding {
            rule: "orphan-requirement".into(),
            severity: Severity::Error,
            element: "SYS-REQ-001 (MaxMass)".into(),
            message: String::new(),
        });
        let line = "`#[sysml::satisfy(req = MaxMass, id = \"SYS-REQ-001\")]`";
        assert!(fix.contains(line), "{fix}");
    }

    #[test]
    fn who_writes_msysml_reads_no_rust() {
        let orphan = "add `#[sysml::satisfy(req = MaxMass, id = \"SYS-1\")]` on the realizing #[sysml::part].";
        let wrong_way = "Use `A` (or `B` (so)) in a port (`#[sysml::out_item]`/`#[sysml::in_item]`) or remove it.";
        let imports = "check imports (`#[sysml::import(\"SI::*\")]`, `A`) and package layer order.";
        for (rule, fix, wanted) in [
            (
                "orphan-requirement",
                orphan,
                "write `satisfy MaxMass id: \"SYS-1\"` in the part that meets it",
            ),
            (
                "unused_definition",
                wrong_way,
                "Use `A` (or `B` (so)) in a port or remove it.",
            ),
            (
                "openmbee:error:x",
                imports,
                "check imports and package layer order.",
            ),
            (
                "unperformed_action",
                "Allocate it with `#[sysml::perform(...)]`.",
                "Let a part or state perform it, or remove it.",
            ),
            (
                "missing_physical_unit",
                "Add `unit = \"...\"`.",
                "Give it the unit of the source, or mark it TBD.",
            ),
            (
                "missing_doc",
                "Add a line (not closed",
                "Add a line (not closed",
            ),
            ("no_such_rule", "Write `#[x]`.", "Write `#[x]`."),
        ] {
            assert_eq!(in_msysml(rule, fix), wanted);
        }
    }

    #[test]
    fn a_private_value_and_a_wrong_import_have_their_own_advice() {
        let of = |severity, message: &str| {
            audit_fix(&AuditFinding {
                rule: "openmbee:x".into(),
                severity,
                element: "m.sysml:5:15".into(),
                message: message.into(),
            })
        };
        let private = of(Severity::Error, "`P::A::level` exists but is private");
        assert!(private.contains("`out attr level`"), "{private}");
        let start = "`start` duplicates the inherited member name from `StateAction`";
        assert!(of(Severity::Error, start).contains("(`Starting`)"));
        // A path is no field of a Rust struct.
        let path = "unresolved reference `Hull::wall_mm` in redefinition";
        assert!(of(Severity::Error, path).starts_with("check imports"));
        assert!(of(Severity::Error, "what").starts_with("check imports"));
        assert!(of(Severity::Warning, "what").starts_with("resolve OMG stdlib warning"));
    }

    #[test]
    fn names_the_target_type() {
        let m = "file.sysml:105:44: feature redefines `processor` but none of its declared types conform to the target's type `Stm32Processor`";
        let h = redefines_type_hint(m).unwrap();
        assert!(
            h.contains("specialize `Stm32Processor`") && h.contains("`processor`"),
            "{h}"
        );
        assert!(redefines_type_hint("unresolved reference `x`").is_none());
    }

    #[test]
    fn suggests_camel_case_for_snake_reference() {
        let hint = snake_redefines_hint("[openmbee:strict-warning:model_ref] x.sysml:211:23: unresolved reference `hull_thickness`").unwrap();
        assert!(hint.contains("redefines = \"hullThickness\""), "{hint}");
        assert!(snake_redefines_hint("unresolved reference `Mass`").is_none());
        assert!(snake_redefines_hint("unresolved reference `SI::kg`").is_none());
    }
}
