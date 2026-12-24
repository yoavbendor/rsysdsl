# ASPICE Bidirectional Traceability Matrix — `solar-system.sysml`

- **Requirements:** 3 total | 3 satisfied (100.0%) | 3 constrained | 0 verified PASS / 0 FAIL / 3 unverified (0.0% constrained coverage)
- **Architecture:** 70 part defs | 0 action defs | 0 perform allocations | 24 modeled calcs | 0 state defs

- **Evidence:** 3 constrained requirement(s) rely only on model values (not verification evidence) | 0 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SOL-001` | `EarthHabitableSurfaceTempReq` | `SolarSystemModel` | Earth | — | `minSurfaceTemp <= surfaceTemp and surfaceTemp <= maxSurfaceTemp` | **unverified** — no `evidence` attribute | — |
| `SOL-002` | `EarthOrbitalIrradianceReq` | `SolarSystemModel` | Earth | — | `minIrradiance <= earthIrradiance and earthIrradiance <= maxIrradiance` | **unverified** — no `evidence` attribute | — |
| `SOL-003` | `PlanetaryThermalEquilibriumReq` | `SolarSystemModel` | SolarSystem | — | `absorbedPowerW - emittedIrPowerW <= maxThermalImbalanceW and emittedIrPowerW - absorbedPowerW <= maxThermalImbalanceW and sinkTempK <= minPlanetTempK` | **unverified** — no `evidence` attribute | — |
