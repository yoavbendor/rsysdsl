//! Diagnostics with a code, a place and a suggested fix, and the two checks on references that need
//! no library. The rules on software and hardware (`E003`, `E004`, `W001`) are in [`crate::sw_rules`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use sysml_ir::{Model, PackageMember};

/// Severity of an [`IrDiagnostic`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IrSeverity {
    Error,
    Warning,
}

impl fmt::Display for IrSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrSeverity::Error => write!(f, "error"),
            IrSeverity::Warning => write!(f, "warning"),
        }
    }
}

/// A single structured, actionable IR diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrDiagnostic {
    pub code: String,
    pub severity: IrSeverity,
    pub element: String,
    pub source_hint: String,
    pub message: String,
    pub suggested_fix: String,
}

impl fmt::Display for IrDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}[{}]: {} ({})\n  element: {}\n  fix: {}",
            self.severity,
            self.code,
            self.message,
            self.source_hint,
            self.element,
            self.suggested_fix
        )
    }
}

/// What [`validate_model_ir`] found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrValidationReport {
    pub ok: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub diagnostics: Vec<IrDiagnostic>,
}

impl IrValidationReport {
    pub fn from_diagnostics(diagnostics: Vec<IrDiagnostic>) -> Self {
        let error_count = diagnostics
            .iter()
            .filter(|d| d.severity == IrSeverity::Error)
            .count();
        let warning_count = diagnostics
            .iter()
            .filter(|d| d.severity == IrSeverity::Warning)
            .count();
        Self {
            ok: error_count == 0,
            error_count,
            warning_count,
            diagnostics,
        }
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("IrValidationReport serializes")
    }

    pub fn render_human(&self) -> String {
        if self.diagnostics.is_empty() {
            return "OK: 0 errors, 0 warnings".to_string();
        }
        let mut lines = Vec::with_capacity(self.diagnostics.len() + 1);
        for d in &self.diagnostics {
            lines.push(d.to_string());
        }
        lines.push(format!(
            "Summary: {} error(s), {} warning(s) [{}]",
            self.error_count,
            self.warning_count,
            if self.ok { "PASS" } else { "FAIL" }
        ));
        lines.join("\n\n")
    }
}

/// Checks that need no library: `E001` a connection to nothing, `E002` a `satisfy` of nothing.
pub fn validate_model_ir(model: &Model) -> IrValidationReport {
    let mut diags = Vec::new();
    let mut req_names: BTreeSet<String> = BTreeSet::new();
    let mut part_defs: BTreeMap<String, &sysml_ir::PartDef> = BTreeMap::new();

    for pkg in &model.packages {
        for m in &pkg.members {
            match m {
                PackageMember::RequirementDef(r) => {
                    req_names.insert(r.name.clone());
                    if let Some(sn) = &r.short_name {
                        req_names.insert(sn.clone());
                    }
                    req_names.insert(format!("{}::{}", pkg.name, r.name));
                }
                PackageMember::PartDef(p) => {
                    part_defs.insert(p.name.clone(), p);
                }
                _ => {}
            }
        }
    }

    for pkg in &model.packages {
        for m in &pkg.members {
            if let PackageMember::PartDef(p) = m {
                // E002: dangling satisfy
                for sat in &p.satisfies {
                    let simple = sat.requirement.rsplit("::").next().unwrap_or(&sat.requirement);
                    if !req_names.contains(&sat.requirement) && !req_names.contains(simple) {
                        diags.push(IrDiagnostic {
                            code: "E002".into(),
                            severity: IrSeverity::Error,
                            element: format!("{}::{}", pkg.name, p.name),
                            source_hint: format!("satisfy {}", sat.requirement),
                            message: format!(
                                "part `{}` satisfies unknown requirement `{}`",
                                p.name, sat.requirement
                            ),
                            suggested_fix: format!(
                                "define requirement `{}` or fix the `satisfy` target on `{}`",
                                sat.requirement, p.name
                            ),
                        });
                    }
                }
                // E001: connection endpoints referencing unknown direct child parts
                let child_names: BTreeSet<&str> = p
                    .parts
                    .iter()
                    .filter_map(|c| c.name.as_deref())
                    .collect();
                let own_ports: BTreeSet<&str> = p.ports.iter().map(|pt| pt.name.as_str()).collect();
                for conn in &p.connections {
                    for (side, endpoint_opt) in [("from", &conn.from), ("to", &conn.to)] {
                        let Some(endpoint) = endpoint_opt.as_deref() else {
                            continue;
                        };
                        let root = endpoint.split('.').next().unwrap_or(endpoint);
                        if !child_names.contains(root) && !own_ports.contains(root) {
                            diags.push(IrDiagnostic {
                                code: "E001".into(),
                                severity: IrSeverity::Error,
                                element: format!(
                                    "{}::{}::{}",
                                    pkg.name,
                                    p.name,
                                    conn.name.as_deref().unwrap_or("<unnamed>")
                                ),
                                source_hint: format!("{side} = {endpoint}"),
                                message: format!(
                                    "connection `{}` on `{}` references unknown {side} endpoint `{endpoint}`",
                                    conn.name.as_deref().unwrap_or("<unnamed>"),
                                    p.name
                                ),
                                suggested_fix: format!(
                                    "add child part/port `{root}` to `{}` or fix `{side} = {endpoint}`",
                                    p.name
                                ),
                            });
                        }
                    }
                }
            }
        }
    }

    IrValidationReport::from_diagnostics(diags)
}
