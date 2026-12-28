//! Static guardrail orchestrator replacing `rustc` trait/const-eval checks on `sysml-ir`.

use sysml_ir::Model;

use crate::check_exprs::{check_calcs_with_model, check_expressions};
use crate::check_pl_safety::check_pl_and_safety;
use crate::check_ports::check_ports_and_connections;
use crate::check_types::{check_types_and_specializations, check_units_and_tbds, SymIndex};
use crate::diag::MicroDiagnostic;
use crate::logic_solver::check_logic;
use crate::lower::ProgramMeta;

/// Run all `rustc`-equivalent static checks in memory against `model` + source `meta`.
pub(crate) fn check_program(model: &Model, meta: &ProgramMeta) -> Vec<MicroDiagnostic> {
    let mut diags = Vec::new();
    let idx = SymIndex::build(model);
    check_units_and_tbds(&idx, meta, &mut diags);
    check_types_and_specializations(&idx, meta, &mut diags);
    check_ports_and_connections(&idx, meta, &mut diags);
    check_expressions(&idx, meta, &mut diags);
    check_calcs_with_model(model, &idx, meta, &mut diags);
    check_pl_and_safety(&idx, meta, &mut diags);
    check_logic(&meta.logic, &mut diags);
    diags
}
