//! What the compiled program computes is what the model says: units, time, events, defaults.
// The expected numbers come from other functions than the ones under test.
#![allow(clippy::disallowed_methods)]

use sysml_micro::{CompiledWasm, MicroSession, WasmRunner};

struct Sim {
    vm: WasmRunner,
    compiled: CompiledWasm,
}

impl Sim {
    fn new(src: &str) -> Self {
        let mut session = MicroSession::new();
        let report = session.apply_patch(src, false);
        assert!(report.ok, "{:#?}", report.diagnostics);
        Self::of(session.emit_wasm())
    }

    fn of_sysml(text: &str) -> Self {
        let model = sysml_lift::lift_sysml_source("m.sysml", text).model;
        Self::of(sysml_micro::compile_ir_to_wasm(&model))
    }

    fn of(compiled: CompiledWasm) -> Self {
        sysml_micro::validate_wasm_bytes(&compiled.bytes).expect("valid");
        let mut vm = WasmRunner::new(&compiled.bytes, 100_000_000).expect("starts");
        vm.call_void("init_defaults").unwrap();
        Sim { vm, compiled }
    }

    fn offset(&self, key: &str) -> u32 {
        let layout = &self.compiled.layout;
        let found = layout.attrs.get(key).or(layout.instances.get(key));
        *found.unwrap_or_else(|| panic!("no `{key}` in {layout:#?}"))
    }

    fn get(&self, key: &str) -> f64 {
        self.vm.read_f64(self.offset(key)).unwrap()
    }

    fn set(&mut self, key: &str, value: f64) {
        self.vm.write_f64(self.offset(key), value).unwrap();
    }

    fn is_near(&self, key: &str, expected: f64) {
        let got = self.get(key);
        assert!(
            (got - expected).abs() < 1e-6 * expected.abs().max(1.0),
            "{key} = {got}, not {expected}"
        );
    }

    fn state(&self, machine: &str) -> &str {
        let layout = &self.compiled.layout;
        let now = self.vm.read_i32(layout.states[machine]).unwrap();
        let of_id = layout.state_modes[machine]
            .iter()
            .find(|(_, id)| **id == now);
        of_id.expect("a mode").0
    }

    fn steps(&mut self, n: usize, dt: f64) {
        for _ in 0..n {
            self.vm.call_f64_void("rk4_step", dt).unwrap();
        }
    }

    fn event(&mut self, machine: &str, event: &str) {
        let id = self.compiled.layout.events[event];
        let step = format!("step_state_{machine}");
        self.vm.call_i32_i32(&step, id).unwrap();
    }

    fn calc(&mut self, name: &str, args: &[f64]) -> f64 {
        self.vm.call_f64_n(&format!("calc_{name}"), args).unwrap()
    }

    fn holds(&mut self, requirement: &str) -> bool {
        self.vm.call_i32(&format!("req_{requirement}")).unwrap() == 1
    }
}

#[test]
fn a_sum_is_in_one_unit() {
    let mut sim = Sim::new(
        "pkg P {
          calc total(a: kg, b: g) -> kg { a + b }
          calc less(a: kg, b: g) -> g { a - b }
          calc more(a: kg, b: g) -> kg { if a > b then a else b }
          calc top(a: kg, b: g) -> kg { max(a, b) }
          calc twice(a: g) -> kg { total(a, a) }
          calc literal(a: kg) -> kg { a + 500.0 [g] }
          calc slope(a: 1) -> 1 { a * sin(30.0 [°]) }
        }",
    );
    assert_eq!(sim.calc("total", &[1.0, 500.0]), 1.5);
    assert_eq!(sim.calc("less", &[1.0, 400.0]), 600.0);
    assert_eq!(sim.calc("more", &[1.0, 500.0]), 1.0);
    assert_eq!(sim.calc("more", &[1.0, 1500.0]), 1.5);
    assert_eq!(sim.calc("top", &[1.0, 1500.0]), 1.5);
    assert_eq!(sim.calc("twice", &[500.0]), 1.0);
    assert_eq!(sim.calc("literal", &[1.0]), 1.5);
    assert!((sim.calc("slope", &[2.0]) - 1.0).abs() < 1e-9);
}

#[test]
fn a_requirement_compares_in_one_unit() {
    let model = |limit: &str| {
        format!(
            "pkg P {{ part S {{ attr m = 1.0 [kg] }}
              req Light \"R1\" on S {{ attr actual = 0.0 [g]; attr limit = {limit} [g]; require actual <= limit }}
              part T {{ part s : S; satisfy Light id: \"R1\" by s (bind actual = s.m) }} }}"
        )
    };
    assert!(!Sim::new(&model("500.0")).holds("Light"));
    assert!(Sim::new(&model("1500.0")).holds("Light"));
}

#[test]
fn an_action_and_a_guard_convert_too() {
    let mut sim = Sim::new(
        "pkg P { item Go {}
          part S { attr m = 1.0 [kg]; attr spare = 700.0 [g] }
          action Fill(s: &mut S) { s.m = s.spare }
          state Mode on S { initial A; mode A; mode B entry: Fill
            on Go from A -> B when m > spare } }",
    );
    sim.event("Mode", "Go");
    assert_eq!(sim.state("Mode"), "B");
    assert_eq!(sim.get("S::m"), 0.7);
}

#[test]
fn a_law_converts_its_inputs_and_its_rate() {
    // 2 g/s into one tank that counts grams, and from a flow that is written in kg/s to another.
    let mut sim = Sim::new(
        "pkg P { part Tank { attr m = 100.0 [g]; attr inflow = 0.002 [kg/s]; attr n = 1.0 [kg] }
          calc one(inflow: kg/s) -> kg/s (rate_of: Tank::m) { inflow }
          calc two(inflow: g/s) -> kg/s (rate_of: Tank::n) { inflow } }",
    );
    sim.steps(100, 0.1);
    sim.is_near("Tank::m", 120.0);
    sim.is_near("Tank::n", 1.02);
}

const TIMER: &str = "pkg P { item Press {}
  part Lamp { attr lit = 0.0 [1]; attr used = 0.0 [1] }
  action On(l: &mut Lamp) { l.lit = 1.0 }
  action Off(l: &mut Lamp) { l.lit = 0.0 }
  action Count(l: &mut Lamp) { l.used = l.used + 1.0 }
  state Light on Lamp { initial Dark
    mode Dark
    mode Lit entry: On exit: Off
    on Press from Dark -> Lit
    after 0.025 [min] from Lit -> Dark effect: Count } }";

#[test]
fn a_time_ends_a_state() {
    let mut sim = Sim::new(TIMER);
    sim.steps(100, 0.1);
    assert_eq!(sim.state("Light"), "Dark");
    sim.event("Light", "Press");
    sim.steps(14, 0.1);
    assert_eq!((sim.state("Light"), sim.get("Lamp::lit")), ("Lit", 1.0));
    sim.steps(1, 0.1);
    assert_eq!((sim.state("Light"), sim.get("Lamp::lit")), ("Dark", 0.0));
    assert_eq!(sim.get("Lamp::used"), 1.0);
    // The time starts again with each entry.
    sim.event("Light", "Press");
    sim.steps(14, 0.1);
    assert_eq!(sim.state("Light"), "Lit");
}

#[test]
fn a_condition_ends_a_state() {
    let mut sim = Sim::new(
        "pkg P { part Tank { attr level = 0.0 [m]; attr inflow = 1.0 [m/s] }
          calc fill(inflow: m/s) -> m/s (rate_of: Tank::level) { inflow }
          action Close(t: &mut Tank) { t.inflow = 0.0 }
          state Valve on Tank { initial Open; mode Open; mode Closed entry: Close
            when level >= 2.0 [m] from Open -> Closed } }",
    );
    sim.steps(10, 0.1);
    assert_eq!(sim.state("Valve"), "Open");
    sim.steps(40, 0.1);
    assert_eq!(sim.state("Valve"), "Closed");
    assert!((sim.get("Tank::level") - 2.0).abs() <= 0.1 + 1e-9);
}

/// The steps of many at once go through the states as single steps do.
#[test]
fn run_steps_moves_the_states_as_well() {
    let mut session = MicroSession::new();
    assert!(session.apply_patch(TIMER, false).ok);
    let compiled = session.emit_wasm();
    assert!(compiled.layout.exports.contains(&"run_steps".to_string()));
    let mut sim = Sim::new(&TIMER.replace("initial Dark", "initial Lit"));
    // The entry action of the first state has run.
    assert_eq!((sim.state("Light"), sim.get("Lamp::lit")), ("Lit", 1.0));
    sim.steps(20, 0.1);
    assert_eq!((sim.state("Light"), sim.get("Lamp::lit")), ("Dark", 0.0));
}

#[test]
fn the_do_action_of_a_state_runs_at_every_step() {
    let src = "pkg P { part C { attr n = 0.0 [1] }
      action Count(c: &mut C) { c.n = c.n + 1.0 }
      state S on C { initial A; mode A do: Count; mode B; after 0.45 [s] from A -> B } }";
    let mut sim = Sim::new(src);
    sim.steps(10, 0.1);
    assert_eq!((sim.state("S"), sim.get("C::n")), ("B", 4.0));
}

#[test]
fn a_guard_reads_the_event() {
    let mut sim = Sim::new(
        "pkg P { item Reading { attr level = 0.0 [mm] } part T { attr full = 0.0 [1] }
          state S on T { initial Low; mode Low; mode High
            on Reading from Low -> High when event.level > 0.5 [m] } }",
    );
    sim.set("Reading::level", 400.0);
    sim.event("S", "Reading");
    assert_eq!(sim.state("S"), "Low");
    sim.set("Reading::level", 600.0);
    sim.event("S", "Reading");
    assert_eq!(sim.state("S"), "High");
}

/// A value that is no plain number was once taken as 0.
#[test]
fn a_default_value_can_be_negative_or_a_formula() {
    let mut sim = Sim::new(
        "pkg P {
          part Cell { attr u = 4.0 [V]; attr i = 2.0 [A]; attr t = -5.0 [K]; attr p = u * i [kW] }
          part Pack { part cell : Cell; attr total = cell.p * 3.0 [W] }
          req Cold \"R1\" on Pack { attr limit = 2.0 * 10.0 [W]; attr actual = 0.0 [W]; require actual <= limit }
          part Best :> Pack { satisfy Cold id: \"R1\" (bind actual = total) } }",
    );
    assert_eq!(sim.get("Cell::t"), -5.0);
    sim.is_near("Cell::p", 0.008);
    sim.is_near("Pack::total", 24.0);
    assert!(!sim.holds("Cold"));
    // It follows what it is computed from.
    sim.set("Cell::u", 3.0);
    assert!(sim.holds("Cold"));
    sim.steps(1, 0.1);
    sim.is_near("Pack::total", 18.0);
}

/// Two parts of one kind are two parts: each follows the law with its own values.
#[test]
fn a_law_holds_for_each_part_of_the_kind() {
    let mut sim = Sim::new(
        "pkg P { part Tank { attr m = 0.0 [kg]; attr inflow = 1.0 [kg/s] }
          calc fill(inflow: kg/s) -> kg/s (rate_of: Tank::m) { inflow }
          part Big :> Tank { attr :>> inflow = 5.0 [kg/s] }
          part Yard { part left : Tank; part right : Tank; part big : Big } }",
    );
    sim.set("Yard::left::inflow", 2.0);
    sim.steps(10, 0.1);
    sim.is_near("Tank::m", 1.0);
    sim.is_near("Yard::left::m", 2.0);
    sim.is_near("Yard::right::m", 1.0);
    sim.is_near("Big::m", 5.0);
}

#[test]
fn a_requirement_is_judged_for_each_part_that_satisfies_it() {
    let mut sim = Sim::new(
        "pkg P { part S { attr m = 1.0 [kg] }
          req Light \"R1\" on S { attr actual = 0.0 [kg]; attr limit = 2.0 [kg]; require actual <= limit }
          part T { part a : S; part b : S
            satisfy Light id: \"R1\" by a (bind actual = a.m)
            satisfy Light id: \"R1\" by b (bind actual = b.m) } }",
    );
    assert!(sim.holds("Light"));
    for part in ["T::a::m", "T::b::m"] {
        sim.set(part, 3.0);
        assert!(!sim.holds("Light"), "{part}");
        sim.set(part, 1.0);
    }
}

#[test]
fn a_total_is_the_sum_of_the_parts() {
    let model = |mass: &str| {
        format!(
            "pkg P {{ part Cell {{ attr m = {mass} [g] @role(mass) }}
              part Case {{ attr m = 1.0 [kg] @role(mass) }}
              part Pack {{ part case : Case; part a : Cell; part b : Cell }}
              req Light \"R1\" on Pack {{ attr actual = 0.0 [kg]; attr limit = 2.0 [kg]; require actual <= limit }}
              part Best :> Pack {{ satisfy Light id: \"R1\" (bind actual = budget(mass)) }} }}"
        )
    };
    assert!(Sim::new(&model("400.0")).holds("Light"));
    assert!(!Sim::new(&model("600.0")).holds("Light"));
}

#[test]
fn definitions_of_one_name_have_their_own_values() {
    let mut sim = Sim::new(
        "pkg Left { part Motor { attr power = 1.0 [W]; attr ramp = 1.0 [W/s] }
           calc rise(ramp: W/s) -> W/s (rate_of: Motor::power) { ramp } }
         pkg Right { part Motor { attr power = 7.0 [W] } }",
    );
    sim.steps(10, 0.1);
    sim.is_near("Left::Motor::power", 2.0);
    sim.is_near("Right::Motor::power", 7.0);
}

/// What the program cannot compute is said, and is no number.
#[test]
fn a_total_that_nobody_knows_is_not_zero() {
    for many in ["1..*", "1..4"] {
        let src = &format!("pkg P {{ part Cell {{ attr m = 1.0 [kg] @role(mass) }}
      part Pack {{ part cells : Cell[{many}] }}
      req Light \"R1\" on Pack {{ attr actual = 0.0 [kg]; attr limit = 9.0 [kg]; require actual <= limit }}
      part Best :> Pack {{ satisfy Light id: \"R1\" (bind actual = budget(mass)) }} }}");
        let mut session = MicroSession::new();
        let report = session.apply_patch(src, false);
        let warning = report
            .diagnostics
            .iter()
            .find(|d| d.code == "not_simulated");
        assert!(
            warning.is_some_and(|d| d.problem.contains("cells")),
            "{report:#?}"
        );
        assert!(!Sim::new(src).holds("Light"));
    }
}

/// A patch of an action takes the place of the action in the simulation as well.
#[test]
fn a_patched_action_is_the_one_that_runs() {
    let mut session = MicroSession::new();
    let first = "pkg P { item Go {} part S { attr n = 0.0 [1] }
      action Mark(s: &mut S) { s.n = 1.0 }
      state M on S { initial A; mode A; mode B entry: Mark; on Go from A -> B } }";
    assert!(session.apply_patch(first, false).ok);
    let patch = "in pkg P { action Mark(s: &mut S) { s.n = 2.0 } }";
    assert!(session.apply_patch(patch, false).ok);
    let compiled = session.emit_wasm();
    let mut vm = WasmRunner::new(&compiled.bytes, 1_000_000).unwrap();
    vm.call_void("init_defaults").unwrap();
    vm.call_i32_i32("step_state_M", 1).unwrap();
    assert_eq!(vm.read_f64(compiled.layout.attrs["S::n"]).unwrap(), 2.0);
}

/// A `when` on the next line begins the next transition; it is no condition of the one before.
#[test]
fn transitions_can_stand_in_any_order() {
    let model = "pkg P { item Go {}
        part Box { attr level = 0.0 [1]; attr full = 1.0 [1] }
        state M on Box { initial A; mode A; mode B; mode C
            on Go from A -> B
                when level <= full
            on Go from B -> A
            when level >= full from B -> C
        } }";
    let mut sim = Sim::new(model);
    sim.set("Box::level", 2.0);
    sim.event("M", "Go");
    assert_eq!(
        sim.state("M"),
        "A",
        "the condition on the line below holds back `Go`"
    );
    sim.set("Box::level", 0.5);
    sim.event("M", "Go");
    assert_eq!(sim.state("M"), "B");
    sim.set("Box::level", 1.0);
    sim.steps(1, 0.1);
    assert_eq!(sim.state("M"), "C");
}

/// SysML text has the effect of a transition as an action of its own; it runs as well.
#[test]
fn an_effect_declared_in_the_transition_runs() {
    let mut session = MicroSession::new();
    let report = session.apply_patch(
        "pkg P { item Go {}
        part Box { attr count = 0.0 [1] }
        action Count(b: &mut Box) { b.count = b.count + 1.0 }
        state M on Box { initial A; mode A; on Go from A -> A effect: Count } }",
        false,
    );
    assert!(report.ok, "{:#?}", report.diagnostics);
    let as_text = session.sysml_model();
    let compiled = sysml_micro::compile_ir_to_wasm(&as_text);
    let vm = WasmRunner::new(&compiled.bytes, 1_000_000).unwrap();
    let mut sim = Sim { vm, compiled };
    sim.vm.call_void("init_defaults").unwrap();
    sim.event("M", "Go");
    sim.is_near("Box::count", 1.0);
}

/// A heater of 1 K/s with an action, in SysML, that takes `steps` while it warms.
fn with_steps(steps: &str) -> Sim {
    Sim::of_sysml(&format!(
        "package P {{
    part def H {{ attribute temp : Real = 300.0; attribute peak : Real = 0.0; attribute low : Real = 0.0;
        exhibit state mode : M; }}
    calc def warm {{ @RateOf {{ feature = \"H::temp\"; }} in h : H; return result : Real = 1.0; }}
    metadata def RateOf {{ attribute feature : String; }}
    action def Watch {{ inout h : H; {steps} }}
    state def M {{ ref part target : H; entry; then on;
        state on {{ do action watch : Watch {{ inout h = target; }} }} }}
}}"
    ))
}

#[test]
fn an_if_in_an_action_runs() {
    let mut sim = with_steps(
        "if h.temp > 305.0 { assign h.peak := h.temp; } else { assign h.low := h.temp; }",
    );
    assert!(
        sim.compiled.layout.problems.is_empty(),
        "{:?}",
        sim.compiled.layout.problems
    );
    sim.steps(5, 1.0);
    assert_eq!((sim.get("H::low"), sim.get("H::peak")), (305.0, 0.0));
    sim.steps(5, 1.0);
    assert_eq!((sim.get("H::low"), sim.get("H::peak")), (305.0, 310.0));
}

/// A limit on such a value must not hold only because nothing ever changed the value.
#[test]
fn what_a_step_that_is_not_simulated_can_change_is_no_number() {
    let mut sim = with_steps(
        "assign h.low := 1.0; attribute x : Real = 2.0; if h.temp > 0.0 { assign h.peak := x; }",
    );
    assert_eq!(sim.compiled.layout.problems.len(), 1);
    sim.steps(1, 1.0);
    assert_eq!(sim.get("H::low"), 1.0);
    assert!(sim.get("H::peak").is_nan());
}

fn problems(sim: &Sim) -> Vec<(&str, &str)> {
    let problems = sim.compiled.layout.problems.iter();
    problems
        .map(|p| (p.element.as_str(), p.problem.as_str()))
        .collect()
}

/// `first start` and `then done` say where the steps begin and end, and only there.
#[test]
fn the_begin_and_the_end_of_an_action_do_nothing() {
    let is_known = |steps: &str| {
        let mut sim = with_steps(steps);
        sim.steps(1, 1.0);
        let is_number = !sim.get("H::peak").is_nan();
        assert_eq!(is_number, problems(&sim).is_empty(), "{:?}", problems(&sim));
        is_number
    };
    let set = "then assign h.peak := 1.0;";
    assert!(is_known(&format!("first start; {set} then done;")));
    assert!(is_known(&format!("first start; {set}")));
    // An order that the simulation does not follow.
    assert!(!is_known(&format!("first other; {set} action other;")));
    assert!(!is_known(&format!(
        "assign h.low := 1.0; first start; {set}"
    )));
    assert!(!is_known(&format!("assign h.low := 1.0; then done; {set}")));
    let named = "action a : B; action other; ";
    assert!(!is_known(&format!("{named} {set} first a then done;")));
}

#[test]
fn a_step_that_is_only_a_name_changes_nothing() {
    let mut sim = with_steps("action warmUp { doc /* Slowly. */ } then assign h.peak := 1.0;");
    let named = "the step `warmUp` has only a name: it changes nothing";
    assert_eq!(problems(&sim), [("Watch", named)]);
    sim.steps(1, 1.0);
    assert_eq!(sim.get("H::peak"), 1.0);
    // This one does something, which is not simulated.
    let mut sim = with_steps("action warmUp : Watch; then assign h.peak := 1.0;");
    sim.steps(1, 1.0);
    assert!(sim.get("H::peak").is_nan());
}

/// A transition at a time of day, or to a state that is not there, never happens.
#[test]
fn a_transition_that_cannot_be_simulated_is_left_out() {
    let mut sim = Sim::of_sysml(
        "package P { item def Go;
    state def M { entry; then a;
        state a; state b;
        transition first a accept at 1.0 then b;
        transition first a accept Go then nowhere;
        transition first nowhere accept Go then b; } }",
    );
    let at = "`a` -> `b` is at a time of day";
    assert_eq!(problems(&sim), [("M", at)]);
    sim.steps(3, 1.0);
    sim.event("M", "Go");
    assert_eq!(sim.state("M"), "a");
}

/// A guard sees what the values are now, also those that are formulas.
#[test]
fn a_guard_reads_a_formula() {
    let mut sim = Sim::new(
        "pkg P { item Go {}
        part Box { attr count = 1.0 [1]; attr twice = count * 2.0 [1] }
        state M on Box { initial A; mode A; mode B; on Go from A -> B when target.twice > 5.0 } }",
    );
    sim.event("M", "Go");
    assert_eq!(sim.state("M"), "A");
    sim.set("Box::count", 3.0);
    sim.event("M", "Go");
    assert_eq!(sim.state("M"), "B");
}

/// Brackets can be empty, end with a comma, or stand in a unit.
#[test]
fn brackets_of_a_calculation_can_be_empty_or_nested() {
    let mut sim = Sim::new(
        "pkg P {
          calc one() -> 1 { 1.0 }
          calc half(a: 1,) -> 1 { a / 2.0 }
          calc heat(m: kg, dt: K, c: J/(kg*K)) -> J { c * m * dt }
        }",
    );
    assert_eq!(sim.calc("one", &[]), 1.0);
    assert_eq!(sim.calc("half", &[3.0]), 1.5);
    assert_eq!(sim.calc("heat", &[2.0, 10.0, 4186.0]), 83720.0);
}

type Comparison = fn(f64, f64) -> bool;

/// Each comparison, asked as it is and turned around; and what is infinite compares as nothing.
#[test]
fn conditions_have_their_truth_tables() {
    let ops: [(&str, Comparison); 6] = [
        ("<", |a, b| a < b),
        ("<=", |a, b| a <= b),
        (">", |a, b| a > b),
        (">=", |a, b| a >= b),
        ("==", |a, b| a == b),
        ("!=", |a, b| a != b),
    ];
    let pairs = [(1.0, 2.0), (2.0, 2.0), (3.0, 2.0)];
    for (op, is) in ops {
        let mut sim = Sim::new(&format!(
            "pkg P {{
              calc plain(a: 1, b: 1) -> 1 {{ if a {op} b then 1.0 else 0.0 }}
              calc turned(a: 1, b: 1) -> 1 {{ if not (a {op} b) then 1.0 else 0.0 }}
              calc broken(a: 1, b: 1) -> 1 {{ if a / b {op} 1.0 then 1.0 else 0.0 }}
            }}"
        ));
        for (a, b) in pairs {
            let expected = f64::from(u8::from(is(a, b)));
            assert_eq!(sim.calc("plain", &[a, b]), expected, "{a} {op} {b}");
            assert_eq!(
                sim.calc("turned", &[a, b]),
                1.0 - expected,
                "not {a} {op} {b}"
            );
        }
        assert_eq!(sim.calc("broken", &[1.0, 0.0]), 0.0, "1/0 {op} 1");
    }
    let mut sim = Sim::new(
        "pkg P {
          calc both(a: 1, b: 1) -> 1 { if a > 0.0 and b > 0.0 then 1.0 else 0.0 }
          calc either(a: 1, b: 1) -> 1 { if a > 0.0 or b > 0.0 then 1.0 else 0.0 }
          calc notBoth(a: 1, b: 1) -> 1 { if not (a > 0.0 and b > 0.0) then 1.0 else 0.0 }
          calc neither(a: 1, b: 1) -> 1 { if not (a > 0.0 or b > 0.0) then 1.0 else 0.0 }
          calc always(a: 1) -> 1 { if true then a else 0.0 }
          calc never(a: 1) -> 1 { if not true then 0.0 else a }
        }",
    );
    for (a, b, and, or) in [
        (0.0, 0.0, 0.0, 0.0),
        (1.0, 0.0, 0.0, 1.0),
        (0.0, 1.0, 0.0, 1.0),
        (1.0, 1.0, 1.0, 1.0),
    ] {
        assert_eq!(sim.calc("both", &[a, b]), and);
        assert_eq!(sim.calc("either", &[a, b]), or);
        assert_eq!(sim.calc("notBoth", &[a, b]), 1.0 - and);
        assert_eq!(sim.calc("neither", &[a, b]), 1.0 - or);
    }
    assert_eq!(sim.calc("always", &[7.0]), 7.0);
    assert_eq!(sim.calc("never", &[7.0]), 7.0);
}

/// The result of a function is in the unit that the checker says it has.
#[test]
fn a_function_keeps_its_units() {
    let mut sim = Sim::new(
        "pkg P {
          calc size(a: °) -> ° { abs(a) }
          calc near(a: 1) -> 1 { nearest(a) }
          calc side(a: mm^2) -> mm { sqrt(a) }
          calc square(a: mm) -> mm^2 { pow(a, 2.0) }
          calc down(a: 1) -> 1 { -(sin(a)) }
          calc beside(a: g, b: 1) -> g { if b > 0.0 then 5.0 [g] else a }
        }",
    );
    assert_eq!(sim.calc("size", &[-30.0]), 30.0);
    assert_eq!(sim.calc("near", &[2.5]), 2.0);
    assert_eq!(sim.calc("near", &[3.5]), 4.0);
    assert_eq!(sim.calc("side", &[4.0]), 2.0);
    assert_eq!(sim.calc("square", &[3.0]), 9.0);
    assert!((sim.calc("down", &[1.0]) + 1.0_f64.sin()).abs() < 1e-9);
    assert_eq!(sim.calc("beside", &[2.0, 0.0]), 2.0);
}

/// Values are computed after those that they read, wherever in the formula these stand.
#[test]
fn a_formula_is_computed_after_what_it_reads() {
    let mut sim = Sim::new(
        "pkg P { part S {
          attr a = -z [kg]
          attr b = if one > 0.0 then z else y [kg]
          attr c = max(y, z) [kg]
          attr one = zero + 1.0 [1]
          attr y = zz * 1.0 [kg]
          attr z = zz * 2.0 [kg]
          attr zero = 0.0 [1]
          attr zz = 3.0 [kg] } }",
    );
    let now = |sim: &Sim| ["S::a", "S::b", "S::c"].map(|key| sim.get(key));
    assert_eq!(now(&sim), [-6.0, 6.0, 6.0]);
    sim.set("S::zz", 5.0);
    sim.steps(1, 0.1);
    assert_eq!(now(&sim), [-10.0, 10.0, 10.0]);
}

/// `motor.power` is that of the motor, also where the part itself has a `power`.
#[test]
fn a_path_is_not_its_last_name() {
    let sim = Sim::new(
        "pkg P { part Motor { attr power = 5.0 [W] }
          part Car { attr power = 100.0 [W]; part motor : Motor; attr all = motor.power + power [W] } }",
    );
    assert_eq!(sim.get("Car::all"), 105.0);
}

/// Three wheels weigh three times as much; only the values with the role count, and only those there are.
#[test]
fn a_total_counts_each_part_as_often_as_it_is_there() {
    let mut sim = Sim::new(
        "pkg P { part Bolt { attr mass = 2.0 [kg] @role(mass); attr length = 50.0 [mm] }
          part Wheel { part bolts : Bolt[5]; attr width = 7.0 [mm]; attr spare = TBD(\"later\") [kg] }
          part Car { part wheels : Wheel[3]; satisfy Light id: \"R\" (bind total = budget(mass)) }
          req Light \"R\" { attr total = 0.0 [kg]; attr limit = 30.0 [kg]; require total <= limit } }",
    );
    assert!(sim.holds("Light"), "3 * 5 * 2 kg");
    sim.set("Bolt::mass", 2.001);
    assert!(!sim.holds("Light"));
    sim.set("Bolt::mass", 1.0);
    assert!(sim.holds("Light"));
}

/// A part that only adds to what it inherits has the same values; one that changes any has its own.
#[test]
fn a_part_shares_what_it_does_not_change() {
    let sim = Sim::new(
        "pkg P {
          part Big :> Motor { attr extra = 1.0 [kg]; part cap : Lid }
          part Strong :> Motor { attr :>> power = 9.0 [W] }
          part Other :> Motor { part :>> shaft : Steel }
          part Lid {}
          part Rod {}
          part Steel :> Rod {}
          part Motor { attr power = 5.0 [W]; attr speed = 3.0 [1]; part shaft : Rod } }",
    );
    let has = |key: &str| sim.compiled.layout.attrs.contains_key(key);
    assert!(has("Motor::power") && has("Big::extra"));
    assert!(!has("Big::power") && !has("Big::speed"));
    assert!(has("Strong::power") && has("Strong::speed"));
    assert!(has("Other::power"));
}

/// The one that is written first, and what it specializes after it, are still one.
#[test]
fn a_shared_value_is_there_once() {
    let mut sim = Sim::new(
        "pkg P { item Go {}
          part Big :> Motor { attr extra = 1.0 [kg] }
          part Motor { attr power = 5.0 [W] }
          part Car { part m : Big; attr used = m.power [W] } }",
    );
    sim.set("Motor::power", 8.0);
    sim.steps(1, 0.1);
    assert_eq!(sim.get("Car::used"), 8.0);
}

/// Only the kind of motor that the car has runs, not the plain one that it specializes.
#[test]
fn a_kind_that_no_part_is_does_not_run() {
    let sim = Sim::new(
        "pkg P { item Go {}
          part Motor { attr power = 5.0 [W] }
          part Big :> Motor { attr :>> power = 9.0 [W] }
          part Car { part m : Big }
          action Stop(m: &mut Motor) { m.power = 0.0 }
          state Run on Motor { initial A; mode A; mode B entry: Stop; on Go from A -> B } }",
    );
    let machines: Vec<_> = sim.compiled.layout.states.keys().collect();
    assert_eq!(machines, ["Run"]);
    let mut sim = sim;
    sim.event("Run", "Go");
    assert_eq!((sim.get("Big::power"), sim.get("Motor::power")), (0.0, 5.0));
}

/// The place of a part leads to its values where it is the only one of its kind.
#[test]
fn a_value_is_found_by_its_place() {
    let sim = Sim::new(
        "pkg P { part Motor { attr power = 5.0 [W] }
          part Pump { attr flow = 1.0 [1] }
          part Car { part m : Motor; part left : Pump; part right : Pump } }",
    );
    let place = |key: &str| sim.compiled.layout.by_place.get(key).map(String::as_str);
    assert_eq!(place("Car::m::power"), Some("Motor::power"));
    assert_eq!(place("Car::left::flow"), None);
    assert_eq!(sim.get("Car::left::flow"), 1.0);
}

/// What the model leaves open is told; what only the library leaves open is not.
#[test]
fn an_open_value_of_the_model_is_told() {
    let sim = Sim::of_sysml(
        "package P { private import ScalarValues::*;
          part def Motor { attribute power : Real; attribute name : String = \"M1\"; attribute isOn : Boolean = true; }
          part def Big :> Motor { attribute size : Real; }
          item def Fuel { attribute heat : Real; } }",
    );
    let layout = &sim.compiled.layout;
    assert_eq!(layout.no_value, ["Motor::power", "Big::size"]);
    assert!(layout.attrs.contains_key("Fuel::heat"));
    assert!(layout.problems.is_empty(), "{:?}", layout.problems);
    assert_eq!(sim.get("Motor::isOn"), 1.0);
}

/// A formula with a text in it, or with a name that is nowhere, is no number, and that is said.
#[test]
fn what_cannot_be_computed_is_no_number() {
    let sim = Sim::of_sysml(
        "package P { private import ScalarValues::*;
          part def Motor { attribute label : String = \"M1\"; attribute twice : Real = label * 2.0;
            attribute gone : Real = nowhere + 1.0; attribute isBig : Boolean = 3.0 > 2.0;
            attribute called : Real = 1.0 + mystery(2.0, 3.0); } }",
    );
    assert!(sim.get("Motor::twice").is_nan() && sim.get("Motor::gone").is_nan());
    assert_eq!(sim.get("Motor::isBig"), 1.0);
    assert!(sim.get("Motor::called").is_nan());
    let said = problems(&sim);
    assert!(
        said.contains(&("Motor::called", "`mystery` is not in the model")),
        "{said:?}"
    );
    assert!(
        said.contains(&("Motor::twice", "`label` is no number")),
        "{said:?}"
    );
    assert!(
        said.contains(&("Motor::gone", "`nowhere` has no value")),
        "{said:?}"
    );
}

#[test]
fn a_program_gets_its_whole_budget_again() {
    let sim = Sim::new("pkg P { part S { attr a = 1.0 [1] } }");
    let mut vm = WasmRunner::new(&sim.compiled.bytes, 10_000).unwrap();
    vm.call_void("init_defaults").unwrap();
    let used = vm.fuel_consumed();
    assert!(used > 0 && vm.fuel_remaining() == 10_000 - used);
    vm.refuel().unwrap();
    assert_eq!((vm.fuel_remaining(), vm.fuel_consumed()), (10_000, used));
    assert!(vm.has_func("init_defaults") && !vm.has_func("nothing"));
}

/// A value that the user left open is asked for; one of a library part that nobody uses is not.
#[test]
fn only_the_open_values_of_the_user_are_asked_for() {
    let sim = Sim::new("use std; pkg P { part Pack :> BatteryPack { attr own : Real [W] } }");
    let layout = &sim.compiled.layout;
    assert_eq!(layout.no_value, ["Pack::own"], "{layout:#?}");
    assert!(layout.attrs.contains_key("Pack::own"), "{layout:#?}");
}

/// A plain number has the unit of what it stands beside, also where units have no dimension.
#[test]
fn a_plain_number_beside_an_angle_is_in_degrees() {
    let sim = Sim::new(
        "pkg P { part A { attr turn = 30.0 [°]; attr more = turn + 5.0 [°]
          attr less = 90.0 - turn [°]; attr most = max(turn, 45.0) [°] } }",
    );
    sim.is_near("A::more", 35.0);
    sim.is_near("A::less", 60.0);
    sim.is_near("A::most", 45.0);
}

/// `sqrt` of a mass has no unit with a name; the number in it is in base units.
#[test]
fn a_root_without_a_unit_is_in_base_units() {
    let sim = Sim::new(
        "pkg P { part A { attr m = 4000.0 [g]; attr again = sqrt(m) * sqrt(m) [kg]
          attr half = pow(m, 0.5) * pow(m, 0.5) [kg]
          attr side = sqrt(m * m) [kg]; attr square = pow(m, 2.0) [kg*kg]
          attr area = sqrt(pow(m, 2.0)) + m [kg] } }",
    );
    sim.is_near("A::again", 4.0);
    sim.is_near("A::half", 4.0);
    sim.is_near("A::side", 4.0);
    sim.is_near("A::square", 16.0);
    sim.is_near("A::area", 8.0);
}
