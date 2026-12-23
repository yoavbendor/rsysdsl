# `sysml-net` Test & Coverage Map

Measured with LLVM source-based coverage (`rustup component add llvm-tools-preview` + `scripts/sysml-net-coverage.py`).

- **Baseline snapshot (2026-12-23):** **88.6% lines** (`13,302 / 15,014`), **89.3% functions** (`1,531 / 1,714`), **88.2% regions** across 31 source files, 38 integration test files, 21 unit tests, and 6 doc-tests.
- **CI ratchet:** `.github/workflows/ci-pages.yml` enforces `--min-line-coverage 85` on `sysml-net` via `scripts/sysml-net-coverage.py`.

## Running Coverage Locally

```bash
# One-time setup:
rustup component add llvm-tools-preview

# Per-file summary + coldest files:
python3 scripts/sysml-net-coverage.py

# With HTML line-by-line report and JSON export:
python3 scripts/sysml-net-coverage.py --html target/llvm-cov/html --json target/llvm-cov/summary.json

# Ratchet check (same as CI):
python3 scripts/sysml-net-coverage.py --min-line-coverage 85
```

## Module → Coverage → Tests

| Source module | Line% | Fn% | Reg% | Primary tests |
| --- | ---: | ---: | ---: | --- |
| `src/sim.rs` | 92.4% | 91.8% | 92.1% | `sim.rs` unit tests, `sim_golden.rs`, `queues.rs`, `shaping.rs`, `packet_buffer_and_cells.rs`, `mutation_log_pcap_suite.rs`, `sim_speed.rs` (`--ignored`) |
| `src/sim/bound.rs` | 94.7% | 97.3% | 95.5% | `burst_bounds.rs`, `queues.rs`, `shaping.rs`, `packet_buffer_and_cells.rs` |
| `src/sim/classify.rs` | 70.4% | 69.2% | 65.8% | `tcam.rs`, `l2_forwarding.rs`, `phase1_multivlan.rs`, `packet_buffer_and_cells.rs` |
| `src/sim/copies.rs` | 96.9% | 100.0% | 95.6% | `l2_forwarding.rs`, `multicast.rs`, `packet_buffer_and_cells.rs` |
| `src/sim/domains.rs` | 93.6% | 93.5% | 94.2% | `gptp.rs`, `gptp_domains.rs`, `pdelay.rs`, `ptp_tree.rs`, `phase2_gptp_relay.rs`, `sync_not_measured.rs` |
| `src/sim/l2.rs` | 75.9% | 84.6% | 69.2% | `l2_forwarding.rs`, `phase1_multivlan.rs`, `packet_buffer_and_cells.rs`, `mutation_log_pcap_suite.rs` |
| `src/sim/live.rs` | 80.1% | 79.2% | 79.6% | `live_sim.rs`, `live_edit.rs`, `live_laws.rs`, `live_state.rs`, `live_view.rs`, `packet_buffer_and_cells.rs` |
| `src/sim/mcast.rs` | 88.4% | 89.7% | 85.8% | `multicast.rs`, `phase1_multivlan.rs`, `packet_buffer_and_cells.rs`, `mutation_log_pcap_suite.rs` |
| `src/sim/model_map.rs` | 89.5% | 100.0% | 88.8% | `live_state.rs`, `live_laws.rs`, `live_view.rs`, `phase1_multivlan.rs` |
| `src/sim/pipeline.rs` | 89.8% | 100.0% | 89.5% | `phase3_mipi_pipeline.rs`, `phase5_ecu_fps_sync.rs`, `mutation_log_pcap_suite.rs` |
| `src/sim/timing_tree.rs` | 86.4% | 92.9% | 89.0% | `ptp_tree.rs`, `gptp_domains.rs`, `phase2_gptp_relay.rs` |
| `src/net/mod.rs` | 90.3% | 86.9% | 88.8% | `rust_model.rs`, `shared_types.rs`, `live_state.rs`, `net_drafts.rs`, doc-tests |
| `src/net/lower.rs` | 93.9% | 96.6% | 93.1% | `rust_model.rs`, `net_import.rs`, `net_drafts.rs`, `phase1_multivlan.rs`, `phase3_mipi_pipeline.rs` |
| `src/net/import.rs` | 79.2% | 84.7% | 78.6% | `net_import.rs`, `shared_types.rs`, `phase1_multivlan.rs`, `phase3_mipi_pipeline.rs`, `phase5_ecu_fps_sync.rs` |
| `src/net/codegen.rs` | 74.3% | 74.5% | 71.7% | `net_codegen.rs`, `packet_buffer_and_cells.rs`, `phase3_mipi_pipeline.rs`, `phase5_ecu_fps_sync.rs` |
| `src/net/packet.rs` | 83.7% | 85.7% | 85.2% | `net/packet.rs` unit tests, `packet_window.rs`, `packet_buffer_and_cells.rs`, `tcam.rs`, `l2_forwarding.rs` |
| `src/net/dynamics.rs` | 100.0% | 100.0% | 100.0% | `net/dynamics.rs` unit tests, `live_laws.rs` |
| `src/net/draft.rs` | 96.6% | 100.0% | 87.1% | `net_drafts.rs`, `net_watch.rs` |
| `src/net/reference.rs` | 98.7% | 95.5% | 99.0% | `rust_model.rs`, `sim_golden.rs`, `net_codegen.rs`, `tcam.rs` |
| `src/elaborate.rs` | 84.4% | 86.4% | 86.7% | `sim_golden.rs`, `model_params.rs`, `rust_model.rs`, `queues.rs`, `multicast.rs` |
| `src/check.rs` | 98.5% | 100.0% | 98.5% | `check.rs` unit tests, `config_check.rs`, `builder_matrix.rs`, `mutation_log_pcap_suite.rs` |
| `src/builder.rs` | 94.8% | 95.7% | 97.0% | `builder.rs` unit tests, `builder_matrix.rs`, `net_import.rs` |
| `src/wire.rs` | 100.0% | 100.0% | 100.0% | `wire.rs` unit tests, `sim_capture.rs`, `packet_window.rs`, `capture.rs` |
| `src/packet.rs` | 91.4% | 90.9% | 86.3% | `packet.rs` unit tests, `capture.rs`, `sim_capture.rs` |
| `src/capture.rs` | 74.5% | 63.6% | 72.7% | `capture.rs`, `sim_capture.rs`, `mutation_log_pcap_suite.rs` |
| `src/observe.rs` | 94.2% | 91.5% | 92.5% | `observe.rs` unit tests, `run_dir.rs`, `sim_golden.rs`, `view.rs` |
| `src/columnar.rs` | 85.9% | 76.5% | 79.4% | `run_dir.rs`, `view.rs` |
| `src/view.rs` | 93.0% | 89.8% | 91.7% | `view.rs`, `live_view.rs`, `phase1_multivlan.rs` |
| `src/watch.rs` | 85.1% | 93.0% | 84.6% | `net_watch.rs`, doc-tests |
| `src/spec.rs` | 89.1% | 91.7% | 89.5% | `shared_types.rs`, `net_import.rs`, `packet_buffer_and_cells.rs` |
| `src/model.rs` | 86.7% | 100.0% | 96.0% | `model.rs` doc-tests (compile-fail + const checks) |
| `src/lib.rs` | 100.0% | 100.0% | 100.0% | all integration suites |

## Feature / Invariant → Test Suite

- **Zero-copy `Packet`, `BufferPool`, `HEADROOM = 16`, 256 B cells, `max_frames`, single-copy multicast SRAM (`TxDone` release), external injection:** `tests/packet_buffer_and_cells.rs`, `tests/packet_window.rs`, `src/sim.rs` + `src/net/packet.rs` unit tests
- **L2 forwarding, VLAN tagging/untagging/Q-in-Q, MAC learning, ingress meters, mirror envelopes:** `tests/l2_forwarding.rs`, `tests/phase1_multivlan.rs`, `tests/packet_buffer_and_cells.rs`
- **Bridge TCAM classification & gPTP `0x88f7` visibility / 802.1AS bypass:** `tests/tcam.rs`, `tests/l2_forwarding.rs`, `tests/packet_buffer_and_cells.rs`
- **gPTP 802.1AS, multi-domain, Pdelay, boundary-clock relay, holdover, settle gating:** `tests/gptp.rs`, `tests/gptp_domains.rs`, `tests/pdelay.rs`, `tests/ptp_tree.rs`, `tests/phase2_gptp_relay.rs`, `tests/sync_not_measured.rs`
- **MIPI CSI-2, reactive & periodic FPS (9/10/18/20/30/36 Hz) pipelines, clock sync vs free-running drift, RX sink budget:** `tests/phase3_mipi_pipeline.rs`, `tests/phase5_ecu_fps_sync.rs`, `tests/mutation_log_pcap_suite.rs`
- **Queues, shaping, analytic burst bounds, multicast fanout:** `tests/queues.rs`, `tests/shaping.rs`, `tests/burst_bounds.rs`, `tests/multicast.rs`
- **Live simulation, dynamic laws (thermal/drift), live editing, live viewer & run directories:** `tests/live_sim.rs`, `tests/live_edit.rs`, `tests/live_laws.rs`, `tests/live_state.rs`, `tests/live_view.rs`, `tests/view.rs`, `tests/run_dir.rs`
- **Rust model ↔ SysML ↔ JSON ↔ codegen round-trips, drafts, watch, config checks:** `tests/rust_model.rs`, `tests/shared_types.rs`, `tests/net_import.rs`, `tests/net_codegen.rs`, `tests/net_drafts.rs`, `tests/net_watch.rs`, `tests/config_check.rs`, `tests/builder_matrix.rs`, `tests/model_params.rs`
- **End-to-end 30-case mutation, log & pcap verification:** `tests/mutation_log_pcap_suite.rs`
- **Performance guard (release, `--ignored`):** `tests/sim_speed.rs`

## Coldest Files (Next Coverage Targets)

1. `src/sim/classify.rs` (**70.4%**, 64 missed lines) — invalid TCAM rule validation branches (`validate`), `normalize_untagged`, and `ingress_vlan` error paths.
2. `src/net/codegen.rs` (**74.3%**, 207 missed lines) — code generation for rare/non-default `L2Forwarding` (meters, static groups, mirror envelopes), `TcamAction` variants, and error formatting.
3. `src/capture.rs` (**74.5%**, 26 missed lines) — `pcapng` writer I/O edge cases and optional block options.
4. `src/sim/l2.rs` (**75.9%**, 127 missed lines) — `L2Runtime::new` negative validation errors, MAC table aging/capacity eviction, and meter edge cases.
5. `src/net/import.rs` (**79.2%**, 99 missed lines) — non-uniform port/queue rejection diagnostics and rare spec fields.
6. `src/sim/live.rs` (**80.1%**, 97 missed lines) — live-edit error rollback paths and `apply_spec` refusal branches.
7. `src/net/packet.rs` (**83.7%**, 143 missed lines) — IPv6 fragment-header edge cases and `read_range` / `PayloadDesc::Data` boundary paths.
