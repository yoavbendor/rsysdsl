//! Model diff and recall over the canonical element listing (`elements`).
//!
//! * [`diff_models`]: what changed between two models, matched by qualified path.
//! * [`recall`]: how much of a reference model a candidate model contains.
//!
//! Units are compared by SI value and dimension, so `1 kg` and `1000 g` are the same value.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use sysml_core::units::parse_unit;
use sysml_ir::Model;

use crate::elements::{list_elements, list_with_ends, Element, Listed};
use crate::reconcile::KgExport;

/// Fixed rendering order of change kinds in [`summary_line`].
pub const CHANGE_ORDER: [&str; 11] = [
    "added",
    "removed",
    "connection_added",
    "connection_removed",
    "renamed",
    "value_changed",
    "type_changed",
    "multiplicity_changed",
    "source_changed",
    "tbd_added",
    "tbd_resolved",
];

/// Recall categories, in report order.
pub const RECALL_CATEGORIES: [&str; 5] = [
    "parts",
    "ports",
    "connections",
    "attributes",
    "requirements",
];

const RELATIONSHIP_KINDS: [&str; 6] = [
    "connection",
    "flow",
    "binding",
    "satisfy",
    "verify",
    "allocation",
];

/// Maximum number of missing reference paths listed per category.
const MISSING_CAP: usize = 50;

/// One difference between two models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub change: String,
    /// Path in the old model (the new path for `added`).
    pub path: String,
    pub kind: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiffReport {
    pub old_label: String,
    pub new_label: String,
    pub changes: Vec<Change>,
    pub summary: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecallCategory {
    pub category: String,
    pub reference: usize,
    pub matched: usize,
    pub recall_pct: f64,
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecallReport {
    pub reference_label: String,
    pub candidate_label: String,
    pub categories: Vec<RecallCategory>,
    pub value_matches: usize,
    pub value_total: usize,
    pub overall_pct: f64,
}

fn is_relationship(kind: &str) -> bool {
    RELATIONSHIP_KINDS.contains(&kind)
}

fn show_value(e: &Element) -> Option<String> {
    match (&e.value, &e.unit) {
        (Some(v), Some(u)) => Some(format!("{v} {u}")),
        (Some(v), None) => Some(v.clone()),
        (None, Some(u)) => Some(u.clone()),
        (None, None) => None,
    }
}

/// `true` when two unit strings denote the same physical dimension (or both are dimensionless).
fn same_dimension(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => match (parse_unit(x), parse_unit(y)) {
            (Some(p), Some(q)) => p == q,
            _ => x.trim() == y.trim(),
        },
        _ => false,
    }
}

/// The `value_changed` rule: numeric values compare in SI base units (relative tolerance 1e-9)
/// and a dimension change is always a change; otherwise `(value, unit)` must match.
pub fn value_differs(o: &Element, n: &Element) -> bool {
    match (o.value_si, n.value_si) {
        (Some(a), Some(b)) => {
            if !same_dimension(o.unit.as_deref(), n.unit.as_deref()) {
                return true;
            }
            let scale = a.abs().max(b.abs());
            (a - b).abs() > 1e-9 * scale
        }
        _ => o.value != n.value || o.unit != n.unit,
    }
}

/// Diff two models. Elements are matched by path (and kind); a removed/added pair with the same
/// kind, type, parent and identical descendants is reported once as `renamed`.
pub fn diff_models(old: &Model, new: &Model) -> DiffReport {
    let old_els = list_elements(old);
    let new_els = list_elements(new);
    let new_by_path: HashMap<&str, usize> = new_els
        .iter()
        .enumerate()
        .map(|(j, e)| (e.path.as_str(), j))
        .collect();

    let mut changes = Vec::new();
    let mut old_matched = vec![false; old_els.len()];
    let mut new_matched = vec![false; new_els.len()];
    for (i, o) in old_els.iter().enumerate() {
        let Some(&j) = new_by_path.get(o.path.as_str()) else {
            continue;
        };
        let n = &new_els[j];
        if n.kind != o.kind {
            continue;
        }
        old_matched[i] = true;
        new_matched[j] = true;
        compare(o, n, &mut changes);
    }

    let old_children = children_index(&old_els);
    let new_children = children_index(&new_els);
    let removed: Vec<usize> = (0..old_els.len()).filter(|&i| !old_matched[i]).collect();
    let added: Vec<usize> = (0..new_els.len()).filter(|&j| !new_matched[j]).collect();

    let mut added_by_sig: BTreeMap<Sig, Vec<usize>> = BTreeMap::new();
    for &j in &added {
        added_by_sig
            .entry(signature(&new_els, &new_children, j))
            .or_default()
            .push(j);
    }

    let mut suppressed_old = vec![false; old_els.len()];
    let mut suppressed_new = vec![false; new_els.len()];
    let mut renames: Vec<(usize, usize)> = Vec::new();
    for &i in &removed {
        if suppressed_old[i] {
            continue;
        }
        let sig = signature(&old_els, &old_children, i);
        let Some(cands) = added_by_sig.get(&sig) else {
            continue;
        };
        let Some(&j) = cands.iter().find(|&&j| !suppressed_new[j]) else {
            continue;
        };
        renames.push((i, j));
        for k in subtree(&old_els, &old_children, i) {
            suppressed_old[k] = true;
        }
        for k in subtree(&new_els, &new_children, j) {
            suppressed_new[k] = true;
        }
    }

    for &(i, j) in &renames {
        changes.push(Change {
            change: "renamed".to_string(),
            path: old_els[i].path.clone(),
            kind: old_els[i].kind.clone(),
            old: Some(old_els[i].path.clone()),
            new: Some(new_els[j].path.clone()),
        });
    }
    for &i in &removed {
        if suppressed_old[i] {
            continue;
        }
        let e = &old_els[i];
        changes.push(Change {
            change: if is_relationship(&e.kind) {
                "connection_removed"
            } else {
                "removed"
            }
            .to_string(),
            path: e.path.clone(),
            kind: e.kind.clone(),
            old: show_value(e),
            new: None,
        });
    }
    for &j in &added {
        if suppressed_new[j] {
            continue;
        }
        let e = &new_els[j];
        changes.push(Change {
            change: if is_relationship(&e.kind) {
                "connection_added"
            } else {
                "added"
            }
            .to_string(),
            path: e.path.clone(),
            kind: e.kind.clone(),
            old: None,
            new: show_value(e),
        });
    }

    changes.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.change.cmp(&b.change)));
    let mut summary: BTreeMap<String, usize> = BTreeMap::new();
    for c in &changes {
        *summary.entry(c.change.clone()).or_insert(0) += 1;
    }
    DiffReport {
        old_label: String::new(),
        new_label: String::new(),
        changes,
        summary,
    }
}

/// (kind, type, parent, sorted descendants). Descendants are (relative path, kind, type, value,
/// unit, multiplicity).
type ChildSig = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);
type Sig = (String, Option<String>, Option<String>, Vec<ChildSig>);

fn children_index(els: &[Element]) -> HashMap<String, Vec<usize>> {
    let mut m: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, e) in els.iter().enumerate() {
        if let Some(p) = &e.parent {
            m.entry(p.clone()).or_default().push(i);
        }
    }
    m
}

/// `root` and all its descendants (root first).
fn subtree(els: &[Element], children: &HashMap<String, Vec<usize>>, root: usize) -> Vec<usize> {
    let mut out = vec![root];
    let mut stack = vec![root];
    while let Some(k) = stack.pop() {
        if let Some(cs) = children.get(&els[k].path) {
            for &c in cs {
                out.push(c);
                stack.push(c);
            }
        }
    }
    out
}

fn signature(els: &[Element], children: &HashMap<String, Vec<usize>>, root: usize) -> Sig {
    let r = &els[root];
    let mut kids: Vec<ChildSig> = subtree(els, children, root)
        .into_iter()
        .skip(1)
        .map(|k| {
            let e = &els[k];
            let rel = e.path.get(r.path.len()..).unwrap_or(&e.path).to_string();
            (
                rel,
                e.kind.clone(),
                e.type_name.clone().unwrap_or_default(),
                e.value.clone(),
                e.unit.clone(),
                e.multiplicity.clone(),
            )
        })
        .collect();
    kids.sort();
    (r.kind.clone(), r.type_name.clone(), r.parent.clone(), kids)
}

fn compare(o: &Element, n: &Element, out: &mut Vec<Change>) {
    let mk = |change: &str, old: Option<String>, new: Option<String>| Change {
        change: change.to_string(),
        path: n.path.clone(),
        kind: n.kind.clone(),
        old,
        new,
    };
    if value_differs(o, n) {
        out.push(mk("value_changed", show_value(o), show_value(n)));
    }
    if o.type_name != n.type_name {
        out.push(mk("type_changed", o.type_name.clone(), n.type_name.clone()));
    }
    if o.multiplicity != n.multiplicity {
        out.push(mk(
            "multiplicity_changed",
            o.multiplicity.clone(),
            n.multiplicity.clone(),
        ));
    }
    if o.doc != n.doc {
        out.push(mk("source_changed", o.doc.clone(), n.doc.clone()));
    }
    if !o.tbd && n.tbd {
        out.push(mk("tbd_added", None, Some("tbd".to_string())));
    }
    if o.tbd && !n.tbd {
        out.push(mk("tbd_resolved", Some("tbd".to_string()), None));
    }
}

/// `1 kind, 2 kind, ...` in [`CHANGE_ORDER`]; `diff: no changes` when empty.
pub fn summary_line(report: &DiffReport) -> String {
    let parts: Vec<String> = CHANGE_ORDER
        .iter()
        .filter_map(|k| {
            report
                .summary
                .get(*k)
                .filter(|n| **n > 0)
                .map(|n| format!("{n} {k}"))
        })
        .collect();
    if parts.is_empty() {
        "diff: no changes".to_string()
    } else {
        format!("diff: {}", parts.join(", "))
    }
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn cell_opt(s: &Option<String>) -> String {
    s.as_deref().map(cell).unwrap_or_default()
}

/// Markdown report: header, summary line and one table row per change.
pub fn render_markdown(report: &DiffReport) -> String {
    let mut s = String::new();
    s.push_str("# Model diff\n\n");
    s.push_str(&format!("- old: `{}`\n", report.old_label));
    s.push_str(&format!("- new: `{}`\n\n", report.new_label));
    s.push_str(&summary_line(report));
    s.push('\n');
    if !report.changes.is_empty() {
        s.push_str("\n| change | kind | path | old | new |\n|---|---|---|---|---|\n");
        for c in &report.changes {
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                c.change,
                c.kind,
                cell(&c.path),
                cell_opt(&c.old),
                cell_opt(&c.new)
            ));
        }
    }
    s
}

fn name_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Leaf of a qualified path, without a `#n` dedup suffix.
fn path_leaf(path: &str) -> &str {
    let base = match path.rsplit_once('#') {
        Some((b, n)) if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => b,
        _ => path,
    };
    base.rsplit("::").next().unwrap_or(base)
}

fn endpoint_leaf(s: &str) -> &str {
    s.rsplit(|c: char| c == '.' || c == ':').next().unwrap_or(s)
}

/// Identity key within a category: normalised leaf name, or both endpoint leaves for
/// relationships.
fn match_key(l: &Listed) -> String {
    match &l.ends {
        Some((a, b)) => format!(
            "{}->{}",
            name_key(endpoint_leaf(a)),
            name_key(endpoint_leaf(b))
        ),
        None => name_key(path_leaf(&l.element.path)),
    }
}

fn category(e: &Element) -> Option<&'static str> {
    match e.kind.as_str() {
        "part_def" | "part" => Some("parts"),
        "port_def" | "port" => Some("ports"),
        "connection" | "flow" | "binding" | "allocation" => Some("connections"),
        "attribute" if e.value.is_some() => Some("attributes"),
        "requirement_def" | "requirement" | "satisfy" => Some("requirements"),
        _ => None,
    }
}

/// normalised name -> KG entity indices whose key or observed aliases contain that name.
fn entity_names(kg: &KgExport) -> HashMap<String, BTreeSet<usize>> {
    let mut m: HashMap<String, BTreeSet<usize>> = HashMap::new();
    for (idx, (key, ent)) in kg.entities.iter().enumerate() {
        let names =
            std::iter::once(key.as_str()).chain(ent.aliases_observed.keys().map(String::as_str));
        for name in names {
            let k = name_key(name);
            if !k.is_empty() {
                m.entry(k).or_default().insert(idx);
            }
        }
    }
    m
}

fn aliased(ents: &HashMap<String, BTreeSet<usize>>, a: &str, b: &str) -> bool {
    match (ents.get(a), ents.get(b)) {
        (Some(x), Some(y)) => x.intersection(y).next().is_some(),
        _ => false,
    }
}

fn pct(matched: usize, reference: usize) -> f64 {
    if reference == 0 {
        return 100.0;
    }
    (matched as f64 * 10000.0 / reference as f64).round() / 100.0
}

/// How much of `reference` the `candidate` contains. Each reference element is matched, in
/// order, by (a) same path, (b) same category and normalised leaf name (endpoints for
/// relationships), (c) same leaf name via a KG entity's aliases. A candidate matches once.
pub fn recall(reference: &Model, candidate: &Model, kg: Option<&KgExport>) -> RecallReport {
    let refs = list_with_ends(reference);
    let cands = list_with_ends(candidate);

    let mut by_path: HashMap<&str, usize> = HashMap::new();
    let mut by_key: HashMap<(&'static str, String), Vec<usize>> = HashMap::new();
    for (ci, c) in cands.iter().enumerate() {
        by_path.insert(c.element.path.as_str(), ci);
        if let Some(cat) = category(&c.element) {
            by_key.entry((cat, match_key(c))).or_default().push(ci);
        }
    }
    let entities = kg.map(entity_names).unwrap_or_default();

    let mut used = vec![false; cands.len()];
    let mut matched: Vec<Option<usize>> = vec![None; refs.len()];
    // Pass 0: same path. Pass 1: same category and leaf key. Pass 2: KG aliases. Exact path
    // matches are claimed first, so a leaf-name match cannot take a candidate that a
    // reference element names exactly.
    for pass in 0..3 {
        for (ri, r) in refs.iter().enumerate() {
            let Some(cat) = category(&r.element) else {
                continue;
            };
            if matched[ri].is_some() {
                continue;
            }
            let found = match pass {
                0 => by_path
                    .get(r.element.path.as_str())
                    .copied()
                    .filter(|&ci| !used[ci] && category(&cands[ci].element) == Some(cat)),
                1 => by_key
                    .get(&(cat, match_key(r)))
                    .and_then(|list| list.iter().copied().find(|&ci| !used[ci])),
                _ => {
                    let rk = name_key(path_leaf(&r.element.path));
                    if r.ends.is_some() || entities.is_empty() {
                        None
                    } else {
                        (0..cands.len()).find(|&ci| {
                            !used[ci]
                                && cands[ci].ends.is_none()
                                && category(&cands[ci].element) == Some(cat)
                                && aliased(
                                    &entities,
                                    &rk,
                                    &name_key(path_leaf(&cands[ci].element.path)),
                                )
                        })
                    }
                }
            };
            if let Some(ci) = found {
                used[ci] = true;
                matched[ri] = Some(ci);
            }
        }
    }

    let mut categories: Vec<RecallCategory> = RECALL_CATEGORIES
        .iter()
        .map(|c| RecallCategory {
            category: c.to_string(),
            reference: 0,
            matched: 0,
            recall_pct: 0.0,
            missing: Vec::new(),
        })
        .collect();
    let mut value_matches = 0;
    let mut value_total = 0;
    for (ri, r) in refs.iter().enumerate() {
        let Some(cat) = category(&r.element) else {
            continue;
        };
        let idx = RECALL_CATEGORIES
            .iter()
            .position(|c| *c == cat)
            .unwrap_or_default();
        let cell = &mut categories[idx];
        cell.reference += 1;
        if cat == "attributes" {
            value_total += 1;
        }
        match matched[ri] {
            Some(ci) => {
                cell.matched += 1;
                if cat == "attributes" && !value_differs(&r.element, &cands[ci].element) {
                    value_matches += 1;
                }
            }
            None => {
                if cell.missing.len() < MISSING_CAP {
                    cell.missing.push(r.element.path.clone());
                }
            }
        }
    }
    let mut total_ref = 0;
    let mut total_matched = 0;
    for cell in &mut categories {
        cell.recall_pct = pct(cell.matched, cell.reference);
        total_ref += cell.reference;
        total_matched += cell.matched;
    }
    RecallReport {
        reference_label: String::new(),
        candidate_label: String::new(),
        categories,
        value_matches,
        value_total,
        overall_pct: pct(total_matched, total_ref),
    }
}

/// Markdown recall report: per-category table, overall figure and missing reference paths.
pub fn render_recall_markdown(report: &RecallReport) -> String {
    let mut s = String::new();
    s.push_str("# Model recall\n\n");
    s.push_str(&format!("- reference: `{}`\n", report.reference_label));
    s.push_str(&format!("- candidate: `{}`\n\n", report.candidate_label));
    s.push_str("| category | reference | matched | recall % |\n|---|---|---|---|\n");
    for c in &report.categories {
        s.push_str(&format!(
            "| {} | {} | {} | {:.2} |\n",
            c.category, c.reference, c.matched, c.recall_pct
        ));
    }
    s.push_str(&format!(
        "\nOverall: {:.2}% of reference elements matched.\n",
        report.overall_pct
    ));
    s.push_str(&format!(
        "Attribute values equal: {} of {} reference attributes with a value.\n",
        report.value_matches, report.value_total
    ));
    for c in report.categories.iter().filter(|c| !c.missing.is_empty()) {
        s.push_str(&format!("\n## Missing: {}\n\n", c.category));
        for p in &c.missing {
            s.push_str(&format!("- `{p}`\n"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reconcile::KgEntity;
    use sysml_ir::{
        AttributeUsage, ConnectionUsage, Multiplicity, Package, PackageMember, PartDef, PartUsage,
        RequirementDef, SatisfyStmt, TbdKind, TbdMark,
    };

    fn model(members: Vec<PackageMember>) -> Model {
        Model::new(vec![Package {
            name: "Pkg".into(),
            members,
            ..Default::default()
        }])
    }

    fn attr(name: &str, value: &str, unit: &str) -> AttributeUsage {
        AttributeUsage {
            name: Some(name.into()),
            value: Some(value.into()),
            unit: Some(unit.into()),
            ..Default::default()
        }
    }

    fn part_def(name: &str, attributes: Vec<AttributeUsage>) -> PackageMember {
        PackageMember::PartDef(PartDef {
            name: name.into(),
            attributes,
            ..Default::default()
        })
    }

    fn pairs(r: &DiffReport) -> Vec<(String, String)> {
        r.changes
            .iter()
            .map(|c| (c.change.clone(), c.path.clone()))
            .collect()
    }

    fn pair(change: &str, path: &str) -> (String, String) {
        (change.to_string(), path.to_string())
    }

    #[test]
    fn identical_models_have_no_changes() {
        let m = model(vec![part_def("Engine", vec![attr("mass", "5", "kg")])]);
        let r = diff_models(&m, &m.clone());
        assert!(r.changes.is_empty());
        assert_eq!(summary_line(&r), "diff: no changes");
    }

    #[test]
    fn added_part_is_reported() {
        let old = model(vec![part_def("A", vec![])]);
        let new = model(vec![part_def("A", vec![]), part_def("B", vec![])]);
        let r = diff_models(&old, &new);
        assert_eq!(pairs(&r), vec![pair("added", "Pkg::B")]);
        assert_eq!(r.summary.get("added"), Some(&1));
    }

    #[test]
    fn removed_attribute_is_reported() {
        let old = model(vec![part_def("A", vec![attr("mass", "5", "kg")])]);
        let new = model(vec![part_def("A", vec![])]);
        let r = diff_models(&old, &new);
        assert_eq!(pairs(&r), vec![pair("removed", "Pkg::A::mass")]);
    }

    #[test]
    fn value_change_five_to_six_kg() {
        let old = model(vec![part_def("A", vec![attr("mass", "5", "kg")])]);
        let new = model(vec![part_def("A", vec![attr("mass", "6", "kg")])]);
        let r = diff_models(&old, &new);
        assert_eq!(pairs(&r), vec![pair("value_changed", "Pkg::A::mass")]);
        assert_eq!(r.changes[0].old.as_deref(), Some("5 kg"));
        assert_eq!(r.changes[0].new.as_deref(), Some("6 kg"));
    }

    #[test]
    fn same_value_in_other_unit_is_not_a_change() {
        let old = model(vec![part_def("A", vec![attr("mass", "1", "kg")])]);
        let new = model(vec![part_def("A", vec![attr("mass", "1000", "g")])]);
        assert!(diff_models(&old, &new).changes.is_empty());
    }

    #[test]
    fn dimension_change_is_a_value_change() {
        let old = model(vec![part_def("A", vec![attr("len", "5", "kg")])]);
        let new = model(vec![part_def("A", vec![attr("len", "5", "m")])]);
        let r = diff_models(&old, &new);
        assert_eq!(pairs(&r), vec![pair("value_changed", "Pkg::A::len")]);
    }

    #[test]
    fn type_and_multiplicity_changes() {
        let old = model(vec![PackageMember::PartUsage(PartUsage {
            name: Some("wheel".into()),
            type_names: vec!["Wheel".into()],
            ..Default::default()
        })]);
        let new = model(vec![PackageMember::PartUsage(PartUsage {
            name: Some("wheel".into()),
            type_names: vec!["Tyre".into()],
            multiplicity: Some(Multiplicity::new(Some("1"), "4")),
            ..Default::default()
        })]);
        let r = diff_models(&old, &new);
        assert_eq!(
            pairs(&r),
            vec![
                pair("multiplicity_changed", "Pkg::wheel"),
                pair("type_changed", "Pkg::wheel"),
            ]
        );
        assert_eq!(r.changes[1].old.as_deref(), Some("Wheel"));
        assert_eq!(r.changes[1].new.as_deref(), Some("Tyre"));
    }

    #[test]
    fn tbd_resolved_is_reported() {
        let mut with_tbd = AttributeUsage {
            name: Some("mass".into()),
            ..Default::default()
        };
        with_tbd.tbd = vec![TbdMark::new(TbdKind::Value, "unknown")];
        let old = model(vec![part_def("A", vec![with_tbd])]);
        let new = model(vec![part_def("A", vec![attr("mass", "5", "kg")])]);
        let r = diff_models(&old, &new);
        assert!(pairs(&r).contains(&pair("tbd_resolved", "Pkg::A::mass")));
        assert!(!pairs(&r).iter().any(|(c, _)| c == "tbd_added"));
    }

    #[test]
    fn source_change_is_doc_text() {
        let old = model(vec![PackageMember::PartDef(PartDef {
            name: "A".into(),
            doc: Some("old text".into()),
            ..Default::default()
        })]);
        let new = model(vec![PackageMember::PartDef(PartDef {
            name: "A".into(),
            doc: Some("new  text".into()),
            ..Default::default()
        })]);
        let r = diff_models(&old, &new);
        assert_eq!(pairs(&r), vec![pair("source_changed", "Pkg::A")]);
    }

    #[test]
    fn connection_added_uses_connection_change_kind() {
        let old = model(vec![part_def("A", vec![])]);
        let new = model(vec![PackageMember::PartDef(PartDef {
            name: "A".into(),
            connections: vec![ConnectionUsage {
                from: Some("x.p".into()),
                to: Some("y.q".into()),
                ..Default::default()
            }],
            ..Default::default()
        })]);
        let r = diff_models(&old, &new);
        assert_eq!(
            pairs(&r),
            vec![pair("connection_added", "Pkg::A::connect(x.p->y.q)")]
        );
    }

    #[test]
    fn rename_with_identical_children_is_one_renamed_change() {
        let old = model(vec![part_def("X", vec![attr("mass", "5", "kg")])]);
        let new = model(vec![part_def("Y", vec![attr("mass", "5", "kg")])]);
        let r = diff_models(&old, &new);
        assert_eq!(r.changes.len(), 1);
        let c = &r.changes[0];
        assert_eq!(c.change, "renamed");
        assert_eq!(c.old.as_deref(), Some("Pkg::X"));
        assert_eq!(c.new.as_deref(), Some("Pkg::Y"));
        assert_eq!(r.summary.get("renamed"), Some(&1));
    }

    #[test]
    fn rename_with_changed_children_is_remove_plus_add() {
        let old = model(vec![part_def("X", vec![attr("mass", "5", "kg")])]);
        let new = model(vec![part_def("Y", vec![attr("mass", "6", "kg")])]);
        let r = diff_models(&old, &new);
        assert!(!r.changes.iter().any(|c| c.change == "renamed"));
        assert_eq!(
            pairs(&r),
            vec![
                pair("removed", "Pkg::X"),
                pair("removed", "Pkg::X::mass"),
                pair("added", "Pkg::Y"),
                pair("added", "Pkg::Y::mass"),
            ]
        );
    }

    #[test]
    fn renamed_part_with_identical_children_matches_inside_its_owner() {
        let owner = |child: &str| {
            PackageMember::PartDef(PartDef {
                name: "Car".into(),
                parts: vec![PartUsage {
                    name: Some(child.into()),
                    attributes: vec![attr("mass", "900", "kg")],
                    ..Default::default()
                }],
                ..Default::default()
            })
        };
        let r = diff_models(&model(vec![owner("wheel")]), &model(vec![owner("tyre")]));
        assert_eq!(
            r.changes
                .iter()
                .map(|c| c.change.as_str())
                .collect::<Vec<_>>(),
            vec!["renamed"]
        );
        assert_eq!(r.changes[0].path, "Pkg::Car::wheel");
    }

    #[test]
    fn recall_missing_one_of_two_parts_is_fifty_percent() {
        let reference = model(vec![part_def("A", vec![]), part_def("B", vec![])]);
        let candidate = model(vec![part_def("A", vec![])]);
        let r = recall(&reference, &candidate, None);
        let parts = r.categories.iter().find(|c| c.category == "parts").unwrap();
        assert_eq!((parts.reference, parts.matched), (2, 1));
        assert_eq!(parts.recall_pct, 50.0);
        assert_eq!(parts.missing, vec!["Pkg::B".to_string()]);
    }

    #[test]
    fn recall_matches_leaf_name_across_packages() {
        let reference = model(vec![part_def("Engine", vec![])]);
        let candidate = Model::new(vec![Package {
            name: "Other".into(),
            members: vec![part_def("engine", vec![])],
            ..Default::default()
        }]);
        let r = recall(&reference, &candidate, None);
        let parts = r.categories.iter().find(|c| c.category == "parts").unwrap();
        assert_eq!(parts.matched, 1);
        assert_eq!(parts.recall_pct, 100.0);
    }

    #[test]
    fn recall_matches_kg_aliases() {
        let reference = model(vec![part_def("Flight Controller", vec![])]);
        let candidate = model(vec![part_def("fmu", vec![])]);
        let mut aliases = BTreeMap::new();
        aliases.insert("Flight Controller".to_string(), 3usize);
        aliases.insert("fmu".to_string(), 1usize);
        let mut kg = KgExport::default();
        kg.entities.insert(
            "FlightController".to_string(),
            KgEntity {
                aliases_observed: aliases,
                ..Default::default()
            },
        );
        let without = recall(&reference, &candidate, None);
        let with = recall(&reference, &candidate, Some(&kg));
        let parts = |r: &RecallReport| r.categories[0].matched;
        assert_eq!(parts(&without), 0);
        assert_eq!(parts(&with), 1);
    }

    #[test]
    fn recall_counts_value_matches_on_attributes() {
        let reference = model(vec![part_def(
            "A",
            vec![attr("mass", "5", "kg"), attr("power", "10", "W")],
        )]);
        let candidate = model(vec![part_def(
            "A",
            vec![attr("mass", "5000", "g"), attr("power", "11", "W")],
        )]);
        let r = recall(&reference, &candidate, None);
        assert_eq!(r.value_total, 2);
        assert_eq!(r.value_matches, 1);
        let attrs = r
            .categories
            .iter()
            .find(|c| c.category == "attributes")
            .unwrap();
        assert_eq!(attrs.matched, 2);
    }

    #[test]
    fn recall_relationships_match_by_endpoint_leaves() {
        let rel = |from: &str, to: &str| {
            PackageMember::PartDef(PartDef {
                name: "A".into(),
                connections: vec![ConnectionUsage {
                    from: Some(from.into()),
                    to: Some(to.into()),
                    ..Default::default()
                }],
                ..Default::default()
            })
        };
        let reference = model(vec![rel("pump.outlet", "tank.inlet")]);
        let candidate = model(vec![rel("x.Outlet", "y.inlet")]);
        let r = recall(&reference, &candidate, None);
        let conns = r
            .categories
            .iter()
            .find(|c| c.category == "connections")
            .unwrap();
        assert_eq!(conns.reference, 1);
        assert_eq!(conns.matched, 1);
    }

    #[test]
    fn recall_satisfy_is_a_requirement_element() {
        let req = PackageMember::RequirementDef(RequirementDef {
            name: "R1".into(),
            ..Default::default()
        });
        let sat = PackageMember::Satisfy(SatisfyStmt {
            requirement: "R1".into(),
            by: Some("A".into()),
            ..Default::default()
        });
        let reference = model(vec![req.clone(), sat.clone()]);
        let candidate = model(vec![req]);
        let r = recall(&reference, &candidate, None);
        let reqs = r
            .categories
            .iter()
            .find(|c| c.category == "requirements")
            .unwrap();
        assert_eq!((reqs.reference, reqs.matched), (2, 1));
        assert!(render_recall_markdown(&r).contains("requirements"));
    }
}
