//! Static guardrail orchestrator replacing `rustc` trait/const-eval checks on `sysml-ir`.

use sysml_ir::scope::unique_names;
use sysml_ir::Model;

use crate::check_behavior::check_behavior;
use crate::check_exprs::check_expressions;
use crate::check_pl_safety::check_pl_and_safety;
use crate::check_ports::check_ports_and_connections;
use crate::check_references::check_references;
use crate::check_types::{check_types_and_specializations, check_units_and_tbds, SymIndex};
use crate::check_unconnected::check_unconnected;
use crate::check_unused::check_unused;
use crate::diag::MicroDiagnostic;
use crate::logic_solver::check_logic;
use crate::lower::ProgramMeta;
use crate::observable::check_exposed;

/// Run all `rustc`-equivalent static checks in memory against `model` + source `meta`. Definitions
/// that share a name are told apart by their packages.
pub(crate) fn check_program(model: &Model, meta: &ProgramMeta) -> Vec<MicroDiagnostic> {
    let scoped = unique_names(model);
    let meta = &meta.named_as_in(&scoped);
    let mut diags: Vec<_> = scoped
        .ambiguous
        .iter()
        .map(|what| ambiguous(what))
        .collect();
    let idx = SymIndex::build(&scoped.model);
    check_units_and_tbds(&idx, meta, &mut diags);
    check_types_and_specializations(&idx, &mut diags);
    check_ports_and_connections(&idx, meta, &mut diags);
    check_expressions(&idx, meta, &mut diags);
    check_behavior(&idx, &meta.calc_sigs, &mut diags);
    check_pl_and_safety(&idx, meta, &mut diags);
    check_references(&idx, &scoped.model, &mut diags);
    check_unused(&idx, &mut diags);
    check_unconnected(&idx, &mut diags);
    check_exposed(&idx, meta, &mut diags);
    check_logic(&meta.logic, &mut diags);
    let own = diags.len();
    for d in sysml_analyze::check_ir_behavior(&scoped.model) {
        let already = diags[..own]
            .iter()
            .any(|e| e.code == d.code && e.element == d.element);
        if !already {
            diags.push(MicroDiagnostic::error(
                d.code,
                d.element,
                d.message,
                d.suggested_fix,
            ));
        }
    }
    for d in &mut diags {
        d.element = scoped.readable(&d.element);
        d.problem = scoped.readable(&d.problem);
        d.fix = scoped.readable(&d.fix);
    }
    diags
}

fn ambiguous(what: &str) -> MicroDiagnostic {
    MicroDiagnostic::error(
        "ambiguous_name",
        "model",
        what,
        "import the package of the definition that is meant, or write its path: `Pkg::Name`",
    )
}
