//! Draws a model: the viewer page and the page of a product line.

pub mod product_line_view;
pub mod viewer;

pub use product_line_view::product_line_html;
pub use viewer::{
    build_viewer_snapshot, product_dim_sets, render_standalone_html, ProductDimSet, ViewerElement,
    ViewerOptions, ViewerRelationship, ViewerSnapshot, ViewerTheme, ViewerView,
};
