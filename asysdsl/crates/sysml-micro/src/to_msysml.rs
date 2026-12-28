//! Canonical `sysml_ir::Model -> .msysml` lifter/emitter (zero `rustc`).
//!
//! Translates any `sysml_ir::Model` (for example, lifted from a `.sysml` file via `sysml-lift`)
//! into a clean, re-parseable `.msysml` program that compiles directly through
//! `MicroSession::apply_patch -> emit_wasm -> wasmi`.

use std::collections::BTreeSet;

use sysml_ir::names::last;
use sysml_ir::{CalcDef, Model, PackageMember, PartDef, RequirementDef, StateDef};

/// Emit a canonical `.msysml` representation of all user packages in `model`.
pub fn emit_msysml(model: &Model) -> String {
    let mut out = String::new();
    let mut packages = BTreeSet::new();
    for pkg in &model.packages {
        if pkg.comes_with_the_tool() {
            continue;
        }
        let pname = sanitize_ident(&pkg.name);
        if pname.is_empty() || !packages.insert(pname.clone()) {
            continue;
        }
        let mut body = String::new();
        emit_members(&pkg.members, &mut BTreeSet::new(), &mut body);
        if !body.is_empty() {
            out.push_str(&format!("pkg {pname} {{\n{body}}}\n\n"));
        }
    }
    if out.is_empty() {
        out.push_str(
            "pkg EmptyModel {\n    part System {\n        attr ready: Real = 1.0 [1];\n    }\n}\n",
        );
    }
    out
}

/// `names` are those that the package has already: the packages inside it are written into it.
fn emit_members(members: &[PackageMember], names: &mut BTreeSet<String>, out: &mut String) {
    for m in members {
        let name: &str = match m {
            PackageMember::PartDef(d) => &d.name,
            PackageMember::CalcDef(d) => &d.name,
            PackageMember::RequirementDef(d) => &d.name,
            PackageMember::StateDef(d) => &d.name,
            _ => "",
        };
        if !name.is_empty() && !names.insert(sanitize_ident(name)) {
            continue;
        }
        match m {
            PackageMember::Package(sub) => emit_members(&sub.members, names, out),
            PackageMember::PartDef(p) => emit_part(p, out),
            PackageMember::CalcDef(c) => emit_calc(c, out),
            PackageMember::RequirementDef(r) => emit_req(r, out),
            PackageMember::StateDef(s) => emit_state(s, names, out),
            _ => {}
        }
    }
}

fn emit_part(p: &PartDef, out: &mut String) {
    let name = sanitize_ident(&p.name);
    if name.is_empty() {
        return;
    }
    out.push_str(&format!("    part {name} {{\n"));
    let mut emitted_attr = false;
    for a in &p.attributes {
        let Some(aname_raw) = a.known_as() else {
            continue;
        };
        let aname = sanitize_ident(aname_raw);
        if aname.is_empty() {
            continue;
        }
        if let Some(val) = a
            .value
            .as_ref()
            .and_then(|v| v.as_str().trim().parse::<f64>().ok())
        {
            if val.is_finite() {
                let unit = a
                    .unit
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| is_safe_unit(u))
                    .unwrap_or("1");
                out.push_str(&format!("        attr {aname}: Real = {val} [{unit}];\n"));
                emitted_attr = true;
            }
        }
    }
    if !emitted_attr {
        out.push_str("        attr nominal: Real = 1.0 [1];\n");
    }
    out.push_str("    }\n");
}

fn emit_calc(c: &CalcDef, out: &mut String) {
    let name = sanitize_ident(&c.name);
    if name.is_empty() {
        return;
    }
    // Only emit scalar calcs whose result expression parses cleanly
    let expr = c.result_expr.as_str().trim();
    if expr.is_empty() || sysml_ir::expr::parse_expr(expr).is_err() {
        return;
    }
    if !c.locals.is_empty() {
        return;
    }
    let params: Vec<String> = c
        .params
        .iter()
        .map(|p| format!("{}: 1", sanitize_ident(&p.name)))
        .collect();
    out.push_str(&format!(
        "    calc {name}({}) -> 1 {{ {expr} }}\n",
        params.join(", ")
    ));
}

fn emit_req(r: &RequirementDef, out: &mut String) {
    let name = sanitize_ident(&r.name);
    if name.is_empty() {
        return;
    }
    out.push_str(&format!("    req {name} {{\n"));
    for a in &r.attributes {
        let Some(aname_raw) = a.known_as() else {
            continue;
        };
        let aname = sanitize_ident(aname_raw);
        if let Some(val) = a
            .value
            .as_ref()
            .and_then(|v| v.as_str().trim().parse::<f64>().ok())
        {
            if val.is_finite() {
                out.push_str(&format!("        attr {aname}: Real = {val} [1];\n"));
            }
        }
    }
    out.push_str("    }\n");
}

fn emit_state(s: &StateDef, names: &mut BTreeSet<String>, out: &mut String) {
    let name = sanitize_ident(&s.name);
    if name.is_empty() || s.states.is_empty() {
        return;
    }
    let mut modes = Vec::new();
    for m in &s.states {
        let mn = sanitize_ident(&m.name);
        if !mn.is_empty() && !modes.contains(&mn) {
            modes.push(mn);
        }
    }
    if modes.is_empty() {
        return;
    }
    let mut trigs = Vec::new();
    for tr in &s.transitions {
        if let Some(t) = tr.trigger.as_deref().map(last).map(sanitize_ident) {
            if !t.is_empty() && !trigs.contains(&t) {
                trigs.push(t);
            }
        }
    }
    for t in trigs.iter().filter(|t| names.insert(t.to_string())) {
        out.push_str(&format!("    item {t};\n"));
    }
    out.push_str(&format!("    state {name} {{\n"));
    out.push_str(&format!("        initial {};\n", modes[0]));
    for mn in &modes {
        out.push_str(&format!("        mode {mn};\n"));
    }
    for tr in &s.transitions {
        let src = sanitize_ident(&tr.source);
        let dst = sanitize_ident(&tr.target);
        let Some(trig) = tr.trigger.as_deref().map(last).map(sanitize_ident) else {
            continue;
        };
        if modes.contains(&src) && modes.contains(&dst) && !trig.is_empty() {
            out.push_str(&format!("        on {trig} from {src} -> {dst};\n"));
        }
    }
    out.push_str("    }\n");
}

fn sanitize_ident(raw: &str) -> String {
    let s = last(raw);
    let mut out = String::with_capacity(s.len());
    for (i, ch) in s.chars().enumerate() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if i == 0 && ch.is_ascii_digit() {
                out.push('_');
            }
            out.push(ch);
        }
    }
    out
}

fn is_safe_unit(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 16
        && u.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '*' | '^' | '-' | '_'))
        && matches!(
            sysml_core::units::check_unit(u),
            sysml_core::units::UnitCheck::Ok(_) | sysml_core::units::UnitCheck::BareOne
        )
}
