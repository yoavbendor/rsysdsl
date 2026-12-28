# `asysdsl` — Agentic Micro-DSL to Deterministic WebAssembly

`asysdsl` is a standalone subproject inside `rsysdsl` that replaces `rustc` in the AI-agent inner modeling loop with **`sysml-micro`**, a deterministic `.msysml -> sysml-ir -> WebAssembly 1.0` compiler with zero LLVM and zero `rustc` dependency at authoring time.

**To write a model, read [MODELING.md](MODELING.md):** the language in one page, a model that works, and how to check it and run it as WebAssembly on your own computer.

Humans review the emitted OMG SysML v2 (`.sysml`), interactive offline diagrams (`asysdsl view`), TBD gap ledgers, and executable behavioral verdicts — never raw `.wasm` bytecode.

## Crates

| Crate | Purpose |
| --- | --- |
| `crates/sysml-micro` | `.msysml` lexer/parser, full `sysml-ir` lowering, 38+ static guardrails, Horn-clause solver, package freeze locks (`freeze_package`), simultaneous coupled RK4 + per-instance WASM 1.0 JIT, and pure-Rust WASM binary validator (`validate_wasm_bytes`). |
| `crates/asysdsl-net` | Zero-`rnanoarrow` in-vehicle Ethernet / gPTP / TSN domain crate: `.net` DSL parser, all 9 `sysml-net` checks (`shared_port`, `mac_clash`, `ip_clash`, `l2_loop`, `vlan_mismatch`, `link_overload`, `coherent_burst_backlog`, `buffer_overflow_risk`, `management_overload`) with `allow`, deterministic integer-ns DES simulator (802.1AS Pdelay + Sync/Follow_Up + exact SFD/residence-time correction + PI servo, 8-queue strict priority, TCAM, shaper, VLANs, IPv4/IPv6 fragmentation), JSONL observer/glob query, deterministic WebAssembly 1.0 JIT, `SysmlStdNet`-compatible SysML v2 export, and offline HTML viewer. |
| `crates/asysdsl-paint` | Self-painting CSS/DOM parts: safe declarative CSS graphical style sheet parser (`part Name[state="..."]`, `part Name[data.x > N]`), auto-generated styles, unified `PaintScene` for both `.msysml` models and `.net` networks where every part holds its data, state, actions/calcs, and display bound to deterministic WASM linear memory, plus an embedded zero-`eval` WASM 1.0 VM fallback for CSP-restricted iframes. |
| `crates/asysdsl-cli` | Zero-external-dependency CLI (`asysdsl check`, `emit-wasm`, `validate-wasm`, `emit-sysml`, `view`, `paint`, `net-check`, `net-sim`, `net-query`, `net-emit-wasm`, `net-emit-sysml`, `net-view`, `net-paint`) with `--freeze <pkg>` write-locks for separating requirements/physics from agent-editable design packages. |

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
cargo run --release -- paint model.msysml -o model_paint.html --css part.css --title "System Parts"

# Network workflow (zero rnanoarrow dependency)
cargo run --release -- net-check network.net
cargo run --release -- net-sim network.net --out run.jsonl
cargo run --release -- net-query run.jsonl 'ADASNet.cam1.clock.servo.servoState' --at 900ms
cargo run --release -- net-emit-wasm network.net -o network.wasm --layout network.layout.json
cargo run --release -- net-emit-sysml network.net -o network.sysml
cargo run --release -- net-view network.net -o network.html
cargo run --release -- net-paint network.net -o network_paint.html --css net.css
```

## Verification & Oracle Suites

Run inside `asysdsl/`:

```sh
SYSML_LIBRARY_DIR=../third_party/omg/sysml.library cargo test --workspace
SYSML_LIBRARY_DIR=../third_party/omg/sysml.library cargo clippy --workspace --all-targets -- -D warnings
```

- `guardrail_parity.rs` — 38 planted `rustc`-equivalent guardrail refusals, 4-layer product line, ISO 26262 safety, transactional rollback, and frozen-package tamper rejection.
- `planted_errors.rs` — one planted fault per test, and the check that has to find it: names given twice, calls and laws with other units, writes to `&Part`, a part in itself, `1/2`, values and `calc`s that need themselves.
- `diagnostic_lines.rs` — a problem has the line of the `.msysml` that is wrong, also when only the check against the OMG library finds it.
- `simulation_truth.rs` — what the program computes is what the model says: units are converted, `after` and `when` act, the order is exit, effect, entry, each instance has its own values, and what has no value is reported and is not 0.
- `audited_behavior.rs` — what the quick check accepts, the check against the OMG library accepts too.
- `modeling_guide.rs` (`asysdsl-cli`) — the model of MODELING.md passes, and runs as the guide says.
- `ir_coverage_oracle.rs` — shadows all `sysml-ir` `PackageMember` & member constructs (`library pkg`, nested `pkg`, `enum`, `attrdef`, `connection`, `flowdef`/`flow`, `bind`, `individual part`, multiplicities, `timeslice`/`snapshot`, `usage part`, `verify`, `analysis`, `viewdef`/`view`, `metadata`, package `allocate`, `when` transitions, `let` locals in `calc`, unparenthesized `[unit]` literals, `&&`/`||` normalization) and verifies product-line invariants via `sysml_ir::products::PlIndex`.
- `wasm_execution.rs` — Node.js V8 execution: coupled 2D harmonic oscillator (`O(dt^4)` simultaneous RK4), multi-instance non-aliasing (`DualHeater::left` vs `DualHeater::right`), `calc` with `let` locals, guarded state machines, and `validate_wasm_bytes` + `WebAssembly.validate()`.
- `differential_and_fuzz.rs` — 3-way differential oracle across 60 seeded random expression trees (`sysml-micro` `.wasm` vs `sysml-analyze::expr_eval` vs reference Rust), 500 hostile/mutated parser fuzz inputs, 100 interleaved rollback/freeze fuzz steps, and byte-identical determinism proofs.
- `net_suite.rs` & `net_cli_e2e.rs` — IPv4/IPv6 fragmentation parity, all 9 static checks + `allow`, deterministic integer-ns gPTP/TSN DES (lock convergence, TCAM drop, speed step-down tail drop, glob query), deterministic network `.wasm` execution in V8, SysML v2 export, and end-to-end `net-*` CLI checks.
- `paint_suite.rs` & `paint_cli_e2e.rs` — safe CSS parser & XSS/unsafe rejection, auto-generated scenes binding all 4 part facets (data, state, actions/calcs, display), bit-exact differential parity between native V8 and the embedded zero-`eval` WASM 1.0 VM fallback across both `.net` and `.msysml` binaries, and end-to-end `paint` / `net-paint` CLI checks.

## Limits

- A state machine acts on the values of its own type, not on those of each part of that type: `Fan::power`, not `Cooler::fan::power`.
- Two parts of one type share the values of the parts inside them.
- A value in `[1]` has no unit in the model, so adding it to one in watts is not refused.
- `exp`, `ln`, `log10`, `clamp`, `ceil`, `trunc`, `atan` and `atan2` can be simulated, but SysML has no such functions, so `check` refuses them; `--no-stdlib` does not.
