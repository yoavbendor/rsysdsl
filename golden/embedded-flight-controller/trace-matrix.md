# ASPICE Bidirectional Traceability Matrix — `embedded-flight-controller.sysml`

- **Requirements:** 1 total | 1 satisfied (100.0%) | 1 constrained | 0 verified PASS / 0 FAIL / 1 unverified (0.0% constrained coverage)
- **Architecture:** 3 part defs | 1 action defs | 0 perform allocations | 1 modeled calcs | 1 state defs

- **Evidence:** 1 constrained requirement(s) rely only on model values (not verification evidence) | 0 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SG-001` | `PreventUncommandedThrust` | `EmbeddedFlightController` | FlightControllerAssembly | — | `actualCutoffLatencyS <= maxFttiS` | **unverified** — no `evidence` attribute | — |
