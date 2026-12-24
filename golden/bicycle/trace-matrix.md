# ASPICE Bidirectional Traceability Matrix — `bicycle.sysml`

- **Requirements:** 3 total | 3 satisfied (100.0%) | 3 constrained | 0 verified PASS / 0 FAIL / 3 unverified (0.0% constrained coverage)
- **Architecture:** 67 part defs | 0 action defs | 0 perform allocations | 24 modeled calcs | 0 state defs

- **Evidence:** 3 constrained requirement(s) rely only on model values (not verification evidence) | 0 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `BIKE-001` | `DrivetrainEfficiencyReq` | `BicycleModel` | Bicycle | — | `drivetrainEfficiency >= minEfficiency` | **unverified** — no `evidence` attribute | — |
| `BIKE-002` | `TotalMassLimitReq` | `BicycleModel` | Bicycle | — | `totalMassKg <= maxMassKg` | **unverified** — no `evidence` attribute | — |
| `BIKE-003` | `BrakeThermalCapacityReq` | `BicycleModel` | Bicycle | — | `brakeThermalCapacityW >= peakBrakingPowerW` | **unverified** — no `evidence` attribute | — |
