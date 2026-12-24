# ASPICE Bidirectional Traceability Matrix — `microwave.sysml`

- **Requirements:** 4 total | 4 satisfied (100.0%) | 4 constrained | 0 verified PASS / 0 FAIL / 4 unverified (0.0% constrained coverage)
- **Architecture:** 78 part defs | 7 action defs | 5 perform allocations | 24 modeled calcs | 1 state defs

- **Evidence:** 4 constrained requirement(s) rely only on model values (not verification evidence) | 0 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `MW-001` | `MagnetronRfOutputRequirement` | `MicrowaveModel` | MagnetronTube | GenerateRfEnergy | `rfOutputPowerW >= minRfPowerW` | **unverified** — evidence is a model default (placeholder) | — |
| `MW-002` | `MagnetronCoolingTempRequirement` | `MicrowaveModel` | MagnetronCoolingFan | CoolMagnetronAndHv | `actualTempRiseK <= maxTempRiseK` | **unverified** — evidence is a model default (placeholder) | — |
| `MW-003` | `AcousticNoiseLimitRequirement` | `MicrowaveModel` | MagnetronCoolingFan | CoolMagnetronAndHv | `operatingNoiseDb <= maxNoiseDb` | **unverified** — evidence is a model default (placeholder) | — |
| `MW-004` | `DoorInterlockCutoffRequirement` | `MicrowaveModel` | MonitorDoorInterlock, PrimaryDoorInterlock | — | `actualCutoffLatencyS <= maxCutoffLatencyS` | **unverified** — evidence is a model default (placeholder) | — |
