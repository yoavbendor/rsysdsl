# ASPICE Bidirectional Traceability Matrix — `power-tools-family.sysml`

- **Requirements:** 3 total | 3 satisfied (100.0%) | 3 constrained | 0 verified PASS / 0 FAIL / 3 unverified (0.0% constrained coverage)
- **Architecture:** 82 part defs | 5 action defs | 3 perform allocations | 24 modeled calcs | 1 state defs

- **Evidence:** 1 constrained requirement(s) rely only on model values (not verification evidence) | 0 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `TOOL-001` | `BatteryRuntimeRequirement` | `PowerToolsFamilyModel` | ToolConfiguration | — | `actualRuntimeS >= minRuntimeS` | **unverified** — no evidence supplied yet | — |
| `TOOL-002` | `MotorThermalSafetyRequirement` | `PowerToolsFamilyModel` | CordlessToolBase | DeliverSpindleTorque, MonitorThermalAndCurrent, RegulateMotorPwm | `motorTempRiseK <= maxTempRiseK` | **unverified** — no `evidence` attribute | — |
| `TOOL-003` | `AcousticEmissionLimitRequirement` | `PowerToolsFamilyModel` | CordlessToolBase | DeliverSpindleTorque, MonitorThermalAndCurrent, RegulateMotorPwm | `measuredNoiseDb <= maxNoiseDb` | **unverified** — no evidence supplied yet | — |
