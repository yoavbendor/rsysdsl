# ASPICE Bidirectional Traceability Matrix — `dishwasher.sysml`

- **Requirements:** 4 total | 4 satisfied (100.0%) | 4 constrained | 0 verified PASS / 0 FAIL / 4 unverified (0.0% constrained coverage)
- **Architecture:** 77 part defs | 8 action defs | 4 perform allocations | 25 modeled calcs | 1 state defs

- **Evidence:** 4 constrained requirement(s) rely only on model values (not verification evidence) | 0 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `DW-001` | `HygienicWashTemperatureReq` | `DishwasherModel` | WashHeater | — | `achievedWashTempK >= minWashTempK` | **unverified** — no `evidence` attribute | — |
| `DW-002` | `QuietOperationNoiseReq` | `DishwasherModel` | WashTub | — | `emittedNoiseDb <= maxNoiseDb` | **unverified** — no `evidence` attribute | — |
| `DW-003` | `PeakMainsPowerBudgetReq` | `DishwasherModel` | PowerSubsystem | RegulatePowerAndHeating | `peakPowerW <= maxMainsPowerW` | **unverified** — no `evidence` attribute | — |
| `DW-004` | `DoorOpenSafetyInterlockReq` | `DishwasherModel` | DoorLatchInterlock | — | `cutoffLatencyS <= maxInterlockLatencyS` | **unverified** — no `evidence` attribute | — |
