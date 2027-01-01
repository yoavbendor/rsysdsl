//! `skipped_steps`: an event that takes a run past steps of its ordinary course.
//!
//! A water level that is too high while a machine fills must drain it. A model that sends the run to the
//! ordinary `draining` state says more: the run then goes on to `rinsing` and ends in `finished`, as if it had
//! washed. Every state and transition of such a model looks right on its own; only the run is wrong.
//!
//! The same is true when the run first goes to a state of its own, `flooded`, and from there on to `draining`.

use super::*;
use sysml_ir::{StateUsage, Transition};

/// What a state machine and a state with states inside have in common.
struct Machine<'a> {
    /// `Cycle`, or `Cycle.washing` for the states inside `washing`.
    path: String,
    initial: Option<&'a str>,
    is_parallel: bool,
    states: &'a [StateUsage],
    transitions: &'a [Transition],
}

impl<'a> Machine<'a> {
    fn of(m: &'a StateDef) -> Self {
        Self {
            path: m.name.clone(),
            initial: m.initial_state.as_deref(),
            is_parallel: m.is_parallel,
            states: &m.states,
            transitions: &m.transitions,
        }
    }

    fn inside(&self, s: &'a StateUsage) -> Self {
        Self {
            path: format!("{}.{}", self.path, s.name),
            initial: s.initial_state.as_deref(),
            is_parallel: s.is_parallel,
            states: &s.states,
            transitions: &s.transitions,
        }
    }
}

/// One state machine, as the ways a run can take through it.
struct Runs<'a> {
    initial: &'a str,
    states: Vec<&'a str>,
    ways: Vec<Way<'a>>,
}

#[derive(Clone, PartialEq)]
struct Way<'a> {
    from: &'a str,
    event: String,
    to: &'a str,
}

impl<'a> Way<'a> {
    fn of(t: &'a Transition) -> Self {
        Self {
            from: bare(&t.source),
            event: t.trigger_text().unwrap_or_else(|| "completion".into()),
            to: bare(&t.target),
        }
    }

    fn same_jump(&self, other: &Way<'_>) -> bool {
        self.event == other.event && self.to == other.to
    }
}

/// A jump, and the states of its own that a run passes before it is back in the ordinary course.
struct Skip<'a> {
    jump: &'a Way<'a>,
    /// Empty when the jump goes straight there.
    detour: Vec<&'a str>,
    back_at: &'a str,
    skipped: Vec<&'a str>,
}

impl<'a> Runs<'a> {
    /// `None` without a known start, and for regions that are active together: they have no one course.
    fn of(machine: &Machine<'a>) -> Option<Self> {
        let states: Vec<_> = machine.states.iter().map(|s| s.name.as_str()).collect();
        let initial = machine.initial?;
        let known = states.contains(&initial) && !machine.is_parallel;
        known.then(|| Self {
            initial,
            states,
            ways: machine.transitions.iter().map(Way::of).collect(),
        })
    }

    /// The states a run reaches from `start` (which counts) over the ways `open` lets through, never entering
    /// `closed`.
    fn reach(
        &self,
        start: &'a str,
        closed: Option<&str>,
        open: impl Fn(&Way<'a>) -> bool,
    ) -> BTreeSet<&'a str> {
        let mut reached = BTreeSet::from([start]);
        let mut next = vec![start];
        while let Some(at) = next.pop() {
            for way in self.ways.iter().filter(|w| w.from == at && open(w)) {
                if Some(way.to) != closed && reached.insert(way.to) {
                    next.push(way.to);
                }
            }
        }
        reached
    }

    /// A run ends where no transition leads on, or when it is back at the start.
    fn is_end(&self, state: &str) -> bool {
        state == self.initial || !self.ways.iter().any(|w| w.from == state && w.to != state)
    }

    /// Another transition on the same event leads elsewhere: a choice (dry or not), not an interruption.
    fn is_choice(&self, jump: &Way<'a>) -> bool {
        let same = |w: &&Way<'_>| w.from == jump.from && w.event == jump.event;
        self.ways.iter().filter(same).any(|w| w.to != jump.to)
    }

    /// The steps that `jump` leaves out. Without that event, every run passes `jump.from`, then the step, then
    /// `jump.to`, in this order; with it the run gets to `jump.to` and never comes back to the step.
    fn skipped_by(&self, jump: &Way<'a>) -> Vec<&'a str> {
        if jump.to == self.initial || jump.to == jump.from || self.is_choice(jump) {
            return Vec::new();
        }
        let ordinary = |w: &Way<'a>| !w.same_jump(jump);
        self.steps_between(jump.from, jump.to, ordinary)
    }

    /// The steps that every run over the `ordinary` ways does after `from` and before `to`, and that a run
    /// which gets to `to` without them never comes back to.
    fn steps_between(
        &self,
        from: &'a str,
        to: &'a str,
        ordinary: impl Fn(&Way<'a>) -> bool + Copy,
    ) -> Vec<&'a str> {
        let course = |closed| self.reach(self.initial, closed, ordinary);
        if !course(None).contains(to) {
            return Vec::new();
        }
        let without_source = course(Some(from));
        let later = self.reach(to, None, |w| w.from != self.initial);
        let skipped = |step: &&'a str| {
            let step = *step;
            let other = step != self.initial && step != from && step != to;
            let ends_without_target = || {
                let on = self.reach(step, Some(to), ordinary);
                on.iter().any(|s| self.is_end(s))
            };
            other
                && !later.contains(step)
                && !without_source.contains(step)
                && !course(Some(step)).contains(to)
                && !ends_without_target()
        };
        self.states.iter().copied().filter(skipped).collect()
    }

    /// `jump` goes to a state that no ordinary run passes (`flooded`) and from there back into the course.
    ///
    /// Such a state can also be another way to do the step: `quickWash` for `washing`. It is taken for a fault
    /// when the run gets into it from several states, or when it is shorter than what it leaves out. A branch
    /// right at the start is a choice of programme.
    fn detour(&self, jump: &'a Way<'a>) -> Option<Skip<'a>> {
        if [self.initial, jump.to].contains(&jump.from) || self.is_choice(jump) {
            return None;
        }
        let ordinary = |w: &Way<'a>| w.to != jump.to && w.from != jump.to;
        let course = self.reach(self.initial, None, ordinary);
        let side = self.reach(jump.to, None, |w| {
            !course.contains(w.from) && !course.contains(w.to)
        });
        if side.iter().any(|s| course.contains(s)) {
            return None;
        }
        let back = (self.ways.iter()).find(|w| side.contains(w.from) && course.contains(w.to))?;
        // One step to clean up and then the start again is a run given up, not one that claims to be done.
        let gives_up = matches!(self.rest_of_run(back.to)[..], [_, end] if end == self.initial);
        if back.to == self.initial || back.to == jump.from || gives_up {
            return None;
        }
        let skipped = self.steps_between(jump.from, back.to, ordinary);
        let entered_from: BTreeSet<_> = (self.ways.iter())
            .filter(|w| w.to == jump.to && !side.contains(w.from))
            .map(|w| w.from)
            .collect();
        let is_fault = entered_from.len() > 1 || side.len() < skipped.len();
        (is_fault && !skipped.is_empty()).then(|| Skip {
            jump,
            detour: self
                .states
                .iter()
                .copied()
                .filter(|s| side.contains(s))
                .collect(),
            back_at: back.to,
            skipped,
        })
    }

    fn skip(&self, jump: &'a Way<'a>) -> Option<Skip<'a>> {
        let skipped = self.skipped_by(jump);
        if skipped.is_empty() {
            return self.detour(jump);
        }
        Some(Skip {
            jump,
            detour: Vec::new(),
            back_at: jump.to,
            skipped,
        })
    }

    /// The shortest way from `start` to an end, `start` included.
    fn rest_of_run(&self, start: &'a str) -> Vec<&'a str> {
        let mut paths = std::collections::VecDeque::from([vec![start]]);
        let mut seen = BTreeSet::from([start]);
        while let Some(path) = paths.pop_front() {
            let at = path[path.len() - 1];
            if self.is_end(at) {
                return path;
            }
            for way in self.ways.iter().filter(|w| w.from == at) {
                if seen.insert(way.to) {
                    paths.push_back([path.as_slice(), &[way.to]].concat());
                }
            }
        }
        vec![start]
    }
}

/// In the machine and in every state with states inside.
pub(super) fn skipped_steps(package: &str, machine: &StateDef) -> Vec<LintFinding> {
    let mut out = Vec::new();
    let mut open = vec![Machine::of(machine)];
    while let Some(machine) = open.pop() {
        open.extend(machine.states.iter().rev().map(|s| machine.inside(s)));
        let Some(runs) = Runs::of(&machine) else {
            continue;
        };
        for (i, jump) in runs.ways.iter().enumerate() {
            if !runs.ways[..i].contains(jump) {
                let skip = runs.skip(jump);
                out.extend(skip.map(|s| finding(package, &machine.path, &runs, &s)));
            }
        }
    }
    out
}

fn finding(package: &str, machine: &str, runs: &Runs<'_>, skip: &Skip<'_>) -> LintFinding {
    let Way { from, event, .. } = skip.jump;
    let rest = runs.rest_of_run(skip.back_at).join("` -> `");
    let (first, own_state) = match skip.detour.join("`, `") {
        none if none.is_empty() => ("goes on".to_string(), "give the event a state of its own"),
        detour => (
            format!("gets to `{detour}`, then goes on"),
            "let the run end there or go back to the step it left",
        ),
    };
    LintFinding {
        code: "skipped_steps".to_string(),
        severity: Severity::Info,
        package: package.to_string(),
        element: format!("{machine}.{from}"),
        message: format!(
            "On `{event}` the run leaves `{from}` and {first} `{rest}`, as if `{}` had been done.",
            skip.skipped.join("`, `")
        ),
        suggestion: format!(
            "Look up what the source says happens after `{event}`. If it does not say, {own_state} and mark what follows with `#[sysml::tbd(reason = \"...\")]`. If the run does go on without these steps, say so in the `///` doc of the state machine."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine from its transitions (`"from event to"`), the first state being the start.
    fn machine(ways: &[&str]) -> StateDef {
        let mut out = StateDef {
            name: "Cycle".into(),
            ..Default::default()
        };
        for way in ways {
            let [from, event, to] = way.split(' ').collect::<Vec<_>>()[..] else {
                panic!("`{way}` is not `from event to`");
            };
            for name in [from, to] {
                if !out.states.iter().any(|s| s.name == name) {
                    out.states.push(sysml_ir::StateUsage {
                        name: name.into(),
                        ..Default::default()
                    });
                }
            }
            out.transitions.push(Transition {
                source: from.into(),
                trigger: Some(event.into()),
                target: to.into(),
                ..Default::default()
            });
        }
        out.initial_state = Some(out.states[0].name.clone());
        out
    }

    const CYCLE: [&str; 6] = [
        "idle Start filling",
        "filling Next heating",
        "heating Next washing",
        "washing Next draining",
        "draining Next rinsing",
        "rinsing Next finished",
    ];

    /// The messages for the ordinary cycle with more transitions.
    fn cycle_with(more: &[&str]) -> Vec<String> {
        let found = skipped_steps("M", &machine(&[&CYCLE, more].concat()));
        found.into_iter().map(|f| f.message).collect()
    }

    #[test]
    fn a_flood_that_drains_into_the_ordinary_course_skips_the_wash() {
        assert_eq!(
            cycle_with(&["filling Flood draining"]),
            ["On `Flood` the run leaves `filling` and goes on `draining` -> `rinsing` -> `finished`, as if `heating`, `washing` had been done."]
        );
    }

    #[test]
    fn every_step_the_same_event_interrupts_is_looked_at() {
        let found = cycle_with(&[
            "filling Flood draining",
            "heating Flood draining",
            "washing Flood draining",
            "rinsing Flood draining",
        ]);
        assert_eq!(
            found.len(),
            2,
            "after the wash nothing is skipped: {found:#?}"
        );
        assert!(found[1].ends_with("as if `washing` had been done."));
    }

    #[test]
    fn a_run_that_claims_to_be_finished_early_is_found() {
        assert_eq!(cycle_with(&["washing Flood finished"]).len(), 1);
    }

    #[test]
    fn a_fault_with_a_state_of_its_own_is_fine() {
        for more in [
            &["filling Flood flooded", "washing Flood flooded"][..],
            &["filling Flood flooded", "washing Hot flooded"],
            &[
                "filling Flood flooded",
                "washing Hot flooded",
                "flooded Reset idle",
            ],
            &["filling Stop idle"],
        ] {
            assert_eq!(cycle_with(more), [""; 0], "{more:?}");
        }
    }

    #[test]
    fn a_fault_state_that_goes_on_in_the_course_skips_the_same_steps() {
        let straight_back = ["filling Flood flooded", "flooded Drained draining"];
        assert_eq!(
            cycle_with(&straight_back),
            ["On `Flood` the run leaves `filling` and gets to `flooded`, then goes on `draining` -> `rinsing` -> `finished`, as if `heating`, `washing` had been done."]
        );
        let shared = [
            "heating Flood flooded",
            "washing Flood flooded",
            "rinsing Hot flooded",
            "flooded Safe draining",
        ];
        assert_eq!(cycle_with(&shared).len(), 1, "{:#?}", cycle_with(&shared));
        let in_two_steps = [
            "filling Flood flooded",
            "washing Flood flooded",
            "flooded Next pumping",
            "pumping Next draining",
        ];
        let found = cycle_with(&in_two_steps);
        assert!(
            found[0].contains("gets to `flooded`, `pumping`, then"),
            "{found:#?}"
        );
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn another_way_to_do_a_step_is_no_fault() {
        for more in [
            &["heating Quick quickWash", "quickWash Next draining"][..],
            &["idle Rinse cold", "cold Next draining"],
            &["washing Next drying", "drying Next finished"],
        ] {
            assert_eq!(cycle_with(more), [""; 0], "{more:?}");
        }
    }

    #[test]
    fn a_fault_that_drains_and_goes_back_to_the_start_gives_up_the_run() {
        let ways = [
            "idle Start filling",
            "filling Next washing",
            "washing Next rinsing",
            "rinsing Next draining",
            "draining Next idle",
            "filling Flood flooded",
            "washing Flood flooded",
            "flooded Next draining",
        ];
        assert_eq!(skipped_steps("M", &machine(&ways)).len(), 0);
    }

    #[test]
    fn states_inside_a_state_have_a_course_too() {
        let inner = machine(&[&CYCLE[..], &["filling Flood draining"]].concat());
        let running = sysml_ir::StateUsage {
            name: "running".into(),
            initial_state: inner.initial_state,
            states: inner.states,
            transitions: inner.transitions,
            ..Default::default()
        };
        let mut outer = machine(&["off On running", "running Off off"]);
        outer.states[1] = running;
        let found = skipped_steps("M", &outer);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].element, "Cycle.running.filling");
        // Also in a region of a machine whose states are active together.
        outer.is_parallel = true;
        assert_eq!(skipped_steps("M", &outer).len(), 1);
    }

    #[test]
    fn a_choice_a_loop_and_a_pause_skip_nothing() {
        for more in [
            &["rinsing Next drying", "drying Next finished"][..],
            &["washing Clear draining"],
            &["draining Again heating"],
            &["washing Open paused", "paused Close washing"],
            // The steps come after all.
            &["filling Flood draining", "draining Again heating"],
        ] {
            assert_eq!(cycle_with(more), [""; 0], "{more:?}");
        }
        // The same event leads to two states: dry or not.
        for more in [
            &["filling Done draining"][..],
            &["filling Done flooded", "flooded Next draining"],
        ] {
            let ways = [
                "idle Start filling",
                "filling Done heating",
                "heating Next washing",
                "washing Next draining",
                "draining Next finished",
            ];
            let found = skipped_steps("M", &machine(&[&ways, more].concat()));
            assert_eq!(found.len(), 0, "{more:?}: {found:#?}");
        }
        // Another state where the event leads elsewhere is no choice.
        let found = cycle_with(&["filling Flood draining", "rinsing Flood idle"]);
        assert_eq!(found.len(), 1, "{found:#?}");
    }

    #[test]
    fn regions_and_machines_without_a_start_have_no_course() {
        let flood = machine(&[&CYCLE[..], &["filling Flood draining"]].concat());
        let no_start = StateDef {
            initial_state: None,
            ..flood.clone()
        };
        let regions = StateDef {
            is_parallel: true,
            ..flood
        };
        assert!(skipped_steps("M", &no_start).is_empty());
        assert!(skipped_steps("M", &regions).is_empty());
    }

    #[test]
    fn lint_reports_it_without_failing_strict() {
        let machine = machine(&[&CYCLE[..], &["filling Flood draining"]].concat());
        let report = lint_model(
            "m",
            &Model::new(vec![Package {
                name: "M".into(),
                members: vec![PackageMember::StateDef(machine)],
                ..Default::default()
            }]),
        );
        let found: Vec<_> = report.findings.iter().map(|f| f.code.as_str()).collect();
        assert!(found.contains(&"skipped_steps"), "{found:?}");
        assert!(report.clean);
        assert_eq!(
            report.summary.info_count, 0,
            "counted as a state review item"
        );
    }
}
