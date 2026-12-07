# rsysdsl gap list for the networked-sensor plan (measured, main 674e9f2)

**Method.** `SysmlStdNet.sysml` and `NetSensorsRef.sysml` both pass the embedded Open-MBEE validator with the OMG stdlib: **0 errors, 0 warnings**. A negative test, a planted bogus type, is reported, so name resolution works. I then pushed both files through rsysdsl's own pipeline:
- `lift`: 31 constructs logged as unsupported;
- `roundtrip-check`: **fidelity_ok = true, 0 missing facts**;
- a grep of original vs re-emitted text;
- `review --files`.

Every gap below was reproduced on these two files.

| Construct | In source | In re-emitted SysML |
|---|---|---|
| `#stream` semantic-metadata usages | 10 | 0 (silent) |
| flow body values (`criticality`, `deadline`) | 9 flows | 0 (silent) |
| `allocate` | 12 | 0 (logged as unsupported) |
| `ref :>>` bindings (GM, loop I/O, `localClock`) | 7 | 0 (logged as unsupported) |
| `satisfy` inside part usages | 2 | 0 (logged as unsupported) |
| `metadata def`, `flow def`, abstract `flow` usage | 4 | 0 (logged as unsupported) |
| port-usage redefinition values (`port :>> eth { linkSpeed = … }`) | 6 | 0 (silent) |
| interface-usage body values (`propagationDelay`) | 12 | 0 (silent) |
| `bit/s` units | 4 | `'bit / s'`, which is an **unresolved reference** (4 warnings) |
| roundtrip-check verdict | | **fidelity_ok, 0 missing**, i.e. blind to all of the above |
| `review` verdict on this valid model | | **FAIL**, from 3 false `orphan-requirement` errors caused by the dropped `satisfy` |

Things that already work: nested attribute redefinition values (`release { period = … }`), enums and enum literals, `default` vs bound values, calc defs with return expressions, requirement defs/usages, `Time::Clock` specialization, and interface usages with `connect a to b`.

## Status after P0 (dev branch, 2026-12-07)

All **B** gaps and the model-coverage/honesty **M** gaps are closed in IR, lift, emit and compare. They are pinned by `crates/sysml-lift/tests/network_constructs_roundtrip.rs`.

| Measure on the two plan files | Before (main 674e9f2) | After P0 |
|---|---|---|
| `lift` constructs logged as unsupported | 31 | **0** |
| compare facts | 246 | **378** |
| roundtrip-check | fidelity_ok (blind) | fidelity_ok **and lossless**; 9 single-construct mutation drops are each detected |
| re-emitted SysML with the OMG stdlib | 4 warnings (`'bit / s'`) | **0 errors, 0 warnings** |
| `review` | FAIL (3 false orphans) | **PASS** (info only: missing docs) |

| Gap | Status | Notes |
|---|---|---|
| G1 | done | Semantic metadata usages are kept on flows as `FlowUsage.metadata` (`#stream`). `MetadataDef` carries short name, `:>` and `baseType`. A general `MetadataUsage` on any element (`@Meta {…}`, `#Probe` on parts) is still P1 work. |
| G2 | done | `FlowDef` was added; `FlowUsage` has type, abstract, multiplicity, nonunique, body attributes and doc. Flows are allowed at package level. Non-attribute flow body members are **logged**, not dropped. |
| G3 | done | `allocate` in part defs, part usages and at top level. Allocations are compare facts. |
| G4 | done | Bare `ref` features and `ref :>> x = y` bindings, including sequences `(c1, c2)`, are modelled as `PartUsage{is_bare_ref}` with ref kind; no separate `RefUsage` type. |
| G5 | done | `PortUsage.attributes` and `ConnectionUsage.attributes` are lifted, emitted and compared. |
| G6 | done | Unit operator expressions over unknown atoms are emitted atom-wise (`[bit/s]`). |
| G7 | done | `satisfy` in part usages (recursive) is lifted, emitted and credited by `review`, including definitions satisfied through a typed usage. |
| G9 | partial | `ref :>> inputs = (c1, c2)` round-trips. `ordered` multi-valued attributes are still untested. |
| G10 | done, as a **separate verdict** | `RoundTripDiff.lossless = fidelity_ok && no unsupported constructs`. `fidelity_ok` keeps its meaning (facts match), so existing consumers don't break. The corpus harness prints `/LOSSY(n)`: Tier 1 is fidelity 10/10 but **lossless 2/10**, which is the honest number. The canonical OMG tests ratchet `original_unsupported_count` (camera ≤ 2, vehicle ≤ 9). |
| G11 | partial | Flow, port, interface and requirement-usage bodies now log unconsumed members (`log_unconsumed`). A universal default arm over every visitor is not done yet. |
| G12 | done | `audit` skips orphan checks for requirement defs inside `library package`s. |
| G13 | open, and now **visible** | The Rust path keeps only 182 of 378 facts on the plan model (Tier 2 still PASS). Codegen's `// unsupported in Rust DSL` comments are not counted as unsupported. There is a spurious `ref[*] :>> localClock = clock;` for an untyped bare ref. `bound` and `bare_ref` part-field flags were added, and they fixed a real bug: bound `=` values were re-emitted as `default` (found in apollo11). |

Regression check: corpus Tier 2 stays at 7/10, the same as main. Workspace tests: 270 pass, 0 fail.

## Gaps, ordered by what the networking simulator needs first

Severity: **B** = blocks the plan, **M** = must fix during it, **L** = later.

### Model coverage (IR and lift; the Rust DSL follows in G13)

| ID | Sev | Gap | Fix |
|---|---|---|---|
| G1 | B | **Semantic metadata usages** (`#stream`, `#Probe`) are dropped silently. There is no metadata *usage* in the IR (`MetadataDef` only; `SafetyGoalMeta` is hard-coded). | Add `MetadataUsage { def, annotated, values }` to the IR. Lift `#kw` / `@Meta { … }`, emit them back, and add them to compare facts. |
| G2 | B | **Flow usage bodies and typing** are dropped silently: `criticality`, `deadline` and the `: Stream` typing. `flow def` and abstract `flow` usages are unsupported. | Add `FlowDef` to the IR. Give `FlowUsage` `type_name`, `attributes` and `metadata`. Lift, emit and compare all of them. |
| G3 | B | **`allocate X to Y`** in part usages is unsupported. `AllocationUsage` exists in the IR, but lift only handles it at package level. | Lift allocations in part defs and usages, emit them, and add `allocations` facts to compare. The simulator derives stream paths from them. |
| G4 | B | **`ref` features and `ref :>>` bindings** (`grandmaster`, `inputs`/`outputs`, `localClock = clock`) are unsupported. | Add `RefUsage { name, type, multiplicity, bound_to }` to the IR for defs and usages. This is the only standard way to bind a node's `localClock`. |
| G5 | B | **Redefinition bodies on ports and interfaces** (`port :>> eth { :>> linkSpeed = … }`, `interface la1 … { attribute :>> propagationDelay = … }`) lose their values silently. | Carry `attributes` on `PortUsage` and `ConnectionUsage`. Emit them and compare them. |
| G6 | M | **Unit expressions are emitted wrongly**: `[bit/s]` comes out as `['bit / s']`, a quoted name that doesn't resolve. Every data-rate value is affected. | Emit unit *expressions* unquoted (`bit/s`, `B/s`). Quote only real symbol names. Add round-trip tests for compound units. |
| G7 | M | **`satisfy` inside part usages** is dropped, so `review` raises false `orphan-requirement` **errors**, i.e. a false FAIL. | Lift it into `PartUsage.requirements`/satisfy links. Until then, `review` should not raise orphan errors for requirements whose satisfy was logged as unsupported. |
| G8 | M | **No prefixed unit symbols** (`ms`, `us`, `ns`, `Mbit/s`, `kB`) in the OMG SI library, so models must write `0.0333 [s]` and `128.0E6 [bit/s]`. | Ship a small `SysmlStdUnits` library: `attribute <ms> millisecond : DurationUnit` with a prefix conversion, and so on. Readability matters for configs that people edit. |
| G9 | L | Sequence values (`ref :>> inputs = (c1, c2)`) and `ordered` multi-valued attributes (`pcpToQueue : Natural[8] ordered`, gate control list entries) have not been verified end to end. | Add round-trip tests. Needed for gate control lists and PCP maps. |

### Pipeline honesty (prerequisites for trusting any of the numbers)

| ID | Sev | Gap | Fix |
|---|---|---|---|
| G10 | B | **`roundtrip-check` reports fidelity_ok while dropping 60+ constructs.** Compare only knows the categories it extracts. | Count every AST member as a fact, with "unknown kind" as a category. Any construct logged as unsupported **must** set fidelity_ok = false (or produce an explicit `lossy` verdict). |
| G11 | M | Silent drops vs logged drops: G1, G2 and G5 don't appear in `unsupported`. | The lift visitor needs a default arm that logs *every* member it doesn't consume. Add a test asserting `unsupported_count > 0` for each known-unsupported construct. |
| G12 | M | `review` treats a `library package`'s requirement *defs* as model content (orphan / unverified noise). | Skip orphan/unverified checks for elements in `library package`s. |

### Authoring and simulation

| ID | Sev | Gap | Fix |
|---|---|---|---|
| G13 | M | The Rust DSL can't express flows with bodies, allocations, refs or metadata usages. Codegen emits `// unsupported` comments for them. | Add macros: `#[sysml::stream]` on a field or `flow!` item, `#[sysml::allocate(to = "…")]`, `#[sysml::ref_bind]` and `#[sysml::meta(...)]`. Until then the network path reads **IR lifted from SysML text** (PLAN P0), so the simulator doesn't wait on the DSL. |
| G14 | M | There is no generic network simulator. `examples/ptp_switch_sim` is hand-written: 1 congested port, 2 queues, Poisson background traffic, **no residence-time correction**, no Pdelay, no fragmentation, no talker phase-locked to its local clock. | PLAN P3: build a `sysml-net` crate that constructs the simulator from the IR. |
| G15 | M | Mixing continuous plant and DES. The fixed-step `Scenario` and the DES `run_des` are separate kernels. | PLAN P4: hybrid DES with a plant integrated from event to event (`StateSpaceRepresentation` semantics). |
| G16 | M | Observability. `Trace` signals are scalar samples. There's no event log of frames and states, no binary format and no capture window. | PLAN P5. |
| G17 | L | No time triggers in the IR (`Transition.trigger` is a `String`), so `accept after/at/when` can't be used for servo or holdover state machines. | Add a structured `Trigger { Signal | After(dur) | At(time) | When(expr) }`. |
| G18 | L | No `variation`/`variant` coverage for mitigation alternatives. Sweeps currently use `SweepAxis` strings. | Later. Sweeps are enough for the first results. |
