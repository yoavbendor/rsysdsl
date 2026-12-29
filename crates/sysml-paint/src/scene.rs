//! Unified `PaintScene` model connecting `.msysml` (`MicroSession`) and `sysml_ir::Model`
//! linear memory layouts, states, actions/calcs, requirements, wires, and visual display metadata.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use sysml_ir::{Model, PackageMember};
use sysml_micro::{CompiledWasm, MicroSession, WasmRunner};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SceneKind {
    Micro,
    Network,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintAttr {
    pub name: String,
    pub key: String,
    pub offset: u32,
    pub kind: String,
    pub unit: String,
    pub default_val: f64,
    pub writable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintState {
    pub name: String,
    pub offset: u32,
    pub kind: String,
    pub modes: Vec<String>,
    pub mode_ids: BTreeMap<String, i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_export: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintAction {
    pub label: String,
    pub export: String,
    pub params: Vec<String>,
    pub returns_value: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintDisplay {
    pub icon: String,
    pub gauge: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_attr: Option<String>,
    pub meter_min: f64,
    pub meter_max: f64,
    pub accent: String,
    pub column: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintPart {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub attrs: Vec<PaintAttr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<PaintState>,
    pub actions: Vec<PaintAction>,
    pub calcs: Vec<PaintAction>,
    pub display: PaintDisplay,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintReq {
    pub id: String,
    pub export: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintWire {
    pub from: String,
    pub to: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintScene {
    pub title: String,
    pub kind: SceneKind,
    pub wasm_base64: String,
    pub wasm_bytes: usize,
    pub has_init: bool,
    pub step_export: Option<String>,
    pub verdict_export: Option<String>,
    pub parts: Vec<PaintPart>,
    pub wires: Vec<PaintWire>,
    pub reqs: Vec<PaintReq>,
}

/// Pure-Rust base64 encoder (zero extra dependencies).
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn infer_icon_accent(name: &str, kind: &str) -> (&'static str, &'static str) {
    let lo = name.to_ascii_lowercase();
    let klo = kind.to_ascii_lowercase();
    if lo.contains("heat") || lo.contains("temp") || lo.contains("therm") {
        ("flame", "#f97316")
    } else if lo.contains("batt") || lo.contains("pow") || lo.contains("volt") {
        ("battery", "#eab308")
    } else if lo.contains("cam") || lo.contains("sens") || klo.contains("sensor") {
        ("sensor", "#38bdf8")
    } else if lo.contains("sw") || lo.contains("bridge") || klo.contains("bridge") {
        ("network", "#a855f7")
    } else if lo.contains("ecu") || lo.contains("ctrl") || klo.contains("ecu") {
        ("cpu", "#14b8a6")
    } else if lo.contains("motor") || lo.contains("pump") || lo.contains("eng") {
        ("motor", "#22c55e")
    } else if lo.contains("stream") {
        ("clock", "#06b6d4")
    } else {
        ("box", "#60a5fa")
    }
}

pub fn infer_display(name: &str, kind: &str, attrs: &[PaintAttr], col: usize) -> PaintDisplay {
    let (icon, accent) = infer_icon_accent(name, kind);
    let meter = attrs.iter().find(|a| {
        matches!(
            a.unit.as_str(),
            "K" | "C" | "W" | "V" | "A" | "m/s" | "m" | "s" | "B" | "ppm"
        ) || a.default_val != 0.0
    });
    let (gauge, meter_attr, meter_min, meter_max) = match meter {
        Some(a) if a.unit == "K" => ("bar", Some(a.name.clone()), 250.0, 450.0),
        Some(a) if a.unit == "C" => ("bar", Some(a.name.clone()), 0.0, 120.0),
        Some(a) if matches!(a.unit.as_str(), "W" | "V" | "A" | "m/s") => (
            "dial",
            Some(a.name.clone()),
            0.0,
            (a.default_val.abs() * 2.0).max(10.0),
        ),
        Some(a) if a.unit == "s" => ("bar", Some(a.name.clone()), 0.0, 1e-5),
        Some(a) if a.unit == "B" => (
            "bar",
            Some(a.name.clone()),
            0.0,
            (a.default_val * 2.0).max(1024.0),
        ),
        Some(a) => {
            let hi = (a.default_val.abs() * 2.0).max(10.0);
            (
                "bar",
                Some(a.name.clone()),
                if a.default_val < 0.0 { -hi } else { 0.0 },
                hi,
            )
        }
        None => ("led", None, 0.0, 1.0),
    };
    PaintDisplay {
        icon: icon.into(),
        gauge: gauge.into(),
        meter_attr,
        meter_min,
        meter_max,
        accent: accent.into(),
        column: col,
    }
}

fn split_owner_attr(key: &str) -> Option<(&str, &str)> {
    let idx = key.find("::")?;
    let mut last_idx = idx;
    let mut search = idx + 2;
    while let Some(next) = key[search..].find("::") {
        last_idx = search + next;
        search = last_idx + 2;
    }
    Some((&key[..last_idx], &key[last_idx + 2..]))
}

fn empty_part(id: &str, title: String, kind: &str, col: usize) -> PaintPart {
    PaintPart {
        id: id.to_string(),
        title,
        kind: kind.to_string(),
        attrs: Vec::new(),
        state: None,
        actions: Vec::new(),
        calcs: Vec::new(),
        display: infer_display(id, kind, &[], col),
    }
}

fn make_paint_attr(
    compiled: &CompiledWasm,
    vm: &WasmRunner,
    name: &str,
    key: &str,
    offset: u32,
) -> PaintAttr {
    PaintAttr {
        name: name.to_string(),
        key: key.to_string(),
        offset,
        kind: "f64".into(),
        unit: compiled.layout.units.get(key).cloned().unwrap_or_default(),
        default_val: vm
            .read_f64(offset)
            .ok()
            .filter(|v| v.is_finite())
            .unwrap_or(0.0),
        writable: true,
    }
}

fn bind_attrs_and_instances(
    compiled: &CompiledWasm,
    vm: &WasmRunner,
    parts_by_id: &mut BTreeMap<String, PaintPart>,
) {
    for (key, &off) in &compiled.layout.attrs {
        let Some((owner, attr)) = split_owner_attr(key) else {
            continue;
        };
        let p = parts_by_id
            .entry(owner.to_string())
            .or_insert_with(|| empty_part(owner, owner.to_string(), "part", 0));
        p.attrs.push(make_paint_attr(compiled, vm, attr, key, off));
    }
    for (key, &off) in &compiled.layout.instances {
        let segs: Vec<&str> = key.split("::").collect();
        if let [asm @ .., child, attr] = &segs[..] {
            let asm = asm.join("::");
            let pid = format!("{asm}.{child}");
            let p = parts_by_id
                .entry(pid.clone())
                .or_insert_with(|| empty_part(&pid, format!("{child} ({asm})"), "instance", 1));
            p.attrs.push(make_paint_attr(compiled, vm, attr, key, off));
        }
    }
}

fn attach_calcs(
    layout: &sysml_micro::WasmLayout,
    calc_params: &BTreeMap<String, Vec<String>>,
    parts_by_id: &mut BTreeMap<String, PaintPart>,
) {
    let calcs: Vec<PaintAction> = layout
        .exports
        .iter()
        .filter_map(|exp| {
            exp.strip_prefix("calc_").map(|cname| PaintAction {
                label: cname.to_string(),
                export: exp.clone(),
                params: calc_params.get(cname).cloned().unwrap_or_default(),
                returns_value: true,
                event_id: None,
            })
        })
        .collect();
    if !calcs.is_empty() {
        if let Some(first) = parts_by_id.values_mut().next() {
            first.calcs.extend(calcs);
        }
    }
}

fn bind_states_and_calcs(
    compiled: &CompiledWasm,
    export_set: &BTreeSet<&str>,
    state_owners: &BTreeMap<String, String>,
    calc_params: &BTreeMap<String, Vec<String>>,
    parts_by_id: &mut BTreeMap<String, PaintPart>,
) {
    let layout = &compiled.layout;
    for (sname, &off) in &layout.states {
        let owner = state_owners
            .get(sname)
            .cloned()
            .or_else(|| {
                parts_by_id
                    .keys()
                    .filter(|pid| {
                        let prefix = format!("{}_", pid.replace('.', "_").replace("::", "_"));
                        sname.starts_with(&prefix)
                    })
                    .max_by_key(|pid| pid.len())
                    .cloned()
            })
            .unwrap_or_else(|| sname.clone());
        let mode_ids = layout.state_modes.get(sname).cloned().unwrap_or_default();
        let mut sorted: Vec<(i32, String)> =
            mode_ids.iter().map(|(k, &v)| (v, k.clone())).collect();
        sorted.sort_by_key(|(v, _)| *v);
        let modes: Vec<String> = sorted.into_iter().map(|(_, k)| k).collect();
        let step_fn = format!("step_state_{sname}");
        let step_export = export_set.contains(step_fn.as_str()).then_some(step_fn);
        let p = parts_by_id
            .entry(owner.clone())
            .or_insert_with(|| empty_part(&owner, owner.clone(), "state", 0));
        if let Some(exp) = &step_export {
            for (ename, &eid) in &layout.events {
                p.actions.push(PaintAction {
                    label: ename.clone(),
                    export: exp.clone(),
                    params: vec![],
                    returns_value: false,
                    event_id: Some(eid),
                });
            }
        }
        p.state = Some(PaintState {
            name: sname.clone(),
            offset: off,
            kind: "i32".into(),
            modes,
            mode_ids,
            step_export,
        });
    }
    attach_calcs(layout, calc_params, parts_by_id);
}

/// Build a self-painting scene from any `MicroSession` (`.msysml` model).
pub fn scene_from_micro(session: &MicroSession, title: &str) -> Result<PaintScene, String> {
    let compiled = session.emit_wasm();
    let model = session.model();
    scene_from_compiled(&model, &compiled, title)
}

/// Build a self-painting scene from any `sysml_ir::Model` (`.sysml`, `.msysml`, or Rust DSL).
pub fn scene_from_model(model: &Model, title: &str) -> Result<PaintScene, String> {
    let compiled = sysml_micro::compile_ir_to_wasm(model);
    scene_from_compiled(model, &compiled, title)
}

fn finalize_scene(
    title: &str,
    compiled: &CompiledWasm,
    export_set: &BTreeSet<&str>,
    parts_by_id: BTreeMap<String, PaintPart>,
    wires: Vec<PaintWire>,
) -> PaintScene {
    let layout = &compiled.layout;
    let reqs = layout
        .exports
        .iter()
        .filter_map(|e| {
            e.strip_prefix("req_").map(|id| PaintReq {
                id: id.to_string(),
                export: e.clone(),
            })
        })
        .collect();
    let mut parts: Vec<PaintPart> = parts_by_id.into_values().collect();
    for (idx, p) in parts.iter_mut().enumerate() {
        p.display = infer_display(&p.id, &p.kind, &p.attrs, idx % 3);
    }
    PaintScene {
        title: title.to_string(),
        kind: SceneKind::Micro,
        wasm_base64: base64_encode(&compiled.bytes),
        wasm_bytes: compiled.bytes.len(),
        has_init: export_set.contains("init_defaults"),
        step_export: export_set.contains("rk4_step").then(|| "rk4_step".into()),
        verdict_export: export_set
            .contains("check_all_reqs")
            .then(|| "check_all_reqs".into()),
        parts,
        wires,
        reqs,
    }
}

fn scene_from_compiled(
    model: &Model,
    compiled: &CompiledWasm,
    title: &str,
) -> Result<PaintScene, String> {
    sysml_micro::validate_wasm_bytes(&compiled.bytes)
        .map_err(|e| format!("invalid model WASM: {e}"))?;
    let layout = &compiled.layout;
    let export_set: BTreeSet<&str> = layout.exports.iter().map(String::as_str).collect();
    let mut vm = WasmRunner::new(&compiled.bytes, 50_000_000)?;
    vm.call_void("init_defaults")?;
    let (mut state_owners, mut part_names, mut wires, mut calc_params) =
        (BTreeMap::new(), Vec::new(), Vec::new(), BTreeMap::new());
    collect_ir_paint_meta(
        model,
        &mut state_owners,
        &mut part_names,
        &mut wires,
        &mut calc_params,
    );
    part_names.retain(|name| {
        let tail = format!("::{name}");
        !layout
            .attrs
            .keys()
            .filter_map(|k| split_owner_attr(k))
            .any(|(owner, _)| owner.ends_with(&tail))
    });
    let mut parts_by_id: BTreeMap<String, PaintPart> = part_names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), empty_part(n, n.clone(), "part", i % 3)))
        .collect();
    bind_attrs_and_instances(compiled, &vm, &mut parts_by_id);
    bind_states_and_calcs(
        compiled,
        &export_set,
        &state_owners,
        &calc_params,
        &mut parts_by_id,
    );
    Ok(finalize_scene(
        title,
        compiled,
        &export_set,
        parts_by_id,
        wires,
    ))
}

fn collect_ir_paint_meta(
    model: &Model,
    state_owners: &mut BTreeMap<String, String>,
    part_names: &mut Vec<String>,
    wires: &mut Vec<PaintWire>,
    calc_params: &mut BTreeMap<String, Vec<String>>,
) {
    for pkg in &model.packages {
        if pkg.comes_with_the_tool() {
            continue;
        }
        for m in &pkg.members {
            match m {
                PackageMember::PartDef(p) => {
                    part_names.push(p.name.clone());
                    for c in &p.connections {
                        let (Some(cf), Some(ct)) = (c.from.as_deref(), c.to.as_deref()) else {
                            continue;
                        };
                        let from = cf.split('.').next().unwrap_or(cf).to_string();
                        let to = ct.split('.').next().unwrap_or(ct).to_string();
                        wires.push(PaintWire {
                            from,
                            to,
                            label: c.name.clone().unwrap_or_default(),
                        });
                    }
                }
                PackageMember::StateDef(s) => {
                    if let Some(subj) = &s.subject_type {
                        state_owners.insert(s.name.clone(), subj.clone());
                    }
                }
                PackageMember::CalcDef(c) => {
                    calc_params.insert(
                        c.name.clone(),
                        c.params.iter().map(|p| p.name.clone()).collect(),
                    );
                }
                _ => {}
            }
        }
    }
}
