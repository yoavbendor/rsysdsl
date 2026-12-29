//! `asysdsl-net`: thin compatibility facade re-exporting `.net` parsing, SysML emission, and
//! deterministic WebAssembly compilation from `sysml-micro`, plus `golden_compat` JSON loading.
//! Full discrete-event simulation, `pcapng` capture, and `--feed` replay live in `crates/sysml-net`.

pub mod golden_compat;

pub use golden_compat::load_sysml_net_spec_json;
pub use sysml_micro::net_dsl as dsl;
pub use sysml_micro::net_dsl::parse_network;
pub use sysml_micro::net_spec as spec;
pub use sysml_micro::net_spec::*;
pub use sysml_micro::net_sysml as sysml;
pub use sysml_micro::net_sysml::emit_net_sysml;
pub use sysml_micro::net_wasm as wasm;
pub use sysml_micro::net_wasm::{compile_net_wasm, CompiledNetWasm, NetWasmLayout};
