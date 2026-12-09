//! Strongly typed Intermediate Representation (IR), compile-time MBSE marker
//! traits, physical quantities, and verification report types for `rsysdsl`.
//!
//! This crate forms the zero-macro foundation shared by:
//! - `sysml-macros` (generates IR builders and compile-time `rustc` checks)
//! - `sysml-emit` (deterministically renders IR into OMG-valid `.sysml`)
//! - `sysml-lift` (lifts parsed `.sysml` ASTs into IR and Rust DSL code)
//! - `sysml-cli` (agent-native CLI tooling)

pub mod ir;
pub mod probe;
pub mod product_line;
pub mod quantity;
pub mod swhw;
pub mod traits;
pub mod verify;

pub use ir::*;
pub use product_line::{
    product_line_metadata_package, PlMark, PlRole, PL_ELEMENT_DEF, PRODUCT_LINE_PACKAGE,
};
pub use probe::{CalcProbe, CompiledProbes, RequirementProbe};
pub use quantity::Quantity;
pub use swhw::{
    BusChannel, BusFaultMode, ComputeNode, SwAllocation, SwConnection, SwHwSystem, SwPartition,
    SwPort, SwPortDirection, SwRequirement, SwTask,
};
pub use traits::*;
pub use verify::*;
