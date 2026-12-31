# Requirements desk

A page for people who write requirements. On the left is the text of the requirements in `.msysml`; the right side says,
while they write, which of them contradict each other, say the same, or cannot be tested or traced. All of it runs in the
browser, and no text leaves it.

```sh
python3 scripts/build-requirements-desk.py -o requirements-desk.html
```

The page is one file and works offline. `F3` or `F8` goes to the next finding after the cursor,
with `Shift` to the one before; two buttons above the text do the same. When a text is
opened, the cursor stands at its first finding; while somebody types, it stays where it is.

## How a requirement names what it is about

```msysml
pkg Robot {
  /// Source: customer letter, 1.1: "The battery weighs at most 5 kg."
  req BatteryMass "SYS-001" on Battery { require mass <= 5.0 [kg] }

  /// Source: customer letter, 1.2: "Battery and drive weigh at most 12 kg."
  req MassOfBoth "SYS-002" { require Battery.mass + Drive.mass <= 12.0 [kg] }
}
```

Nobody has to model `Battery` or `Drive` first. An item that is named and not modelled is added to the model as an
abstract part, marked `@tbd`, with each value that a requirement limits. The tab "View" draws which requirement
is about which item, comes from which other, and contradicts which. The tab "Model" shows that text, and saves it as
`.msysml` or SysML v2 for the design to go on from.

## What it finds

| Finding | Example |
| --- | --- |
| Contradiction | `speed <= 1.5 [m/s]` and `speed >= 1.8 [m/s]`; two parts of 35 kg and 30 kg in a whole of 60 kg; `isLocked` and `not isLocked` |
| Impossible | one requirement whose own limits exclude each other |
| Trade-off | the same, when one of the two is a goal and not required |
| Two different units | the same value in `[kg]` and in `[W]` |
| Copy | the same limit on the same value, also in another unit: 8 h and 480 min; or the same sentence |
| Already covered | a limit that another requirement makes tighter |
| Design misses it | the item is modelled, and its value is beyond the limit |
| Text and limit differ | the text says 42 kg or two hours, and the formula `45.0 [kg]` or `120.0 [s]` |
| Never applies | the conditions of one requirement exclude each other |
| Not testable | no `require` ("stops quickly"), or a `require` with a value that nothing gives |
| Not traceable | a requirement about no item, or without an ID |
| No source | nothing says where the requirement comes from |
| Two spellings? | `Battery` and `Batery` |
| Looser than its parent | the battery `refines` a requirement of 60 kg, and may weigh 70 kg |
| Parts exceed the whole | the parts that `refine` one limit of 60 kg may weigh 35 kg and 30 kg |
| Comes from itself | A refines B, and B refines A |
| Test has no verdict | a `verify` without `pass if`, for a requirement that nothing can compute |
| Tests another value | the test passes on `mass`, and the requirement limits `speed` |
| Test passes too easily | the test accepts 6 kg, and the requirement 5 kg |
| Cannot be seen | the value is `private`, and no requirement asks to show it: the review writes the one that is missing |
| Design hides it | a requirement `exposes` the value, and the part that is modelled does not show it |
| Test misses a value | the requirement compares two values, and the test looks at one |
| Test cannot see it | the test looks at a `private` value |
| Question | can these values be seen from outside, or are they hidden inside? Which unit have two values that are compared? |
| No test | others have a `verify` case, and this one has none |
| Nobody wants it | others name a stakeholder, and this one does not |

The last two appear only when the text has test cases or stakeholders at all. A question is no fault: `--strict` passes with it.

## What can be seen

A limit can be tested only if somebody can measure the value. That holds before anybody knows what the item is:

```msysml
pkg P {
  req Compared "B-1" on A { require c <= d }
  req Access "B-2" on A { exposes c, d; require d <= 9.0 [V] }   // a test has to see both, in volt
  verify Compare on A { verifies Compared; pass if c <= d }
}
```

In an item, `out attr c` is an output and `private attr c` is hidden inside; a port with `c` shows it too.

A requirement that holds only sometimes says when: `assume isRaining; require speed <= 1.0 [m/s]`. One with
`assume not isRaining` may then ask for the opposite.

How to write levels, tests and people is in [the guide](../../docs/MSYSML.md#requirements-before-there-is-a-design).

What `rsysdsl check` finds in every model is shown too: units that do not fit, an ID that is used twice, logic that
contradicts itself.

Only limits on sums of values are compared: `2.0 * a + b <= 5.0 [kg]`. The table of requirements says which ones have a
limit that is not compared, such as a product of two values or an `if`.

A `net` block (a network) in the text is kept, but not reviewed.

The same review for a script or an agent, with exit code 1 when there is a finding:

```sh
rsysdsl review --requirements --strict requirements.msysml   # --format json: all of it, with the completed model
```

The review itself is `sysml_micro::review_requirements`; its tests are in `crates/sysml-micro/tests/review_requirements.rs`.
