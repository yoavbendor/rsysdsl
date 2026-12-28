//! Port polarity, conjugation, symmetric ports, interface ends, and `core.*` connection checks.

use sysml_ir::names::last;
use sysml_ir::{ConnectionUsage, PartDef};

use crate::check_types::{DefKind, SymIndex};
use crate::diag::MicroDiagnostic;
use crate::lower::ProgramMeta;

pub(crate) fn check_ports_and_connections(
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    for (pkg, pt) in &idx.user_ports {
        for base in &pt.specializes {
            if idx.kind_of(base) != Some(DefKind::Port) {
                diags.push(MicroDiagnostic::error(
                    "bad_specialization_kind",
                    format!("{pkg}::{}", pt.name),
                    format!("port `{}` cannot specialize `{base}`", pt.name),
                    "specialize a `port` definition",
                ));
            }
        }
    }
    for (pkg, p) in &idx.user_parts {
        for pt in &p.ports {
            if !pt.type_name.is_empty() && idx.kind_of(&pt.type_name) != Some(DefKind::Port) {
                diags.push(MicroDiagnostic::error(
                    "unknown_type",
                    format!("{pkg}::{}::{}", p.name, pt.name),
                    format!(
                        "port usage `{}` references unknown port `{}`",
                        pt.name, pt.type_name
                    ),
                    "declare the port or import its package",
                ));
            }
        }
        let core_name = meta.pl_cores.get(&p.name).map(String::as_str);
        for conn in &p.connections {
            check_one_connection(idx, pkg, p, core_name, conn, diags);
        }
    }
    check_core_paths(idx, meta, diags);
}

fn check_core_paths(idx: &SymIndex<'_>, meta: &ProgramMeta, diags: &mut Vec<MicroDiagnostic>) {
    for (pkg, owner, rest) in &meta.core_connect_paths {
        let Some(core_name) = meta.pl_cores.get(owner).map(String::as_str) else {
            diags.push(MicroDiagnostic::error(
                "pl_connect_bad_inherited",
                format!("{pkg}::{owner}"),
                format!("`core.{rest}` used on `{owner}`, which declares no `core:`"),
                "declare `core: <CoreName>` on the feature or remove the `core.` prefix",
            ));
            continue;
        };
        let core_path = format!("core.{rest}");
        let Some(owner_def) = idx.part(owner) else {
            continue;
        };
        if resolve_port_endpoint(idx, owner_def, Some(core_name), &core_path).is_none() {
            diags.push(MicroDiagnostic::error(
                "pl_connect_bad_inherited",
                format!("{pkg}::{owner}"),
                format!(
                    "inherited core endpoint `core.{rest}` does not exist on core `{core_name}`"
                ),
                format!("check child part and port names on `{core_name}`"),
            ));
        }
    }
}

fn check_one_connection(
    idx: &SymIndex<'_>,
    pkg: &str,
    owner: &PartDef,
    core_name: Option<&str>,
    conn: &ConnectionUsage,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let elem = format!(
        "{pkg}::{}::{}",
        owner.name,
        conn.name.as_deref().unwrap_or("<conn>")
    );
    let is_tbd = conn
        .tbd
        .iter()
        .any(|t| t.kind == sysml_ir::TbdKind::Channel);
    let (Some(from_p), Some(to_p)) = (conn.from.as_deref(), conn.to.as_deref()) else {
        return;
    };
    let lhs = resolve_port_endpoint(idx, owner, core_name, from_p);
    let rhs = resolve_port_endpoint(idx, owner, core_name, to_p);
    if lhs.is_none() {
        diags.push(MicroDiagnostic::error(
            "E001",
            &elem,
            format!("unknown `from` endpoint `{from_p}` on `{}`", owner.name),
            format!("declare the child part and port referenced by `{from_p}`"),
        ));
    }
    if rhs.is_none() {
        diags.push(MicroDiagnostic::error(
            "E001",
            &elem,
            format!("unknown `to` endpoint `{to_p}` on `{}`", owner.name),
            format!("declare the child part and port referenced by `{to_p}`"),
        ));
    }
    if is_tbd {
        return;
    }
    if let (Some((lt, lc)), Some((rt, rc))) = (lhs, rhs) {
        check_port_pair(idx, &elem, lt, lc, rt, rc, diags);
        if let Some(via) = conn.type_name.as_deref() {
            check_interface_via(idx, &elem, via, lt, lc, rt, rc, diags);
        }
    }
}

/// Resolve `a.p`, `core.a.p`, or `p` (own port) into `(port_type_name, is_conjugated)`.
fn resolve_port_endpoint<'a>(
    idx: &SymIndex<'a>,
    owner: &'a PartDef,
    core_name: Option<&str>,
    path: &str,
) -> Option<(&'a str, bool)> {
    let segs: Vec<&str> = path.split('.').collect();
    let (mut cur_type, rest) = if segs.first() == Some(&"core") {
        let core = core_name?;
        if segs.len() < 3 {
            return None;
        }
        (core, &segs[1..])
    } else if segs.len() == 1 {
        return idx.port_usage_info(&owner.name, segs[0]);
    } else {
        (owner.name.as_str(), &segs[..])
    };
    for &part_seg in &rest[..rest.len() - 1] {
        cur_type = idx.child_part_type(cur_type, part_seg)?;
    }
    idx.port_usage_info(cur_type, rest[rest.len() - 1])
}

fn is_symmetric_port(idx: &SymIndex<'_>, port_name: &str) -> bool {
    let mut cur = last(port_name);
    for _ in 0..8 {
        let Some(p) = idx.port(cur) else { return false };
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

fn check_port_pair(
    idx: &SymIndex<'_>,
    elem: &str,
    lt: &str,
    lc: bool,
    rt: &str,
    rc: bool,
    diags: &mut Vec<MicroDiagnostic>,
) {
    if last(lt) != last(rt) {
        diags.push(MicroDiagnostic::error(
            "bad_port_mismatch",
            elem,
            format!("incompatible port types `{lt}` and `{rt}`"),
            "connect matching port types (one plain `MyPort`, one `~MyPort`), or mark `@tbd(\"reason\")`",
        ));
        return;
    }
    if lc == rc && !is_symmetric_port(idx, lt) {
        diags.push(MicroDiagnostic::error(
            "bad_port_polarity",
            elem,
            format!("port polarity mismatch: both ends are {}`{lt}`", if lc { "~" } else { "" }),
            "make the receiving port conjugated (`~MyPort`), swap `from`/`to`, or mark the port `symmetric`",
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn check_interface_via(
    idx: &SymIndex<'_>,
    elem: &str,
    via: &str,
    lt: &str,
    lc: bool,
    rt: &str,
    rc: bool,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let Some(iface) = idx.interface(via) else {
        diags.push(MicroDiagnostic::error(
            "unknown_type",
            elem,
            format!("connect `via` references unknown interface `{via}`"),
            format!("declare `interface {via}` or import its package"),
        ));
        return;
    };
    if iface.ends.is_empty() {
        diags.push(MicroDiagnostic::error(
            "no_interface_ends",
            elem,
            format!("interface `{via}` declares no `end` ports"),
            "use a concrete interface with two `end` ports (`end src : P; end dst : ~P;`)",
        ));
        return;
    }
    if iface.ends.len() >= 2 {
        let (e0, e1) = (&iface.ends[0], &iface.ends[1]);
        let direct = last(&e0.type_name) == last(lt)
            && e0.conjugated == lc
            && last(&e1.type_name) == last(rt)
            && e1.conjugated == rc;
        let flipped = last(&e0.type_name) == last(rt)
            && e0.conjugated == rc
            && last(&e1.type_name) == last(lt)
            && e1.conjugated == lc;
        if !direct && !flipped {
            diags.push(MicroDiagnostic::error(
                "interface_end_mismatch",
                elem,
                format!(
                    "interface `{via}` ends ({}{}, {}{}) do not match connected ports ({}{}, {}{})",
                    if e0.conjugated { "~" } else { "" },
                    e0.type_name,
                    if e1.conjugated { "~" } else { "" },
                    e1.type_name,
                    if lc { "~" } else { "" },
                    lt,
                    if rc { "~" } else { "" },
                    rt,
                ),
                "align the interface `end` types/conjugation with the connected ports",
            ));
        }
    }
}
