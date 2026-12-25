//! Requirement monitors sampled by the runner, and the verdicts they produce.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysml_ir::EvaluableRequirement;
use sysml_ir::Verdict;

/// When a monitor is sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sampling {
    /// At `t = 0` and after every fixed step (invariants: "at all times ...").
    EveryStep,
    /// Once, after `Scenario::finalize` (terminal conditions: "at touchdown ...").
    AtEnd,
}

type Check<S> = Box<dyn Fn(&S) -> Option<bool>>;
type Margin<S> = Box<dyn Fn(&S) -> f64>;
type Evidence<S> = Box<dyn Fn(&S) -> Value>;

/// A requirement check over the scenario state `S`.
///
/// Build one from an arbitrary predicate ([`Monitor::new`]) or from a model's
/// macro-generated requirement ([`Monitor::requirement`]), which calls
/// `EvaluableRequirement::evaluate()` so the predicate is never duplicated.
pub struct Monitor<S> {
    pub(crate) requirement_id: String,
    pub(crate) requirement_name: String,
    pub(crate) satisfied_by: String,
    pub(crate) verified_by: Option<String>,
    pub(crate) pass_message: String,
    pub(crate) fail_message: String,
    pub(crate) sampling: Sampling,
    pub(crate) check: Check<S>,
    pub(crate) margin: Option<Margin<S>>,
    pub(crate) evidence: Option<Evidence<S>>,
    pub(crate) evidence_at_violation: bool,
}

impl<S: 'static> Monitor<S> {
    /// Monitor from any closure returning `true` while the requirement holds.
    pub fn new(requirement_id: impl Into<String>, check: impl Fn(&S) -> bool + 'static) -> Self {
        let id = requirement_id.into();
        Self {
            requirement_name: id.clone(),
            requirement_id: id,
            satisfied_by: String::new(),
            verified_by: None,
            pass_message: "requirement held".to_string(),
            fail_message: "requirement violated".to_string(),
            sampling: Sampling::EveryStep,
            check: Box::new(move |s| Some(check(s))),
            margin: None,
            evidence: None,
            evidence_at_violation: false,
        }
    }

    /// Monitor that instantiates a model requirement from the current state and calls
    /// its generated `evaluate()`. ID and name come from `R::REQ_ID` / `R::SYSML_NAME`.
    /// When `R::assumptions_met()` is `false`, the sample is inactive (skipped from
    /// evaluation and margin); if it never holds across any sample, the verdict fails.
    /// Also requires `R::evidence_populated()` so unpopulated `NaN` evidence fields fail.
    pub fn requirement<R: EvaluableRequirement>(build: impl Fn(&S) -> R + 'static) -> Self {
        Self {
            requirement_name: R::SYSML_NAME.to_string(),
            requirement_id: R::REQ_ID.to_string(),
            satisfied_by: String::new(),
            verified_by: None,
            pass_message: "requirement held".to_string(),
            fail_message: "requirement violated".to_string(),
            sampling: Sampling::EveryStep,
            check: Box::new(move |s| {
                let r = build(s);
                if !r.assumptions_met() {
                    None
                } else {
                    Some(r.evidence_populated() && r.evaluate())
                }
            }),
            margin: None,
            evidence: None,
            evidence_at_violation: false,
        }
    }

    /// Compile-time `test -> req` link: instantiates a model requirement `R` and proves via `rustc`
    /// that verification case `V` declares `#[sysml::verify(req = R)]` (`V: Verifies<R>`).
    ///
    /// Passing a verification case `V` that does not implement `Verifies<R>` fails to compile:
    ///
    /// ```compile_fail
    /// use sysml_ir::{AnySubject, EvaluableRequirement, SysmlRequirementCore, SysmlVerificationCore};
    /// use sysml_sim::Monitor;
    ///
    /// struct State;
    /// struct MyReq;
    /// impl SysmlRequirementCore for MyReq {
    ///     type Subject = AnySubject;
    ///     const REQ_ID: &'static str = "REQ-1";
    ///     const SYSML_NAME: &'static str = "MyReq";
    /// }
    /// impl EvaluableRequirement for MyReq {
    ///     fn evaluate(&self) -> bool { true }
    /// }
    ///
    /// struct UnlinkedCase;
    /// impl SysmlVerificationCore for UnlinkedCase {
    ///     const SYSML_NAME: &'static str = "UnlinkedCase";
    /// }
    ///
    /// let _ = Monitor::<State>::verified_by::<UnlinkedCase, MyReq>(|_| MyReq);
    /// ```
    pub fn verified_by<
        V: sysml_ir::SysmlVerificationCore + sysml_ir::Verifies<R>,
        R: EvaluableRequirement,
    >(
        build: impl Fn(&S) -> R + 'static,
    ) -> Self {
        let mut m = Self::requirement(build);
        m.verified_by = Some(V::SYSML_NAME.to_string());
        m
    }

    /// Sample only once at the end of the run instead of every step.
    pub fn at_end(mut self) -> Self {
        self.sampling = Sampling::AtEnd;
        self
    }

    /// Signed margin (`>= 0` means inside the limit); the minimum over all active samples is reported.
    pub fn with_margin(mut self, margin: impl Fn(&S) -> f64 + 'static) -> Self {
        self.margin = Some(Box::new(margin));
        self
    }

    /// Evidence JSON, captured at the end of the run (or at the first failing sample if
    /// [`Monitor::evidence_at_violation`] is also set).
    pub fn with_evidence(mut self, evidence: impl Fn(&S) -> Value + 'static) -> Self {
        self.evidence = Some(Box::new(evidence));
        self
    }

    /// Capture [`Monitor::with_evidence`] at the first failing sample instead of at the end
    /// of the run (useful for `EveryStep` invariants whose state recovers or changes later).
    pub fn evidence_at_violation(mut self) -> Self {
        self.evidence_at_violation = true;
        self
    }

    /// Model element path that claims to satisfy this requirement (for reports).
    pub fn satisfied_by(mut self, path: impl Into<String>) -> Self {
        self.satisfied_by = path.into();
        self
    }

    /// Human-readable pass / fail messages (for reports).
    pub fn messages(mut self, pass: impl Into<String>, fail: impl Into<String>) -> Self {
        self.pass_message = pass.into();
        self.fail_message = fail.into();
        self
    }

    pub fn requirement_id(&self) -> &str {
        &self.requirement_id
    }
}

/// Running statistics of one monitor during a run.
pub(crate) struct MonitorState {
    pub samples: usize,
    pub active_samples: usize,
    pub pass: bool,
    pub first_violation_s: Option<f64>,
    pub first_violation_evidence: Option<Value>,
    pub min_margin: Option<f64>,
}

impl MonitorState {
    pub fn new() -> Self {
        Self {
            samples: 0,
            active_samples: 0,
            pass: true,
            first_violation_s: None,
            first_violation_evidence: None,
            min_margin: None,
        }
    }

    pub fn sample<S>(&mut self, m: &Monitor<S>, s: &S, t: f64) {
        self.samples += 1;
        match (m.check)(s) {
            None => {} // assumptions not met: skip evaluation AND skip margin!
            Some(ok) => {
                self.active_samples += 1;
                if !ok {
                    self.pass = false;
                    if self.first_violation_s.is_none() {
                        self.first_violation_s = Some(t);
                        if m.evidence_at_violation {
                            if let Some(ev) = &m.evidence {
                                self.first_violation_evidence = Some(ev(s));
                            }
                        }
                    }
                }
                if let Some(margin) = &m.margin {
                    let v = margin(s);
                    self.min_margin = Some(self.min_margin.map_or(v, |cur| cur.min(v)));
                }
            }
        }
    }

    pub(crate) fn into_verdict<S>(
        mut self,
        m: &Monitor<S>,
        scenario: &S,
        scenario_name: &str,
    ) -> RequirementResult {
        let vacuous = self.samples > 0 && self.active_samples == 0;
        let status = match vacuous {
            true => Verdict::Unknown,
            false => Verdict::of(self.pass),
        };
        let message = if vacuous {
            format!(
                "assumptions never met during scenario (0/{} active samples)",
                self.samples
            )
        } else if self.pass {
            m.pass_message.clone()
        } else {
            m.fail_message.clone()
        };
        let active_samples = (self.active_samples != self.samples).then_some(self.active_samples);
        let evidence = self
            .first_violation_evidence
            .take()
            .unwrap_or_else(|| m.evidence.as_ref().map_or(Value::Null, |e| e(scenario)));
        RequirementResult {
            scenario: scenario_name.to_string(),
            requirement_id: m.requirement_id.clone(),
            requirement_name: m.requirement_name.clone(),
            satisfied_by: m.satisfied_by.clone(),
            verified_by: m.verified_by.clone(),
            status,
            sampling: m.sampling,
            samples: self.samples,
            active_samples,
            first_violation_s: self.first_violation_s,
            min_margin: self.min_margin,
            message,
            evidence,
        }
    }
}

/// Outcome of one requirement monitor over one scenario run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequirementResult {
    pub scenario: String,
    pub requirement_id: String,
    pub requirement_name: String,
    pub satisfied_by: String,
    /// Name of the modeled `#[sysml::verification]` case when constructed via `Monitor::verified_by`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_by: Option<String>,
    pub status: Verdict,
    pub sampling: Sampling,
    pub samples: usize,
    /// Active samples where `assumptions_met()` held (omitted from JSON when equal to `samples`
    /// so existing scenario JSON outputs remain byte-identical).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_samples: Option<usize>,
    /// Simulation time of the first failing sample, if any.
    pub first_violation_s: Option<f64>,
    /// Minimum margin over all active samples, when a margin closure was given.
    pub min_margin: Option<f64>,
    pub message: String,
    pub evidence: Value,
}

impl Default for RequirementResult {
    fn default() -> Self {
        Self {
            scenario: String::new(),
            requirement_id: String::new(),
            requirement_name: String::new(),
            satisfied_by: String::new(),
            status: Verdict::Unknown,
            sampling: Sampling::AtEnd,
            samples: 0,
            active_samples: None,
            verified_by: None,
            first_violation_s: None,
            min_margin: None,
            message: String::new(),
            evidence: Value::Null,
        }
    }
}
