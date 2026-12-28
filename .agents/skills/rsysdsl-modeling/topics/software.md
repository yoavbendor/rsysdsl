# Software: programs, tasks, computers

Add `use sysml_std::prelude::*;` and specialize these:

| You have | Specialize |
| --- | --- |
| a program or process | `SwPartition` |
| a task or thread | `SwTask`, a part of its program; `period`, `deadline`, `wcet` (longest run time) in `s` |
| a computer or processor | `ComputeNode` with `cores`, `max_utilization` |
| a bus with a delay | `BusChannel` with `latency` in `s` |
| data between programs | `SwData` (item), `SwDataPort` (port), `SwDataLink` (interface) |
| machine learning; a monitor that guards it | also `AiComponent`; also `SafetyGuardrail` |

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "RobotSoftware")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdSoftware::*")]
pub mod robot_software {
    use super::*;
    use sysml_std::prelude::*;

    #[sysml::part]
    #[sysml::specializes(SwTask)]
    pub struct SteeringTask {
        /// Source: Robot software › Tasks (line 6): "every 10 ms, done within 8 ms, takes at most 3 ms"
        #[sysml::attr(redefines, default = 10.0 * MS, unit = "s")]
        pub period: Quantity<f64>,
        /// Source: Robot software › Tasks (line 6): "done within 8 ms"
        #[sysml::attr(redefines, default = 8.0 * MS, unit = "s")]
        pub deadline: Quantity<f64>,
        /// Source: Robot software › Tasks (line 6): "takes at most 3 ms"
        #[sysml::attr(redefines, default = 3.0 * MS, unit = "s")]
        pub wcet: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    pub struct MotionSoftware {
        #[sysml::part]
        pub steering: SteeringTask,
    }

    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    pub struct MotionComputer {
        /// Source: Robot hardware › Computer (line 2): "two cores"
        #[sysml::attr(redefines, default = 2, dimensionless)]
        pub cores: i64,
        #[sysml::attr(redefines, dimensionless, tbd_value = "highest load not stated")]
        pub max_utilization: f64,
    }

    #[sysml::part]
    #[sysml::allocate(name = "motionOnComputer", from = software, to = computer)]
    pub struct Robot {
        #[sysml::part]
        pub software: MotionSoftware,
        #[sysml::part]
        pub computer: MotionComputer,
    }
}
```

- `allocate` says which computer runs what. Put it on the part that holds both.
- `rsysdsl lint` then checks: a task takes no longer than its deadline, the deadline is within the period, and a
  computer is not overloaded (`E003`); no unguarded AI or low-safety program feeds a high-safety one (`E004`); every
  safety program runs somewhere (`W001`).
- The safety level is that of the goal the program satisfies (`safety.md`). There is no attribute for it.
- When a task runs and in what mode: `behaviour.md`.
- Data between programs, whole example: Pattern 10 of `references/PATTERNS.md`.
