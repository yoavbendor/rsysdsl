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
