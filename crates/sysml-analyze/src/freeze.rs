//! Shared frozen-package governance for both Rust/SysML and `.msysml` models.

use sysml_emit::emit_model;
use sysml_ir::{Model, Severity};

use crate::ir_validate::IrDiagnostic;

/// Compare each package named in `frozen` between `baseline` and `candidate` using canonical
/// emitted SysML text. Missing, added, or modified frozen packages produce `frozen_package` errors.
pub fn check_frozen_packages(
    baseline: &Model,
    candidate: &Model,
    frozen: &[String],
) -> Vec<IrDiagnostic> {
    let mut diags = Vec::new();
    for name in frozen {
        let base_pkg = baseline.packages.iter().find(|p| &p.name == name);
        let cand_pkg = candidate.packages.iter().find(|p| &p.name == name);
        let changed = match (base_pkg, cand_pkg) {
            (None, None) => continue,
            (Some(b), Some(c)) => {
                let b_text = emit_model(&Model::new(vec![b.clone()]));
                let c_text = emit_model(&Model::new(vec![c.clone()]));
                b_text != c_text
            }
            (Some(_), None) | (None, Some(_)) => true,
        };
        if changed {
            diags.push(IrDiagnostic {
                code: "frozen_package".into(),
                severity: Severity::Error,
                element: name.clone(),
                source_hint: format!("--freeze {name}"),
                message: format!("package `{name}` is frozen and differs from the baseline"),
                suggested_fix:
                    "put design changes in an unlocked package instead of modifying a frozen package"
                        .into(),
            });
        }
    }
    diags
}
