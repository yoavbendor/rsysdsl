# Safety: goals, failures, two channels

For ISO 26262 or a source that speaks of hazards, safe states and failure modes. In `build_model()` add
`sysml_emit::iso26262_metadata_package()` to the packages.

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "HeaterSafety")]
#[sysml::import("SI::*")]
#[sysml::import("ISO26262Metadata::*")]
pub mod heater_safety {
    use super::*;

    #[sysml::requirement(id = "SG-001")]
    #[sysml::safety_goal(asil = AsilB, safe_state = "HeaterOff", ftti_ms = 500)]
    #[sysml::require_constraint(cutoff_time <= max_cutoff_time)]
    pub struct NoOverheating {
        #[sysml::attr(default = 0.5, unit = "s")]
        pub max_cutoff_time: Quantity<f64>,
        #[sysml::attr(unit = "s", evidence)]
        pub cutoff_time: Quantity<f64>,
    }

    #[sysml::item]
    pub struct TooHot {}

    #[sysml::part]
    #[sysml::satisfy(req = NoOverheating, id = "SG-001", bind(cutoff_time = self.cutoff_time))]
    #[sysml::fmea(
        failure_mode = "RelayStuckClosed",
        effect = "Overheating",
        severity = 9,
        occurrence = 2,
        detection = 3,
        asil = AsilB
    )]
    #[sysml::exhibit(name = "mode", state = HeaterMode)]
    pub struct HeaterCutoff {
        #[sysml::attr(default = 0.1, unit = "s")]
        pub cutoff_time: Quantity<f64>,
    }

    #[sysml::state(subject = HeaterCutoff)]
    pub enum HeaterMode {
        #[sysml::initial]
        #[sysml::transition(on = TooHot, to = HeaterOff)]
        Heating,
        HeaterOff,
    }
}
```

- **The `safe_state` is a state.** A state with that name must be in the state machine of the part that satisfies the
  goal, and something must lead to it (`missing-safe-state`).
- `ftti_ms` is the time the system has to react. `severity`, `occurrence` and `detection` go from 1 to 10. A rating or
  an ASIL the source does not give is not yours to choose: leave the annotation out, write a `#[sysml::tbd]`.
- **Two channels share a goal:** `#[sysml::independent(Other)]` on both parts, and on the part that holds them
  `#[sysml::asil_decompose(goal = G, left = A, left_asil = AsilB, right = B, right_asil = AsilB)]`. The compiler checks
  that the split is allowed (D is B + B).
- Software of high and low safety together: `software.md`.
- `rsysdsl audit --files target/<name>.sysml --stdlib --strict --maturity detailed` checks the safe states.
