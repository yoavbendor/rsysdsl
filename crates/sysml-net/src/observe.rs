//! Observability: every internal state of the network simulator is registered under its SysML
//! path (`baseline8.sw1.egress[p8].queues[7].occupancy`, `baseline8.c1.clock.servo.servoState`).
//!
//! - `summary`: the current value and the extremes of every state; KPIs only.
//! - `events`: additionally the full **change log** of every state, so any state can be read
//!   back at any time (`Observer::at`). This is exact, not sampled: a state that does not appear
//!   in the log at time t kept its previous value.
//! - `full`: additionally one record per frame operation (enqueue, transmit, drop, deliver) and
//!   per gPTP message, with its hardware timestamps.
//!
//! The logs are kept in memory (and written as JSONL by [`Observer::write_jsonl`]) unless the
//! run streams to a directory ([`Observer::stream_to`]): then every change and event becomes a
//! table row as it happens, written in chunks by background threads, and nothing accumulates.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::Path;

use rnanoarrow::Column;

use serde::{Deserialize, Serialize};

use crate::columnar::{self, RunFiles, RunFormat, RunOut};
use crate::spec::TraceLevel;

pub type StateId = u32;
/// Interned event location (a SysML path).
pub type LocId = u32;
/// Interned event subject (a stream name or a gPTP message type).
pub type WhatId = u32;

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
    MirrorReceive,
}

impl EventKind {
    /// Dictionary values of the `kind` column, in discriminant order (the JSONL names).
    pub const LITERALS: [&'static str; 8] = [
        "enqueue",
        "transmit",
        "drop",
        "deliver",
        "frameDone",
        "ptpTx",
        "ptpRx",
        "mirrorReceive",
    ];
}

/// Why an event happened, when it says more than its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    None,
    QueueFull,
    SharedBufferFull,
    BitError,
    ReassemblyBufferFull,
    Datagram,
    /// `FrameDone`: `lat_ns` and `span_ns` hold the worst datagram latency and the frame span.
    FrameDone,
    /// A bridge had no multicast forwarding entry for the frame's group.
    TableMiss,
    /// A bridge's TCAM rule discarded the frame.
    TcamDrop,
    /// A modeled TCAM egress could not forward or deliver the packet.
    TcamForwardingDrop,
    VlanAdmissionDrop,
    L2ForwardingDrop,
    UnexpectedListener,
    IngressFrameTooLarge,
    EgressFrameTooLarge,
    IngressRateLimited,
    StorageBufferFull,
    /// The management controller is resetting the switch core, which forwards nothing.
    SwitchResetting,
    /// The management controller had no room for the message, or was booting.
    ManagementDrop,
    /// The link was down: no cable, no power at an end, or not up yet.
    LinkDown,
    /// The node has power but its software is not up yet.
    NodeNotRunning,
    /// The station's RAM had no room for it.
    MemoryFull,
}

impl Note {
    /// Dictionary values of the `note` column, in discriminant order.
    pub const LITERALS: [&'static str; 22] = [
        "",
        "queue full",
        "shared buffer full",
        "bit error",
        "reassembly buffer full",
        "datagram",
        "frame done",
        "multicast table miss",
        "tcam deny",
        "tcam forwarding drop",
        "vlan admission drop",
        "l2 forwarding drop",
        "unexpected listener",
        "ingress frame too large",
        "egress frame too large",
        "ingress rate limited",
        "storage buffer full",
        "switch resetting",
        "management controller drop",
        "link down",
        "node not running",
        "memory full",
    ];
}

/// One `full`-level record as the simulator produces it: numbers and interned ids only.
#[derive(Debug, Clone, Copy)]
pub struct EventRec {
    pub t: u64,
    pub kind: EventKind,
    pub at: LocId,
    pub what: WhatId,
    pub seq: u32,
    pub dgram: u32,
    pub frag: u16,
    pub bytes: u32,
    pub queue: u8,
    pub ts: f64,
    pub note: Note,
    pub lat_ns: u64,
    pub span_ns: u64,
}

/// Strings interned before the run, so the hot path only carries ids.
#[derive(Debug, Clone, Default)]
struct Interner {
    names: Vec<String>,
    index: HashMap<String, u32>,
}

impl Interner {
    fn id(&mut self, s: &str) -> u32 {
        if let Some(i) = self.index.get(s) {
            return *i;
        }
        let i = self.names.len() as u32;
        self.names.push(s.to_string());
        self.index.insert(s.to_string(), i);
        i
    }

    fn column(&self) -> Column {
        let v: Vec<&str> = self.names.iter().map(String::as_str).collect();
        Column::from_strs(&v)
    }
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
    locs: Interner,
    whats: Interner,
    /// Streaming output; `None` keeps the logs in memory.
    out: Option<Box<RunOut>>,
    /// Streaming: changes at time `pend_t` not yet written, so that a state set twice at the
    /// same time writes one row (as the in-memory log does) and rows come out sorted by id.
    pend_t: u64,
    pend: Vec<(StateId, f64)>,
    /// Per state: index into `pend`, or `u32::MAX`.
    pend_slot: Vec<u32>,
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
            locs: Interner::default(),
            whats: Interner::default(),
            out: None,
            pend_t: 0,
            pend: Vec::new(),
            pend_slot: Vec::new(),
        }
    }

    /// Intern an event location (before the run; ids index the `at` dictionary).
    pub fn loc(&mut self, path: &str) -> LocId {
        let n = self.locs.names.len();
        let id = self.locs.id(path);
        debug_assert!(
            self.out.is_none() || self.locs.names.len() == n,
            "loc interned after stream_to"
        );
        id
    }

    /// Intern an event subject (before the run; ids index the `what` dictionary).
    pub fn what(&mut self, name: &str) -> WhatId {
        let n = self.whats.names.len();
        let id = self.whats.id(name);
        debug_assert!(
            self.out.is_none() || self.whats.names.len() == n,
            "what interned after stream_to"
        );
        id
    }

    /// Stream the change log (and, at `full`, the event log) to `dir` from now on, instead of
    /// keeping it in memory. Call after every state, location and subject is registered and
    /// before the run; finish with [`Observer::finish_run`].
    pub fn stream_to(&mut self, dir: &Path, fmt: RunFormat) -> io::Result<()> {
        if self.level < TraceLevel::Events {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a run directory needs trace level `events` or `full` (nothing to stream at `summary`)",
            ));
        }
        let dicts = self.full().then(|| {
            (
                Column::from_strs(&EventKind::LITERALS),
                self.locs.column(),
                self.whats.column(),
                Column::from_strs(&Note::LITERALS),
            )
        });
        self.out = Some(Box::new(RunOut::create(dir, fmt, dicts)?));
        // The initial values logged so far (time 0) go through the pending set, so a set at
        // t = 0 still replaces them.
        let logs = std::mem::take(&mut self.changes);
        self.pend_slot = vec![u32::MAX; self.paths.len()];
        self.pend_t = 0;
        for (i, log) in logs.iter().enumerate() {
            for &(t, v) in log {
                self.stream_change(t, i as StateId, v);
            }
        }
        self.changes = vec![Vec::new(); self.paths.len()];
        Ok(())
    }

    #[inline]
    fn stream_change(&mut self, t: u64, id: StateId, v: f64) {
        if t != self.pend_t {
            self.flush_pending();
            self.pend_t = t;
        }
        let slot = self.pend_slot[id as usize];
        if slot != u32::MAX {
            self.pend[slot as usize].1 = v;
        } else {
            self.pend_slot[id as usize] = self.pend.len() as u32;
            self.pend.push((id, v));
        }
    }

    fn flush_pending(&mut self) {
        if self.pend.is_empty() {
            return;
        }
        self.pend.sort_unstable_by_key(|p| p.0);
        let t = self.pend_t;
        let out = self.out.as_deref_mut().expect("streaming");
        for &(id, v) in &self.pend {
            self.pend_slot[id as usize] = u32::MAX;
            let c = &mut out.changes;
            c.t.push(0, t);
            c.t.push(1, id);
            c.t.push(2, v);
            let r = c.end_row();
            out.check(r);
        }
        self.pend.clear();
    }

    /// Write the last rows, close the tables, and write `states` and `run.json`.
    pub fn finish_run(
        &mut self,
        header: &serde_json::Value,
        summary: &serde_json::Value,
    ) -> io::Result<RunFiles> {
        if self.out.is_none() {
            return Err(io::Error::other("finish_run: the run is not streaming"));
        }
        self.flush_pending();
        let out = self.out.take().expect("streaming");
        let states: Vec<(String, StateKind)> = self
            .paths
            .iter()
            .cloned()
            .zip(self.kinds.iter().cloned())
            .collect();
        out.finish(&states, header, summary, self.level)
    }

    /// Register a state (idempotent per path) with its initial value at t = 0.
    fn register(&mut self, path: impl Into<String>, kind: StateKind, init: f64) -> StateId {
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
        if self.out.is_some() {
            self.changes.push(Vec::new());
            self.pend_slot.push(u32::MAX);
            self.stream_change(0, id, init);
        } else {
            self.changes.push(if self.level >= TraceLevel::Events {
                vec![(0, init)]
            } else {
                Vec::new()
            });
        }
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
        if self.out.is_some() {
            self.stream_change(t, id, v);
        } else if self.level >= TraceLevel::Events {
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

    /// Record a `full`-level event: a table row when streaming, else a [`NetEvent`].
    #[inline]
    pub fn record(&mut self, e: &EventRec) {
        if !self.full() {
            return;
        }
        let Some(out) = self.out.as_deref_mut() else {
            let ev = self.net_event(e);
            self.events.push(ev);
            return;
        };
        let Some(tab) = out.events.as_mut() else {
            return;
        };
        let t = &mut tab.t;
        t.push(columnar::E_T, e.t);
        t.push(columnar::E_KIND, e.kind as u8);
        t.push(columnar::E_AT, e.at);
        t.push(columnar::E_WHAT, e.what);
        t.push(columnar::E_SEQ, e.seq);
        t.push(columnar::E_DGRAM, e.dgram);
        t.push(columnar::E_FRAG, e.frag);
        t.push(columnar::E_BYTES, e.bytes);
        t.push(columnar::E_QUEUE, e.queue);
        t.push(columnar::E_TS, e.ts);
        t.push(columnar::E_NOTE, e.note as u8);
        t.push(columnar::E_LAT, e.lat_ns);
        t.push(columnar::E_SPAN, e.span_ns);
        let r = tab.end_row();
        out.check(r);
    }

    /// The JSONL form of an event record.
    fn net_event(&self, e: &EventRec) -> NetEvent {
        let note = match e.note {
            Note::FrameDone => format!(
                "worst datagram latency {:.3} us, frame span {:.3} us",
                e.lat_ns as f64 * 1e-3,
                e.span_ns as f64 * 1e-3
            ),
            n => Note::LITERALS[n as usize].to_string(),
        };
        NetEvent {
            t: e.t,
            kind: e.kind,
            at: self.locs.names[e.at as usize].clone(),
            what: self.whats.names[e.what as usize].clone(),
            seq: e.seq,
            dgram: e.dgram,
            frag: e.frag,
            bytes: e.bytes,
            queue: e.queue,
            ts: e.ts,
            note,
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
