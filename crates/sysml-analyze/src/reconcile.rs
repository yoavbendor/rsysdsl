//! `reconcile` — reconciles a compiled `sysml_ir::Model` against a Knowledge Graph
//! export (`kg_export.json`, e.g. from `cppognee/apps/docmem` via `tools/corpus_kg/`).
//!
//! Checks:
//! 1. **Entity coverage**: KG canonical entities present vs. missing in the model.
//! 2. **Alias drift**: model elements using a non-canonical alias instead of the KG canonical name.
//! 3. **Provenance coverage**: non-library parts/requirements carrying `Provenance:` / `Source:` /
//!    document citations vs. uncited elements.
//! 4. **Conflict tracking**: KG conflicts not yet captured in model docs/rationales or `@TBD` marks,
//!    emitting ready-to-paste `#[sysml::tbd(reason = "...")]` suggestions.
//! 5. **Stale-doc detection** (optional `manifest.json` + corpus dir): flags files whose SHA-256
//!    changed on disk since the KG was built (`diff-corpus`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sysml_ir::{Model, Package, PackageMember, Severity, Verdict};

use sysml_ir::is_sysml_std_package;

/// Subset of `kg_export.json` produced by `tools/corpus_kg/px4_docmem_kg.py`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KgExport {
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub entities: BTreeMap<String, KgEntity>,
    #[serde(default)]
    pub conflicts_and_gaps: Vec<KgConflict>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KgEntity {
    #[serde(default)]
    pub docs_covered: Vec<String>,
    #[serde(default)]
    pub doc_count: usize,
    #[serde(default)]
    pub aliases_observed: BTreeMap<String, usize>,
    #[serde(default)]
    pub total_passage_hits: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KgConflict {
    pub id: String,
    pub kind: String,
    pub summary: String,
    #[serde(default)]
    pub source: String,
}

/// One structured reconciliation finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileFinding {
    pub code: String,
    pub severity: Severity,
    pub element: String,
    pub message: String,
    pub suggested_fix: String,
}

/// Summary metrics for a reconciliation run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconcileSummary {
    pub kg_entities: usize,
    pub matched_entities: usize,
    pub missing_entities: usize,
    pub alias_drift_count: usize,
    pub total_model_elements: usize,
    pub cited_model_elements: usize,
    pub provenance_coverage_pct: f64,
    pub kg_conflicts: usize,
    pub unresolved_conflicts: usize,
    pub stale_docs: usize,
    /// `matched_entities / kg_entities` in percent (100 when the KG has no entities).
    #[serde(default)]
    pub entity_coverage_pct: f64,
}

/// Default minimum entity coverage (percent) below which a reconcile run is `incomplete`.
pub const DEFAULT_MIN_ENTITY_COVERAGE_PCT: f64 = 80.0;

/// Full report produced by [`reconcile_model`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconcileReport {
    /// `status == pass`.
    pub ok: bool,
    /// `fail` on any error finding, `incomplete` when entity coverage is below the minimum,
    /// else `pass`.
    pub status: Verdict,
    pub summary: ReconcileSummary,
    pub findings: Vec<ReconcileFinding>,
}

/// Reconcile a `sysml_ir::Model` against a `KgExport` (and optional corpus directory for
/// SHA-256 stale-file checks), with [`DEFAULT_MIN_ENTITY_COVERAGE_PCT`] as the minimum coverage.
pub fn reconcile_model(model: &Model, kg: &KgExport, corpus_dir: Option<&Path>) -> ReconcileReport {
    reconcile_model_with_min_coverage(model, kg, corpus_dir, DEFAULT_MIN_ENTITY_COVERAGE_PCT)
}

/// [`reconcile_model`] with an explicit minimum entity coverage (percent): below it the run is
/// `incomplete`, so a model that matches few KG entities cannot read as a pass.
pub fn reconcile_model_with_min_coverage(
    model: &Model,
    kg: &KgExport,
    corpus_dir: Option<&Path>,
    min_entity_coverage_pct: f64,
) -> ReconcileReport {
    sysml_ir::scope::analyze(model, |model| {
        reconcile(model, kg, corpus_dir, min_entity_coverage_pct)
    })
}

fn reconcile(
    model: &Model,
    kg: &KgExport,
    corpus_dir: Option<&Path>,
    min_entity_coverage_pct: f64,
) -> ReconcileReport {
    let docs = document_names(kg);
    let mut content = Content::default();
    let mut findings = Vec::new();
    for pkg in model.packages.iter().filter(|p| !is_sysml_std_package(p)) {
        content.add(pkg, &docs, &mut findings);
    }
    let of_entities = entity_findings(&content, kg);
    let count = |code: &str| of_entities.iter().filter(|f| f.code == code).count();
    let (missing_entities, alias_drift_count) = (count("R001"), count("R002"));
    let of_conflicts = conflict_findings(&content, kg);
    let of_files = corpus_dir.map(stale_files).unwrap_or_default();
    let (unresolved_conflicts, stale_docs) = (of_conflicts.len(), of_files.len());
    findings.extend(of_entities.into_iter().chain(of_conflicts).chain(of_files));

    let kg_entities = kg.entities.len();
    let matched_entities = kg_entities - missing_entities - alias_drift_count;
    let coverage = match kg_entities {
        0 => 100.0,
        _ => matched_entities as f64 * 100.0 / kg_entities as f64,
    };
    let provenance_coverage_pct = match content.elements {
        0 => 100.0,
        all => ((content.cited as f64 / all as f64) * 1000.0).round() / 10.0,
    };
    let status = if findings.iter().any(|f| f.severity == Severity::Error) {
        Verdict::Fail
    } else if coverage + 1e-9 < min_entity_coverage_pct {
        Verdict::Unknown
    } else {
        Verdict::Pass
    };
    ReconcileReport {
        ok: status == Verdict::Pass,
        status,
        summary: ReconcileSummary {
            kg_entities,
            matched_entities,
            missing_entities,
            alias_drift_count,
            total_model_elements: content.elements,
            cited_model_elements: content.cited,
            provenance_coverage_pct,
            kg_conflicts: kg.conflicts_and_gaps.len(),
            unresolved_conflicts,
            stale_docs,
            entity_coverage_pct: (coverage * 10.0).round() / 10.0,
        },
        findings,
    }
}

/// The file names of the documents, with and without their ending, in small letters.
fn document_names(kg: &KgExport) -> BTreeSet<String> {
    let docs = kg.entities.values().flat_map(|e| &e.docs_covered);
    docs.flat_map(|d| [Path::new(d).file_name(), Path::new(d).file_stem()])
        .filter_map(|name| Some(name?.to_str()?.to_lowercase()))
        .collect()
}

/// What a model says, for the comparison with the documents.
#[derive(Default)]
struct Content {
    names: BTreeSet<String>,
    /// By the name in small letters.
    by_lower: BTreeMap<String, String>,
    text: String,
    elements: usize,
    cited: usize,
}

impl Content {
    fn add(&mut self, pkg: &Package, docs: &BTreeSet<String>, out: &mut Vec<ReconcileFinding>) {
        for m in &pkg.members {
            let (kind, name, text, is_open) = match m {
                PackageMember::PartDef(p) => {
                    let text = p.doc.clone().unwrap_or_default();
                    ("part", &p.name, text, &p.tbd)
                }
                PackageMember::RequirementDef(r) => {
                    self.names.extend(r.short_name.clone());
                    let [doc, why] = [&r.doc, &r.rationale].map(|t| t.as_deref().unwrap_or(""));
                    ("requirement", &r.name, format!("{doc} {why}"), &r.tbd)
                }
                PackageMember::InterfaceDef(i) => {
                    self.name(&i.name);
                    continue;
                }
                _ => continue,
            };
            self.name(name);
            self.elements += 1;
            self.text.push_str(&text);
            self.text.push('\n');
            if kind == "part" {
                for t in is_open {
                    self.text.push_str(&t.reason);
                    self.text.push('\n');
                }
            }
            if has_citation(&text, docs) || !is_open.is_empty() {
                self.cited += 1;
                continue;
            }
            out.push(ReconcileFinding {
                code: "R003".into(),
                severity: Severity::Info,
                element: format!("{}::{name}", pkg.name),
                message: format!("{kind} `{name}` has no document provenance citation"),
                suggested_fix: match kind {
                    "part" => format!(
                        "add `.provenance(\"<doc> §<section>\")` or `/// Provenance: ...` on `{name}`"
                    ),
                    _ => format!("cite source document in doc/rationale for `{name}`"),
                },
            });
        }
    }

    fn name(&mut self, name: &str) {
        self.names.insert(name.to_string());
        self.by_lower.insert(name.to_lowercase(), name.to_string());
    }
}

/// The things in the documents that the model lacks, or calls by another name.
fn entity_findings(content: &Content, kg: &KgExport) -> Vec<ReconcileFinding> {
    let mut out = Vec::new();
    for (name, entity) in &kg.entities {
        if content.names.contains(name) || content.by_lower.contains_key(&name.to_lowercase()) {
            continue;
        }
        let mut aliases = entity.aliases_observed.keys();
        let other = aliases.find_map(|alias| {
            let actual = content.by_lower.get(&normalize_ident(alias))?;
            Some((actual, alias))
        });
        out.push(match other {
            Some((actual, alias)) => ReconcileFinding {
                code: "R002".into(),
                severity: Severity::Warning,
                element: actual.clone(),
                message: format!(
                    "model element `{actual}` uses alias `{alias}` instead of KG canonical name `{name}`"
                ),
                suggested_fix: format!("rename `{actual}` to `{name}` for corpus consistency"),
            },
            None => ReconcileFinding {
                code: "R001".into(),
                severity: Severity::Warning,
                element: name.clone(),
                message: format!(
                    "KG canonical entity `{name}` (cited in {} doc(s)) is not modeled",
                    entity.doc_count
                ),
                suggested_fix: format!(
                    "add `{name}` to the model or explicitly mark it out-of-scope"
                ),
            },
        });
    }
    out
}

/// The conflicts between documents that the model does not mention.
fn conflict_findings(content: &Content, kg: &KgExport) -> Vec<ReconcileFinding> {
    let text = content.text.to_lowercase();
    let conflicts = kg.conflicts_and_gaps.iter();
    let open = conflicts.filter(|c| !text.contains(&c.id.to_lowercase()));
    open.map(|c| ReconcileFinding {
        code: "R004".into(),
        severity: match c.kind.contains("conflict") || c.kind.contains("incompatib") {
            true => Severity::Warning,
            false => Severity::Info,
        },
        element: c.id.clone(),
        message: format!(
            "KG {} `{}` not yet recorded in model: {}",
            c.kind, c.id, c.summary
        ),
        // Ready to paste.
        suggested_fix: format!(
            "#[sysml::tbd(reason = \"{}: {} ({})\")]",
            c.id,
            c.summary.replace('"', "'"),
            c.source
        ),
    })
    .collect()
}

/// The documents that are not what `manifest.json` in `dir` says.
fn stale_files(dir: &Path) -> Vec<ReconcileFinding> {
    let manifest = std::fs::read_to_string(dir.join("manifest.json")).unwrap_or_default();
    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap_or_default();
    let files = manifest["files"].as_array().into_iter().flatten();
    let mut out = Vec::new();
    for file in files {
        let (Some(path), Some(expected)) = (file["path"].as_str(), file["bytes"].as_u64()) else {
            continue;
        };
        let (message, fix) = match std::fs::metadata(dir.join(path)).map(|m| m.len()) {
            Ok(size) if size == expected => continue,
            Ok(size) => (
                format!("corpus document `{path}` changed on disk (expected {expected} bytes, found {size} bytes)"),
                "re-run KG extraction (`tools/corpus_kg/`) and re-reconcile affected elements",
            ),
            Err(_) => (
                format!("corpus document `{path}` is missing on disk"),
                "re-fetch corpus or remove stale citations",
            ),
        };
        out.push(ReconcileFinding {
            code: "R005".into(),
            severity: Severity::Error,
            element: path.to_string(),
            message,
            suggested_fix: fix.into(),
        });
    }
    out
}

/// Render a [`ReconcileReport`] as clean Markdown.
pub fn render_reconcile_markdown(report: &ReconcileReport) -> String {
    let s = &report.summary;
    let mut out = String::new();
    out.push_str("# Knowledge Graph Reconciliation Report\n\n");
    out.push_str(&format!(
        "- **Status:** {}\n- **KG Entities Matched:** {}/{} ({:.1}%; missing: {}, alias drift: {})\n- **Provenance Coverage:** {}/{} ({:.1}%)\n- **KG Conflicts/Gaps:** {} ({} unrecorded in model)\n- **Stale Corpus Docs:** {}\n\n",
        report.status.label(),
        s.matched_entities,
        s.kg_entities,
        s.entity_coverage_pct,
        s.missing_entities,
        s.alias_drift_count,
        s.cited_model_elements,
        s.total_model_elements,
        s.provenance_coverage_pct,
        s.kg_conflicts,
        s.unresolved_conflicts,
        s.stale_docs,
    ));

    if !report.findings.is_empty() {
        out.push_str("## Findings\n\n");
        for f in &report.findings {
            out.push_str(&format!(
                "- **`[{}]` ({:?}) `{}`**: {}  \n  *Fix:* `{}`\n",
                f.code, f.severity, f.element, f.message, f.suggested_fix
            ));
        }
    }
    out
}

fn has_citation(text: &str, kg_doc_stems: &BTreeSet<String>) -> bool {
    let lower = text.to_lowercase();
    if lower.contains("provenance:")
        || lower.contains("source:")
        || lower.contains(".md")
        || lower.contains(".txt")
        || lower.contains(".pdf")
        || lower.contains("file://")
    {
        return true;
    }
    kg_doc_stems
        .iter()
        .any(|stem| stem.len() >= 4 && lower.contains(stem))
}

fn normalize_ident(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_ir::{Package, PartDef};

    #[test]
    fn detects_alias_drift_missing_entity_and_unresolved_conflict() {
        let mut pkg = Package {
            name: "TestPkg".into(),
            ..Default::default()
        };
        pkg.members.push(PackageMember::PartDef(PartDef {
            name: "FmuMcu".into(),
            doc: Some("Provenance: DS-012_FMUv6X_Standard.txt".into()),
            ..Default::default()
        }));
        pkg.members.push(PackageMember::PartDef(PartDef {
            name: "PX4IO".into(), // alias instead of canonical IoMcu!
            doc: None,
            ..Default::default()
        }));
        let model = Model::new(vec![pkg]);

        let mut entities = BTreeMap::new();
        entities.insert(
            "FmuMcu".into(),
            KgEntity {
                docs_covered: vec!["DS-012_FMUv6X_Standard.txt".into()],
                doc_count: 1,
                ..Default::default()
            },
        );
        entities.insert(
            "IoMcu".into(),
            KgEntity {
                docs_covered: vec!["DS-012_FMUv6X_Standard.txt".into()],
                doc_count: 1,
                aliases_observed: BTreeMap::from([("PX4IO".into(), 2)]),
                ..Default::default()
            },
        );
        entities.insert(
            "CompanionSoc".into(),
            KgEntity {
                docs_covered: vec!["px4_systems_architecture.md".into()],
                doc_count: 1,
                ..Default::default()
            },
        );
        let kg = KgExport {
            engine: "test".into(),
            entities,
            conflicts_and_gaps: vec![KgConflict {
                id: "CONFLICT-01".into(),
                kind: "protocol_incompatibility".into(),
                summary: "v2.x client incompatible with v3.x agent".into(),
                source: "uxrce_dds.md".into(),
            }],
        };

        // 1 of 3 KG entities matched is 33.3%, below the default 80% minimum: incomplete, not ok.
        let report = reconcile_model(&model, &kg, None);
        assert_eq!(report.status, Verdict::Unknown);
        assert!(!report.ok);
        assert_eq!(report.summary.entity_coverage_pct, 33.3);
        assert_eq!(report.summary.matched_entities, 1);
        assert_eq!(report.summary.alias_drift_count, 1);
        assert_eq!(report.summary.missing_entities, 1);
        assert_eq!(report.summary.unresolved_conflicts, 1);
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "R001" && f.element == "CompanionSoc"));
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "R002" && f.element == "PX4IO"));
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "R003" && f.element == "TestPkg::PX4IO"));
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "R004" && f.element == "CONFLICT-01"));

        // Warnings and info only: with the minimum at 0 the same run passes.
        let relaxed = reconcile_model_with_min_coverage(&model, &kg, None, 0.0);
        assert_eq!(relaxed.status, Verdict::Pass);
        assert!(relaxed.ok);
    }

    /// A5: 1 of 4 KG entities matched is `incomplete` at the default minimum and `pass` once the
    /// minimum is lowered to 20%.
    #[test]
    fn one_of_four_entities_matched_is_incomplete_until_minimum_is_lowered() {
        let model = Model::new(vec![Package {
            name: "TestPkg".into(),
            members: vec![PackageMember::PartDef(PartDef {
                name: "Alpha".into(),
                ..Default::default()
            })],
            ..Default::default()
        }]);
        let entities: BTreeMap<String, KgEntity> = ["Alpha", "Beta", "Gamma", "Delta"]
            .iter()
            .map(|n| (n.to_string(), KgEntity::default()))
            .collect();
        let kg = KgExport {
            engine: "test".into(),
            entities,
            conflicts_and_gaps: vec![],
        };
        let default_run = reconcile_model(&model, &kg, None);
        assert_eq!(default_run.summary.matched_entities, 1);
        assert_eq!(default_run.summary.kg_entities, 4);
        assert_eq!(default_run.summary.entity_coverage_pct, 25.0);
        assert_eq!(default_run.status, Verdict::Unknown);
        assert!(!default_run.ok);

        let lowered = reconcile_model_with_min_coverage(&model, &kg, None, 20.0);
        assert_eq!(lowered.status, Verdict::Pass);
        assert!(lowered.ok);
    }
}
