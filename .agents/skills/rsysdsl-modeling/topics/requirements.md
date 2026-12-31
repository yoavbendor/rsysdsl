# Requirements and logic

Model **every** requirement of the source, each with an id and its source. Then link each to the part that meets it.

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "DoorRequirements")]
#[sysml::import("SI::*")]
#[sysml::import("ModelingMetadata::*")]
#[sysml::logic_rule(id = "one_state", "door(P, A) && door(P, B) && A != B => false")]
pub mod door_requirements {
    use super::*;

    // A number: the limit has a value, the measured side is evidence and has none.
    #[sysml::requirement(id = "DOOR-001")]
    #[sysml::rationale("Source: Door spec › Closing (line 12): shall close within 4 s")]
    #[sysml::require_constraint(closing_time <= max_closing_time)]
    pub struct ClosesInTime {
        #[sysml::attr(default = 4.0, unit = "s")]
        pub max_closing_time: Quantity<f64>,
        #[sysml::attr(unit = "s", evidence)]
        pub closing_time: Quantity<f64>,
    }

    // A rule without a number.
    #[sysml::requirement(id = "DOOR-002")]
    #[sysml::rationale("Source: Door spec › Driving (line 15): shall be shut while driving")]
    #[sysml::require_logic("door(driving, shut)")]
    pub struct ShutWhileDriving {}

    // The part that meets the first one; `bind` says with which of its values.
    #[sysml::part]
    #[sysml::satisfy(req = ClosesInTime, id = "DOOR-001", bind(closing_time = self.stroke_time))]
    #[sysml::satisfy(req = ShutWhileDriving, id = "DOOR-002")]
    pub struct DoorDrive {
        /// Source: Drive sheet › Stroke (line 2): "one stroke takes 3.2 s"
        #[sysml::attr(default = 3.2, unit = "s")]
        pub stroke_time: Quantity<f64>,
    }

    // A rule without a number has no value to bind: a test case is its link.
    #[sysml::verification]
    #[sysml::verify(req = ShutWhileDriving, id = "DOOR-002")]
    pub struct TryToOpenWhileDriving {}
}
```

- **The limit has a value, the measured side has none** (`evidence`). Never copy the limit into the measured side.
- **A bare `satisfy` is only paper.** Link it with `bind(closing_time = self.stroke_time)`, with a sum over all parts
  `bind(total_mass = budget(mass))`, or with a test case (`#[sysml::verification]` + `#[sysml::verify]`).
  `a + b` in a `bind` is refused.
- A limit the source does not give: `tbd_value = "reason"` in place of `default`.
- Not binding? `#[sysml::requirement(id = "R-3", strength = "goal", strength_evidence = "Priority: Medium")]`
  (`required`, `goal`, `option`, `assumption`, `info`).
- A requirement about a part you have not modeled: add the part as `#[sysml::part(abstract)]` with
  `#[sysml::tbd(reason = "...")]` and satisfy the requirement on it.
- When does the test pass? `#[sysml::pass_if("robot.mass <= 60.0 [kg]")]` on the verification, with
  `#[sysml::subject(name = "robot", ty = Robot)]`.
- Can the measured value be seen from outside? `#[sysml::attr(direction = "out", ...)]` is an output, and
  `#[sysml::attr(private, ...)]` is hidden: no requirement can name it, so show it with a port.
- Who wants it, and which requirement it comes from: `stakeholder`, `actor`, `concern`, `derivation` in
  `references/AUTHORING.md`. Write them when the source says so.
- In another package than the part: the part's module needs `use super::requirements::*;`.

**Logic.** `require_logic` states a relation (`before(dog, window)`), a value (`door(driving, shut)`) or a rule with
capital letters for "every" (`audience(U) => interesting(plot, U)`). Rules and facts of the whole package go on the
module: `logic_rule`, `logic_fact`. If the statements cannot all hold, the build stops and names them. More:
`docs/LOGIC_REQUIREMENTS.md`.

**Check:** `rsysdsl check` ends with a `Readiness:` line that names each requirement without a real link.
`rsysdsl trace-matrix --files target/<name>.sysml --format markdown` shows them all.
