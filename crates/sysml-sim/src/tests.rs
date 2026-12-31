use super::*;
use serde_json::json;
use sysml_ir::{EvaluableRequirement, SysmlRequirementCore};

/// dx/dt = -x, x(0) = 1, integrated with RK4; mode switches when x crosses 0.5.
struct Decay {
    x: [f64; 1],
    dt: f64,
    crossing: ZeroCrossing,
    crossed_at: Option<f64>,
    mode: &'static str,
}

impl Decay {
    fn new(dt: f64) -> Self {
        Self {
            x: [1.0],
            dt,
            crossing: ZeroCrossing::new(Crossing::Falling),
            crossed_at: None,
            mode: "high",
        }
    }
}

impl Scenario for Decay {
    fn name(&self) -> &str {
        "decay"
    }
    fn dt(&self) -> f64 {
        self.dt
    }
    fn duration(&self) -> f64 {
        5.0
    }
    fn initialize(&mut self) {
        self.crossing.update(0.0, self.x[0] - 0.5);
    }
    fn step(&mut self, t: f64, dt: f64) {
        self.x = rk4_step(|_t, x: &[f64; 1]| [-x[0]], t, &self.x, dt);
        if let Some(tc) = self.crossing.update(t + dt, self.x[0] - 0.5) {
            self.crossed_at = Some(tc);
            self.mode = "low";
        }
    }
    fn signals(&self) -> Vec<(&'static str, f64)> {
        vec![("x", self.x[0])]
    }
    fn mode(&self) -> Option<&str> {
        Some(self.mode)
    }
    fn monitors(&self) -> Vec<Monitor<Self>> {
        vec![Monitor::new("DECAY-001", |s: &Decay| s.x[0] > 0.0)
            .with_margin(|s: &Decay| s.x[0])
            .with_evidence(|s: &Decay| json!({ "x_end": s.x[0] }))]
    }
}

#[test]
fn rk4_matches_exponential_decay_within_1e_6() {
    // Stated tolerance: |x_rk4(t) - exp(-t)| < 1e-6 for t in [0, 5] with dt = 0.1
    // (RK4 global error is O(dt^4); measured max error is ~1.4e-7).
    let mut s = Decay::new(0.1);
    let r = run(&mut s);
    assert_eq!(r.steps, 50);
    let xs = r.trace.signal("x").unwrap();
    let max_err = r
        .trace
        .time_s
        .iter()
        .zip(xs)
        .map(|(t, x)| (x - crate::math::exp(-t)).abs())
        .fold(0.0, f64::max);
    assert!(max_err < 1e-6, "max error {max_err}");

    // Fourth-order convergence: halving dt shrinks the end-point error ~16x.
    let err_at_end = |dt: f64| {
        let mut s = Decay::new(dt);
        run(&mut s);
        (s.x[0] - crate::math::exp(-5.0)).abs()
    };
    let ratio = err_at_end(0.2) / err_at_end(0.1);
    assert!((12.0..20.0).contains(&ratio), "convergence ratio {ratio}");
}

#[test]
fn zero_crossing_fires_mode_change_mid_run() {
    let mut s = Decay::new(0.1);
    let r = run(&mut s);
    let tc = s.crossed_at.expect("x crosses 0.5");
    assert!(
        (tc - std::f64::consts::LN_2).abs() < 0.01,
        "crossing at {tc}"
    );
    let modes: Vec<_> = r
        .trace
        .events
        .iter()
        .filter(|e| e.kind == EventKind::Mode)
        .map(|e| (e.name.as_str(), e.t_s))
        .collect();
    assert_eq!(modes.len(), 2);
    assert_eq!(modes[0], ("high", 0.0));
    assert_eq!(modes[1].0, "low");
    assert!((modes[1].1 - 0.7).abs() < 1e-12, "first sample after ln 2");
    let v = r.verdict("DECAY-001").unwrap();
    assert!(v.status.is_pass());
    assert_eq!(v.samples, 51);
    assert_eq!(v.min_margin, Some(xs_last(&r)));
}

fn xs_last(r: &RunResult) -> f64 {
    *r.trace.signal("x").unwrap().last().unwrap()
}

/// x(t) = t ramp with a fault that freezes it; monitors check x <= 0.35.
struct Ramp {
    x: f64,
    frozen: bool,
}

struct RampLimit {
    actual: f64,
    limit: f64,
}
impl SysmlRequirementCore for RampLimit {
    type Subject = sysml_ir::AnySubject;
    const REQ_ID: &'static str = "RAMP-002";
    const SYSML_NAME: &'static str = "RampLimit";
}
impl EvaluableRequirement for RampLimit {
    fn evaluate(&self) -> bool {
        self.actual <= self.limit
    }
}

impl Scenario for Ramp {
    fn name(&self) -> &str {
        "ramp"
    }
    fn dt(&self) -> f64 {
        0.1
    }
    fn duration(&self) -> f64 {
        1.0
    }
    fn step(&mut self, t: f64, dt: f64) {
        if !self.frozen {
            self.x = t + dt;
        }
    }
    fn is_done(&self, _t: f64) -> bool {
        self.x > 0.85
    }
    fn signals(&self) -> Vec<(&'static str, f64)> {
        vec![("x", self.x)]
    }
    fn monitors(&self) -> Vec<Monitor<Self>> {
        vec![
            Monitor::new("RAMP-001", |s: &Ramp| s.x <= 0.35).with_margin(|s: &Ramp| 0.35 - s.x),
            Monitor::requirement(|s: &Ramp| RampLimit {
                actual: s.x,
                limit: 0.35,
            })
            .at_end()
            .satisfied_by("Ramp.x")
            .messages("ok", "too high"),
        ]
    }
}

#[test]
fn monitor_records_first_violation_at_the_right_step() {
    let mut s = Ramp {
        x: 0.0,
        frozen: false,
    };
    let r = run(&mut s);
    // x = 0.4 at k = 4 is the first sample above 0.35.
    let every = r.verdict("RAMP-001").unwrap();
    assert!(!every.status.is_pass());
    assert_eq!(every.first_violation_s, Some(0.4));
    // is_done stops the run once x > 0.85, i.e. at t = 0.9 (k = 9).
    assert!(r.stopped_early);
    assert_eq!(r.steps, 9);
    assert_eq!(every.samples, 10);
    assert!((every.min_margin.unwrap() - (0.35 - 0.9)).abs() < 1e-12);

    let end = r.verdict("RAMP-002").unwrap();
    assert_eq!(end.requirement_name, "RampLimit");
    assert_eq!(end.samples, 1);
    assert!(!end.status.is_pass());
    assert_eq!(end.message, "too high");
    assert!((end.first_violation_s.unwrap() - 0.9).abs() < 1e-12);

    let report = r.to_report("RampModel");
    assert_eq!(report.failed, 2);
    assert_eq!(report.verdicts[1].satisfied_by, "Ramp.x");
    assert_eq!(r.requirement_ids, vec!["RAMP-001", "RAMP-002"]);
}

#[test]
fn fault_schedule_applies_at_its_time() {
    struct Frozen(Ramp);
    impl Scenario for Frozen {
        fn name(&self) -> &str {
            "ramp_frozen"
        }
        fn dt(&self) -> f64 {
            0.1
        }
        fn duration(&self) -> f64 {
            1.0
        }
        fn step(&mut self, t: f64, dt: f64) {
            self.0.step(t, dt)
        }
        fn monitors(&self) -> Vec<Monitor<Self>> {
            vec![Monitor::new("RAMP-001", |s: &Frozen| s.0.x <= 0.35)]
        }
        fn faults(&self) -> Vec<Fault<Self>> {
            vec![Fault::at(0.3, "freeze", |s: &mut Frozen| s.0.frozen = true)]
        }
    }
    let mut s = Frozen(Ramp {
        x: 0.0,
        frozen: false,
    });
    let r = run(&mut s);
    assert!(r.status.is_pass(), "x frozen at 0.3 never exceeds 0.35");
    assert!((s.0.x - 0.3).abs() < 1e-12);
    assert_eq!(r.steps, 10);
    assert_eq!(
        r.trace.events,
        vec![TraceEvent {
            t_s: 0.30000000000000004,
            kind: EventKind::Fault,
            name: "freeze".into()
        }]
    );
}

#[test]
fn runs_are_deterministic() {
    let a = run(&mut Decay::new(0.05)).to_json();
    let b = run(&mut Decay::new(0.05)).to_json();
    assert_eq!(a, b);
    let parsed: RunResult = serde_json::from_str(&a).unwrap();
    assert_eq!(parsed.verdicts.len(), 1);
}

#[test]
fn registry_finds_by_name_and_alias() {
    fn outcome() -> ScenarioOutcome {
        let run = super::run(&mut Decay::new(0.1));
        ScenarioOutcome {
            report: run.to_report("Decay"),
            run,
        }
    }
    let mut reg = Registry::new();
    reg.extend([RegisteredScenario {
        name: "decay_nominal",
        aliases: &["decay"],
        key: "decay",
        model: "Decay",
        description: "test",
        expect_pass: true,
        requirement_ids: &["DECAY-001"],
        run: outcome,
    }]);
    let s = reg.find("decay").unwrap();
    assert_eq!(s.name, "decay_nominal");
    assert!(s.meets_expectation(&(s.run)()));
    assert!(reg.find("nope").is_none());
}

#[test]
fn registry_may_cover_req_filters_without_running_non_matching_scenarios() {
    fn matching_run() -> ScenarioOutcome {
        let run = super::run(&mut Decay::new(0.1));
        ScenarioOutcome {
            report: run.to_report("Decay"),
            run,
        }
    }
    fn panicking_run() -> ScenarioOutcome {
        panic!("non-matching scenario's run closure must not be invoked");
    }

    let mut reg = Registry::new();
    reg.extend([
        RegisteredScenario {
            name: "matching",
            aliases: &[],
            key: "matching",
            model: "Decay",
            description: "matches DECAY-001",
            expect_pass: true,
            requirement_ids: &["DECAY-001"],
            run: matching_run,
        },
        RegisteredScenario {
            name: "non_matching",
            aliases: &[],
            key: "non_matching",
            model: "Other",
            description: "only OTHER-999",
            expect_pass: true,
            requirement_ids: &["OTHER-999"],
            run: panicking_run,
        },
        RegisteredScenario {
            name: "empty_fallback",
            aliases: &[],
            key: "empty_fallback",
            model: "Legacy",
            description: "empty requirement_ids falls back to running",
            expect_pass: true,
            requirement_ids: &[],
            run: matching_run,
        },
    ]);

    let matching = reg.find("matching").unwrap();
    assert!(matching.may_cover_req("DECAY-001"));
    assert!(matching.may_cover_req("decay-001"));
    assert!(!matching.may_cover_req("OTHER-999"));

    let non_matching = reg.find("non_matching").unwrap();
    assert!(!non_matching.may_cover_req("DECAY-001"));

    let fallback = reg.find("empty_fallback").unwrap();
    assert!(fallback.may_cover_req("DECAY-001"));
    assert!(fallback.may_cover_req("ANYTHING"));

    let filtered: Vec<&RegisteredScenario> = reg
        .iter()
        .filter(|s| s.may_cover_req("DECAY-001"))
        .collect();
    assert_eq!(filtered.len(), 2);
    for s in filtered {
        assert!(s.meets_expectation(&(s.run)()));
    }
}

#[test]
fn evidence_at_violation_and_substep_event_time_are_recorded() {
    struct TransientSpike {
        x: f64,
        mode: &'static str,
        cross: ZeroCrossing,
        last_event_t: Option<f64>,
    }

    impl Scenario for TransientSpike {
        fn name(&self) -> &str {
            "transient_spike"
        }
        fn dt(&self) -> f64 {
            0.1
        }
        fn duration(&self) -> f64 {
            1.0
        }
        fn step(&mut self, t: f64, dt: f64) {
            self.last_event_t = None;
            let t_next = t + dt;
            // Linearly rises through 0.5 at t = 0.25, peaks at 0.5, then drops back to 0.0
            self.x = if t_next <= 0.5 {
                2.0 * t_next
            } else {
                2.0 * (1.0 - t_next)
            };
            if let Some(tc) = self.cross.update(t_next, self.x - 0.5) {
                self.mode = "over_limit";
                self.last_event_t = Some(tc);
            }
        }
        fn mode(&self) -> Option<&str> {
            Some(self.mode)
        }
        fn event_time(&self) -> Option<f64> {
            self.last_event_t
        }
        fn monitors(&self) -> Vec<Monitor<Self>> {
            vec![Monitor::new("LIM-1", |s: &Self| s.x <= 0.5)
                .evidence_at_violation()
                .with_evidence(|s: &Self| serde_json::json!({ "x": s.x }))]
        }
    }

    let mut s = TransientSpike {
        x: 0.0,
        mode: "normal",
        cross: ZeroCrossing::new(Crossing::Rising),
        last_event_t: None,
    };
    let res = run(&mut s);
    let v = res.verdict("LIM-1").unwrap();
    assert!(!v.status.is_pass());
    // At end of run x is 0.0, but evidence_at_violation captured the first failing sample (x = 0.6 at t = 0.3)
    let captured_x = v.evidence["x"].as_f64().unwrap();
    assert!(
        (captured_x - 0.6).abs() < 1e-9,
        "expected violation-time x=0.6, got {captured_x}"
    );
    // Mode change to "over_limit" recorded at interpolated zero-crossing time t = 0.25, not step end 0.3
    let mode_ev = res
        .trace
        .events
        .iter()
        .find(|e| e.kind == EventKind::Mode && e.name == "over_limit")
        .expect("mode event");
    assert!(
        (mode_ev.t_s - 0.25).abs() < 1e-9,
        "expected sub-step t=0.25, got {}",
        mode_ev.t_s
    );
}

#[test]
fn monitor_requirement_gates_evaluation_on_assumptions_met() {
    struct AssumedLimit {
        active: bool,
        actual: f64,
        limit: f64,
    }
    impl SysmlRequirementCore for AssumedLimit {
        type Subject = sysml_ir::AnySubject;
        const REQ_ID: &'static str = "ASSUME-001";
        const SYSML_NAME: &'static str = "AssumedLimit";
    }
    impl EvaluableRequirement for AssumedLimit {
        fn assumptions_met(&self) -> bool {
            self.active
        }
        fn evaluate(&self) -> bool {
            self.actual <= self.limit
        }
    }

    struct GatedScenario {
        active: bool,
        x: f64,
        warmup_until: Option<f64>,
    }
    impl Scenario for GatedScenario {
        fn name(&self) -> &str {
            "gated"
        }
        fn dt(&self) -> f64 {
            0.5
        }
        fn duration(&self) -> f64 {
            1.0
        }
        fn step(&mut self, t: f64, dt: f64) {
            if let Some(until) = self.warmup_until {
                if t + dt >= until {
                    self.active = true;
                    self.x = 0.25;
                }
            }
        }
        fn monitors(&self) -> Vec<Monitor<Self>> {
            vec![Monitor::requirement(|s: &Self| AssumedLimit {
                active: s.active,
                actual: s.x,
                limit: 1.0,
            })
            .with_margin(|s: &Self| 1.0 - s.x)]
        }
    }

    // 1. Assumption is false on ALL samples: silent vacuous pass is rejected!
    let mut unassumed = GatedScenario {
        active: false,
        x: 5.0,
        warmup_until: None,
    };
    let r_vacuous = run(&mut unassumed);
    let v_vacuous = r_vacuous.verdict("ASSUME-001").unwrap();
    assert!(
        !v_vacuous.status.is_pass(),
        "when assumptions_met() is false on all samples, Monitor::requirement must fail"
    );
    assert_eq!(v_vacuous.samples, 3);
    assert_eq!(v_vacuous.active_samples, Some(0));
    assert_eq!(v_vacuous.min_margin, None);
    assert!(
        v_vacuous.message.contains("assumptions never met"),
        "unexpected message: {}",
        v_vacuous.message
    );

    // 2. Assumption is false during negative-margin warm-up (t = 0.0: x = 5.0, margin = -4.0),
    //    then true during active phase (t = 0.5, 1.0: x = 0.25, margin = +0.75).
    let mut warmup = GatedScenario {
        active: false,
        x: 5.0,
        warmup_until: Some(0.5),
    };
    let r_warmup = run(&mut warmup);
    let v_warmup = r_warmup.verdict("ASSUME-001").unwrap();
    assert!(v_warmup.status.is_pass());
    assert_eq!(v_warmup.samples, 3);
    assert_eq!(v_warmup.active_samples, Some(2));
    assert!(v_warmup.active_samples.unwrap() < v_warmup.samples);
    assert!(
        (v_warmup.min_margin.unwrap() - 0.75).abs() < 1e-12,
        "expected active-phase margin 0.75, got {:?}",
        v_warmup.min_margin
    );

    // 3. Assumption is true on all samples while actual > limit: monitor must fail,
    //    and active_samples == None (omitted when equal to samples).
    let mut assumed = GatedScenario {
        active: true,
        x: 5.0,
        warmup_until: None,
    };
    let r_fail = run(&mut assumed);
    let v_fail = r_fail.verdict("ASSUME-001").unwrap();
    assert!(
        !v_fail.status.is_pass(),
        "when assumptions_met() is true and evaluate() is false, Monitor::requirement must fail"
    );
    assert_eq!(v_fail.active_samples, None);
    assert_eq!(v_fail.min_margin, Some(-4.0));
}

#[test]
fn monitor_verified_by_enforces_verifies_trait_and_evaluates_verdict() {
    struct MyVerifCase;
    impl sysml_ir::SysmlVerificationCore for MyVerifCase {
        const SYSML_NAME: &'static str = "MyVerifCase";
    }
    impl sysml_ir::Verifies<RampLimit> for MyVerifCase {}

    struct VerifiedRamp {
        x: f64,
        step_dx: f64,
    }
    impl Scenario for VerifiedRamp {
        fn name(&self) -> &str {
            "verified_ramp"
        }
        fn dt(&self) -> f64 {
            0.5
        }
        fn duration(&self) -> f64 {
            1.0
        }
        fn step(&mut self, _t: f64, _dt: f64) {
            self.x += self.step_dx;
        }
        fn monitors(&self) -> Vec<Monitor<Self>> {
            vec![Monitor::verified_by::<MyVerifCase, RampLimit>(
                |s: &Self| RampLimit {
                    actual: s.x,
                    limit: 0.5,
                },
            )]
        }
    }

    let mut passing = VerifiedRamp {
        x: 0.0,
        step_dx: 0.25,
    };
    let r_pass = run(&mut passing);
    let v_pass = r_pass.verdict("RAMP-002").unwrap();
    assert!(v_pass.status.is_pass());
    assert_eq!(v_pass.requirement_name, "RampLimit");
    assert_eq!(v_pass.verified_by.as_deref(), Some("MyVerifCase"));

    let mut failing = VerifiedRamp {
        x: 0.0,
        step_dx: 0.5,
    };
    let r_fail = run(&mut failing);
    let v_fail = r_fail.verdict("RAMP-002").unwrap();
    assert!(!v_fail.status.is_pass());
    assert_eq!(v_fail.first_violation_s, Some(1.0));
    assert_eq!(v_fail.verified_by.as_deref(), Some("MyVerifCase"));
}

#[test]
fn verdict_default_serializes_without_optional_keys() {
    let v = RequirementResult::default();
    let json_val = serde_json::to_value(&v).expect("RequirementResult::default() serializes");
    let obj = json_val.as_object().expect("JSON object");
    assert!(!obj.contains_key("active_samples"));
    assert!(!obj.contains_key("verified_by"));
    let roundtrip: RequirementResult =
        serde_json::from_value(json_val).expect("RequirementResult deserializes");
    assert_eq!(roundtrip, v);
}
