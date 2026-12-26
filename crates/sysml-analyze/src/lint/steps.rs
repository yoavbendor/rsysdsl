//! `skipped_steps`: an event that takes a run past steps of its ordinary course.
//!
//! A water level that is too high while a machine fills must drain it. A model that sends the run to the
//! ordinary `draining` state says more: the run then goes on to `rinsing` and ends in `finished`, as if it had
//! washed. Every state and transition of such a model looks right on its own; only the run is wrong.

use super::*;
use sysml_ir::Transition;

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

impl<'a> Runs<'a> {
    /// `None` without a known start, and for regions that are active together: they have no one course.
    fn of(machine: &'a StateDef) -> Option<Self> {
        let states: Vec<_> = machine.states.iter().map(|s| s.name.as_str()).collect();
        let initial = machine.initial_state.as_deref()?;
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
        let course = |closed| self.reach(self.initial, closed, ordinary);
        if !course(None).contains(jump.to) {
            return Vec::new();
        }
        let without_source = course(Some(jump.from));
        let later = self.reach(jump.to, None, |w| w.from != self.initial);
        let skipped = |step: &&'a str| {
            let step = *step;
            let other = step != self.initial && step != jump.from && step != jump.to;
            let ends_without_target = || {
                let on = self.reach(step, Some(jump.to), ordinary);
                on.iter().any(|s| self.is_end(s))
            };
            other
                && !later.contains(step)
                && !without_source.contains(step)
                && !course(Some(step)).contains(jump.to)
                && !ends_without_target()
        };
        self.states.iter().copied().filter(skipped).collect()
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

pub(super) fn skipped_steps(package: &str, machine: &StateDef) -> Vec<LintFinding> {
    let Some(runs) = Runs::of(machine) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, jump) in runs.ways.iter().enumerate() {
        let skipped = runs.skipped_by(jump);
        if skipped.is_empty() || runs.ways[..i].contains(jump) {
            continue;
        }
        let rest = runs.rest_of_run(jump.to).join("` -> `");
        let Way { from, event, .. } = jump;
        out.push(LintFinding {
            code: "skipped_steps".to_string(),
            severity: Severity::Info,
            package: package.to_string(),
            element: format!("{}.{from}", machine.name),
            message: format!(
                "On `{event}` the run leaves `{from}` and goes on `{rest}`, as if `{}` had been done.",
                skipped.join("`, `")
            ),
            suggestion: format!(
                "Look up what the source says happens after `{event}`. If it does not say, give the event a state of its own and mark what follows with `#[sysml::tbd(reason = \"...\")]`. If the run does go on without these steps, say so in the `///` doc of the state machine."
            ),
        });
    }
    out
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
    fn a_choice_a_loop_and_a_pause_skip_nothing() {
        for more in [
            &["rinsing Next drying", "drying Next finished"][..],
            &["washing Clear draining"],
            &["draining Again heating"],
            &["washing Open paused", "paused Close washing"],
        ] {
            assert_eq!(cycle_with(more), [""; 0], "{more:?}");
        }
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
