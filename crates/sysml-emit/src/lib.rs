//! Writes a model as SysML v2 text. The same model always gives the same text.

mod attributes;
mod behavior;
pub mod checks;
pub mod emit;
pub mod emit_cli;
mod metadata;
mod requirements;
mod resolve;
mod structure;
mod text;
mod units;

pub use emit::{emit_model, emit_package, emit_packages_separately};
pub use emit_cli::emit_model_split_std;
pub use resolve::qualify_requirement_refs;
pub use sysml_ir::iso26262_metadata_package;
