# Model Review: `plant` — **FAIL**

- **Findings:** 1 error(s), 1 warning(s), 9 info(s) | **OMG stdlib:** loaded
- **Coverage:** 4 part defs (50% documented), 1 connections, 2/3 requirements satisfied (1 verified), 2 TBDs (1 overdue)
- **Readiness:** achieved `concept` — next phase blockers: 1 orphan requirement(s): R-3 (Open); 1 TBD(s) due by `preliminary`; 1 uncoupled requirement(s) (no bind/verify): R-2 (Cold)
- **Budgets:** mass=2.00 kg, power=5.00 W, cost=$9.50

## Model Atlas

| Package | Parts (Abstract) | Ports | Ifaces | Connects | Reqs (Sat/Ver) | Actions | States | TBDs | Doc % |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `Rules` | 0 (0) | 0 | 0 | 0 | 3 (2/1) | 0 | 0 | 1 | 100% |
| `Plant` | 4 (1) | 3 | 1 | 1 | 0 (0/0) | 2 | 1 | 1 | 50% |

## Findings

- **[F1] `ERROR` (`orphan-requirement` / `traceability`)** `R-3 (Open)`: requirement `Open` has no `satisfy` link in any part or specification
  - `fix:` write `satisfy Open id: "R-3"` in the part that meets it
- **[F2] `WARNING` (`tbd-overdue` / `tbd`)** `Plant::Tank::level`: value TBD due by `concept` is still open at maturity `concept`: no sensor yet
  - `fix:` Put in the sourced value, or agree on a later phase.
- **[F3] `INFO` (`unperformed_action` / `cross_view`)** `Idle`: `action def Idle` is never performed by any part or state machine.
  - `fix:` Let a part or state perform it, or remove it.
- **[F4] `INFO` (`unused_definition` / `hierarchy`)** `Plant::Forgotten`: Item definition `Forgotten` is never referenced by any port, action, or state.
  - `fix:` Use `Forgotten` in a port or remove the unused definition.
- **[F5] `INFO` (`unused_definition` / `hierarchy`)** `Plant::Lonely`: Port definition `Lonely` is never referenced by any part or interface.
  - `fix:` Use `Lonely` on a part or remove the unused definition.
- **[F6] `INFO` (`unused_definition` / `hierarchy`)** `Plant::Steam`: Item definition `Steam` is never referenced by any port, action, or state.
  - `fix:` Use `Steam` in a port or remove the unused definition.
- **[F7] `INFO` (`missing_physical_unit` / `hierarchy`)** `Pump.price`: Numeric attribute `Pump.price` has value `9.5` without an SI unit.
  - `fix:` Give it the unit of the source, or mark it TBD.
- **[F8] `INFO` (`missing_doc` / `hierarchy`)** `Tank, Machine`: 2 part definition(s) have no doc comment: Tank, Machine.
  - `fix:` Add a one-line `///` comment above each saying what the part is (it becomes the SysML `doc`).
- **[F9] `INFO` (`paper_satisfy` / `traceability`)** `Cold`: Constrained requirement `Cold` has a `satisfy` link with 0 `bind(...)` design bindings and 0 `verify` links (design/test blast radius = 0), so changing design parameters cannot affect its verdict.
  - `fix:` Add a `bind` to a value of the design, or a verification case.
- **[F10] `INFO` (`tautological_requirement` / `traceability`)** `Cold`: Every attribute on `Cold` is a static default with no `evidence` attribute and no `bind(...)` to design parameters, so its constraint verdict can never change when the design changes.
  - `fix:` Bind a value of the design, or mark the measured one as `evidence`.
- **[F11] `INFO` (`unverified_requirement` / `traceability`)** `Rules::Cold`: Requirement `Cold` is satisfied by Site but has no `verify` case.
  - `fix:` Add a verification case that verifies it.
