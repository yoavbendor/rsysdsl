# `asysdsl` — Agentic Micro-DSL to Deterministic WebAssembly

`asysdsl` is a standalone subproject inside `rsysdsl` that replaces `rustc` in the AI-agent inner modeling loop with **`sysml-micro`**, a deterministic `.msysml -> sysml-ir -> WebAssembly 1.0` compiler with zero LLVM and zero `rustc` dependency at authoring time.

Humans review the emitted OMG SysML v2 (`.sysml`), interactive offline diagrams (`asysdsl view`), TBD gap ledgers, and executable behavioral verdicts — never raw `.wasm` bytecode.

## Crates

| Crate | Purpose |
| --- | --- |
| `crates/sysml-micro` | `.msysml` lexer/parser, full `sysml-ir` lowering, 38+ static guardrails, Horn-clause solver, package freeze locks (`freeze_package`), simultaneous coupled RK4 + per-instance WASM 1.0 JIT, and pure-Rust WASM binary validator (`validate_wasm_bytes`). |
| `crates/asysdsl-cli` | Zero-external-dependency CLI (`asysdsl check`, `emit-wasm`, `validate-wasm`, `emit-sysml`, `view`) with `--freeze <pkg>` write-locks for separating requirements/physics from agent-editable design packages. |

## CLI Usage

```sh
cd asysdsl
SYSML_LIBRARY_DIR=../third_party/omg/sysml.library cargo run --release -- \
  check model.msysml --freeze MissionRequirements --patch design_edit.msysml
SYSML_LIBRARY_DIR=../third_party/omg/sysml.library cargo run --release -- \
  emit-wasm model.msysml -o model.wasm --layout model.layout.json
cargo run --release -- validate-wasm model.wasm
cargo run --release -- emit-sysml model.msysml -o model.sysml
cargo run --release -- view model.msysml -o model.html --title "System"
```

## Verification & Oracle Suites

Run inside `asysdsl/`:

```sh
SYSML_LIBRARY_DIR=../third_party/omg/sysml.library cargo test --workspace
SYSML_LIBRARY_DIR=../third_party/omg/sysml.library cargo clippy --workspace --all-targets -- -D warnings
```

- `guardrail_parity.rs` — 38 planted `rustc`-equivalent guardrail refusals, 4-layer product line, ISO 26262 safety, transactional rollback, and frozen-package tamper rejection.
- `ir_coverage_oracle.rs` — shadows all `sysml-ir` `PackageMember` & member constructs (`library pkg`, nested `pkg`, `enum`, `attrdef`, `connection`, `flowdef`/`flow`, `bind`, `individual part`, multiplicities, `timeslice`/`snapshot`, `usage part`, `verify`, `analysis`, `viewdef`/`view`, `metadata`, package `allocate`, `when` transitions, `let` locals in `calc`, unparenthesized `[unit]` literals, `&&`/`||` normalization) and verifies product-line invariants via `sysml_ir::products::PlIndex`.
- `wasm_execution.rs` — Node.js V8 execution: coupled 2D harmonic oscillator (`O(dt^4)` simultaneous RK4), multi-instance non-aliasing (`DualHeater::left` vs `DualHeater::right`), `calc` with `let` locals, guarded state machines, and `validate_wasm_bytes` + `WebAssembly.validate()`.
- `differential_and_fuzz.rs` — 3-way differential oracle across 60 seeded random expression trees (`sysml-micro` `.wasm` vs `sysml-analyze::expr_eval` vs reference Rust), 500 hostile/mutated parser fuzz inputs, 100 interleaved rollback/freeze fuzz steps, and byte-identical determinism proofs.

## Next Stretch Goals

- Full `sysml-net` Ethernet/gPTP discrete-event simulation compiled directly in `asysdsl`.
- Self-painting CSS/DOM parts: declarative visual style sheets attached to each part so every part carries its data, state, actions, functions, and display.
