//! Observability: every internal state of the network simulator is registered under its SysML
//! path (`baseline8.sw1.egress[p8].queues[7].occupancy`, `baseline8.c1.clock.servo.servoState`).
//!
//! - `summary`: the current value and the extremes of every state; KPIs only.
//! - `events`: additionally the full **change log** of every state, so any state can be read
//!   back at any time (`Observer::at`). This is exact, not sampled: a state that does not appear
//!   in the log at time t kept its previous value.
//! - `full`: additionally one record per frame operation (enqueue, transmit, drop, deliver) and
//!   per gPTP message, with its hardware timestamps.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};

use crate::spec::TraceLevel;

pub type StateId = u32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StateKind {
    /// Numeric state in an SI unit (`s`, `B`, `ppm`, `1` for counts and ratios).
    Num { unit: String },
    /// Enumeration state; the value is the index into `literals`.
    Enum { literals: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventKind {
    Enqueue,
    Transmit,
    Drop,
    Deliver,
    FrameDone,
    PtpTx,
    PtpRx,
}

/// One `full`-level record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetEvent {
    /// True simulation time (ns).
    pub t: u64,
    pub kind: EventKind,
    /// SysML path of the node / port the event happened at.
    pub at: String,
    /// Stream name, or the gPTP message type.
    pub what: String,
    /// Stream frame number (or gPTP sequence id).
    pub seq: u32,
    pub dgram: u32,
    pub frag: u16,
    pub bytes: u32,
    pub queue: u8,
    /// Local hardware timestamp (ns) for gPTP event messages, else 0.
    pub ts: f64,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct Observer {
    pub level: TraceLevel,
    paths: Vec<String>,
    kinds: Vec<StateKind>,
    index: HashMap<String, StateId>,
    last: Vec<f64>,
    min: Vec<f64>,
    max: Vec<f64>,
    changes: Vec<Vec<(u64, f64)>>,
    pub events: Vec<NetEvent>,
    /// Only states (and events) after this time count towards min/max (warmup).
    pub stats_from_ns: u64,
}

impl Observer {
    pub fn new(level: TraceLevel, stats_from_ns: u64) -> Self {
        Self {
            level,
            paths: Vec::new(),
            kinds: Vec::new(),
            index: HashMap::new(),
            last: Vec::new(),
            min: Vec::new(),
            max: Vec::new(),
            changes: Vec::new(),
            events: Vec::new(),
            stats_from_ns,
        }
    }

    /// Register a state (idempotent per path) with its initial value at t = 0.
    pub fn register(&mut self, path: impl Into<String>, kind: StateKind, init: f64) -> StateId {
        let path = path.into();
        if let Some(id) = self.index.get(&path) {
            return *id;
        }
        let id = self.paths.len() as StateId;
        self.index.insert(path.clone(), id);
        self.paths.push(path);
        self.kinds.push(kind);
        self.last.push(init);
        self.min.push(f64::INFINITY);
        self.max.push(f64::NEG_INFINITY);
        self.changes.push(if self.level >= TraceLevel::Events {
            vec![(0, init)]
        } else {
            Vec::new()
        });
        id
    }

    pub fn num(&mut self, path: impl Into<String>, unit: &str, init: f64) -> StateId {
        self.register(
            path,
            StateKind::Num {
                unit: unit.to_string(),
            },
            init,
        )
    }

    pub fn enumeration(
        &mut self,
        path: impl Into<String>,
        literals: &[&str],
        init: usize,
    ) -> StateId {
        self.register(
            path,
            StateKind::Enum {
                literals: literals.iter().map(|s| s.to_string()).collect(),
            },
            init as f64,
        )
    }

    #[inline]
    pub fn set(&mut self, t: u64, id: StateId, v: f64) {
        let i = id as usize;
        if t >= self.stats_from_ns {
            if v < self.min[i] {
                self.min[i] = v;
            }
            if v > self.max[i] {
                self.max[i] = v;
            }
        }
        if self.last[i] == v {
            return;
        }
        self.last[i] = v;
        if self.level >= TraceLevel::Events {
            let log = &mut self.changes[i];
            match log.last_mut() {
                Some(last) if last.0 == t => last.1 = v,
                _ => log.push((t, v)),
            }
        }
    }

    #[inline]
    pub fn add(&mut self, t: u64, id: StateId, dv: f64) {
        let v = self.last[id as usize] + dv;
        self.set(t, id, v);
    }

    #[inline]
    pub fn get(&self, id: StateId) -> f64 {
        self.last[id as usize]
    }

    #[inline]
    pub fn full(&self) -> bool {
        self.level >= TraceLevel::Full
    }

    pub fn event(&mut self, e: NetEvent) {
        if self.full() {
            self.events.push(e);
        }
    }

    pub fn id(&self, path: &str) -> Option<StateId> {
        self.index.get(path).copied()
    }

    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    pub fn kind(&self, id: StateId) -> &StateKind {
        &self.kinds[id as usize]
    }

    /// Extremes after `stats_from_ns` (None if the state never got a value then).
    pub fn extremes(&self, id: StateId) -> Option<(f64, f64)> {
        let i = id as usize;
        (self.min[i] <= self.max[i]).then(|| (self.min[i], self.max[i]))
    }

    /// The full change log of a state (`events` level and above).
    pub fn history(&self, path: &str) -> Option<&[(u64, f64)]> {
        self.id(path).map(|i| self.changes[i as usize].as_slice())
    }

    /// Value of a state at true time `t_ns` (requires `events` level or above).
    pub fn at(&self, path: &str, t_ns: u64) -> Option<f64> {
        let h = self.history(path)?;
        value_at(h, t_ns)
    }

    /// Render a value for humans (enum literal or number with unit).
    pub fn render(&self, id: StateId, v: f64) -> String {
        render(&self.kinds[id as usize], v)
    }

    /// Write the run as JSONL: a `run` header, one `state` record per state, every `change`
    /// in time order, every `event` (full level), and `extra` (the summary) last.
    pub fn write_jsonl<W: Write>(
        &self,
        w: &mut W,
        header: &serde_json::Value,
        extra: &serde_json::Value,
    ) -> io::Result<()> {
        writeln!(w, "{}", serde_json::json!({"type": "run", "run": header}))?;
        for (i, p) in self.paths.iter().enumerate() {
            let rec =
                serde_json::json!({"type": "state", "id": i, "path": p, "kind": self.kinds[i]});
            writeln!(w, "{rec}")?;
        }
        let mut all: Vec<(u64, u32, f64)> = Vec::new();
        for (i, log) in self.changes.iter().enumerate() {
            all.extend(log.iter().map(|(t, v)| (*t, i as u32, *v)));
        }
        all.sort_by_key(|(t, i, _)| (*t, *i));
        for (t, i, v) in all {
            writeln!(
                w,
                "{{\"type\":\"change\",\"t\":{t},\"id\":{i},\"v\":{}}}",
                fmt_f64(v)
            )?;
        }
        for e in &self.events {
            let mut v = serde_json::to_value(e).unwrap_or_default();
            v["type"] = serde_json::Value::from("event");
            writeln!(w, "{v}")?;
        }
        writeln!(
            w,
            "{}",
            serde_json::json!({"type": "summary", "summary": extra})
        )?;
        Ok(())
    }
}

fn fmt_f64(v: f64) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "null".into()
    }
}

pub fn render(kind: &StateKind, v: f64) -> String {
    match kind {
        StateKind::Enum { literals } => literals
            .get(v as usize)
            .cloned()
            .unwrap_or_else(|| format!("#{v}")),
        StateKind::Num { unit } if unit == "1" => format!("{v}"),
        StateKind::Num { unit } => format!("{v} [{unit}]"),
    }
}

fn value_at(h: &[(u64, f64)], t_ns: u64) -> Option<f64> {
    let k = h.partition_point(|(t, _)| *t <= t_ns);
    (k > 0).then(|| h[k - 1].1)
}

/// Answer of [`query_jsonl`].
#[derive(Debug, Clone, Serialize)]
pub struct QueryAnswer {
    pub path: String,
    pub t_ns: u64,
    pub value: f64,
    pub rendered: String,
    /// Time of the change that set this value.
    pub since_ns: u64,
}

/// Read back states from a run file: every state whose path matches `pattern` (exact, or a
/// `*` glob anywhere), valued at `t_ns`.
pub fn query_jsonl<R: BufRead>(r: R, pattern: &str, t_ns: u64) -> io::Result<Vec<QueryAnswer>> {
    let mut wanted: HashMap<u64, (String, StateKind)> = HashMap::new();
    let mut best: HashMap<u64, (u64, f64)> = HashMap::new();
    for line in r.lines() {
        let line = line?;
        if line.starts_with("{\"type\":\"change\"") {
            if wanted.is_empty() {
                continue;
            }
            let v: serde_json::Value = serde_json::from_str(&line)?;
            let id = v["id"].as_u64().unwrap_or(u64::MAX);
            let t = v["t"].as_u64().unwrap_or(0);
            if t <= t_ns && wanted.contains_key(&id) {
                best.insert(id, (t, v["v"].as_f64().unwrap_or(f64::NAN)));
            }
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v["type"] == "state" {
            let path = v["path"].as_str().unwrap_or("").to_string();
            if glob_match(pattern, &path) {
                let kind: StateKind = serde_json::from_value(v["kind"].clone())
                    .unwrap_or(StateKind::Num { unit: "1".into() });
                wanted.insert(v["id"].as_u64().unwrap_or(0), (path, kind));
            }
        }
    }
    let mut out: Vec<QueryAnswer> = wanted
        .into_iter()
        .filter_map(|(id, (path, kind))| {
            let (since, value) = *best.get(&id)?;
            Some(QueryAnswer {
                rendered: render(&kind, value),
                path,
                t_ns,
                value,
                since_ns: since,
            })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// `*` matches any run of characters (including dots and brackets).
pub fn glob_match(pat: &str, s: &str) -> bool {
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 {
        return pat == s;
    }
    let mut pos = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !s.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if i == parts.len() - 1 {
            return s.len() >= pos + part.len() && s[pos..].ends_with(part);
        } else {
            match s[pos..].find(part) {
                Some(k) => pos += k + part.len(),
                None => return false,
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_log_answers_any_time() {
        let mut o = Observer::new(TraceLevel::Events, 0);
        let q = o.num("sys.sw1.egress[p8].queues[4].occupancy", "B", 0.0);
        o.set(10, q, 1500.0);
        o.set(20, q, 1500.0); // no change, not logged
        o.set(30, q, 0.0);
        let p = "sys.sw1.egress[p8].queues[4].occupancy";
        assert_eq!(o.at(p, 5), Some(0.0));
        assert_eq!(o.at(p, 10), Some(1500.0));
        assert_eq!(o.at(p, 29), Some(1500.0));
        assert_eq!(o.at(p, 31), Some(0.0));
        assert_eq!(o.history(p).unwrap().len(), 3);
    }

    #[test]
    fn globs() {
        assert!(glob_match(
            "*.clock.servo.servoState",
            "b8.c1.clock.servo.servoState"
        ));
        assert!(glob_match(
            "b8.sw1.egress[*].queues[7].*",
            "b8.sw1.egress[p8].queues[7].occupancy"
        ));
        assert!(!glob_match("b8.sw2.*", "b8.sw1.x"));
    }
}
