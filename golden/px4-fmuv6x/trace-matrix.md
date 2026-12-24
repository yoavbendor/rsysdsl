# ASPICE Bidirectional Traceability Matrix — `px4-fmuv6x.sysml`

- **Requirements:** 8 total | 8 satisfied (100.0%) | 0 constrained | 0 verified PASS / 0 FAIL / 8 unverified (100.0% constrained coverage)
- **Architecture:** 73 part defs | 2 action defs | 0 perform allocations | 24 modeled calcs | 2 state defs

- **TBDs:** 15 open (see the TBDs column and `rsysdsl tbd`)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `CommanderSafetyMonitorIntegrity` | `CommanderSafetyMonitorIntegrity` | `Px4Brownfield` | CommanderSafetyMonitor | — | — | **unverified** | Px4Brownfield::CommanderSafetyMonitorIntegrity [value, resolve by detailed]: FTTI not given in the source |
| `ControlAllocatorIntegrity` | `ControlAllocatorIntegrity` | `Px4Brownfield` | ControlAllocator | — | — | **unverified** | Px4Brownfield::ControlAllocatorIntegrity [value, resolve by detailed]: FTTI not given in the source |
| `Ekf2EstimatorIntegrity` | `Ekf2EstimatorIntegrity` | `Px4Brownfield` | Ekf2Estimator | — | — | **unverified** | Px4Brownfield::Ekf2EstimatorIntegrity [value, resolve by detailed]: FTTI not given in the source |
| `ImuSensorDriverIntegrity` | `ImuSensorDriverIntegrity` | `Px4Brownfield` | ImuSensorDriver | — | — | **unverified** | Px4Brownfield::ImuSensorDriverIntegrity [value, resolve by detailed]: FTTI not given in the source |
| `PX4-SAFE-01` | `ExternalModeFallbackReq` | `Px4Requirements` | CommanderSafetyMonitor | — | — | **unverified** | — |
| `PX4-SAFE-02` | `CollisionPreventionGuardrailReq` | `Px4Requirements` | CommanderSafetyMonitor | — | — | **unverified** | — |
| `PX4-SAFE-03` | `PwmLimitDisarmOverrideReq` | `Px4Requirements` | Px4IoFailsafeMixer | — | — | **unverified** | — |
| `Px4IoFailsafeMixerIntegrity` | `Px4IoFailsafeMixerIntegrity` | `Px4Brownfield` | Px4IoFailsafeMixer | — | — | **unverified** | Px4Brownfield::Px4IoFailsafeMixerIntegrity [value, resolve by detailed]: FTTI not given in the source |
