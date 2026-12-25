//! S7 TBD ledger: every escape hatch (`tbd_unit`, `tbd_value`, `custom_unit`, `#[sysml::tbd]`,
//! `#[sysml::connect(tbd = ...)]`) of a model, with its reason, owner and `resolve_by` phase.
//!
//! The ledger is built from the IR, so it works both on a Rust-built `Model` and on a model
//! lifted from emitted `.sysml` (the `@TbdMetadata::TBD` metadata round-trips through `sysml-lift`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use sysml_ir::tbd::{collect_tbd_ledger, TbdEntry};
use sysml_ir::{Model, TbdKind, TbdPhase};

/// TBD totals per kind (every kind is listed, zeros included, for stable baselines).
pub fn count_by_kind(entries: &[TbdEntry]) -> BTreeMap<String, usize> {
    let mut out: BTreeMap<String, usize> = TbdKind::ALL
        .iter()
        .map(|k| (k.as_str().to_string(), 0))
        .collect();
    for e in entries {
        *out.entry(e.kind.as_str().to_string()).or_default() += 1;
    }
    out
}

/// TBDs that `--maturity <phase>` rejects: those whose `resolve_by` is at or before `phase`.
/// The default maturity `concept` therefore only rejects TBDs due at `concept`; `release`
/// rejects every TBD.
pub fn overdue_at(entries: &[TbdEntry], maturity: TbdPhase) -> Vec<TbdEntry> {
    entries
        .iter()
        .filter(|e| e.resolve_by <= maturity)
        .cloned()
        .collect()
}

/// `rsysdsl tbd` output: the ledger plus totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TbdLedger {
    pub model: String,
    pub tbd_count: usize,
    /// Count per kind (`unit`, `value`, `element`, `channel`, `custom_unit`), zeros included.
    pub by_kind: BTreeMap<String, usize>,
    pub entries: Vec<TbdEntry>,
}

/// Build the TBD ledger report for `model`.
pub fn tbd_ledger_report(model_name: impl Into<String>, model: &Model) -> TbdLedger {
    let entries = collect_tbd_ledger(model);
    TbdLedger {
        model: model_name.into(),
        tbd_count: entries.len(),
        by_kind: count_by_kind(&entries),
        entries,
    }
}

/// Markdown rendering of a [`TbdLedger`].
pub fn render_tbd_markdown(l: &TbdLedger) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "# TBD ledger — `{}`\n", l.model);
    let kinds: Vec<String> = l
        .by_kind
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(k, n)| format!("{n} {k}"))
        .collect();
    let _ = writeln!(
        out,
        "- **TBDs:** {} open{}\n",
        l.tbd_count,
        if kinds.is_empty() {
            String::new()
        } else {
            format!(" ({})", kinds.join(", "))
        }
    );
    if l.entries.is_empty() {
        let _ = writeln!(out, "No TBDs.");
        return out;
    }
    let _ = writeln!(out, "| Element | Kind | Resolve by | Owner | Reason |");
    let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
    for e in &l.entries {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} |",
            e.element,
            e.kind.as_str(),
            e.resolve_by.as_str(),
            e.owner.as_deref().unwrap_or("—"),
            e.reason.replace('|', "\\|")
        );
    }
    out
}

/// Result of `rsysdsl tbd --baseline <file> --check` (the TBD ratchet).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TbdRatchet {
    /// `false` when the total or any per-kind count rose above the baseline.
    pub ok: bool,
    pub baseline_count: usize,
    pub current_count: usize,
    /// Kinds (and `total`) whose count rose: `kind: baseline -> current`.
    pub rose: Vec<String>,
    /// Current entries absent from the baseline (matched on element, kind and reason).
    pub new_entries: Vec<TbdEntry>,
    /// Baseline entries no longer present (resolved TBDs; lower the baseline to lock them in).
    pub resolved_entries: Vec<TbdEntry>,
}

/// Compare a current ledger with a committed baseline. Counts may fall freely; any rise (in
/// total or per kind) fails, so adding a TBD requires updating the baseline deliberately.
pub fn check_tbd_ratchet(baseline: &TbdLedger, current: &TbdLedger) -> TbdRatchet {
    let key = |e: &TbdEntry| (e.element.clone(), e.kind, e.reason.clone());
    let base_keys: std::collections::BTreeSet<_> = baseline.entries.iter().map(key).collect();
    let cur_keys: std::collections::BTreeSet<_> = current.entries.iter().map(key).collect();
    let mut rose = Vec::new();
    if current.tbd_count > baseline.tbd_count {
        rose.push(format!(
            "total: {} -> {}",
            baseline.tbd_count, current.tbd_count
        ));
    }
    for k in TbdKind::ALL {
        let b = baseline.by_kind.get(k.as_str()).copied().unwrap_or(0);
        let c = current.by_kind.get(k.as_str()).copied().unwrap_or(0);
        if c > b {
            rose.push(format!("{}: {b} -> {c}", k.as_str()));
        }
    }
    TbdRatchet {
        ok: rose.is_empty(),
        baseline_count: baseline.tbd_count,
        current_count: current.tbd_count,
        rose,
        new_entries: current
            .entries
            .iter()
            .filter(|e| !base_keys.contains(&key(e)))
            .cloned()
            .collect(),
        resolved_entries: baseline
            .entries
            .iter()
            .filter(|e| !cur_keys.contains(&key(e)))
            .cloned()
            .collect(),
    }
}
