# ASPICE Bidirectional Traceability Matrix — `starter-model.sysml`

- **Requirements:** 1 total | 1 satisfied (100.0%) | 1 constrained | 0 verified PASS / 0 FAIL / 1 unverified (0.0% constrained coverage)
- **Architecture:** 4 part defs | 0 action defs | 0 perform allocations | 0 modeled calcs | 0 state defs

- **Evidence:** 1 constrained requirement(s) rely only on model values (not verification evidence) | 0 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SYS-REQ-001` | `MaxOperatingTemperature` | `StarterArchitecture` | StarterThermalSystem | — | `measuredTempK <= maxTempK` | **unverified** — no `evidence` attribute | — |
