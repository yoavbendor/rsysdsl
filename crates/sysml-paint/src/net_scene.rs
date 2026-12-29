//! Self-painting scene builder for `.net` (`NetSpec`) networks compiled via `sysml-micro`.

use std::collections::BTreeMap;

use sysml_micro::net_spec::{NetSpec, NodeKind, NodeSpec, ServoState};
use sysml_micro::net_wasm::{compile_net_wasm, NodeWasmSlot, StreamWasmSlot};

use crate::{
    base64_encode, infer_display, render_paint_html, PaintAction, PaintAttr, PaintPart, PaintReq,
    PaintScene, PaintState, PaintWire, SceneKind,
};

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
    let mode_ids: BTreeMap<String, i32> = ServoState::NAMES
        .iter()
        .enumerate()
        .map(|(i, s)| ((*s).to_string(), i as i32))
        .collect();
    let mut parts: Vec<PaintPart> = spec
        .nodes
        .iter()
        .enumerate()
        .map(|(ni, nspec)| node_paint_part(nspec, &layout.nodes[ni], &mode_ids))
        .collect();
    parts.extend(
        layout
            .streams
            .iter()
            .enumerate()
            .map(|(si, slot)| stream_paint_part(si, slot)),
    );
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

fn net_attr(
    owner: &str,
    name: &str,
    suffix: &str,
    offset: u32,
    unit: &str,
    default_val: f64,
) -> PaintAttr {
    PaintAttr {
        name: name.into(),
        key: format!("{owner}::{suffix}"),
        offset,
        kind: "f64".into(),
        unit: unit.into(),
        default_val,
        writable: false,
    }
}

fn node_attrs(nspec: &NodeSpec, slot: &NodeWasmSlot) -> Vec<PaintAttr> {
    vec![
        net_attr(
            &nspec.name,
            "offset",
            "offset_s",
            slot.offset_s_off,
            "s",
            slot.init_offset_s,
        ),
        net_attr(
            &nspec.name,
            "max_offset",
            "max_offset_s",
            slot.max_offset_s_off,
            "s",
            0.0,
        ),
        net_attr(
            &nspec.name,
            "integral_ppm",
            "integral_ppm",
            slot.integral_ppm_off,
            "ppm",
            0.0,
        ),
        net_attr(
            &nspec.name,
            "sync_count",
            "sync_count",
            slot.sync_count_off,
            "",
            0.0,
        ),
    ]
}

fn node_paint_part(
    nspec: &NodeSpec,
    slot: &NodeWasmSlot,
    mode_ids: &BTreeMap<String, i32>,
) -> PaintPart {
    let col = match nspec.kind {
        NodeKind::Sensor => 0,
        NodeKind::Bridge => 1,
        _ => 2,
    };
    let attrs = node_attrs(nspec, slot);
    let kind_str = format!("{:?}", nspec.kind);
    let mut display = infer_display(&nspec.name, &kind_str, &attrs, col);
    display.meter_attr = Some("offset".into());
    display.meter_min = -20e-6;
    display.meter_max = 20e-6;
    let gm_suffix = if slot.is_gm { " (GM)" } else { "" };
    PaintPart {
        id: nspec.name.clone(),
        title: format!("{}{}", nspec.name, gm_suffix),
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
    }
}

fn stream_paint_part(si: usize, slot: &StreamWasmSlot) -> PaintPart {
    let attrs = vec![
        net_attr(
            &slot.name,
            "released",
            "released",
            slot.released_off,
            "",
            0.0,
        ),
        net_attr(&slot.name, "drops", "drops", slot.drops_off, "", 0.0),
        net_attr(
            &slot.name,
            "max_lat",
            "max_lat_s",
            slot.max_lat_s_off,
            "s",
            0.0,
        ),
    ];
    let mut display = infer_display(&slot.name, "stream", &attrs, 1);
    display.meter_attr = Some("max_lat".into());
    display.meter_min = 0.0;
    display.meter_max = slot.deadline_s.clamp(1e-4, 0.01);
    PaintPart {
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
    }
}
