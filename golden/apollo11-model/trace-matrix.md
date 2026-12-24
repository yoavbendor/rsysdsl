# ASPICE Bidirectional Traceability Matrix — `apollo11-model.sysml`

- **Requirements:** 5 total | 5 satisfied (100.0%) | 4 constrained | 0 verified PASS / 0 FAIL / 5 unverified (0.0% constrained coverage)
- **Architecture:** 15 part defs | 9 action defs | 3 perform allocations | 3 modeled calcs | 3 state defs

- **Evidence:** 4 constrained requirement(s) rely only on model values (not verification evidence) | 1 hollow (measured value equals the limit)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `CLR-R018` | `LMDSThrottleableEngine` | `RequirementsPackage` | LunarModuleDescentStage, apolloSpacecraft.lunarModule.lunarModuleDescentStage | ExecuteAscentBurn, ExecuteDescentBurn, SeparateLanderFromOrbiter | — | **unverified** | — |
| `CLR-R050` | `LMDSVelocityLimits` | `RequirementsPackage` | LunarModuleDescentStage, apolloSpacecraft.lunarModule.lunarModuleDescentStage | ExecuteAscentBurn, ExecuteDescentBurn, SeparateLanderFromOrbiter | `actualVerticalVelocity <= maxTouchdownVerticalVelocity and actualHorizontalVelocity <= maxTouchdownHorizontalVelocity` | **unverified** — no `evidence` attribute | — |
| `CLR-R057` | `DPSThrottlingRange` | `RequirementsPackage` | LunarModuleDescentStage, apolloSpacecraft.lunarModule.lunarModuleDescentStage | ExecuteAscentBurn, ExecuteDescentBurn, SeparateLanderFromOrbiter | `actualMinThrottlePercentage <= minRequiredThrottlePercentage and actualMaxThrottlePercentage >= maxRequiredThrottlePercentage` | **unverified** — no `evidence` attribute — HOLLOW: actualMinThrottlePercentage <= minRequiredThrottlePercentage (both = 10); actualMaxThrottlePercentage >= maxRequiredThrottlePercentage (both = 100) | — |
| `CLR-R058` | `LMASBurnDuration` | `RequirementsPackage` | LunarModuleAscentStage, apolloSpacecraft.lunarModule.lunarModuleAscentStage | ExecuteAscentBurn, ExecuteDescentBurn, SeparateLanderFromOrbiter | `actualAscentBurnDuration <= maxAscentBurnDuration` | **unverified** — no `evidence` attribute | — |
| `HLR-R002` | `LunarLanderSoftLandingRequirement` | `RequirementsPackage` | ApolloLunarModule, apolloSpacecraft.lunarModule | ExecuteAscentBurn, ExecuteDescentBurn, SeparateLanderFromOrbiter | `actualVerticalVelocity <= maxVerticalVelocity and actualHorizontalVelocity <= maxHorizontalVelocity and actualLandingZoneDeviation <= maxLandingZoneDeviation` | **unverified** — no `evidence` attribute | — |
