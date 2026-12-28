//! `asysdsl-paint`: self-painting CSS/DOM parts where every modeled part holds its own
//! **data**, **state**, **actions & functions**, and **CSS graphical display**, bound directly
//! to deterministic WebAssembly 1.0 linear memory (with a zero-`eval` VM fallback for CSP iframes).

pub mod css;
pub mod render;
pub mod scene;

pub use css::{generate_default_css, parse_paint_css, CondOp, PaintCond, PaintRule};
pub use render::{paint_model_html, paint_net_html, render_paint_html};
pub use scene::{
    scene_from_micro, scene_from_net, PaintAction, PaintAttr, PaintDisplay, PaintPart, PaintReq,
    PaintScene, PaintState, PaintWire, SceneKind,
};
