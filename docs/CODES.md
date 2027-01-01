# The codes of the findings

Written from `crates/sysml-ir/src/codes.rs` and `crates/sysml-micro/tests/fixtures/codes.txt`; `UPDATE_DOCS=1 cargo test -p sysml-micro --test codes` writes it again.
`rsysdsl explain <code>` prints one entry.

## Reading a model

### `parse_error`

The text is not `.msysml`, so nothing of it is checked.

fix: Correct the place that the message names; `docs/MSYSML.md` shows each form.

Wrong:

```msysml
p P {}
```

Right:

```msysml
pkg P {}
```

### `bad_expression_syntax`

An expression cannot be read.

fix: Use numbers with units, names, `+ - * /`, comparisons, `and`, `or`, `not`, `if/then/else` and calls.

Wrong:

```msysml
pkg P { calc c(x: W) -> W { x + * 3.0 } }
```

Right:

```msysml
pkg P { calc c(x: W) -> W { x * 3.0 } }
```

### `bad_constraint_syntax`

A `require` or `assume` cannot be read.

fix: Write it as a comparison, such as `actual <= limit`.

Wrong:

```msysml
pkg P { req R "R-1" { attr l = 9.0 [W]; require < l } }
```

Right:

```msysml
pkg P { req R "R-1" { attr l = 9.0 [W]; attr a = 1.0 [W]; require a < l } }
```

### `bad_logic_syntax`

A logic rule, fact or requirement cannot be read.

fix: Write it as `term => term`, with `&&`, `!=` and `false` where needed.

Wrong:

```msysml
pkg P { logic_fact a "on(" }
```

Right:

```msysml
pkg P { logic_fact a "on(lamp)" }
```

### `bad_number`

A number is too large or too small to compute with.

fix: Write a number between 1e-300 and 1e300, or choose another unit.

Wrong:

```msysml
pkg P { part S { attr a = 1e999 [W] } }
```

Right:

```msysml
pkg P { part S { attr a = 1e9 [W] } }
```

### `empty_model`

The file has no model in it.

fix: Write a package: `pkg Name { part Thing { attr mass = 1.0 [kg] } }`.

### `file_not_read`

A file cannot be read.

fix: Check the path and the rights of the file.

### `not_simulated`

`rsysdsl run` cannot compute with a text or an expression; the model can still be right.

fix: Nothing to repair, unless the value has to be simulated: give it a number.

Wrong:

```msysml
pkg P { req A "R1" { attr a : Boolean = true; attr s : String = "x"
require s != "a && b || c" && a } }
```

Right:

```msysml
pkg P { req A "R1" { attr a : Boolean = true
require a } }
```

## Names

### `unknown_name`

A name is used that nothing has, or that is declared as another kind.

fix: Declare it, or correct the name; the message suggests the nearest one.

Wrong:

```msysml
pkg P { port Tap { out water : Watr } }
```

Right:

```msysml
pkg P { item Water {} port Tap { out water : Water } }
```

### `unknown_type`

A part or port has a type that is not declared.

fix: Declare the type, or import its package.

Wrong:

```msysml
pkg P { part B { part g : Ghost } }
```

Right:

```msysml
pkg P { part Ghost {} part B { part g : Ghost } }
```

### `unknown_package`

A patch names a package that the model does not have.

fix: Declare the package with `pkg`, or add it with `upsert pkg`.

Wrong:

```msysml
in pkg Nowhere { part A {} }
```

Right:

```msysml
pkg Nowhere { part A {} }
```

### `unknown_target`

A patch names a definition that the package does not have.

fix: Use the name of an existing definition, or `upsert` it.

Wrong:

```msysml
pkg Design { part Unit {} }
in pkg Design { set Nowhere.power = 1.0 [W] }
```

Right:

```msysml
pkg Design { part Unit { attr power = 2.0 [W] } }
in pkg Design { set Unit.power = 1.0 [W] }
```

### `unknown_attribute`

A patch sets an attribute that the definition does not have.

fix: Use an existing attribute, or `upsert` the definition with the new one.

Wrong:

```msysml
pkg Design { part Unit {} }
in pkg Design { set Unit.missing = 1.0 [W] }
```

Right:

```msysml
pkg Design { part Unit { attr power = 2.0 [W] } }
in pkg Design { set Unit.power = 1.0 [W] }
```

### `ambiguous_name`

A name stands for definitions of several packages.

fix: Import the package that is meant, or write the path: `Pkg::Name`.

Wrong:

```msysml
pkg A { part Motor {} } pkg B { part Motor {} } pkg C { import A::*; import B::*; part Car { part m : Motor } }
```

Right:

```msysml
pkg A { part Motor {} } pkg C { import A::*; part Car { part m : Motor } }
```

### `duplicate_definition`

Two definitions have the same name, and only one would be in the model.

fix: Rename one; to change a definition use `in pkg` or `upsert pkg`.

Wrong:

```msysml
pkg P { part A {} part A {} }
```

Right:

```msysml
pkg P { part A {} part B {} }
```

### `duplicate_member`

A definition declares a member twice.

fix: Remove one, or give it another name.

Wrong:

```msysml
pkg P { part A { attr x = 1.0 [W]; attr x = 2.0 [W] } }
```

Right:

```msysml
pkg P { part A { attr x = 1.0 [W]; attr y = 2.0 [W] } }
```

### `written_twice`

The same line stands twice.

fix: Remove one, or change what the copy should say.

Wrong:

```msysml
pkg P { part Motor { attr power = 5.0 [W] } action Stop(m: &mut Motor) { m.power = 0.0 [W]
m.power = 0.0 [W]
} }
```

Right:

```msysml
pkg P { part Motor { attr power = 5.0 [W] } action Stop(m: &mut Motor) { m.power = 0.0 [W]
} }
```

### `reserved_name`

A `calc` has the name of a function of the language.

fix: Give the `calc` another name, or call the function without declaring it.

Wrong:

```msysml
pkg P { calc max(a: W, b: W) -> W { a } }
```

Right:

```msysml
pkg P { calc larger(a: W, b: W) -> W { if a > b then a else b } }
```

### `reserved_package_name`

A package has the name of one that comes with the tool, which is not checked.

fix: Give the package another name.

Wrong:

```msysml
pkg TbdMetadata { part A {} }
```

Right:

```msysml
pkg Design { part A {} }
```

### `hides_a_unit`

A name is also a unit, which then means the name.

fix: Give it a longer name.

Wrong:

```msysml
pkg P { part s {} part A { attr speed = 9.0 [m/s] } }
```

Right:

```msysml
pkg P { part Sensor {} part A { attr speed = 9.0 [m/s] } }
```

### `inherited_twice`

An attribute is declared again that is inherited already.

fix: Write `:>> name` to give the inherited one its value, or use another name.

Wrong:

```msysml
pkg P { part F { attr a = 1.0 [W] } part F1 :> F { attr a = 2.0 [W] } }
```

Right:

```msysml
pkg P { part F { attr a = 1.0 [W] } part F1 :> F { attr :>> a = 2.0 [W] } }
```

## Values and units

### `missing_unit`

A number has no unit, so nothing can check it.

fix: Add `[kg]`, `[W]`, ..., `[1]` for a plain number, or `[TBD("reason")]`.

Wrong:

```msysml
pkg P { part A { attr m = 1.0 } }
```

Right:

```msysml
pkg P { part A { attr m = 1.0 [kg] } }
```

### `unit_of_no_number`

Something that is no number has a unit.

fix: Remove the unit, or give a number.

Wrong:

```msysml
pkg P { part Door { attr isOpen = true [kg] } }
```

Right:

```msysml
pkg P { part Door { attr isOpen = true } }
```

### `bad_unit_symbol`

A unit is not known.

fix: Use an SI symbol, or add `@custom_unit("reason")`.

Wrong:

```msysml
pkg P { part A { attr m = 1.0 [fooBar] } }
```

Right:

```msysml
pkg P { part A { attr m = 1.0 [kg] } }
```

### `bad_unit_not_in_omg`

A unit is not in the SI library of SysML.

fix: Use the unit that the message names, and convert the value.

Wrong:

```msysml
pkg P { part A { attr f = 1.0 [kN] } }
```

Right:

```msysml
pkg P { part A { attr f = 1000.0 [N] } }
```

### `bad_redefinition_unit`

An inherited value is redefined as another quantity.

fix: Give the value in the inherited unit, or declare it under another name.

Wrong:

```msysml
pkg P { part A { attr mass = 1.0 [N] } part B :> A { attr :>> mass = 2.0 [kg] } }
```

Right:

```msysml
pkg P { part A { attr mass = 1.0 [kg] } part B :> A { attr :>> mass = 2.0 [kg] } }
```

### `bad_redefines_field`

`:>>` names no inherited attribute.

fix: Check the name in the parent, or remove `:>>`.

Wrong:

```msysml
pkg P { part A {} part B :> A { attr :>> nope = 1.0 [W] } }
```

Right:

```msysml
pkg P { part A { attr power = 2.0 [W] } part B :> A { attr :>> power = 1.0 [W] } }
```

### `mixed_units_value`

The two sides of a value have different dimensions.

fix: Use values of the same dimension on both sides.

Wrong:

```msysml
pkg P { part Motor { attr power = 1.0 [W] } part Car { attr power = 1.0 [kg]; part motor : Motor; attr twice = motor.power + 1.0 [kg] } }
```

Right:

```msysml
pkg P { part Motor { attr power = 1.0 [W] } part Car { part motor : Motor; attr twice = motor.power + 1.0 [W] } }
```

### `mixed_units_constraint`

The two sides of a requirement have different dimensions.

fix: Compare values of the same dimension.

Wrong:

```msysml
pkg P { req R "R-1" { attr p = 1.0 [W]; attr t = 2.0 [s]; require p <= t } }
```

Right:

```msysml
pkg P { req R "R-1" { attr p = 1.0 [W]; attr t = 2.0 [W]; require p <= t } }
```

### `mixed_units_calc`

A `calc` adds or compares different dimensions.

fix: Use values of the same dimension on both sides.

Wrong:

```msysml
pkg P { calc f(p: W, t: s) -> W { p + t } }
```

Right:

```msysml
pkg P { calc f(p: W, t: W) -> W { p + t } }
```

### `mixed_units_action`

An action assigns a value of another dimension.

fix: Assign a value of the dimension of the attribute.

Wrong:

```msysml
pkg P { part H { attr p = 10.0 [W]; attr t = 1.0 [s] } action Do(h: &mut H) { h.p = h.t } }
```

Right:

```msysml
pkg P { part H { attr p = 10.0 [W]; attr t = 1.0 [s] } action Do(h: &mut H) { h.p = h.p * 2.0 } }
```

### `mixed_units_guard`

A guard compares different dimensions.

fix: Compare values of the same dimension.

Wrong:

```msysml
pkg P { item Ev {} part H { attr p = 10.0 [W]; attr t = 1.0 [s]; exhibit S } state S on H { initial A; mode A; mode B; on Ev from A -> B when p > t } }
```

Right:

```msysml
pkg P { item Ev {} part H { attr p = 10.0 [W]; attr t = 1.0 [W]; exhibit S } state S on H { initial A; mode A; mode B; on Ev from A -> B when p > t } }
```

### `integer_division`

Two whole numbers are divided, which drops the remainder.

fix: Write one with a decimal point: `1.0 / 2.0`.

Wrong:

```msysml
pkg P { calc f(x: W) -> W { x * (1 / 2) } }
```

Right:

```msysml
pkg P { calc f(x: W) -> W { x * (1.0 / 2.0) } }
```

### `not_a_number`

A value is not a number at the start, perhaps by a division by zero.

fix: Give the divisor a value that is not 0.

Wrong:

```msysml
pkg P {
  part Big { attr m = 9.0 [kg]; attr z = 0.0 [kg]; attr q = m / z [1]; satisfy L id: "L-1" (bind t = q) }
  req L "L-1" { attr t = 0.0 [1]; attr lim = 3.0 [1]; require t >= lim }
}
```

Right:

```msysml
pkg P {
  part Big { attr m = 9.0 [kg]; attr z = 2.0 [kg]; attr q = m / z [1]; satisfy L id: "L-1" (bind t = q) }
  req L "L-1" { attr t = 0.0 [1]; attr lim = 3.0 [1]; require t >= lim }
}
```

### `value_cycle`

A value is computed from itself.

fix: Give one of the values as a number.

Wrong:

```msysml
pkg P { part A { attr x = y + 1.0 [W]; attr y = x * 2.0 [W] } }
```

Right:

```msysml
pkg P { part A { attr x = 1.0 [W]; attr y = x * 2.0 [1] } }
```

### `not_a_condition`

A value stands where true or false is needed.

fix: Compare it: `power > 3.0`.

Wrong:

```msysml
pkg P { req R "R-1" { attr a = 1.0 [W]; attr b = 2.0 [W]; require a + b } }
```

Right:

```msysml
pkg P { req R "R-1" { attr a = 1.0 [W]; attr b = 2.0 [W]; require a <= b } }
```

### `truth_as_number`

Something true or false stands where a number is needed.

fix: Say which numbers it stands for: `if isHot then 1.0 else 0.0`.

Wrong:

```msysml
pkg P { part Lamp { attr isHot : Boolean = true; attr load = isHot + 1.0 [1] } }
```

Right:

```msysml
pkg P { part Lamp { attr isHot : Boolean = true; attr load = (if isHot then 1.0 else 0.0) + 1.0 [1] } }
```

## Calculations

### `bad_call_count`

A `calc` is called with another number of values than it takes.

fix: Call it as the message shows.

Wrong:

```msysml
pkg P { calc a(x: W) -> W { x } calc c(x: W) -> W { a(x, x) } }
```

Right:

```msysml
pkg P { calc a(x: W) -> W { x } calc c(x: W) -> W { a(x) } }
```

### `bad_call_unit`

A `calc` is called with a value of another dimension.

fix: Pass values in the units of the parameters.

Wrong:

```msysml
pkg P { calc f(x: W) -> W { x } calc g(x: W) -> W { f(1.0 [K]) } }
```

Right:

```msysml
pkg P { calc f(x: W) -> W { x } calc g(x: W) -> W { f(1.0 [W]) } }
```

### `calc_cycle`

A `calc` calls itself and never gives a value.

fix: Write the formula without the call.

Wrong:

```msysml
pkg P { calc f(x: W) -> W { f(x) } }
```

Right:

```msysml
pkg P { calc f(x: W) -> W { x } }
```

### `opaque_call_in_calc`

A function is called that the model does not have.

fix: Declare a `calc` with that name.

Wrong:

```msysml
pkg P { calc f(x: W) -> W { secret_fn(x) } }
```

Right:

```msysml
pkg P { calc known(x: W) -> W { x } calc f(x: W) -> W { known(x) } }
```

### `budget_outside_bind`

`budget(..)` stands outside the `bind` of a `satisfy`.

fix: Write the sum there: `satisfy X id: "R-1" (bind total = budget(power))`.

Wrong:

```msysml
pkg P { calc f(power: W) -> W { budget(power) } }
```

Right:

```msysml
pkg P { calc f(power: W) -> W { power } }
```

### `never_used`

The result does not depend on a parameter.

fix: Use the parameter, or remove it.

Wrong:

```msysml
pkg P { calc f(a: W, b: W) -> W { a } }
```

Right:

```msysml
pkg P { calc f(a: W, b: W) -> W { a + b } }
```

### `unused_calc`

A `calc` is never called.

fix: Call it where its result is needed, or remove it.

## Ports and connections

### `bad_port_mismatch`

A connection joins ports of different types.

fix: Connect a port `P` with its `~P`, or with that of a special kind of `P` (`port Q :> P`), or mark the connection `@tbd("reason")`.

Wrong:

```msysml
pkg P { port P1 {} port P2 {} part A { port p : P1 } part B { port q : ~P2 } part S { part a : A; part b : B; connect a.p -> b.q } }
```

Right:

```msysml
pkg P { port P1 {} part A { port p : P1 } part B { port q : ~P1 } part S { part a : A; part b : B; connect a.p -> b.q } }
```

### `bad_port_polarity`

A connection joins two ports that point the same way.

fix: Make the receiving port `~P`, swap the ends, or mark the port `symmetric`.

Wrong:

```msysml
pkg P { port Pt {} part A { port p : Pt } part B { port q : Pt } part S { part a : A; part b : B; connect a.p -> b.q } }
```

Right:

```msysml
pkg P { port Pt {} part A { port p : Pt } part B { port q : ~Pt } part S { part a : A; part b : B; connect a.p -> b.q } }
```

### `interface_end_mismatch`

The ends of an interface do not match the ports that it connects.

fix: Use the interface whose `end` types match (a special kind of an end will do), or change its ends.

Wrong:

```msysml
pkg P { port P1 {} port P2 {} interface I { end a : P2; end b : ~P2 } part A { port p : P1 } part B { port q : ~P1 } part S { part a : A; part b : B; connect a.p -> b.q via I } }
```

Right:

```msysml
pkg P { port P1 {} interface I { end a : P1; end b : ~P1 } part A { port p : P1 } part B { port q : ~P1 } part S { part a : A; part b : B; connect a.p -> b.q via I } }
```

### `no_interface_ends`

An interface declares no ends.

fix: Give it two: `end src : P; end dst : ~P;`.

Wrong:

```msysml
pkg P { port P1 {} interface Empty {} part A { port p : P1 } part B { port q : ~P1 } part S { part a : A; part b : B; connect a.p -> b.q via Empty } }
```

Right:

```msysml
pkg P { port P1 {} interface Full { end a : P1; end b : ~P1 } part A { port p : P1 } part B { port q : ~P1 } part S { part a : A; part b : B; connect a.p -> b.q via Full } }
```

### `untyped_connections`

Connections have no interface type, so their kind is not said.

fix: Write `connect a -> b via SomeInterface`.

### `unclassified_interfaces`

Interfaces have no common base, so they cannot be told apart by kind.

fix: Declare an abstract base interface and specialize it.

### `unconnected_port`

A port is connected to nothing.

fix: Connect it, or remove it.

### `not_connected`

Two ports fit each other and nothing connects them.

fix: Add the `connect` that the message names, or remove the port.

Wrong:

```msysml
pkg P { item W {} port Pipe { out w : W } part Pump { port outlet : Pipe } part Tank { port inlet : ~Pipe } part S { part p : Pump; part t : Tank } }
```

Right:

```msysml
pkg P { item W {} port Pipe { out w : W } part Pump { port outlet : Pipe } part Tank { port inlet : ~Pipe } part S { part p : Pump; part t : Tank; connect p.outlet -> t.inlet } }
```

### `E001`

A connection ends at a part or port that is not there.

fix: Declare the part and port of the end, or correct the path.

Wrong:

```msysml
pkg P { port Pt {} part A { port p : Pt } part S { part a : A; connect a.p -> missing.p } }
```

Right:

```msysml
pkg P { port Pt {} part A { port p : Pt } part B { port q : ~Pt } part S { part a : A; part b : B; connect a.p -> b.q } }
```

## Behaviour

### `no_initial`

A state machine does not say where it starts.

fix: Add `initial <Mode>`.

Wrong:

```msysml
pkg P { item E {} part H { exhibit S } state S on H { mode A; mode B; on E from A -> B } }
```

Right:

```msysml
pkg P { item E {} part H { exhibit S } state S on H { initial A; mode A; mode B; on E from A -> B } }
```

### `not_exhibited`

A state machine belongs to a part that does not exhibit it.

fix: Add `exhibit <Machine>` to the part.

Wrong:

```msysml
pkg P { item E {} part H {} state S on H { initial A; mode A; mode B; on E from A -> B } }
```

Right:

```msysml
pkg P { item E {} part H { exhibit S } state S on H { initial A; mode A; mode B; on E from A -> B } }
```

### `unknown_initial_state`

The initial state is not declared.

fix: Declare the mode, or name an existing one.

Wrong:

```msysml
pkg P { state S { initial A } }
```

Right:

```msysml
pkg P { state S { initial A; mode A } }
```

### `unknown_transition_state`

A transition names a state that is not declared.

fix: Declare the mode, or correct the name.

Wrong:

```msysml
pkg P { item Ev {} state S { initial A; mode A; on Ev from A -> Ghost } }
```

Right:

```msysml
pkg P { item Ev {} state S { initial A; mode A; mode Ghost; on Ev from A -> Ghost } }
```

### `unknown_action`

An entry, do or exit action is not defined.

fix: Define the action, or correct the name.

Wrong:

```msysml
pkg P { state S { initial A; mode A entry: MissingAct } }
```

Right:

```msysml
pkg P { part H {} action Go(h: &H) {} state S on H { initial A; mode A entry: Go } }
```

### `unknown_action_field`

An action sets what is no attribute of its part.

fix: Assign an attribute of the parameter.

Wrong:

```msysml
pkg P { part H { attr p = 1.0 [W] } action Do(h: &mut H) { h.zz = 3.0 [W] } }
```

Right:

```msysml
pkg P { part H { attr p = 1.0 [W] } action Do(h: &mut H) { h.p = 3.0 [W] } }
```

### `write_to_read_only`

An action changes a part that it only reads.

fix: Write the parameter as `&mut Part`.

Wrong:

```msysml
pkg P { part H { attr p = 1.0 [W] } action Do(h: &H) { h.p = 3.0 [W] } }
```

Right:

```msysml
pkg P { part H { attr p = 1.0 [W] } action Do(h: &mut H) { h.p = 3.0 [W] } }
```

### `unknown_after_duration`

`after` names an attribute that the part does not have.

fix: Declare it with a time unit, or correct the name.

Wrong:

```msysml
pkg P { part L { exhibit M } state M on L { initial A; mode A; mode B; after missingTime from A -> B } }
```

Right:

```msysml
pkg P { part L { attr wait = 1.0 [s]; exhibit M } state M on L { initial A; mode A; mode B; after wait from A -> B } }
```

### `after_wrong_unit`

`after` is given a value that is not a time.

fix: Give it in `[s]`.

Wrong:

```msysml
pkg P { state S { initial A; mode A; mode B; after 5.0 [kg] from A -> B } }
```

Right:

```msysml
pkg P { state S { initial A; mode A; mode B; after 5.0 [s] from A -> B } }
```

### `unknown_rate_field`

`rate_of:` names no attribute.

fix: Write `rate_of: Part::attribute` with an attribute of the part.

Wrong:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r(temp: K) -> K/s (rate_of: T::nope) { temp * 1.0 [1/s] } }
```

Right:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r(temp: K) -> K/s (rate_of: T::temp) { temp * 1.0 [1/s] } }
```

### `unknown_rate_input`

A rate law takes a value that the part does not have.

fix: Name the parameter like an attribute of the part, or declare it.

Wrong:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r(typo: K) -> K/s (rate_of: T::temp) { typo * 1.0 [1/s] } }
```

Right:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r(temp: K) -> K/s (rate_of: T::temp) { temp * 1.0 [1/s] } }
```

### `bad_rate_input_unit`

A rate law takes a value in another unit than the part has.

fix: Declare the parameter in the unit of the attribute.

Wrong:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r(temp: W) -> K/s (rate_of: T::temp) { temp * 1.0 [K/J] } }
```

Right:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r(temp: K) -> K/s (rate_of: T::temp) { temp * 1.0 [1/s] } }
```

### `bad_rate_unit`

A rate law does not give the change per second of its attribute.

fix: Return the attribute's unit per second: `-> K/s`.

Wrong:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r(temp: K) -> K (rate_of: T::temp) { temp } }
```

Right:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r(temp: K) -> K/s (rate_of: T::temp) { temp * 1.0 [1/s] } }
```

### `duplicate_rate`

An attribute has two rate laws.

fix: Combine them into one `calc`.

Wrong:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r1(temp: K) -> K/s (rate_of: T::temp) { temp * 1.0 [1/s] } calc r2(temp: K) -> K/s (rate_of: T::temp) { temp * 2.0 [1/s] } }
```

Right:

```msysml
pkg P { part T { attr temp = 300.0 [K] } calc r1(temp: K) -> K/s (rate_of: T::temp) { temp * 3.0 [1/s] } }
```

### `FSM-UNREACHABLE`

A state cannot be reached from the initial state.

fix: Add the transition into it that the source describes, or remove the state.

### `unreachable_state`

A state has no transition path from the initial state.

fix: Add the transition that the source describes, or remove the state.

Wrong:

```msysml
pkg P { item E {} part H { exhibit S } state S on H { initial A; mode A; mode B; mode Orphan; on E from A -> B; on E from B -> A } }
```

Right:

```msysml
pkg P { item E {} part H { exhibit S } state S on H { initial A; mode A; mode B; on E from A -> B; on E from B -> A } }
```

### `dead_end_state`

A state has no transition out of it.

fix: Add the way out, unless the machine is meant to end there.

### `overlapping_guards`

Two transitions of a state may be possible at once.

fix: Make their guards exclude each other.

### `skipped_steps`

A run leaves out steps of a sequence.

fix: Check the order of the transitions against the source.

### `unperformed_action`

An action is never performed.

fix: Let a part or state perform it, or remove it.

## Structure

### `bad_specialization_kind`

A definition specializes one of another kind.

fix: Specialize a definition of the same kind.

Wrong:

```msysml
pkg P { port Pt {} part A :> Pt {} }
```

Right:

```msysml
pkg P { part Base {} part A :> Base {} }
```

### `specialization_cycle`

A definition specializes itself through others.

fix: Remove the `:>` that closes the circle.

Wrong:

```msysml
pkg P { part A :> B {} part B :> A {} }
```

Right:

```msysml
pkg P { part A {} part B :> A {} }
```

### `containment_cycle`

A part contains itself without end.

fix: Remove one part of the circle, or make it optional: `[0..1]`.

Wrong:

```msysml
pkg P { part S { part next : S } }
```

Right:

```msysml
pkg P { part S { part next : S[0..1] } }
```

### `bad_variation_member`

A variant does not specialize the base of its variation.

fix: Add `:> Base` to the variant.

Wrong:

```msysml
pkg P { part Base {} part Stranger {} variation V : Base { one: Stranger } }
```

Right:

```msysml
pkg P { part Base {} part Kin :> Base {} variation V : Base { one: Kin } }
```

### `duplicate_part_shape`

Several parts have the same members and no common base.

fix: Put the members on an abstract part and specialize it.

Wrong:

```msysml
pkg P { part A { attr m = 1.0 [kg]; attr p = 1.0 [W]; attr t = 1.0 [K] } part B { attr m = 2.0 [kg]; attr p = 2.0 [W]; attr t = 2.0 [K] } part C { attr m = 3.0 [kg]; attr p = 3.0 [W]; attr t = 3.0 [K] } part S { part a : A; part b : B; part c : C } }
```

Right:

```msysml
pkg P { abstract part Base { attr m = 1.0 [kg]; attr p = 1.0 [W]; attr t = 1.0 [K] } part A :> Base {} part B :> Base {} part S { part a : A; part b : B } }
```

### `flat_god_assembly`

One part holds very many parts directly.

fix: Group them into subsystems.

### `wide_part`

A part has many direct parts.

fix: Group them, if the source does.

### `repeated_sibling_part`

Each variant declares the same part.

fix: Move it to the common base.

### `repeated_sibling_attribute`

Each specialization declares the same attribute.

fix: Declare it on the base and redefine it in the specializations.

### `renamed_inherited_attribute`

A specialization declares under a new name what it inherits.

fix: Redefine the inherited attribute instead.

### `inherited_std_default`

A value comes from the default of a standard part, not from the source.

fix: Redefine it with the sourced value, or mark it TBD.

### `count_attribute_instead_of_multiplicity`

An attribute counts parts.

fix: Give the part usage a multiplicity and remove the count.

### `orphan_part_def`

A part is defined and used nowhere.

fix: Use it, or remove it.

### `unused_definition`

A definition is used nowhere.

fix: Use it, or remove it.

### `missing_doc`

Definitions have no doc comment.

fix: Write a `///` line that says what each is and where it comes from.

### `missing_physical_unit`

A value that looks physical has no unit.

fix: Give it the unit of the source, or mark it TBD.

## Requirements

### `bad_duplicate_req_id`

Two requirements have the same ID.

fix: Give each its own ID.

Wrong:

```msysml
pkg P { req R1 "DUP-1" {} req R2 "DUP-1" {} }
```

Right:

```msysml
pkg P { req R1 "R-1" {} req R2 "R-2" {} }
```

### `duplicate-requirement-id`

Two requirements of the model have the same ID.

fix: Give each its own ID.

### `bad_requirement_id`

A `satisfy` gives another ID than the requirement has.

fix: Copy the requirement's ID.

Wrong:

```msysml
pkg P { req R1 "ID-1" {} part A { satisfy R1 id: "ID-2" } }
```

Right:

```msysml
pkg P { req R1 "ID-1" {} part A { satisfy R1 id: "ID-1" } }
```

### `E002`

A `satisfy` names a requirement that does not exist.

fix: Define the requirement, or correct the name.

Wrong:

```msysml
pkg P { part Cooler { satisfy PowerLimit } }
```

Right:

```msysml
pkg P { req PowerLimit "R-1" {} part Cooler { satisfy PowerLimit } }
```

### `bad_satisfy_subject`

The part that satisfies is not of the kind that the requirement is about.

fix: Satisfy it on a part of that kind, or delegate with `by`.

Wrong:

```msysml
pkg P { part Subj {} part B {} req R1 "R1" on Subj {} part S { part b : B; satisfy R1 by b } }
```

Right:

```msysml
pkg P { part Subj {} part B :> Subj {} req R1 "R1" on Subj {} part S { part b : B; satisfy R1 by b } }
```

### `bad_bind_req_field`

`bind` names an attribute that the requirement does not have.

fix: Bind an attribute of the requirement.

Wrong:

```msysml
pkg P { req R "R-1" { attr l = 9.0 [W]; require l <= 9.0 [W] } part B { attr p = 1.0 [W]; satisfy R (bind actual = p) } }
```

Right:

```msysml
pkg P { req R "R-1" { attr l = 9.0 [W]; require l <= 9.0 [W] } part B { attr p = 1.0 [W]; satisfy R (bind l = p) } }
```

### `bad_bind_design_path`

`bind` names a value that the design does not have.

fix: Correct the path, as seen from the part that satisfies.

Wrong:

```msysml
pkg P { req R "R-1" { attr a = 1.0 [W]; require a <= 2.0 [W] } part Best { satisfy R (bind a = m.torque) } }
```

Right:

```msysml
pkg P { req R "R-1" { attr a = 1.0 [W]; require a <= 2.0 [W] } part M { attr torque = 1.0 [W] } part Best { part m : M; satisfy R (bind a = m.torque) } }
```

### `bad_bind_dimension`

`bind` joins values of different dimensions.

fix: Bind values of the same dimension.

Wrong:

```msysml
pkg P { req R1 "R1" { attr m = 1.0 [kg]; require m <= 2.0 [kg] } part B { attr p = 5.0 [W]; satisfy R1 (bind m = p) } }
```

Right:

```msysml
pkg P { req R1 "R1" { attr m = 1.0 [kg]; require m <= 2.0 [kg] } part B { attr p = 1.5 [kg]; satisfy R1 (bind m = p) } }
```

### `bad_constraint_field`

A requirement uses a name that it does not declare.

fix: Declare the attribute, or correct the name.

Wrong:

```msysml
pkg P { req R "R-1" { attr l = 9.0 [kg]; require subject.n <= l } }
```

Right:

```msysml
pkg P { req R "R-1" { attr l = 9.0 [kg]; attr n = 1.0 [kg]; require n <= l } }
```

### `value_of_another`

The part named by `by` is not the one whose value is bound.

fix: Write `by` the part of the value, or bind a value of that part.

Wrong:

```msysml
pkg P { part Motor { attr power = 5.0 [W] } part Pump {} req Weak "R" { attr actual = 0.0 [W]; require actual <= 9.0 [W] } part U { part m : Motor; part p : Pump; satisfy Weak by p (bind actual = m.power) } }
```

Right:

```msysml
pkg P { part Motor { attr power = 5.0 [W] } req Weak "R" { attr actual = 0.0 [W]; require actual <= 9.0 [W] } part U { part m : Motor; satisfy Weak by m (bind actual = m.power) } }
```

### `satisfied_and_not`

The same requirement is both satisfied and not satisfied.

fix: Remove the statement that is not true.

Wrong:

```msysml
pkg P { req Whole "R-1" {} part A { satisfy Whole; not satisfy Whole } }
```

Right:

```msysml
pkg P { req Whole "R-1" {} part A { satisfy Whole } }
```

### `refines_loop`

A requirement refines itself through others.

fix: Remove the `refines` that goes from the higher to the lower level.

Wrong:

```msysml
pkg P { req A "R-1" refines B {} req B "R-2" refines A {} }
```

Right:

```msysml
pkg P { req A "R-1" {} req B "R-2" refines A {} }
```

### `not_linked`

No value of the design reaches the requirement, so nothing is checked.

fix: Bind a value: `satisfy X ... (bind actual = part.value)`.

Wrong:

```msysml
pkg P { req R "R-1" { attr a = 0.0 [W]; require a <= 9.0 [W] } part U { satisfy R } }
```

Right:

```msysml
pkg P { req R "R-1" { attr a = 0.0 [W]; require a <= 9.0 [W] } part U { attr p = 1.0 [W]; satisfy R (bind a = p) } }
```

### `nothing_required`

A requirement has values and no `require`, so every design satisfies it.

fix: Say what has to hold: `require actual <= limit`.

Wrong:

```msysml
pkg P { req R1 "R1" { attr a = 1.0 [W] } }
```

Right:

```msysml
pkg P { req R1 "R1" { attr a = 1.0 [W]; require a <= 9.0 [W] } }
```

### `requirement-fails`

A design does not meet a requirement.

fix: Compare both numbers with the source; never change a value to make it pass.

### `requirement-not-judged`

A requirement cannot be computed for a part.

fix: Correct what the part supplies through `bind`: an existing value in a fitting unit.

### `requirement-evaluation-error`

A constraint cannot be evaluated.

fix: Align the attribute names and units in the constraint.

### `requirement-not-satisfied`

The design says `not satisfy`.

fix: Change the design, or agree with the stakeholder on what it can meet.

### `orphan-requirement`

Nothing satisfies a requirement.

fix: Add `satisfy` on the part that fulfills it, with a `bind`.

### `uncoupled-requirement`

A `satisfy` has no `bind` and no test, so no change of the design can affect it.

fix: Add a `bind` to a value of the design, or a verification case.

### `paper_satisfy`

A requirement is satisfied on paper only: no `bind`, no test.

fix: Add a `bind` to a value of the design, or a verification case.

### `prose-only-requirement`

A requirement is only text.

fix: Add a constraint or a logic line, refine it, or mark it TBD.

### `no-requirements`

The model has parts and no requirement.

fix: Write the requirements of the source, each satisfied by a part.

### `tautological_requirement`

All values of a requirement are fixed, so its verdict can never change.

fix: Bind a value of the design, or mark the measured one as `evidence`.

### `tautological-requirement`

The same as `tautological_requirement`, where the maturity of the model asks for it.

fix: Bind a value of the design, or mark the measured one as `evidence`.

### `hollow-requirement`

Both sides of a constraint hold the same value: the measured one looks copied from the limit.

fix: Mark the measured attribute `evidence` without a default.

### `hollow-requirement-strict`

`hollow-requirement`, where the maturity of the model refuses it.

fix: Mark the measured attribute `evidence` without a default.

### `unverified_requirement`

A requirement has no test.

fix: Add a verification case that verifies it.

### `unverified-constrained-requirement`

A constrained requirement has no PASS verdict.

fix: Run or add its verification.

### `unverified-release-requirement`

Release maturity needs a PASS verdict for each constrained requirement.

fix: Supply a verification report that covers them.

### `logic_contradiction`

Required logic statements cannot all hold.

fix: Record a real conflict as TBD, or correct the wrong rule or strength.

Wrong:

```msysml
pkg P { logic_fact a "on(lamp)" logic_rule r "on(X) => false" }
```

Right:

```msysml
pkg P { logic_fact a "on(lamp)" logic_rule r "broken(X) => false" }
```

### `logic_tradeoff`

A goal or assumption conflicts with other statements.

fix: Note which gives way, or correct its strength.

Wrong:

```msysml
pkg P { req Lit "R1" { logic "on(lamp)" } req Dark "R2" @strength(goal) { logic "on(lamp) => false" } }
```

Right:

```msysml
pkg P { req Lit "R1" { logic "on(lamp)" } req Dark "R2" @strength(goal) { logic "broken(lamp) => false" } }
```

## Review of requirements

### `req_without_id`

A requirement has no ID, so nothing can refer to it.

fix: Write an ID: `req Name "SYS-001"`.

Wrong:

```msysml
pkg P { req A on Battery @rationale("letter") { require mass <= 5.0 [kg] } }
```

Right:

```msysml
pkg P { req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] } }
```

### `req_without_source`

A requirement does not say where it comes from.

fix: Write `/// Source: ...` above it.

Wrong:

```msysml
pkg P { req A "R-1" on Door { require width >= 0.9 [m] } }
```

Right:

```msysml
pkg P { req A "R-1" on Door @rationale("letter") { require width >= 0.9 [m] } }
```

### `req_no_stakeholder`

Others name who wants them, and this one does not.

fix: Write `stakeholder name : Kind;`.

Wrong:

```msysml
pkg P {
req Whole "R-1" on Drone @rationale("letter") { stakeholder pilot : Pilot; require mass <= 5.0 [kg] }
req Long "R-2" on Drone @rationale("letter") { require length <= 1.0 [m] }
}
```

Right:

```msysml
pkg P {
req Whole "R-1" on Drone @rationale("letter") { stakeholder pilot : Pilot; require mass <= 5.0 [kg] }
req Long "R-2" on Drone @rationale("letter") { stakeholder pilot : Pilot; require length <= 1.0 [m] }
}
```

### `req_no_test`

Others have a test, and this one does not.

fix: Add `verifies <name>;` to a `verify`.

Wrong:

```msysml
pkg P {
req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] }
req Long "R-2" on Drone @rationale("letter") { require length <= 1.0 [m] }
verify Weigh on Drone { verifies Whole; pass if mass <= 5.0 [kg]; }
}
```

Right:

```msysml
pkg P {
req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] }
req Long "R-2" on Drone @rationale("letter") { require length <= 1.0 [m] }
verify Weigh on Drone { verifies Whole; verifies Long; pass if mass <= 5.0 [kg] and length <= 1.0 [m]; }
}
```

### `req_not_testable`

A requirement has no `require`, so it cannot be tested.

fix: Say what is measured and its limit, or mark it open.

Wrong:

```msysml
pkg P { req High "R-1" on Drone @rationale("letter") { } }
```

Right:

```msysml
pkg P { req High "R-1" on Drone @rationale("letter") { require height <= 120.0 [m] } }
```

### `req_not_met`

The design does not meet a requirement.

fix: Change the design or the limit, after checking the source.

Wrong:

```msysml
pkg P { part Door { attr isLocked: Boolean = false } req A "R-1" on Door @rationale("letter") { require isLocked } }
```

Right:

```msysml
pkg P { part Door { attr isLocked: Boolean = true } req A "R-1" on Door @rationale("letter") { require isLocked } }
```

### `req_about_nothing`

A requirement names no item, so nothing can be traced to it.

fix: Write `on <Item>`.

Wrong:

```msysml
pkg P { req A "R-1" @rationale("letter") { require 1.0 <= 2.0 } }
```

Right:

```msysml
pkg P { req A "R-1" on Door @rationale("letter") { require width >= 0.9 [m] } }
```

### `req_named_as_item`

A requirement is named like an item and is about none.

fix: Write which item it is about: `on <Item>`.

### `req_items_alike`

Two item names differ by little: perhaps one thing.

fix: Write the same name, or names that differ more.

Wrong:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Batery @rationale("letter") { require power <= 5.0 [W] }
}
```

Right:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery @rationale("letter") { require power <= 5.0 [W] }
}
```

### `req_measures_nothing`

A requirement does not say which value it measures.

fix: Name the value: `require Door.temperature <= limit`.

Wrong:

```msysml
pkg P { req A "R-1" on Door @rationale("letter") { attr actual = 0.0 [s]; require actual <= 3.0 [s] } }
```

Right:

```msysml
pkg P { req A "R-1" on Door @rationale("letter") { require closingTime <= 3.0 [s] } }
```

### `req_value_of_nothing`

A value is named that no item has.

fix: Name the item of the value, or declare it.

### `req_value_not_modelled`

An item is modelled and lacks the value that a requirement names.

fix: Add the attribute, or correct the name.

Wrong:

```msysml
pkg P { part Battery { attr mass = 4.0 [kg] } req B "R-2" on Battery @rationale("letter") { require weight <= 5.0 [kg] } }
```

Right:

```msysml
pkg P { part Battery { attr mass = 4.0 [kg] } req B "R-2" on Battery @rationale("letter") { require mass <= 5.0 [kg] } }
```

### `req_no_unit`

Nothing says the unit of values that are compared.

fix: Give a limit with a unit, or `TBD` with its unit open.

Wrong:

```msysml
pkg P {
/// Source: letter.
req B "B-1" on A { require C <= D; }
}
```

Right:

```msysml
pkg P {
/// Source: letter.
req B "B-1" on A { require C <= 9.0 [V]; }
}
```

### `req_other_quantity`

The same name is a different quantity in two requirements.

fix: Rename one, or correct its unit.

Wrong:

```msysml
pkg P {
req Mass "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req Power "R-2" on Battery @rationale("letter") { require mass <= 5.0 [W] }
}
```

Right:

```msysml
pkg P {
req Mass "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req Power "R-2" on Battery @rationale("letter") { require power <= 5.0 [W] }
}
```

### `req_text_differs`

The text of a requirement says another number than its `require`.

fix: Correct the one that is wrong.

Wrong:

```msysml
pkg P { req A "R-1" on Drone @rationale("the supply gives 90 W") { require power <= 80.0 [W] } }
```

Right:

```msysml
pkg P { req A "R-1" on Drone @rationale("the supply gives 90 W") { require power <= 90.0 [W] } }
```

### `req_contradiction`

Two requirements cannot both be met.

fix: Agree on one limit, or say when each holds with `assume`.

Wrong:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery @rationale("letter") { require mass >= 6.0 [kg] }
}
```

Right:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery @rationale("letter") { require mass >= 1.0 [kg] }
}
```

### `req_tradeoff`

A requirement that is not required cannot be met with one that is.

fix: Accept it as open, or change its limit.

Wrong:

```msysml
pkg P {
req Mass "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req Heavy "R-2" on Battery @rationale("letter") @strength(goal) { require mass >= 6.0 [kg] }
}
```

Right:

```msysml
pkg P {
req Mass "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req Heavy "R-2" on Battery @rationale("letter") @strength(goal) { require mass >= 4.0 [kg] }
}
```

### `req_impossible`

Nothing can fulfil a requirement.

fix: Correct a limit, or split it into two requirements with conditions.

Wrong:

```msysml
pkg P { req A "R-1" on Tank @rationale("letter") { require level >= 5.0 [m] and level <= 2.0 [m] } }
```

Right:

```msysml
pkg P { req A "R-1" on Tank @rationale("letter") { require level >= 2.0 [m] and level <= 5.0 [m] } }
```

### `req_never_applies`

The conditions of a requirement can never all be true.

fix: Correct a condition, or write two requirements.

Wrong:

```msysml
pkg P { req A "R-1" on Drone @rationale("letter") { assume wind < 1.0 [m/s]; assume wind > 5.0 [m/s]; require tilt <= 5.0 [m] } }
```

Right:

```msysml
pkg P { req A "R-1" on Drone @rationale("letter") { assume wind < 1.0 [m/s]; require tilt <= 5.0 [m] } }
```

### `req_copy`

Two requirements say the same.

fix: Remove one, or change what the copy should say.

Wrong:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
}
```

Right:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery @rationale("letter") { require power <= 5.0 [W] }
}
```

### `req_covered`

A requirement adds nothing to a stricter one.

fix: Remove it, or say what is different.

Wrong:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery @rationale("letter") { require mass <= 7.0 [kg] }
}
```

Right:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery @rationale("letter") { require mass >= 1.0 [kg] }
}
```

### `req_looser_than_parent`

A requirement allows more than the one that it refines.

fix: Make its limit as strict as the one above, or stricter.

Wrong:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery refines A @rationale("letter") { require mass <= 6.0 [kg] }
}
```

Right:

```msysml
pkg P {
req A "R-1" on Battery @rationale("letter") { require mass <= 5.0 [kg] }
req B "R-2" on Battery refines A @rationale("letter") { require mass <= 4.0 [kg] }
}
```

### `req_parts_exceed_whole`

The limits of the parts together exceed that of the whole.

fix: Give the parts smaller limits.

Wrong:

```msysml
pkg P {
req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] }
req BatteryMass "R-Battery" on Battery refines Whole @rationale("letter") { require mass <= 2.0 [kg] }
req FrameMass "R-Frame" on Frame refines Whole @rationale("letter") { require mass <= 3.5 [kg] }
}
```

Right:

```msysml
pkg P {
req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] }
req BatteryMass "R-Battery" on Battery refines Whole @rationale("letter") { require mass <= 2.0 [kg] }
req FrameMass "R-Frame" on Frame refines Whole @rationale("letter") { require mass <= 2.5 [kg] }
}
```

### `req_seen_or_hidden`

It is not said whether a value can be seen from outside.

fix: Write `exposes` in a requirement, or `out attr` in the item.

Wrong:

```msysml
pkg P { req A "R-1" on Door { require width >= 0.9 [m] } }
```

Right:

```msysml
pkg P { req A "R-1" on Door { exposes width; require width >= 0.9 [m] } }
```

### `req_value_hidden`

A requirement asks about a value that nothing shows.

fix: Let the item show it with `out attr` or a port, and ask for it with `exposes`.

Wrong:

```msysml
pkg P {
/// Source: letter.
req B "B-1" on A { require C <= D; }
part A { private attr C = 3.0 [V]; out attr D = 9.0 [V]; }
}
```

Right:

```msysml
pkg P {
/// Source: letter.
req B "B-1" on A { require C <= D; }
part A { out attr C = 3.0 [V]; out attr D = 9.0 [V]; }
}
```

### `req_not_exposed`

A requirement asks to see a value that the item does not show.

fix: Write `out attr` in the item, or give it a port with the value.

Wrong:

```msysml
pkg P { part A { attr C = 1.0 [V]; } req R "R-1" on A { exposes C; } }
```

Right:

```msysml
pkg P { part A { out attr C = 1.0 [V]; } req R "R-1" on A { exposes C; } }
```

### `bad_exposes`

`exposes` names a value of no item.

fix: Write `exposes Item.value;`, or `on Item` for the requirement.

Wrong:

```msysml
pkg P { req Shows "B-1" { exposes C } }
```

Right:

```msysml
pkg P { part A { out attr C = 1.0 [V]; } req Shows "B-1" on A { exposes C } }
```

### `test_cannot_see`

A test uses a value that is inside the item.

fix: Let the item show it, and ask for it in a requirement.

Wrong:

```msysml
pkg P {
/// Source: letter.
req B "B-1" on A { require C <= D; }
abstract part A @tbd("item") { out attr C = TBD("open") [V]; out attr D = TBD("open") [V]; private attr E = TBD("open") [V]; }
verify Compare on A { verifies B; pass if C <= D and E <= 1.0 [V]; }
}
```

Right:

```msysml
pkg P {
/// Source: letter.
req B "B-1" on A { require C <= D; }
abstract part A @tbd("item") { out attr C = TBD("open") [V]; out attr D = TBD("open") [V]; }
verify Compare on A { verifies B; pass if C <= D; }
}
```

### `test_misses_value`

A test does not look at a value that its requirement compares.

fix: Capture it and use it in `pass if`.

Wrong:

```msysml
pkg P {
/// Source: letter.
req B "B-1" on A { require C <= D; }
abstract part A @tbd("item") { out attr C = TBD("open") [V]; out attr D = TBD("open") [V]; }
verify Compare on A { verifies B; pass if C <= 4.0 [V]; }
}
```

Right:

```msysml
pkg P {
/// Source: letter.
req B "B-1" on A { require C <= D; }
abstract part A @tbd("item") { out attr C = TBD("open") [V]; out attr D = TBD("open") [V]; }
verify Compare on A { verifies B; pass if C <= D; }
}
```

### `test_measures_other`

A test passes without a look at what the requirement asks for.

fix: Add it to `pass if`, or verify another requirement.

Wrong:

```msysml
pkg P {
req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] }
req Long "R-2" on Drone @rationale("letter") { require length <= 1.0 [m] }
verify Weigh on Drone { verifies Whole; pass if length <= 1.0 [m]; }
}
```

Right:

```msysml
pkg P {
req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] }
req Long "R-2" on Drone @rationale("letter") { require length <= 1.0 [m] }
verify Weigh on Drone { verifies Whole; pass if mass <= 5.0 [kg]; }
}
```

### `test_passes_too_easily`

A test passes beyond the limit of its requirement.

fix: Make the limit of the test as strict as that of the requirement.

Wrong:

```msysml
pkg P { req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] } verify Weigh on Drone { verifies Whole; pass if mass <= 5.5 [kg]; } }
```

Right:

```msysml
pkg P { req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] } verify Weigh on Drone { verifies Whole; pass if mass <= 5.0 [kg]; } }
```

### `test_without_verdict`

A test does not say when it passes.

fix: Add `pass if <value> <= <limit>;`.

Wrong:

```msysml
pkg P { req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] } verify Weigh on Drone { verifies Whole; } }
```

Right:

```msysml
pkg P { req Whole "R-1" on Drone @rationale("letter") { require mass <= 5.0 [kg] } verify Weigh on Drone { verifies Whole; pass if mass <= 5.0 [kg]; } }
```

## Open points

### `bad_tbd_marker`

A TBD has an unknown key or phase.

fix: The phases are `concept`, `preliminary`, `detailed` and `release`.

Wrong:

```msysml
pkg P { part A { attr m = TBD("open", by: someday) [kg] } }
```

Right:

```msysml
pkg P { part A { attr m = TBD("open", by: detailed) [kg] } }
```

### `bad_tbd_no_reason`

A TBD says no reason.

fix: Write why it is open: `TBD("supplier open")`.

Wrong:

```msysml
pkg P { part A { attr m = TBD("") [kg] } }
```

Right:

```msysml
pkg P { part A { attr m = TBD("not in the sheet") [kg] } }
```

### `bad_tbd_value_with_default`

A value is both open and given.

fix: Remove the number, or the TBD.

Wrong:

```msysml
pkg P { part A { attr m = TBD("open") [kg] default 2.0 } }
```

Right:

```msysml
pkg P { part A { attr m = TBD("open") [kg] } }
```

### `gap_no_reason`

Something is open and does not say why.

fix: Write the reason in the TBD.

Wrong:

```msysml
pkg P { part A { attr m = TBD("") [kg] } }
```

Right:

```msysml
pkg P { part A { attr m = TBD("not in the sheet") [kg] } }
```

### `tbd-overdue`

A TBD is due at or before the current phase.

fix: Put in the sourced value, or agree on a later phase.

## Safety and software

### `bad_asil_decomposition`

An ASIL decomposition adds up to less than its parent.

fix: Use a pair of ISO 26262-9 Table 1.

Wrong:

```msysml
pkg P { req G "G1" @safety_goal(asil: AsilD, safe_state: "Off") {} part A {} part B {} part S @independent(a, b) @asil_decompose(goal: G, left: a(AsilB), right: b(AsilA)) { part a : A; part b : B } }
```

Right:

```msysml
pkg P { req G "G1" @safety_goal(asil: AsilD, safe_state: "Off") {} part A {} part B {} part S @independent(a, b) @asil_decompose(goal: G, left: a(AsilB), right: b(AsilB)) { part a : A; part b : B } }
```

### `missing_asil_independence`

The parts of a decomposition are not said to be independent.

fix: Add `@independent(a, b)`, if the design really is.

Wrong:

```msysml
pkg P { req G "G1" @safety_goal(asil: AsilD, safe_state: "Off") {} part A {} part B {} part S @asil_decompose(goal: G, left: a(AsilB), right: b(AsilB)) { part a : A; part b : B } }
```

Right:

```msysml
pkg P { req G "G1" @safety_goal(asil: AsilD, safe_state: "Off") {} part A {} part B {} part S @independent(a, b) @asil_decompose(goal: G, left: a(AsilB), right: b(AsilB)) { part a : A; part b : B } }
```

### `bad_budget_role_dimension`

`@role` is on a value of another dimension.

fix: Use the unit of the role, or correct the role.

Wrong:

```msysml
pkg P { part A { attr m = 1.0 [W] @role(mass) } }
```

Right:

```msysml
pkg P { part A { attr m = 1.0 [kg] @role(mass) } }
```

### `missing-safe-state`

No state matches the `safe_state` of a safety goal.

fix: Add the state, or correct the name in `safe_state`.

### `missing_safe_state`

The same as `missing-safe-state`, as a note of `lint`.

fix: Add the state, or correct the name in `safe_state`.

### `E003`

Timing of software cannot be kept: a deadline or the load of a processor.

fix: Check `wcet`, `deadline`, `period` and `cores` against the source.

### `E004`

Data of an AI or QM partition reaches a high-ASIL partition without a guardrail.

fix: Put a guardrail partition in between, or give the receiver a fallback.

### `W001`

A safety-relevant partition is allocated to no compute node.

fix: Allocate it.

## Product lines

### `PL001`

A module is used nowhere.

fix: Use it in the core, a feature or a product, or remove it.

Wrong:

```msysml
pkg M (layer: modules) { module Spare {} } pkg C (layer: core) { core Base {} } pkg Pr (layer: products) { import C::*; product P (core: Base) {} }
```

Right:

```msysml
pkg M (layer: modules) { module Used {} } pkg C (layer: core) { import M::*; core Base { part u : Used } } pkg Pr (layer: products) { import C::*; product P (core: Base) {} }
```

### `PL002`

A feature adds no module.

fix: Add the parts and wiring that deliver it, or use `requires(..)`.

Wrong:

```msysml
pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1]) {} }
```

Right:

```msysml
pkg M (layer: modules) { module A {} } pkg C (layer: core) { core Base {} } pkg F (layer: features) { import M::*; import C::*; feature F1 (core: Base) { part a : A } } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1]) {} }
```

### `PL003`

Two part usages have the same name.

fix: Give each its own name, or redefine with `adapt`.

### `PL004`

Only some products have a part of their own.

fix: Make it a feature if more products need it.

### `PL005`

A product redefines a part of the core.

fix: Check that the change belongs to this product only.

### `PL006`

A variant module differs in nothing.

fix: State what differs, or use the module itself.

### `PL007`

A product selects a feature of another core.

fix: Select features of the product's core.

### `PL008`

Two products cannot be told apart.

fix: Merge them, or model what differs.

Wrong:

```msysml
pkg C (layer: core) { core Base {} } pkg Pr (layer: products) { import C::*; product P (core: Base) {} product Q (core: Base) {} }
```

Right:

```msysml
pkg C (layer: core) { core Base {} } pkg Pr (layer: products) { import C::*; product P (core: Base) {} }
```

### `pl_wrong_layer`

A definition is in the package of another layer.

fix: Move it to the package of its layer.

Wrong:

```msysml
pkg M (layer: modules) { product Bad {} }
```

Right:

```msysml
pkg M (layer: modules) { module Fine {} }
```

### `pl_core_part_not_module`

A part of a core is not a module.

fix: Declare it as `module` and use it as one.

Wrong:

```msysml
pkg M (layer: modules) { part NotMod {} } pkg C (layer: core) { import M::*; core Base { part x : NotMod } }
```

Right:

```msysml
pkg M (layer: modules) { module Mod {} } pkg C (layer: core) { import M::*; core Base { part x : Mod } }
```

### `pl_adapt_not_variant`

`adapt` uses a module that is not a variant of the part.

fix: Declare it `module X (variant_of: Base)`.

Wrong:

```msysml
pkg M (layer: modules) { module A {} module Unrelated {} } pkg C (layer: core) { import M::*; core Base { part a : A } } pkg Pr (layer: products) { import M::*; import C::*; product P (core: Base, adapt: { a = Unrelated }) {} }
```

Right:

```msysml
pkg M (layer: modules) { module A {} module Big (variant_of: A) {} } pkg C (layer: core) { import M::*; core Base { part a : A } } pkg Pr (layer: products) { import M::*; import C::*; product P (core: Base, adapt: { a = Big }) {} }
```

### `pl_connect_bad_inherited`

`core.` names something that the core does not have.

fix: Check the part and port names of the core, and declare `core:`.

Wrong:

```msysml
pkg M (layer: modules) { port Pt {} module A { port p : ~Pt } } pkg C (layer: core) { import M::*; core Base { part a : A } } pkg F (layer: features) { import M::*; import C::*; feature F1 (core: Base) { part a : A; connect core.nope.p -> a.p } }
```

Right:

```msysml
pkg M (layer: modules) { port Pt {} module S { port p : Pt } module A { port p : ~Pt } } pkg C (layer: core) { import M::*; core Base { part s : S } } pkg F (layer: features) { import M::*; import C::*; feature F1 (core: Base) { part a : A; connect core.s.p -> a.p } }
```

### `pl_feature_of_other_core`

A product selects a feature of another core.

fix: Select features of the product's core.

Wrong:

```msysml
pkg C (layer: core) { core Base {} core Other {} } pkg F (layer: features) { import C::*; feature F1 (core: Other) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1]) {} }
```

Right:

```msysml
pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1]) {} }
```

### `pl_requires_missing`

A product lacks a feature that another one requires.

fix: Add it to `features: [..]`.

Wrong:

```msysml
pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base) {} feature F2 (core: Base, requires: [F1]) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F2]) {} }
```

Right:

```msysml
pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base) {} feature F2 (core: Base, requires: [F1]) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1, F2]) {} }
```

### `pl_excludes_selected`

A product selects two features that exclude each other.

fix: Remove one.

Wrong:

```msysml
pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base, excludes: [F2]) {} feature F2 (core: Base) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1, F2]) {} }
```

Right:

```msysml
pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base, excludes: [F2]) {} feature F2 (core: Base) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1]) {} }
```

### `pl_requires_variant_base_selected`

A product selects a feature and its variant.

fix: Keep one of the two.

Wrong:

```msysml
pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base) {} feature F1v (variant_of: F1) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1, F1v]) {} }
```

Right:

```msysml
pkg C (layer: core) { core Base {} } pkg F (layer: features) { import C::*; feature F1 (core: Base) {} feature F1v (variant_of: F1) {} } pkg Pr (layer: products) { import C::*; import F::*; product P (core: Base, features: [F1v]) {} }
```

## Governance

### `frozen_package`

A frozen package differs from the baseline, or is not there.

fix: Put the change in another package.

### `unchecked_model`

A model crate has no `sysml_checks!` line, so `cargo test` does not check it.

fix: Add the line that the `fix:` names.

### `unused_allowance`

`allow(..)` names a finding that the model does not have.

fix: Remove the `allow(..)`.

### `emit_failed`

The model could not write itself as SysML.

fix: Make `cargo run --bin emit` of the crate succeed.

## Against a knowledge graph

### `R001`

An entity of the knowledge graph is not in the model.

fix: Model it, or note why it is left out.

### `R002`

The model uses another name than the canonical one.

fix: Use the canonical name.

### `R003`

Parts or requirements cite no source.

fix: Write the source above them.

### `R004`

A conflict of the sources is not recorded in the model.

fix: Record it as a TBD that cites both passages.

### `R005`

A source document changed or is missing.

fix: Extract the graph again and check the affected elements.

## Network

### `net_syntax`

The `net` block cannot be read.

fix: See "A network" in `docs/MSYSML.md`.

### `net_shared_port`

One port is used by two links.

fix: Give each link its own port.

### `net_mac_clash`

Two ports of a broadcast domain have the same MAC address.

fix: Give each its own.

### `net_ip_clash`

Two ports of a broadcast domain have the same IP address.

fix: Give each its own.

### `net_l2_loop`

A layer-2 loop has no loop protection.

fix: Remove a link, or split the VLANs.

### `net_vlan_mismatch`

A stream arrives in a VLAN that the port discards.

fix: Use the same VLAN on both ends.

### `net_link_overload`

A port has more to send than it can: its queues grow without bound.

fix: Send less, or use a faster link.

### `net_coherent_burst_backlog`

Bursts that arrive together build a queue.

fix: Shift the senders, or give the port more buffer.

### `net_buffer_overflow_risk`

A queue or shared buffer can overflow.

fix: Give more buffer, or shape the traffic.

### `net_management_overload`

gPTP and management take too much of a switch processor.

fix: Send less often, or use a stronger processor.

### `net_processor_overload`

Receiving and processing take too much of a processor.

fix: Lower the load, or use a stronger processor.

## Wrappers

### `audit`

A finding of the SysML validator, which has no code of its own.

fix: Follow the message; it is often a missing import or a wrong kind.

### `lint`

A finding of `lint`; its own code stands in brackets in the message.

fix: Explain the code in the brackets.

### `product_audit`

A product of a product line fails the audit.

fix: Follow the message, which names the product.
