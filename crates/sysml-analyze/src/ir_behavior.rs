//! Shared IR-level behavioral and connection checks run on both Rust-authored and `.msysml` models.

use std::collections::{BTreeMap, BTreeSet};

use sysml_core::units::{DimKind, DimVal};
use sysml_ir::names::last;
use sysml_ir::{
    ActionUsage, CalcDef, ConnectionUsage, Model, PackageMember, PartDef, PortDef, Severity,
    StateDef, TriggerKind,
};

use crate::ir_validate::IrDiagnostic;

struct IrIndex<'a> {
    parts: BTreeMap<String, &'a PartDef>,
    ports: BTreeMap<String, &'a PortDef>,
    actions: BTreeSet<String>,
    user_calcs: Vec<(&'a str, &'a CalcDef)>,
    user_states: Vec<(&'a str, &'a StateDef)>,
    user_parts: Vec<(&'a str, &'a PartDef)>,
}

impl<'a> IrIndex<'a> {
    fn build(model: &'a Model) -> Self {
        let mut idx = Self {
            parts: BTreeMap::new(),
            ports: BTreeMap::new(),
            actions: BTreeSet::new(),
            user_calcs: Vec::new(),
            user_states: Vec::new(),
            user_parts: Vec::new(),
        };
        for pkg in &model.packages {
            let is_tool = pkg.comes_with_the_tool();
            for m in &pkg.members {
                match m {
                    PackageMember::PartDef(p) => {
                        idx.parts.insert(p.name.clone(), p);
                        idx.parts.insert(format!("{}::{}", pkg.name, p.name), p);
                        if !is_tool {
                            idx.user_parts.push((&pkg.name, p));
                        }
                    }
                    PackageMember::PortDef(pt) => {
                        idx.ports.insert(pt.name.clone(), pt);
                        idx.ports.insert(format!("{}::{}", pkg.name, pt.name), pt);
                    }
                    PackageMember::ActionDef(a) => {
                        idx.actions.insert(a.name.clone());
                        idx.actions.insert(format!("{}::{}", pkg.name, a.name));
                    }
                    PackageMember::CalcDef(c) | PackageMember::CalcUsage(c) if !is_tool => {
                        idx.user_calcs.push((&pkg.name, c));
                    }
                    PackageMember::StateDef(s) if !is_tool => {
                        idx.user_states.push((&pkg.name, s));
                    }
                    _ => {}
                }
            }
        }
        idx
    }

    fn part(&self, name: &str) -> Option<&'a PartDef> {
        self.parts
            .get(name)
            .or_else(|| self.parts.get(last(name)))
            .copied()
    }

    fn port(&self, name: &str) -> Option<&'a PortDef> {
        self.ports
            .get(name)
            .or_else(|| self.ports.get(last(name)))
            .copied()
    }

    fn attr_unit(&self, owner: &str, name: &str) -> Option<Option<&'a str>> {
        let mut cur = owner;
        for _ in 0..8 {
            let p = self.part(cur)?;
            if let Some(a) = p.attributes.iter().find(|a| a.known_as() == Some(name)) {
                return Some(a.unit.as_deref());
            }
            cur = p.specializes.first().map(String::as_str)?;
        }
        None
    }

    fn port_usage_info(&self, owner: &str, port_name: &str) -> Option<(&'a str, bool)> {
        let mut cur = owner;
        for _ in 0..8 {
            let p = self.part(cur)?;
            if let Some(pt) = p.ports.iter().find(|pt| pt.name == port_name) {
                return Some((pt.type_name.as_str(), pt.conjugated));
            }
            cur = p.specializes.first().map(String::as_str)?;
        }
        None
    }

    fn child_part_type(&self, owner: &str, child_name: &str) -> Option<&'a str> {
        let mut cur = owner;
        for _ in 0..8 {
            let p = self.part(cur)?;
            if let Some(c) = p
                .parts
                .iter()
                .find(|c| c.name.as_deref() == Some(child_name))
            {
                return c.type_names.first().map(String::as_str);
            }
            cur = p.specializes.first().map(String::as_str)?;
        }
        None
    }

    fn is_symmetric_port(&self, port_name: &str) -> bool {
        let mut cur = last(port_name);
        for _ in 0..8 {
            let Some(p) = self.port(cur) else {
                return false;
            };
            if p.is_symmetric {
                return true;
            }
            let Some(base) = p.specializes.first() else {
                return false;
            };
            cur = last(base);
        }
        false
    }
}

/// Whether `port` is `base`, or a special kind of it. `def` finds a port by its name.
pub fn is_port_kind<'a>(def: &dyn Fn(&str) -> Option<&'a PortDef>, port: &str, base: &str) -> bool {
    let (mut open, mut seen) = (vec![last(port)], BTreeSet::new());
    while let Some(name) = open.pop() {
        if name == last(base) {
            return true;
        }
        if seen.insert(name) {
            let bases = def(name).into_iter().flat_map(|d| &d.specializes);
            open.extend(bases.map(|base| last(base)));
        }
    }
    false
}

/// Run shared IR-level behavioral, rate-law, state-machine, and port-conjugation checks.
pub fn check_ir_behavior(model: &Model) -> Vec<IrDiagnostic> {
    let idx = IrIndex::build(model);
    let mut diags = Vec::new();
    check_rate_laws(&idx, &mut diags);
    check_state_machines(&idx, &mut diags);
    check_connections(&idx, &mut diags);
    diags
}

fn diag(code: &str, element: String, hint: &str, message: String, fix: String) -> IrDiagnostic {
    sysml_ir::codes::assert_registered([code]);
    IrDiagnostic {
        code: code.into(),
        severity: Severity::Error,
        element,
        source_hint: hint.into(),
        message,
        suggested_fix: fix,
    }
}

fn check_rate_laws(idx: &IrIndex<'_>, diags: &mut Vec<IrDiagnostic>) {
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    for (pkg, c) in &idx.user_calcs {
        let Some(field) = c.rate_of.as_deref() else {
            continue;
        };
        let elem = format!("{pkg}::{}", c.name);
        if let Some(other) = seen.insert(field, &c.name) {
            diags.push(diag(
                "duplicate_rate",
                elem.clone(),
                field,
                format!("`{field}` already has a rate law: `{other}`"),
                "combine both rates into one `calc`".into(),
            ));
        }
        check_one_rate_law(idx, &elem, c, field, diags);
    }
}

fn check_one_rate_law(
    idx: &IrIndex<'_>,
    elem: &str,
    c: &CalcDef,
    field: &str,
    diags: &mut Vec<IrDiagnostic>,
) {
    let name = last(field);
    let owner = field
        .strip_suffix(name)
        .and_then(|s| s.strip_suffix("::"))
        .unwrap_or("");
    let Some(unit_opt) = idx.attr_unit(owner, name) else {
        diags.push(diag(
            "unknown_rate_field",
            elem.into(),
            field,
            format!("`rate_of: {field}` names no attribute of `{owner}`"),
            "write `rate_of: Part::attribute` naming an existing attribute on the part".into(),
        ));
        return;
    };
    let (Some(declared_ret), Some(attr_unit)) = (c.return_unit.as_deref(), unit_opt) else {
        return;
    };
    let ret_dim = DimVal::from_unit(declared_ret);
    let expected = DimVal::from_unit(attr_unit).div(DimVal::from_unit("s"));
    if ret_dim.kind == DimKind::Known
        && expected.kind == DimKind::Known
        && !ret_dim.compatible(expected)
    {
        diags.push(diag(
            "bad_rate_unit",
            elem.into(),
            field,
            format!("the rate of `{field}` [{attr_unit}] is per second, not [{declared_ret}]"),
            format!("return the change per second: `-> {attr_unit}/s`"),
        ));
    }
}

fn check_state_machines(idx: &IrIndex<'_>, diags: &mut Vec<IrDiagnostic>) {
    for (pkg, st) in &idx.user_states {
        let elem = format!("{pkg}::{}", st.name);
        let modes: BTreeSet<&str> = st.states.iter().map(|s| s.name.as_str()).collect();
        if let Some(init) = st.initial_state.as_deref() {
            if !modes.contains(init) {
                diags.push(diag(
                    "unknown_initial_state",
                    elem.clone(),
                    init,
                    format!("initial state `{init}` is not declared in `{}`", st.name),
                    format!("declare mode `{init}` or pick an existing mode as `initial`"),
                ));
            }
        }
        for sub in &st.states {
            check_action_ref(idx, &elem, "entry", &sub.entry_action, diags);
            check_action_ref(idx, &elem, "do", &sub.do_action, diags);
            check_action_ref(idx, &elem, "exit", &sub.exit_action, diags);
        }
        check_transitions(idx, &elem, st, &modes, diags);
    }
}

fn check_action_ref(
    idx: &IrIndex<'_>,
    elem: &str,
    slot: &str,
    action: &Option<ActionUsage>,
    diags: &mut Vec<IrDiagnostic>,
) {
    let Some(act) = action.as_ref() else {
        return;
    };
    let name = act.type_name.as_deref().unwrap_or(act.name.as_str());
    if name.is_empty() || name.starts_with('{') || act.type_name.is_none() {
        return;
    }
    if !idx.actions.contains(name) && !idx.actions.contains(last(name)) {
        diags.push(diag(
            "unknown_action",
            elem.into(),
            slot,
            format!("{slot} action `{name}` is not defined"),
            format!("define action `{name}` or fix the `{slot}` reference"),
        ));
    }
}

fn check_transitions(
    idx: &IrIndex<'_>,
    elem: &str,
    st: &StateDef,
    modes: &BTreeSet<&str>,
    diags: &mut Vec<IrDiagnostic>,
) {
    for tr in &st.transitions {
        for (role, mode) in [("from", tr.source.as_str()), ("to", tr.target.as_str())] {
            if !modes.contains(mode) {
                diags.push(diag(
                    "unknown_transition_state",
                    elem.into(),
                    mode,
                    format!(
                        "transition `{role}` state `{mode}` is not declared in `{}`",
                        st.name
                    ),
                    format!("declare mode `{mode}` inside `{}`", st.name),
                ));
            }
        }
        if let Some(eff) = tr.effect.as_deref() {
            if !idx.actions.contains(eff) && !idx.actions.contains(last(eff)) {
                diags.push(diag(
                    "unknown_action",
                    elem.into(),
                    eff,
                    format!("transition effect action `{eff}` is not defined"),
                    format!("define action `{eff}` or fix `effect: {eff}`"),
                ));
            }
        }
        if let Some(timing) = &tr.timing {
            if timing.kind == TriggerKind::After {
                check_after_duration(idx, elem, st, timing.expr.as_str(), diags);
            }
        }
    }
}

fn check_after_duration(
    idx: &IrIndex<'_>,
    elem: &str,
    st: &StateDef,
    expr: &str,
    diags: &mut Vec<IrDiagnostic>,
) {
    let trimmed = expr.trim();
    let is_ident = !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !is_ident {
        return;
    }
    let Some(subject) = st.subject_type.as_deref() else {
        return;
    };
    if idx.attr_unit(subject, trimmed).is_none() {
        diags.push(diag(
            "unknown_after_duration",
            elem.into(),
            trimmed,
            format!("`after {trimmed}` references no attribute on `{subject}`"),
            format!("declare attribute `{trimmed}` with a time unit on `{subject}`"),
        ));
    }
}

fn check_connections(idx: &IrIndex<'_>, diags: &mut Vec<IrDiagnostic>) {
    for (pkg, part) in &idx.user_parts {
        for conn in &part.connections {
            check_connection_ports(idx, pkg, part, conn, diags);
        }
    }
}

fn check_connection_ports(
    idx: &IrIndex<'_>,
    pkg: &str,
    owner: &PartDef,
    conn: &ConnectionUsage,
    diags: &mut Vec<IrDiagnostic>,
) {
    let is_tbd = conn
        .tbd
        .iter()
        .any(|t| t.kind == sysml_ir::TbdKind::Channel);
    if is_tbd {
        return;
    }
    let (Some(from_p), Some(to_p)) = (conn.from.as_deref(), conn.to.as_deref()) else {
        return;
    };
    let Some((lt, lc)) = resolve_port(idx, owner, from_p) else {
        return;
    };
    let Some((rt, rc)) = resolve_port(idx, owner, to_p) else {
        return;
    };
    let elem = format!(
        "{pkg}::{}::{}",
        owner.name,
        conn.name.as_deref().unwrap_or("<conn>")
    );
    if lt.is_empty() || rt.is_empty() {
        return;
    }
    let is_kind = |port, base| is_port_kind(&|name| idx.port(name), port, base);
    // The more general one of the two.
    let general = match (is_kind(lt, rt), is_kind(rt, lt)) {
        (true, _) => Some(rt),
        (_, true) => Some(lt),
        _ => None,
    };
    let Some(general) = general else {
        diags.push(diag(
            "bad_port_mismatch",
            elem,
            from_p,
            format!("incompatible port types on `{from_p} -> {to_p}`: `{lt}` and `{rt}`"),
            "connect matching port types (one plain `MyPort`, one `~MyPort`), or mark `@tbd(\"reason\")`".into(),
        ));
        return;
    };
    let is_delegation = !from_p.contains('.') != !to_p.contains('.');
    if !is_delegation && lc == rc && !idx.is_symmetric_port(general) {
        let tilde = if lc { "~" } else { "" };
        diags.push(diag(
            "bad_port_polarity",
            elem,
            from_p,
            format!("port polarity mismatch on `{from_p} -> {to_p}`: both ends are {tilde}`{general}`"),
            "make the receiving port conjugated (`~MyPort`), swap `from`/`to`, or mark the port `symmetric`".into(),
        ));
    }
}

fn resolve_port<'a>(idx: &IrIndex<'a>, owner: &'a PartDef, path: &str) -> Option<(&'a str, bool)> {
    let segs: Vec<&str> = path.split('.').collect();
    if segs.len() == 1 {
        return idx.port_usage_info(&owner.name, segs[0]);
    }
    let mut cur = owner.name.as_str();
    for &part_seg in &segs[..segs.len() - 1] {
        cur = idx.child_part_type(cur, part_seg)?;
    }
    idx.port_usage_info(cur, segs[segs.len() - 1])
}
