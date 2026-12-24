# ASPICE Bidirectional Traceability Matrix — `ptp-switch.sysml`

- **Requirements:** 4 total | 4 satisfied (100.0%) | 4 constrained | 0 verified PASS / 0 FAIL / 4 unverified (0.0% constrained coverage)
- **Architecture:** 68 part defs | 5 action defs | 3 perform allocations | 24 modeled calcs | 1 state defs

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `PTP-001` | `SteadyStateSyncRequirement` | `PtpSwitchModel` | SinkStation | SteerLocalClock | `actualFinalOffsetS <= maxFinalOffsetS` | **unverified** — no evidence supplied yet | — |
| `PTP-002` | `CongestedPeakOffsetRequirement` | `PtpSwitchModel` | PtpHighPrioritySwitch | ForwardAndTimestampPtp | `actualPeakOffsetS <= maxPeakOffsetS` | **unverified** — no evidence supplied yet | — |
| `PTP-003` | `ZeroPtpFrameDropsRequirement` | `PtpSwitchModel` | PtpHighPrioritySwitch | ForwardAndTimestampPtp | `actualPtpDrops <= maxPtpDrops` | **unverified** — no evidence supplied yet | — |
| `PTP-004` | `BmcaFailoverSafetyRequirement` | `PtpSwitchModel` | PtpHighPrioritySwitch | ForwardAndTimestampPtp | `actualActiveMasters <= maxActiveMasters` | **unverified** — no evidence supplied yet | — |
