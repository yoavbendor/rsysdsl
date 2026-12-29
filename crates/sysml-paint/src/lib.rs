//! `sysml-paint`: self-painting CSS/DOM parts where every modeled part holds its own
//! **data**, **state**, **actions & functions**, and **CSS graphical display**, bound directly
//! to deterministic WebAssembly 1.0 linear memory (with a zero-`eval` VM fallback for CSP iframes).

pub mod css;
pub mod net_scene;
pub mod render;
pub mod scene;

pub use css::{generate_default_css, parse_paint_css, CondOp, PaintCond, PaintRule};
pub use net_scene::{paint_net_html, scene_from_net};
pub use render::{paint_ir_html, paint_model_html, render_paint_html};
pub use scene::{
    base64_encode, infer_display, scene_from_micro, scene_from_model, PaintAction, PaintAttr,
    PaintDisplay, PaintPart, PaintReq, PaintScene, PaintState, PaintWire, SceneKind,
};
