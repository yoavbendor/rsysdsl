//! Draws a model: the viewer page and the page of a product line.

pub mod product_line_view;
pub mod viewer;

pub use product_line_view::product_line_html;
#[cfg(feature = "embedded-assets")]
pub use viewer::render_standalone_html;
pub use viewer::{
    build_viewer_snapshot, product_dim_sets, ProductDimSet, ViewerElement, ViewerOptions,
    ViewerRelationship, ViewerShell, ViewerSnapshot, ViewerTheme, ViewerView,
};
