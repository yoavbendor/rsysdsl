//! The program that runs a command: its name, how it prints, and the models built into it.

use sysml_ir::{Model, VerificationReport};
use sysml_sim::bfs::RegisteredBfsCheck;
use sysml_sim::{RegisteredScenario, Registry};

/// A model that is part of the program, with its simulations: what `--model <name>` stands for.
pub struct BuiltInModel {
    pub name: &'static str,
    pub title: &'static str,
    pub model: fn() -> Model,
    pub scenarios: Vec<RegisteredScenario>,
    pub searches: Vec<RegisteredBfsCheck>,
    verification: Option<fn() -> VerificationReport>,
}

impl BuiltInModel {
    /// `title` is the headline of its simulation page. `model` is the `checked_model` that
    /// `sysml_checks!` writes; another one is run with a warning and drawn with a watermark.
    pub fn new(name: &'static str, title: &'static str, model: fn() -> Model) -> Self {
        BuiltInModel {
            name,
            title,
            model,
            scenarios: Vec::new(),
            searches: Vec::new(),
            verification: None,
        }
    }

    /// For `verify` and `sim-view`.
    pub fn scenarios(mut self, scenarios: Vec<RegisteredScenario>) -> Self {
        self.scenarios = scenarios;
        self
    }

    /// For `model-check`: searches through every state.
    pub fn searches(mut self, searches: Vec<RegisteredBfsCheck>) -> Self {
        self.searches = searches;
        self
    }

    /// The evidence for `--verify`, if it is more than the scenarios that are expected to pass.
    pub fn verification(mut self, report: fn() -> VerificationReport) -> Self {
        self.verification = Some(report);
        self
    }

    /// What the simulations say about the requirements.
    pub(crate) fn verify(&self) -> Result<VerificationReport, String> {
        match (self.verification, &self.scenarios[..]) {
            (Some(report), _) => Ok(report()),
            (None, []) => Err(format!("model '{}' has no simulation to verify", self.name)),
            (None, scenarios) => Ok(sysml_sim::evidence(scenarios)),
        }
    }
}

pub(crate) struct Tool {
    pub(crate) name: &'static str,
    pub(crate) pretty: bool,
    pub(crate) models: Vec<BuiltInModel>,
}

impl Tool {
    pub(crate) fn model(&self, name: &str) -> Result<&BuiltInModel, String> {
        let found = self.models.iter().find(|m| m.name == name);
        found.ok_or_else(|| match self.models.is_empty() {
            true => self.nothing_built_in("models; it reads `.sysml` files"),
            false => format!(
                "unknown model '{name}' (available: {})",
                self.names(|_| true)
            ),
        })
    }

    pub(crate) fn names(&self, of: impl Fn(&&BuiltInModel) -> bool) -> String {
        let names: Vec<_> = self.models.iter().filter(of).map(|m| m.name).collect();
        names.join(", ")
    }

    pub(crate) fn nothing_built_in(&self, what: &str) -> String {
        format!(
            "`{}` has no built-in {what}. The examples are in `rsysdsl-examples`; for your own, \
             write a program that calls `sysml_cli::run` with them (docs/HOW_IT_WORKS.md)",
            self.name
        )
    }

    /// Says which of the models that are about to run are unchecked.
    pub(crate) fn warn_unchecked(&self, runs: impl Fn(&BuiltInModel) -> bool) {
        for m in self.models.iter().filter(|m| runs(m)) {
            warn_unchecked(m.name, &(m.model)());
        }
    }

    /// Every scenario that `verify` can run.
    pub(crate) fn scenarios(&self) -> Registry {
        let mut all = Registry::new();
        for m in &self.models {
            all.extend(m.scenarios.iter().cloned());
        }
        all
    }

    /// Every search that `model-check` can run.
    pub(crate) fn searches(&self) -> Vec<&RegisteredBfsCheck> {
        self.models.iter().flat_map(|m| &m.searches).collect()
    }
}

/// Before a run of the model `name`: a warning, if no `sysml_checks!` line is behind it.
pub(crate) fn warn_unchecked(name: &str, model: &Model) {
    if !model.checked {
        eprintln!("warning: {name}: {}", sysml_ir::checked::WARNING);
    }
}
