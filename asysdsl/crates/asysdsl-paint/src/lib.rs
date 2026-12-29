//! `asysdsl-paint`: re-exports `sysml-paint` and adds `.net` (`NetSpec`) scene painting
//! until Phase 4 unifies network simulation onto `crates/sysml-net`.

use asysdsl_net::{compile_net_wasm, NetSpec, NodeKind, ServoState};
use std::collections::BTreeMap;
pub use sysml_paint::*;

/// Compile a `NetSpec` (`.net`) into a standalone self-painting HTML page.
pub fn paint_net_html(
    spec: &NetSpec,
    title: &str,
    custom_css: Option<&str>,
) -> Result<String, String> {
    let scene = scene_from_net(spec, title)?;
    render_paint_html(&scene, custom_css)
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
            NodeKind::Sensor => 0,
            NodeKind::Bridge => 1,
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
