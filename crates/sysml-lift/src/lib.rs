//! SysML v2 -> Rust DSL lifter (`sysml-lift`).
//!
//! Powered by `Open-MBEE/sysml-toolkit`'s normative `sysmlv2-syntax` parser:
//! - `lift`: lifts `.sysml` ASTs into `sysml_ir::Model` while explicitly
//!   logging every unsupported construct (zero silent drops).
//! - `codegen`: generates clean, idiomatic, compilable Rust DSL source code
//!   using `#[sysml::*]` proc-macros.
//! - `compare`: compares parsed semantic graphs of original vs. re-emitted
//!   `.sysml` files to verify round-trip fidelity.

mod behavior;
pub mod codegen;
mod codegen_behavior;
mod codegen_safety;
mod codegen_structure;
pub mod compare;
pub mod lift;
mod types;

pub use codegen::{generate_rust_dsl, generate_rust_dsl_with_drops, CodegenOptions, RustDropped};
pub use compare::{compare_sysml_roundtrip, extract_semantic_graph, RoundTripDiff, SemanticGraph};
pub use lift::{lift_sysml_source, lift_sysml_units, LiftReport, LiftStats, UnsupportedConstruct};
