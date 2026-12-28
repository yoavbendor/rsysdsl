//! `asysdsl-net`: deterministic in-vehicle Ethernet / gPTP / TSN modeling, checks,
//! integer-nanosecond discrete-event simulation, direct WebAssembly 1.0 JIT, SysML v2 export,
//! and offline HTML visualization for `asysdsl` (zero `rnanoarrow` dependency).

pub mod check;
pub mod dsl;
pub mod observe;
pub mod sim;
pub mod spec;
pub mod sysml;
pub mod view;
pub mod wasm;

pub use check::{check_all, check_config, BurstReport, Finding, QueueBound, CHECKS};
pub use dsl::parse_network;
pub use observe::{ChangeRecord, EventRecord, Observer, StateKind, StateMeta};
pub use sim::{
    fragment_sizes, simulate, ClockSummary, Failure, PortPdelaySummary, PortSummary, QueueSummary,
    RequirementVerdict, RunSummary, StreamSummary,
};
pub use spec::*;
pub use sysml::emit_net_sysml;
pub use view::render_net_html;
pub use wasm::{compile_net_wasm, CompiledNetWasm, NetWasmLayout};
