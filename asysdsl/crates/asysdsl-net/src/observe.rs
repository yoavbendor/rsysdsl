//! Lightweight, zero-`rnanoarrow` observer storing state metadata, exact change history,
//! discrete events, JSONL serialization, and glob queries at any timestamp.

use crate::spec::TraceLevel;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type StateId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StateKind {
    Num,
    Enum,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateMeta {
    pub id: StateId,
    pub path: String,
    pub kind: StateKind,
    #[serde(default)]
    pub unit: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub literals: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub t_ns: u64,
    pub id: StateId,
    pub v: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventRecord {
    pub t_ns: u64,
    pub kind: String,
    pub at: String,
    pub what: String,
    #[serde(default)]
    pub bytes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observer {
    pub system: String,
    pub trace_level: TraceLevel,
    pub states: Vec<StateMeta>,
    pub changes: Vec<ChangeRecord>,
    pub events: Vec<EventRecord>,
    #[serde(skip)]
    values: Vec<f64>,
    #[serde(skip)]
    initialized: Vec<bool>,
    #[serde(skip)]
    index: BTreeMap<String, StateId>,
}

impl Observer {
    pub fn new(system: impl Into<String>, trace_level: TraceLevel) -> Self {
        Self {
            system: system.into(),
            trace_level,
            states: Vec::new(),
            changes: Vec::new(),
            events: Vec::new(),
            values: Vec::new(),
            initialized: Vec::new(),
            index: BTreeMap::new(),
        }
    }

    pub fn register_num(&mut self, path: impl Into<String>, unit: impl Into<String>) -> StateId {
        self.register(path.into(), StateKind::Num, unit.into(), Vec::new())
    }

    pub fn register_enum(&mut self, path: impl Into<String>, literals: &[&str]) -> StateId {
        let lits = literals.iter().map(|s| (*s).to_string()).collect();
        self.register(path.into(), StateKind::Enum, String::new(), lits)
    }

    fn register(
        &mut self,
        path: String,
        kind: StateKind,
        unit: String,
        literals: Vec<String>,
    ) -> StateId {
        if let Some(&id) = self.index.get(&path) {
            return id;
        }
        let id = self.states.len();
        self.index.insert(path.clone(), id);
        self.states.push(StateMeta {
            id,
            path,
            kind,
            unit,
            literals,
        });
        self.values.push(0.0);
        self.initialized.push(false);
        id
    }

    pub fn set(&mut self, t_ns: u64, id: StateId, v: f64) {
        if id >= self.values.len() {
            return;
        }
        let changed = !self.initialized[id] || (self.values[id] - v).abs() > 0.0;
        self.values[id] = v;
        self.initialized[id] = true;
        if changed && matches!(self.trace_level, TraceLevel::Events | TraceLevel::Full) {
            self.changes.push(ChangeRecord { t_ns, id, v });
        }
    }

    pub fn get(&self, id: StateId) -> f64 {
        self.values.get(id).copied().unwrap_or(0.0)
    }

    pub fn record_event(
        &mut self,
        t_ns: u64,
        kind: &str,
        at: impl Into<String>,
        what: impl Into<String>,
        bytes: u32,
        note: Option<String>,
    ) {
        if self.trace_level == TraceLevel::Full {
            self.events.push(EventRecord {
                t_ns,
                kind: kind.to_string(),
                at: at.into(),
                what: what.into(),
                bytes,
                note,
            });
        }
    }

    /// Query every matching state path's latest value at or before `at_ns`.
    pub fn query(&self, glob: &str, at_ns: u64) -> Vec<(String, String, u64)> {
        let mut latest: BTreeMap<StateId, (u64, f64)> = BTreeMap::new();
        for c in &self.changes {
            if c.t_ns > at_ns {
                break;
            }
            latest.insert(c.id, (c.t_ns, c.v));
        }
        let mut out = Vec::new();
        for st in &self.states {
            if !glob_match(glob, &st.path) {
                continue;
            }
            if let Some(&(t_ns, v)) = latest.get(&st.id) {
                let formatted = match st.kind {
                    StateKind::Enum => st
                        .literals
                        .get(v.round().max(0.0) as usize)
                        .cloned()
                        .unwrap_or_else(|| format!("{v}")),
                    StateKind::Num => {
                        if st.unit.is_empty() {
                            format!("{v:.6}")
                        } else {
                            format!("{v:.6} {}", st.unit)
                        }
                    }
                };
                out.push((st.path.clone(), formatted, t_ns));
            }
        }
        out
    }

    pub fn to_jsonl(&self) -> String {
        let mut out = String::new();
        let hdr = serde_json::json!({
            "type": "run",
            "system": self.system,
            "trace_level": self.trace_level,
            "states": self.states.len(),
            "changes": self.changes.len(),
            "events": self.events.len(),
        });
        out.push_str(&hdr.to_string());
        out.push('\n');
        for s in &self.states {
            let line = serde_json::json!({ "type": "state", "data": s });
            out.push_str(&line.to_string());
            out.push('\n');
        }
        for c in &self.changes {
            let line = serde_json::json!({ "type": "change", "data": c });
            out.push_str(&line.to_string());
            out.push('\n');
        }
        for e in &self.events {
            let line = serde_json::json!({ "type": "event", "data": e });
            out.push_str(&line.to_string());
            out.push('\n');
        }
        out
    }

    pub fn from_jsonl(text: &str) -> Result<Self, String> {
        let mut obs = Observer::new("", TraceLevel::Full);
        for (ln, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let val: serde_json::Value =
                serde_json::from_str(line).map_err(|e| format!("JSONL line {}: {e}", ln + 1))?;
            match val.get("type").and_then(|v| v.as_str()) {
                Some("run") => {
                    if let Some(sys) = val.get("system").and_then(|v| v.as_str()) {
                        obs.system = sys.to_string();
                    }
                    if let Some(tl) = val.get("trace_level") {
                        if let Ok(t) = serde_json::from_value::<TraceLevel>(tl.clone()) {
                            obs.trace_level = t;
                        }
                    }
                }
                Some("state") => {
                    let s: StateMeta = serde_json::from_value(val["data"].clone())
                        .map_err(|e| format!("JSONL state line {}: {e}", ln + 1))?;
                    obs.index.insert(s.path.clone(), s.id);
                    obs.states.push(s);
                    obs.values.push(0.0);
                    obs.initialized.push(false);
                }
                Some("change") => {
                    let c: ChangeRecord = serde_json::from_value(val["data"].clone())
                        .map_err(|e| format!("JSONL change line {}: {e}", ln + 1))?;
                    obs.changes.push(c);
                }
                Some("event") => {
                    let e: EventRecord = serde_json::from_value(val["data"].clone())
                        .map_err(|e| format!("JSONL event line {}: {e}", ln + 1))?;
                    obs.events.push(e);
                }
                _ => {}
            }
        }
        Ok(obs)
    }
}

/// Simple deterministic glob matcher supporting `*` (matches any sequence of chars).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == t[ti] || p[pi] == '?') {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            let next_st = st + 1;
            star = Some((sp, next_st));
            ti = next_st;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}
