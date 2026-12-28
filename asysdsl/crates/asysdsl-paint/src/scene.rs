//! Unified `PaintScene` model connecting `.msysml` (`MicroSession`) and `.net` (`NetSpec`)
//! linear memory layouts, states, actions/calcs, requirements, wires, and visual display metadata.

use asysdsl_net::{compile_net_wasm, NetSpec, ServoState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use sysml_ir::{Model, PackageMember};
use sysml_micro::MicroSession;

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
    pub kind: String, // "f64" | "i32"
    pub unit: String,
    pub default_val: f64,
    pub writable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintState {
    pub name: String,
    pub offset: u32,
    pub kind: String, // "i32" | "f64"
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
    pub gauge: String, // "bar" | "dial" | "led" | "badge"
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

fn infer_display(name: &str, kind: &str, attrs: &[PaintAttr], col: usize) -> PaintDisplay {
    let lo = name.to_ascii_lowercase();
    let klo = kind.to_ascii_lowercase();
    let (icon, accent) = if lo.contains("heat") || lo.contains("temp") || lo.contains("therm") {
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
    };
    let meter = attrs.iter().find(|a| {
        let u = a.unit.as_str();
        matches!(
            u,
            "K" | "C" | "W" | "V" | "A" | "m/s" | "m" | "s" | "B" | "ppm"
        ) || a.default_val != 0.0
    });
    let (gauge, meter_attr, meter_min, meter_max) = match meter {
        Some(a) if a.unit == "K" => ("bar", Some(a.name.clone()), 250.0, 450.0),
        Some(a) if a.unit == "C" => ("bar", Some(a.name.clone()), 0.0, 120.0),
        Some(a) if matches!(a.unit.as_str(), "W" | "V" | "A" | "m/s") => {
            let hi = (a.default_val.abs() * 2.0).max(10.0);
            ("dial", Some(a.name.clone()), 0.0, hi)
        }
        Some(a) if a.unit == "s" => ("bar", Some(a.name.clone()), 0.0, 1e-5),
        Some(a) if a.unit == "B" => (
            "bar",
            Some(a.name.clone()),
            0.0,
            (a.default_val * 2.0).max(1024.0),
        ),
        Some(a) => {
            let hi = (a.default_val.abs() * 2.0).max(10.0);
            let lo_v = if a.default_val < 0.0 { -hi } else { 0.0 };
            ("bar", Some(a.name.clone()), lo_v, hi)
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

/// Build a self-painting scene from any `MicroSession` (`.msysml` model).
pub fn scene_from_micro(session: &MicroSession, title: &str) -> Result<PaintScene, String> {
    let compiled = session.emit_wasm();
    sysml_micro::validate_wasm_bytes(&compiled.bytes)
        .map_err(|e| format!("invalid model WASM: {e}"))?;
    let model = session.model();
    let layout = &compiled.layout;
    let export_set: std::collections::BTreeSet<&str> =
        layout.exports.iter().map(String::as_str).collect();

    let mut unit_map: BTreeMap<String, String> = BTreeMap::new();
    let mut def_map: BTreeMap<String, f64> = BTreeMap::new();
    let mut state_owners: BTreeMap<String, String> = BTreeMap::new();
    let mut part_names: Vec<String> = Vec::new();
    let mut wires = Vec::new();
    let mut calc_params: BTreeMap<String, Vec<String>> = BTreeMap::new();

    collect_ir_paint_meta(
        &model,
        &mut unit_map,
        &mut def_map,
        &mut state_owners,
        &mut part_names,
        &mut wires,
        &mut calc_params,
    );

    let mut parts_by_id: BTreeMap<String, PaintPart> = BTreeMap::new();
    for (i, pname) in part_names.iter().enumerate() {
        parts_by_id.insert(
            pname.clone(),
            PaintPart {
                id: pname.clone(),
                title: pname.clone(),
                kind: "part".into(),
                attrs: Vec::new(),
                state: None,
                actions: Vec::new(),
                calcs: Vec::new(),
                display: infer_display(pname, "part", &[], i % 3),
            },
        );
    }

    // Bind type-level attr slots
    for (key, &off) in &layout.attrs {
        let Some((owner, attr)) = key.split_once("::") else {
            continue;
        };
        let p = parts_by_id
            .entry(owner.to_string())
            .or_insert_with(|| PaintPart {
                id: owner.to_string(),
                title: owner.to_string(),
                kind: "part".into(),
                attrs: Vec::new(),
                state: None,
                actions: Vec::new(),
                calcs: Vec::new(),
                display: infer_display(owner, "part", &[], 0),
            });
        p.attrs.push(PaintAttr {
            name: attr.to_string(),
            key: key.clone(),
            offset: off,
            kind: "f64".into(),
            unit: unit_map.get(key).cloned().unwrap_or_default(),
            default_val: def_map.get(key).copied().unwrap_or(0.0),
            writable: true,
        });
    }

    // Bind non-aliasing instance slots
    for (key, &off) in &layout.instances {
        let segs: Vec<&str> = key.split("::").collect();
        if segs.len() == 3 {
            let (asm, child, attr) = (segs[0], segs[1], segs[2]);
            let pid = format!("{asm}.{child}");
            let p = parts_by_id.entry(pid.clone()).or_insert_with(|| PaintPart {
                id: pid.clone(),
                title: format!("{child} ({asm})"),
                kind: "instance".into(),
                attrs: Vec::new(),
                state: None,
                actions: Vec::new(),
                calcs: Vec::new(),
                display: infer_display(child, "instance", &[], 1),
            });
            p.attrs.push(PaintAttr {
                name: attr.to_string(),
                key: key.clone(),
                offset: off,
                kind: "f64".into(),
                unit: unit_map.get(key).cloned().unwrap_or_default(),
                default_val: def_map.get(key).copied().unwrap_or(0.0),
                writable: true,
            });
        }
    }

    // Bind states + trigger event buttons
    for (sname, &off) in &layout.states {
        let owner = state_owners
            .get(sname)
            .cloned()
            .unwrap_or_else(|| sname.clone());
        let mode_ids = layout.state_modes.get(sname).cloned().unwrap_or_default();
        let mut sorted_modes: Vec<(i32, String)> =
            mode_ids.iter().map(|(k, &v)| (v, k.clone())).collect();
        sorted_modes.sort_by_key(|(v, _)| *v);
        let modes: Vec<String> = sorted_modes.into_iter().map(|(_, k)| k).collect();
        let step_fn = format!("step_state_{sname}");
        let step_export = export_set.contains(step_fn.as_str()).then_some(step_fn);
        let p = parts_by_id
            .entry(owner.clone())
            .or_insert_with(|| PaintPart {
                id: owner.clone(),
                title: owner.clone(),
                kind: "state".into(),
                attrs: Vec::new(),
                state: None,
                actions: Vec::new(),
                calcs: Vec::new(),
                display: infer_display(&owner, "state", &[], 0),
            });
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

    // Attach calcs to the first part (or a dedicated Calcs part if none)
    let mut calcs_list = Vec::new();
    for exp in &layout.exports {
        if let Some(cname) = exp.strip_prefix("calc_") {
            calcs_list.push(PaintAction {
                label: cname.to_string(),
                export: exp.clone(),
                params: calc_params.get(cname).cloned().unwrap_or_default(),
                returns_value: true,
                event_id: None,
            });
        }
    }
    if !calcs_list.is_empty() {
        if let Some(first) = parts_by_id.values_mut().next() {
            first.calcs.extend(calcs_list);
        }
    }

    let reqs: Vec<PaintReq> = layout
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

    Ok(PaintScene {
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
    })
}

fn collect_ir_paint_meta(
    model: &Model,
    unit_map: &mut BTreeMap<String, String>,
    def_map: &mut BTreeMap<String, f64>,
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
                    for a in &p.attributes {
                        let Some(aname) = a.name.as_deref() else {
                            continue;
                        };
                        let key = format!("{}::{aname}", p.name);
                        if let Some(u) = &a.unit {
                            unit_map.insert(key.clone(), u.clone());
                        }
                        if let Some(d) = a
                            .value
                            .as_ref()
                            .and_then(|v| v.as_str().trim().parse::<f64>().ok())
                        {
                            def_map.insert(key, d);
                        }
                    }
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

/// Build a self-painting scene from any `NetSpec` (`.net` network).
pub fn scene_from_net(spec: &NetSpec, title: &str) -> Result<PaintScene, String> {
    let compiled = compile_net_wasm(spec)?;
    let layout = &compiled.layout;
    let mut parts = Vec::new();
    let mode_ids: BTreeMap<String, i32> = ServoState::NAMES
        .iter()
        .enumerate()
        .map(|(i, s)| ((*s).to_string(), i as i32))
        .collect();

    for (ni, nspec) in spec.nodes.iter().enumerate() {
        let slot = &layout.nodes[ni];
        let col = match nspec.kind {
            asysdsl_net::NodeKind::Sensor => 0,
            asysdsl_net::NodeKind::Bridge => 1,
            _ => 2,
        };
        let attrs = vec![
            PaintAttr {
                name: "offset".into(),
                key: format!("{}::offset_s", nspec.name),
                offset: slot.offset_s_off,
                kind: "f64".into(),
                unit: "s".into(),
                default_val: slot.init_offset_s,
                writable: false,
            },
            PaintAttr {
                name: "max_offset".into(),
                key: format!("{}::max_offset_s", nspec.name),
                offset: slot.max_offset_s_off,
                kind: "f64".into(),
                unit: "s".into(),
                default_val: 0.0,
                writable: false,
            },
            PaintAttr {
                name: "integral_ppm".into(),
                key: format!("{}::integral_ppm", nspec.name),
                offset: slot.integral_ppm_off,
                kind: "f64".into(),
                unit: "ppm".into(),
                default_val: 0.0,
                writable: false,
            },
            PaintAttr {
                name: "sync_count".into(),
                key: format!("{}::sync_count", nspec.name),
                offset: slot.sync_count_off,
                kind: "f64".into(),
                unit: "".into(),
                default_val: 0.0,
                writable: false,
            },
        ];
        let kind_str = format!("{:?}", nspec.kind);
        let mut display = infer_display(&nspec.name, &kind_str, &attrs, col);
        display.meter_attr = Some("offset".into());
        display.meter_min = -20e-6;
        display.meter_max = 20e-6;
        parts.push(PaintPart {
            id: nspec.name.clone(),
            title: format!("{}{}", nspec.name, if slot.is_gm { " (GM)" } else { "" }),
            kind: kind_str,
            attrs,
            state: Some(PaintState {
                name: "servoState".into(),
                offset: slot.servo_state_off,
                kind: "f64".into(),
                modes: ServoState::NAMES.iter().map(|s| (*s).to_string()).collect(),
                mode_ids: mode_ids.clone(),
                step_export: Some("step_sync".into()),
            }),
            actions: vec![PaintAction {
                label: "Sync Tick".into(),
                export: "step_sync".into(),
                params: vec![],
                returns_value: false,
                event_id: None,
            }],
            calcs: vec![],
            display,
        });
    }

    for (si, slot) in layout.streams.iter().enumerate() {
        let attrs = vec![
            PaintAttr {
                name: "released".into(),
                key: format!("{}::released", slot.name),
                offset: slot.released_off,
                kind: "f64".into(),
                unit: "".into(),
                default_val: 0.0,
                writable: false,
            },
            PaintAttr {
                name: "drops".into(),
                key: format!("{}::drops", slot.name),
                offset: slot.drops_off,
                kind: "f64".into(),
                unit: "".into(),
                default_val: 0.0,
                writable: false,
            },
            PaintAttr {
                name: "max_lat".into(),
                key: format!("{}::max_lat_s", slot.name),
                offset: slot.max_lat_s_off,
                kind: "f64".into(),
                unit: "s".into(),
                default_val: 0.0,
                writable: false,
            },
        ];
        let mut display = infer_display(&slot.name, "stream", &attrs, 1);
        display.meter_attr = Some("max_lat".into());
        display.meter_min = 0.0;
        display.meter_max = slot.deadline_s.clamp(1e-4, 0.01);
        parts.push(PaintPart {
            id: slot.name.clone(),
            title: format!("stream: {}", slot.name),
            kind: "Stream".into(),
            attrs,
            state: None,
            actions: vec![PaintAction {
                label: "Inject Burst".into(),
                export: "inject_burst".into(),
                params: vec![],
                returns_value: false,
                event_id: Some(si as i32),
            }],
            calcs: vec![],
            display,
        });
    }

    let wires = spec
        .links
        .iter()
        .map(|l| PaintWire {
            from: l.a_node.clone(),
            to: l.b_node.clone(),
            label: l.name.clone(),
        })
        .collect();

    let reqs = layout
        .req_offsets
        .iter()
        .map(|(id, export)| PaintReq {
            id: id.clone(),
            export: export.clone(),
        })
        .collect();

    Ok(PaintScene {
        title: title.to_string(),
        kind: SceneKind::Network,
        wasm_base64: base64_encode(&compiled.bytes),
        wasm_bytes: compiled.bytes.len(),
        has_init: true,
        step_export: Some("step_sync".into()),
        verdict_export: Some("run_verdict".into()),
        parts,
        wires,
        reqs,
    })
}
