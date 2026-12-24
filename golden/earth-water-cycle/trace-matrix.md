# ASPICE Bidirectional Traceability Matrix — `earth-water-cycle.sysml`

- **Requirements:** 3 total | 3 satisfied (100.0%) | 3 constrained | 0 verified PASS / 0 FAIL / 3 unverified (0.0% constrained coverage)
- **Architecture:** 64 part defs | 4 action defs | 4 perform allocations | 25 modeled calcs | 1 state defs

- **Evidence:** 3 constrained requirement(s) rely only on model values (not verification evidence) | 0 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `HYD-001` | `GlobalWaterMassConservationReq` | `EarthWaterCycleModel` | EarthHydrologicSystem | — | `totalInflowKgS - totalOutflowKgS <= maxMassImbalanceKgS and totalOutflowKgS - totalInflowKgS <= maxMassImbalanceKgS` | **unverified** — no `evidence` attribute | — |
| `HYD-002` | `OceanSteadyStateBalanceReq` | `EarthWaterCycleModel` | EarthHydrologicSystem | — | `precipOceanKgS + runoffKgS + baseflowKgS - evapOceanKgS <= maxOceanImbalanceKgS and evapOceanKgS - (precipOceanKgS + runoffKgS + baseflowKgS) <= maxOceanImbalanceKgS` | **unverified** — no `evidence` attribute | — |
| `HYD-003` | `HydrologicLatentHeatBalanceReq` | `EarthWaterCycleModel` | EarthHydrologicSystem | — | `surfaceLatentHeatW - atmosphereLatentReleaseW <= maxThermalImbalanceW and atmosphereLatentReleaseW - surfaceLatentHeatW <= maxThermalImbalanceW and surfaceLatentHeatW <= absorbedSolarPowerW` | **unverified** — no `evidence` attribute | — |
