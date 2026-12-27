# `sysml-net` Test & Coverage Map

Measured with LLVM source-based coverage (`rustup component add llvm-tools-preview` + `scripts/sysml-net-coverage.py`).

- **Baseline snapshot (2026-12-23):** **91.6% lines** (`16,177 / 17,651`), **90.2% functions** (`1,797 / 1,993`), **90.9% regions** across 34 source files, 40 integration test files, 22 unit tests, and 6 doc-tests.
- **CI ratchet:** `.github/workflows/ci-pages.yml` enforces `--min-line-coverage 88` on `sysml-net` via `scripts/sysml-net-coverage.py`.

## Running Coverage Locally

```bash
# One-time setup:
rustup component add llvm-tools-preview

# Per-file summary + coldest files:
python3 scripts/sysml-net-coverage.py

# With HTML line-by-line report and JSON export:
python3 scripts/sysml-net-coverage.py --html target/llvm-cov/html --json target/llvm-cov/summary.json

# Ratchet check (same as CI):
python3 scripts/sysml-net-coverage.py --min-line-coverage 88
```

## Module → Coverage → Tests

| Source module | Line% | Fn% | Reg% | Primary tests |
| --- | ---: | ---: | ---: | --- |
| `src/sim.rs` with `setup`, `transmit`, `receive`, `ptp`, `clock`, `record`, `external`, `summary` | 91.2% | 89.2% | 90.7% | `sim/tests.rs`, `sim_golden.rs`, `queues.rs`, `shaping.rs`, `packet_buffer_and_cells.rs`, `mutation_log_pcap_suite.rs`, `feed_and_control.rs`, `sim_speed.rs` (`--ignored`) |
| `src/sim/bound.rs` | 95.3% | 97.3% | 95.8% | `burst_bounds.rs`, `queues.rs`, `shaping.rs`, `packet_buffer_and_cells.rs` |
| `src/sim/classify.rs` | 95.4% | 100.0% | 92.0% | `tcam.rs`, `l2_forwarding.rs`, `phase1_multivlan.rs`, `packet_buffer_and_cells.rs`, `coverage_hardening.rs` |
| `src/sim/copies.rs` | 96.9% | 100.0% | 95.6% | `l2_forwarding.rs`, `multicast.rs`, `packet_buffer_and_cells.rs` |
| `src/sim/domains.rs` | 93.8% | 93.7% | 94.1% | `gptp.rs`, `gptp_domains.rs`, `pdelay.rs`, `ptp_tree.rs`, `phase2_gptp_relay.rs`, `sync_not_measured.rs`, `feed_and_control.rs` |
| `src/sim/l2.rs` | 93.4% | 98.1% | 88.7% | `l2_forwarding.rs`, `phase1_multivlan.rs`, `packet_buffer_and_cells.rs`, `mutation_log_pcap_suite.rs`, `coverage_hardening.rs` |
| `src/sim/live.rs` | 92.3% | 88.9% | 90.7% | `live_sim.rs`, `live_edit.rs`, `live_laws.rs`, `live_state.rs`, `live_view.rs`, `packet_buffer_and_cells.rs`, `coverage_hardening.rs`, `feed_and_control.rs` |
| `src/sim/mcu.rs` | 98.6% | 100.0% | 98.8% | `switch_management.rs`, `mcu.rs` unit test, `examples/network_live/tests/managed_switch.rs` |
| `src/sim/mcast.rs` | 88.4% | 89.7% | 85.8% | `multicast.rs`, `phase1_multivlan.rs`, `packet_buffer_and_cells.rs`, `mutation_log_pcap_suite.rs` |
| `src/sim/model_map.rs` | 90.1% | 100.0% | 89.3% | `live_state.rs`, `live_laws.rs`, `live_view.rs`, `phase1_multivlan.rs` |
| `src/sim/pipeline.rs` | 89.8% | 100.0% | 89.5% | `phase3_mipi_pipeline.rs`, `phase5_ecu_fps_sync.rs`, `mutation_log_pcap_suite.rs` |
| `src/sim/timing_tree.rs` | 96.8% | 100.0% | 98.0% | `ptp_tree.rs`, `gptp_domains.rs`, `phase2_gptp_relay.rs`, `coverage_hardening.rs` |
| `src/net/mod.rs` | 90.9% | 86.9% | 89.5% | `rust_model.rs`, `shared_types.rs`, `live_state.rs`, `net_drafts.rs`, doc-tests |
| `src/net/management.rs` | 100.0% | 100.0% | 100.0% | `switch_management.rs` |
| `src/net/lower.rs` | 94.6% | 98.3% | 93.8% | `rust_model.rs`, `net_import.rs`, `net_drafts.rs`, `phase1_multivlan.rs`, `phase3_mipi_pipeline.rs` |
| `src/net/import.rs` | 87.4% | 88.1% | 85.0% | `net_import.rs`, `shared_types.rs`, `phase1_multivlan.rs`, `phase3_mipi_pipeline.rs`, `phase5_ecu_fps_sync.rs`, `coverage_hardening.rs` |
| `src/net/codegen.rs` | 91.6% | 91.5% | 90.5% | `net_codegen.rs`, `packet_buffer_and_cells.rs`, `phase3_mipi_pipeline.rs`, `phase5_ecu_fps_sync.rs`, `coverage_hardening.rs` |
| `src/net/packet.rs` | 88.4% | 92.3% | 89.0% | `net/packet.rs` unit tests, `packet_window.rs`, `packet_buffer_and_cells.rs`, `tcam.rs`, `l2_forwarding.rs`, `coverage_hardening.rs` |
| `src/net/dynamics.rs` | 100.0% | 100.0% | 100.0% | `net/dynamics.rs` unit tests, `live_laws.rs` |
| `src/net/draft.rs` | 96.6% | 100.0% | 87.1% | `net_drafts.rs`, `net_watch.rs` |
| `src/net/reference.rs` | 98.7% | 95.5% | 99.0% | `rust_model.rs`, `sim_golden.rs`, `net_codegen.rs`, `tcam.rs` |
| `src/feed.rs` | 90.6% | 76.1% | 90.1% | `feed_and_control.rs`, `crates/sysml-cli/tests/net_feed_control_cli.rs`, `crates/sysml-cli/tests/net_serve_cli.rs`, `examples/network_live/tests/feed_and_control_wasm.rs` |
| `src/control.rs` | 92.7% | 75.7% | 87.5% | `feed_and_control.rs`, `crates/sysml-cli/tests/net_feed_control_cli.rs`, `crates/sysml-cli/tests/net_serve_cli.rs`, `examples/network_live/tests/feed_and_control_wasm.rs` |
| `src/elaborate.rs` | 84.4% | 86.4% | 86.7% | `sim_golden.rs`, `model_params.rs`, `rust_model.rs`, `queues.rs`, `multicast.rs` |
| `src/check.rs` | 98.5% | 100.0% | 98.5% | `check.rs` unit tests, `config_check.rs`, `builder_matrix.rs`, `mutation_log_pcap_suite.rs` |
| `src/builder.rs` | 94.8% | 95.7% | 97.0% | `builder.rs` unit tests, `builder_matrix.rs`, `net_import.rs` |
| `src/wire.rs` | 98.2% | 100.0% | 98.8% | `wire.rs` unit tests, `sim_capture.rs`, `packet_window.rs`, `capture.rs`, `feed_and_control.rs` |
| `src/packet.rs` | 91.4% | 90.9% | 86.3% | `packet.rs` unit tests, `capture.rs`, `sim_capture.rs` |
| `src/capture.rs` | 84.0% | 60.0% | 79.0% | `capture.rs`, `sim_capture.rs`, `mutation_log_pcap_suite.rs`, `coverage_hardening.rs`, `feed_and_control.rs` |
| `src/observe.rs` | 94.2% | 91.5% | 92.7% | `observe.rs` unit tests, `run_dir.rs`, `sim_golden.rs`, `view.rs` |
| `src/columnar.rs` | 90.6% | 82.4% | 83.4% | `run_dir.rs`, `view.rs`, `coverage_hardening.rs` |
| `src/view.rs` | 93.0% | 89.8% | 91.7% | `view.rs`, `live_view.rs`, `phase1_multivlan.rs` |
| `src/watch.rs` | 86.7% | 93.0% | 86.3% | `net_watch.rs`, `coverage_hardening.rs`, doc-tests |
| `src/spec.rs` | 89.1% | 91.7% | 89.5% | `shared_types.rs`, `net_import.rs`, `packet_buffer_and_cells.rs` |
| `src/model.rs` | 86.7% | 100.0% | 96.0% | `model.rs` doc-tests (compile-fail + const checks) |
| `src/lib.rs` | 100.0% | 100.0% | 100.0% | all integration suites |

## Feature / Invariant → Test Suite

- **Streaming PCAPNG feeder (`PcapNgFeeder`, `SpeedPacer`, `LiveSim::step_with_feed`/`run_with_feed` with pipe backpressure, LE/BE SHB, `if_tsresol`/`if_tsoffset`, RSYS `Watermark`/`SyncCredit`, `HeaderRewrite`), sensor/MCU TX replacement & L2-less bridge forwarding, bidirectional gPTP port channeling (`wire::parse_ptp_message`), bounded `RingCaptureSink`, AI-agent `ControlSession` v1, WASM ABI, `rsysdsl net-sim --feed`/`--control`, and `rsysdsl net-serve`:** `tests/feed_and_control.rs`, `src/wire.rs` unit tests, `crates/sysml-cli/tests/net_feed_control_cli.rs`, `crates/sysml-cli/tests/net_serve_cli.rs`, `examples/network_live/tests/feed_and_control_wasm.rs`
- **`net-serve`: a stalled page pauses producers without loss, reload and second page, multi-sensor merge order and silent sensors, wall-clock captures, tokens:** `crates/sysml-cli/tests/net_serve_cli.rs`
- **A failed requirement names a state and a time, and `net-query` shows it:** `crates/sysml-cli/tests/net_failures_cli.rs`
- **Agents and a live feed at once, pacing after reset, the Python client over TCP and Unix sockets:** `crates/sysml-cli/tests/net_feed_control_cli.rs`
- **The page's side (an agent's step drawn, restarts, buckets denser than the queue):** `examples/network_live/tests/feed_and_control_wasm.rs`
- **All of it in headless Chromium (two sensors, agent over WebSocket, stall, reload, file loading):** `scripts/check-network-live.py PAGE --serve RSYSDSL`, run by the `pages` CI job
- **Zero-copy `Packet`, `BufferPool`, `HEADROOM = 16`, 256 B cells, `max_frames`, single-copy multicast SRAM (`TxDone` release), external injection:** `tests/packet_buffer_and_cells.rs`, `tests/packet_window.rs`, `src/sim/tests.rs`, `src/net/packet.rs` unit tests
- **L2 forwarding, VLAN tagging/untagging/Q-in-Q (`PushService`), MAC learning, ingress priority, ingress meters, mirror envelopes:** `tests/l2_forwarding.rs`, `tests/phase1_multivlan.rs`, `tests/packet_buffer_and_cells.rs`, `tests/coverage_hardening.rs`
- **Bridge TCAM classification (`normalize_untagged`, `match_envelope`, `ingress_vlan`, validation) & gPTP `0x88f7` visibility / 802.1AS bypass:** `tests/tcam.rs`, `tests/l2_forwarding.rs`, `tests/packet_buffer_and_cells.rs`, `tests/coverage_hardening.rs`
- **The servo of the model, which the simulator runs: PI law, lock, holdover, restart:** `tests/servo_model.rs`
- **gPTP 802.1AS, multi-domain, Pdelay, boundary-clock relay, holdover, settle gating:** `tests/gptp.rs`, `tests/gptp_domains.rs`, `tests/pdelay.rs`, `tests/ptp_tree.rs`, `tests/phase2_gptp_relay.rs`, `tests/sync_not_measured.rs`
- **Switch management controller (one CPU for the gPTP of every port and domain, table and flash writes, firmware update, boot), its load check, live edits, viewer rows:** `tests/switch_management.rs`, `src/sim/mcu.rs` unit test, `examples/network_live/tests/managed_switch.rs`; the page's panel: `scripts/check-network-live.py` on a rolling page
- **Late ECUs, switches, grandmasters and cables, power failure, frames lost on the wire and in queues, start-up times in the summary:** `tests/startup.rs`
- **SOME/IP service discovery: offers, finds, subscriptions, time to live, withdrawal, late servers and clients, bytes on the wire, service to SysML and back:** `tests/service_discovery.rs`
- **MIPI CSI-2, reactive & periodic FPS (9/10/18/20/30/36 Hz) pipelines, clock sync vs free-running drift, RX sink budget:** `tests/phase3_mipi_pipeline.rs`, `tests/phase5_ecu_fps_sync.rs`, `tests/mutation_log_pcap_suite.rs`
- **Queues, shaping, analytic burst bounds, multicast fanout:** `tests/queues.rs`, `tests/shaping.rs`, `tests/burst_bounds.rs`, `tests/multicast.rs`
- **Live simulation, dynamic laws (thermal/drift), live editing, multicast load scaling, live viewer & run directories:** `tests/live_sim.rs`, `tests/live_edit.rs`, `tests/live_laws.rs`, `tests/live_state.rs`, `tests/live_view.rs`, `tests/view.rs`, `tests/run_dir.rs`, `tests/coverage_hardening.rs`
- **`Network` → SysML → `Network` with every vocabulary value, changed values, all example networks; values without a SysML form are named:** `tests/sysml_roundtrip.rs`, `examples/network_live/tests/sysml_roundtrip.rs`, `crates/sysml-cli/tests/net_export_cli.rs`
- **The checked-in SysML library is what the Rust vocabulary gives:** `tests/library.rs`; the macros themselves: `crates/sysml-dsl/tests/values.rs`
- **`network!` refuses wrong structures (one `tests/ui/network_*.rs` each); `shared_port`:** `tests/typed_network.rs`
- **Rust model ↔ SysML ↔ JSON ↔ codegen round-trips, drafts, watch, config checks:** `tests/rust_model.rs`, `tests/shared_types.rs`, `tests/net_import.rs`, `tests/net_codegen.rs`, `tests/net_drafts.rs`, `tests/net_watch.rs`, `tests/config_check.rs`, `tests/builder_matrix.rs`, `tests/model_params.rs`, `tests/coverage_hardening.rs`
- **End-to-end 30-case mutation, log & pcap verification:** `tests/mutation_log_pcap_suite.rs`
- **Performance guard (release, `--ignored`):** `tests/sim_speed.rs`

## Remaining Coldest Files (Next Coverage Targets)

1. `src/capture.rs` (**84.0%**, 30 missed lines) — defensive `> 4 GiB` block / `> u32::MAX` interface overflow guards and error paths.
2. `src/elaborate.rs` (**84.4%**, 186 missed lines) — legacy SysML attribute parsing error/fallback branches.
3. `src/model.rs` (**86.7%**, 4 missed lines) — compile-time invariant helpers.
4. `src/watch.rs` (**86.7%**, 41 missed lines) — diff formatting branches for rare model deltas.
5. `src/net/import.rs` (**87.4%**, 60 missed lines) — rare round-trip import fallback branches.
