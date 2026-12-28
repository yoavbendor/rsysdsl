//! `sysml-micro` — Hybrid Declarative + Incremental Patch Micro-DSL, in-memory static checker,
//! and direct zero-LLVM `sysml-ir -> WebAssembly` behavioral JIT compiler.

mod ast;
mod check;
mod check_behavior;
mod check_exprs;
mod check_names;
mod check_pl_safety;
mod check_ports;
mod check_types;
mod diag;
mod expr_text;
mod infer;
mod late_errors;
mod lexer;
mod logic_solver;
mod lower;
mod lower_ir_ext;
mod parse_behavior;
mod parse_ir_ext;
mod parse_part;
mod parse_util;
mod parser;
mod session;
mod source_map;
mod sysml_text;
mod to_msysml;
pub mod wasm_encode;
mod wasm_expr;
mod wasm_jit;
mod wasm_machine;
mod wasm_math;
mod wasm_objects;
mod wasm_run;
mod wasm_validate;

pub use diag::{MicroDiagnostic, MicroReport, MicroTimings};
pub use session::MicroSession;
pub use to_msysml::emit_msysml;
pub use wasm_expr::SimProblem;
pub use wasm_jit::{compile_model_to_wasm as compile_ir_to_wasm, CompiledWasm, WasmLayout};
pub use wasm_run::WasmRunner;
pub use wasm_validate::validate_wasm_bytes;
