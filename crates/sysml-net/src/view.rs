//! `net-view`: the visual summary of a run directory. [`extract`] reduces the run to a small
//! bundle (topology with a layout, plus every port's and clock's states folded into time
//! buckets), and [`html`] renders the bundle as one self-contained offline HTML page.
//!
//! A bucket holds what happened in its time span, not a sample: the time-weighted mean of a
//! port's `txBusy` (link utilization), the highest occupancy any of its queues reached, the
//! extremes of each clock's true offset from the grandmaster, and each servo's state at the end.

use crate::net::{BitsPerSecond, Bytes, Seconds};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::Path;

use serde::Serialize;

use crate::sim::domains::{self, clock_path, main_clock_domains};
use crate::spec::{NetSpec, NodeKind, NodeSpec};

/// Default number of time buckets.
pub const BUCKETS: usize = 600;

#[derive(Debug, Clone, Serialize)]
pub struct Bundle {
    pub system: String,
    pub duration_s: Seconds,
    pub warmup_s: Seconds,
    /// Bucket width (s); bucket `i` covers `[i * dt, (i + 1) * dt)`.
    pub dt_s: f64,
    pub buckets: usize,
    pub nodes: Vec<VNode>,
    pub links: Vec<VLink>,
    pub ports: Vec<VPort>,
    pub clocks: Vec<VClock>,
    /// The switches' management controllers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub management: Vec<VManagement>,
    pub servo_states: Vec<String>,
    pub ptp_domain: u8,
    /// The run summary (verdicts and KPIs), as written in `run.json`.
    pub summary: serde_json::Value,
    /// Packet capture outputs written alongside this run.
    pub captures: Vec<CaptureOutput>,
    /// The buckets arrive while the run goes on ([`LiveView`]); the arrays start empty.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rolling: bool,
    /// What the page shows over a network without checks ([`sysml_ir::checked::WATERMARK`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watermark: Option<&'static str>,
}

#[derive(Debug, Clone, serde::Deserialize, Serialize)]
pub struct CaptureOutput {
    pub path: String,
    pub ports: Vec<String>,
    pub format: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VNode {
    pub name: String,
    pub kind: NodeKind,
    pub grandmaster: bool,
    /// Layout: column (hops from the grandmaster, or from the first node) and row.
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct VLink {
    pub name: String,
    pub a: usize,
    pub b: usize,
    pub speed_bps: BitsPerSecond,
    pub propagation_delay_s: Seconds,
    /// Egress port of each end in [`Bundle::ports`] (a -> b, b -> a), when the run has it.
    pub port_ab: Option<usize>,
    pub port_ba: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VPort {
    pub path: String,
    pub node: usize,
    pub name: String,
    pub speed_bps: BitsPerSecond,
    pub vlans: Vec<u16>,
    pub pcp_to_queue: [u8; 8],
    pub queue_capacity_b: [Option<Bytes>; 8],
    pub shared_buffer_b: Option<Bytes>,
    pub frame_size_limits: Option<crate::spec::FrameSizeLimits>,
    pub phy_tx_latency_s: Seconds,
    pub phy_rx_latency_s: Seconds,
    /// Fraction of the bucket the port was transmitting.
    pub util: Vec<f32>,
    /// Highest occupancy (bytes) of any of its queues during the bucket.
    pub queue_max_b: Vec<f32>,
    /// Frames dropped (all queues and link errors) up to the end of the bucket.
    pub drops: Vec<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VClock {
    /// Ports timestamped by this clock, from the typed model binding.
    pub ports: Vec<String>,
    pub node: usize,
    /// Name of the port clock when not the node's main `clock`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<String>,
    /// The gPTP domain, when the network has several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// It sets the time of its domain.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub grandmaster: bool,
    /// Domain and clock of the node that the values come from.
    #[serde(skip)]
    pub(crate) source: Option<(usize, usize)>,
    /// Extremes of the true offset from the grandmaster (s) during the bucket.
    pub offset_min_s: Vec<f32>,
    pub offset_max_s: Vec<f32>,
    /// Servo state index (into [`Bundle::servo_states`]) at the end of the bucket.
    pub servo: Vec<u8>,
}

/// A switch's management controller ([`crate::net::SwitchManagement`]).
#[derive(Debug, Clone, Serialize)]
pub struct VManagement {
    pub node: usize,
    /// The internal port it is on.
    pub port: String,
    pub speed_bps: BitsPerSecond,
    pub queue_limit: u32,
    /// Fraction of the bucket its CPU worked.
    pub cpu: Vec<f32>,
    /// Most tasks waiting during the bucket.
    pub queue_max: Vec<u32>,
    /// Tasks and messages lost up to the end of the bucket.
    pub drops: Vec<u32>,
    /// State at the end of the bucket: index into [`VManagement::STATES`].
    pub state: Vec<u8>,
}

impl VManagement {
    pub const STATES: [&'static str; 3] = crate::sim::MANAGEMENT_STATES;
}

/// What to fold a state into.
#[derive(Clone, Copy)]
enum Role {
    Busy(usize),
    Occupancy(usize),
    Drops(usize),
    Offset(usize),
    Servo(usize),
    McuBusy(usize),
    McuQueue(usize),
    McuDrops(usize),
    McuState(usize),
}

/// Running fold of one state over the buckets.
struct Track {
    role: Role,
    v: f64,
    t: u64,
    /// Bucket being filled.
    b: usize,
    min: f64,
    max: f64,
    /// Integral of the value over the bucket so far (value * ns).
    area: f64,
}

struct Fold {
    dt: u64,
    n: usize,
    end: u64,
}

impl Fold {
    fn bucket_end(&self, b: usize) -> u64 {
        if b + 1 >= self.n {
            self.end
        } else {
            (b as u64 + 1) * self.dt
        }
    }
}

/// Outputs of the fold, per role target.
struct Out {
    util: Vec<Vec<f64>>,
    qmax: Vec<Vec<f64>>,
    drops: Vec<Vec<f64>>,
    off_min: Vec<Vec<f64>>,
    off_max: Vec<Vec<f64>>,
    servo: Vec<Vec<u8>>,
    mcu: Vec<VManagement>,
}

impl Track {
    fn new(role: Role, v: f64) -> Self {
        Track {
            role,
            v,
            t: 0,
            b: 0,
            min: v,
            max: v,
            area: 0.0,
        }
    }

    /// Close bucket `self.b` (its value held from `self.t` to the bucket's end).
    fn close(&mut self, f: &Fold, out: &mut Out) {
        let end = f.bucket_end(self.b);
        self.area += self.v * end.saturating_sub(self.t) as f64;
        let start = self.b as u64 * f.dt;
        let width = end.saturating_sub(start).max(1) as f64;
        let b = self.b;
        match self.role {
            Role::Busy(p) => out.util[p][b] = self.area / width,
            Role::Occupancy(p) => out.qmax[p][b] = out.qmax[p][b].max(self.max),
            Role::Drops(p) => out.drops[p][b] += self.v,
            Role::Offset(c) => {
                out.off_min[c][b] = out.off_min[c][b].min(self.min);
                out.off_max[c][b] = out.off_max[c][b].max(self.max);
            }
            Role::Servo(c) => out.servo[c][b] = self.v as u8,
            Role::McuBusy(m) => out.mcu[m].cpu[b] = (self.area / width) as f32,
            Role::McuQueue(m) => out.mcu[m].queue_max[b] = self.max as u32,
            Role::McuDrops(m) => out.mcu[m].drops[b] = self.v as u32,
            Role::McuState(m) => out.mcu[m].state[b] = self.v as u8,
        }
        self.b += 1;
        self.t = end;
        self.area = 0.0;
        self.min = self.v;
        self.max = self.v;
    }

    /// The state takes value `v` at time `t`.
    fn set(&mut self, t: u64, v: f64, f: &Fold, out: &mut Out) {
        let t = t.max(self.t).min(f.end);
        while self.b + 1 < f.n && t >= f.bucket_end(self.b) {
            self.close(f, out);
        }
        self.area += self.v * (t - self.t) as f64;
        self.t = t;
        self.v = v;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
    }

    fn finish(&mut self, f: &Fold, out: &mut Out) {
        while self.b < f.n {
            self.close(f, out);
        }
    }
}

/// Reduce the Arrow IPC run directory `dir` to a [`Bundle`] of `buckets` time buckets.
pub fn extract(dir: &Path, buckets: usize) -> io::Result<Bundle> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let run = crate::columnar::read_run_json(dir)?;
    let spec: NetSpec = serde_json::from_value(run["run"]["spec"].clone()).map_err(|_| {
        bad("run.json has no network spec (written by an older net-sim); rerun net-sim".into())
    })?;
    let read = crate::columnar::table_reader(dir, &run)?;

    let mut states = Vec::new();
    for batch in read("states")? {
        let (ids, paths, literals) = (&batch.columns[0], &batch.columns[1], &batch.columns[4]);
        for (row, &id) in ids.values_typed::<u32>().iter().enumerate() {
            states.push((
                id,
                paths.str_at(row).unwrap_or("").to_string(),
                serde_json::from_str(literals.str_at(row).unwrap_or("[]")).unwrap_or_default(),
            ));
        }
    }
    let mut bundle = fold_bundle(&spec, run["summary"].clone(), buckets, states, |feed| {
        for batch in read("changes")? {
            let times = batch.columns[0].values_typed::<u64>();
            let ids = batch.columns[1].values_typed::<u32>();
            let values = batch.columns[2].values_typed::<f64>();
            for ((&time, &id), &value) in times.iter().zip(ids).zip(values) {
                feed(time, id, value);
            }
        }
        Ok(())
    })?;
    if let Some(captures) = run["run"].get("captures") {
        bundle.captures = serde_json::from_value(captures.clone())?;
    }
    Ok(bundle)
}

/// Build the same viewer bundle directly from an in-memory timed run.
pub fn from_run(
    spec: &NetSpec,
    summary: &crate::sim::RunSummary,
    observer: &crate::observe::Observer,
    buckets: usize,
) -> io::Result<Bundle> {
    use crate::observe::StateKind;

    let states = observer.paths().iter().enumerate().map(|(id, path)| {
        let literals = match observer.kind(id as u32) {
            StateKind::Enum { literals } => literals.clone(),
            StateKind::Num { .. } => Vec::new(),
        };
        (id as u32, path.clone(), literals)
    });
    fold_bundle(
        spec,
        serde_json::to_value(summary)?,
        buckets,
        states,
        |feed| {
            for (id, path) in observer.paths().iter().enumerate() {
                if let Some(history) = observer.history(path) {
                    for &(time, value) in history {
                        feed(time, id as u32, value);
                    }
                }
            }
            Ok(())
        },
    )
}

fn fold_bundle(
    spec: &NetSpec,
    summary: serde_json::Value,
    buckets: usize,
    states: impl IntoIterator<Item = (u32, String, Vec<String>)>,
    changes: impl FnOnce(&mut dyn FnMut(u64, u32, f64)) -> io::Result<()>,
) -> io::Result<Bundle> {
    let mut bundle = frame(spec, summary, buckets);
    let n_buckets = bundle.buckets;
    let end = spec.sim.duration_s.as_ns().round().max(1.0) as u64;
    let fold = Fold {
        dt: end.div_ceil(n_buckets as u64).max(1),
        n: n_buckets,
        end,
    };

    // The states that feed the bundle's ports and clocks.
    let mut wanted: HashMap<String, Role> = HashMap::new();
    for (pi, p) in bundle.ports.iter().enumerate() {
        let path = &p.path;
        wanted.insert(format!("{path}.txBusy"), Role::Busy(pi));
        wanted.insert(format!("{path}.linkErrors"), Role::Drops(pi));
        for q in 0..8 {
            wanted.insert(format!("{path}.queues[{q}].occupancy"), Role::Occupancy(pi));
            wanted.insert(format!("{path}.queues[{q}].drops"), Role::Drops(pi));
        }
    }
    for (mi, m) in bundle.management.iter().enumerate() {
        let path = format!("{}.{}.management", spec.system, spec.nodes[m.node].name);
        wanted.insert(format!("{path}.cpuBusy"), Role::McuBusy(mi));
        wanted.insert(format!("{path}.queue"), Role::McuQueue(mi));
        wanted.insert(format!("{path}.drops"), Role::McuDrops(mi));
        wanted.insert(format!("{path}.state"), Role::McuState(mi));
    }
    for (ci, c) in bundle.clocks.iter().enumerate() {
        if let Some((dom, clk)) = c.source {
            let base = clock_path(spec, c.node, clk, dom);
            wanted.insert(format!("{base}.trueOffsetFromGm"), Role::Offset(ci));
            wanted.insert(format!("{base}.servo.servoState"), Role::Servo(ci));
        }
    }

    // State ids -> tracks.
    let mut tracks: Vec<Option<Track>> = Vec::new();
    let mut servo_states = Vec::new();
    for (id, path, literals) in states {
        let Some(role) = wanted.get(&path).copied() else {
            continue;
        };
        if matches!(role, Role::Servo(_)) && servo_states.is_empty() {
            servo_states = literals;
        }
        let i = id as usize;
        if tracks.len() <= i {
            tracks.resize_with(i + 1, || None);
        }
        tracks[i] = Some(Track::new(role, 0.0));
    }

    let (np, nc, nb) = (bundle.ports.len(), bundle.clocks.len(), n_buckets);
    let mut out = Out {
        util: vec![vec![0.0; nb]; np],
        qmax: vec![vec![0.0; nb]; np],
        drops: vec![vec![0.0; nb]; np],
        off_min: vec![vec![f64::INFINITY; nb]; nc],
        off_max: vec![vec![f64::NEG_INFINITY; nb]; nc],
        servo: vec![vec![0; nb]; nc],
        mcu: bundle
            .management
            .drain(..)
            .map(|m| VManagement {
                cpu: vec![0.0; nb],
                queue_max: vec![0; nb],
                drops: vec![0; nb],
                state: vec![0; nb],
                ..m
            })
            .collect(),
    };
    let mut seen = vec![false; tracks.len()];
    changes(&mut |t, id, v| {
        let i = id as usize;
        let Some(Some(tr)) = tracks.get_mut(i) else {
            return;
        };
        if !seen[i] && t == 0 {
            *tr = Track::new(tr.role, v);
        } else if v.is_finite() {
            tr.set(t, v, &fold, &mut out);
        }
        seen[i] = true;
    })?;
    for tr in tracks.iter_mut().flatten() {
        tr.finish(&fold, &mut out);
    }

    let f32s = |v: &[f64]| -> Vec<f32> {
        v.iter()
            .map(|x| if x.is_finite() { *x as f32 } else { 0.0 })
            .collect()
    };
    for (pi, p) in bundle.ports.iter_mut().enumerate() {
        p.util = f32s(&out.util[pi]);
        p.queue_max_b = f32s(&out.qmax[pi]);
        p.drops = f32s(&out.drops[pi]);
    }
    for (ci, c) in bundle.clocks.iter_mut().enumerate() {
        c.offset_min_s = f32s(&out.off_min[ci]);
        c.offset_max_s = f32s(&out.off_max[ci]);
        c.servo = out.servo[ci].clone();
    }
    bundle.management = out.mcu;
    bundle.servo_states = servo_states;
    Ok(bundle)
}

/// The bundle of a network with no buckets filled: topology and layout, and every port and
/// clock with empty arrays.
fn frame(spec: &NetSpec, summary: serde_json::Value, buckets: usize) -> Bundle {
    let sys = spec.system.clone();
    let n_buckets = buckets.max(1);
    let end = spec.sim.duration_s.as_ns().round().max(1.0) as u64;
    let dt = end.div_ceil(n_buckets as u64).max(1);
    let mut ports = Vec::new();
    let mut port_ix: HashMap<(usize, String), usize> = HashMap::new();
    for (ni, n) in spec.nodes.iter().enumerate() {
        for p in &n.ports {
            port_ix.insert((ni, p.name.clone()), ports.len());
            ports.push(VPort {
                path: format!("{sys}.{}.egress[{}]", n.name, p.name),
                node: ni,
                name: p.name.clone(),
                speed_bps: p.link_speed_bps,
                vlans: p.vlans.clone(),
                pcp_to_queue: p.queue_map(),
                queue_capacity_b: p.queue_capacity_b,
                shared_buffer_b: n.bridge.as_ref().and_then(|b| b.shared_buffer_b),
                frame_size_limits: p.frame_size_limits,
                phy_tx_latency_s: p.phy_tx_latency_s,
                phy_rx_latency_s: p.phy_rx_latency_s,
                util: Vec::new(),
                queue_max_b: Vec::new(),
                drops: Vec::new(),
            });
        }
    }
    let links = spec
        .links
        .iter()
        .map(|l| {
            let pname = |end: (usize, usize)| spec.nodes[end.0].ports[end.1].name.clone();
            VLink {
                name: l.name.clone(),
                a: l.a.0,
                b: l.b.0,
                speed_bps: l.speed_bps,
                propagation_delay_s: l.propagation_delay_s,
                port_ab: port_ix.get(&(l.a.0, pname(l.a))).copied(),
                port_ba: port_ix.get(&(l.b.0, pname(l.b))).copied(),
            }
        })
        .collect();
    Bundle {
        system: sys,
        duration_s: spec.sim.duration_s,
        warmup_s: spec.sim.warmup_s,
        dt_s: dt as f64 * 1e-9,
        buckets: n_buckets,
        nodes: layout(spec),
        links,
        ports,
        clocks: clocks(spec),
        management: managements(spec),
        servo_states: Vec::new(),
        ptp_domain: spec.gptp.profile.domain_number,
        summary,
        captures: Vec::new(),
        live: false,
        rolling: false,
        watermark: (!spec.checked).then_some(sysml_ir::checked::WATERMARK),
    }
}

/// The management port of each switch that has one, with nothing recorded yet.
fn managements(spec: &NetSpec) -> Vec<VManagement> {
    let of_node = |(node, n): (usize, &NodeSpec)| {
        let m = n.bridge.as_ref()?.management.as_ref()?;
        Some(VManagement {
            node,
            port: m.port.clone(),
            speed_bps: m.link_speed_bps,
            queue_limit: m.queue_limit,
            cpu: Vec::new(),
            queue_max: Vec::new(),
            drops: Vec::new(),
            state: Vec::new(),
        })
    };
    spec.nodes.iter().enumerate().filter_map(of_node).collect()
}

/// One row for each clock and gPTP domain that it follows, and one for a clock that follows none.
/// Of a node's rows the first is the one its main clock shows.
fn clocks(spec: &NetSpec) -> Vec<VClock> {
    let reach = domains::reach(spec);
    let shown = domains::main_clock_domains(spec);
    let several = reach.len() > 1;
    let mut out = Vec::new();
    for (ni, n) in spec.nodes.iter().enumerate() {
        let is_in = |d: usize| d == 0 || domains::gptp_capable(spec, ni);
        let follows = (0..reach.len()).filter(|&d| is_in(d));
        let mut rows: Vec<(usize, Option<usize>)> = follows
            .filter_map(|d| Some((reach[d][ni]?, Some(d))))
            .collect();
        for clk in 0..=n.other_clocks.len() {
            if !rows.iter().any(|(c, _)| *c == clk) {
                // The run records a main clock that runs free under the main domain.
                rows.push((clk, (clk == 0 && reach[0][ni].is_none()).then_some(0)));
            }
        }
        rows.sort_by_key(|&(clk, d)| (clk, d != Some(shown[ni]), d));
        out.extend(rows.into_iter().map(|(clk, dom)| {
            let ports = n.ports.iter().enumerate();
            let ports = ports.filter(|(i, _)| n.clock_of_port(*i) == clk);
            let reached = dom.filter(|d| reach[*d][ni].is_some());
            VClock {
                ports: ports.map(|(_, p)| p.name.clone()).collect(),
                node: ni,
                clock: (clk > 0).then(|| n.clock_name(clk).to_string()),
                domain: reached
                    .filter(|_| several)
                    .map(|d| spec.domain(d).name.clone()),
                grandmaster: reached.is_some_and(|d| spec.domain(d).grandmaster == Some(ni)),
                source: dom.map(|d| (d, clk)),
                offset_min_s: Vec::new(),
                offset_max_s: Vec::new(),
                servo: Vec::new(),
            }
        }));
    }
    out
}

/// Columns by hop distance from the grandmaster (else the first node). In each column, a node
/// wants the mean row of its neighbours in the previous column; nodes keep that order and are
/// pushed apart to one row of spacing, then the column is shifted back so that on average each
/// node sits where it wants. Links then mostly run short and do not cross other columns' boxes.
fn layout(spec: &NetSpec) -> Vec<VNode> {
    let n = spec.nodes.len();
    let mut adj = vec![Vec::new(); n];
    for l in &spec.links {
        adj[l.a.0].push(l.b.0);
        adj[l.b.0].push(l.a.0);
    }
    let root = spec.gptp.grandmaster.unwrap_or(0);
    let mut depth = vec![usize::MAX; n];
    let mut order = Vec::new();
    let mut q = VecDeque::new();
    for start in std::iter::once(root).chain(0..n) {
        if start >= n || depth[start] != usize::MAX {
            continue;
        }
        depth[start] = 0;
        q.push_back(start);
        while let Some(u) = q.pop_front() {
            order.push(u);
            for &v in &adj[u] {
                if depth[v] == usize::MAX {
                    depth[v] = depth[u] + 1;
                    q.push_back(v);
                }
            }
        }
    }
    let cols = depth.iter().copied().max().unwrap_or(0) + 1;
    let mut by_col: Vec<Vec<usize>> = vec![Vec::new(); cols];
    for &u in &order {
        by_col[depth[u]].push(u);
    }
    let mut row = vec![0.0f64; n];
    for (c, col) in by_col.iter_mut().enumerate() {
        let want: HashMap<usize, f64> = col
            .iter()
            .enumerate()
            .map(|(i, &u)| {
                let prev: Vec<f64> = adj[u]
                    .iter()
                    .filter(|&&v| depth[v] + 1 == depth[u])
                    .map(|&v| row[v])
                    .collect();
                let w = if c == 0 || prev.is_empty() {
                    i as f64
                } else {
                    prev.iter().sum::<f64>() / prev.len() as f64
                };
                (u, w)
            })
            .collect();
        // Nodes that lead further (switches) go after leaves wanting the same row, so the
        // next column fans out below rather than through the leaves.
        let fan = |u: usize| adj[u].iter().filter(|&&v| depth[v] > depth[u]).count();
        col.sort_by(|&a, &b| {
            want[&a]
                .total_cmp(&want[&b])
                .then(fan(a).cmp(&fan(b)))
                .then(a.cmp(&b))
        });
        let mut placed = Vec::with_capacity(col.len());
        for &u in col.iter() {
            let y = match placed.last() {
                Some(&prev) => want[&u].max(prev + 1.0),
                None => want[&u],
            };
            placed.push(y);
        }
        let shift = col
            .iter()
            .zip(&placed)
            .map(|(u, y)| want[u] - y)
            .sum::<f64>()
            / col.len().max(1) as f64;
        for (&u, y) in col.iter().zip(&placed) {
            row[u] = y + shift;
        }
    }
    let top = row.iter().copied().fold(f64::INFINITY, f64::min);
    let top = if top.is_finite() { top } else { 0.0 };
    let shown = main_clock_domains(spec);
    spec.nodes
        .iter()
        .enumerate()
        .map(|(i, nd)| VNode {
            name: nd.name.clone(),
            kind: nd.kind,
            grandmaster: Some(i) == spec.domain(shown[i]).grandmaster,
            x: depth[i] as f64,
            y: row[i] - top,
        })
        .collect()
}

const TEMPLATE: &str = include_str!("view.html");

/// The bundle as one self-contained HTML page (no network access, no external files).
pub fn html(b: &Bundle) -> String {
    // `</` would end the script element that holds the JSON.
    let json = serde_json::to_string(b)
        .unwrap_or_default()
        .replace("</", "<\\/");
    let title = sysml_ir::escape_html(&format!("{} · net-view", b.system));
    TEMPLATE
        .replacen("/*TITLE*/", &title, 1)
        .replacen("/*BUNDLE*/", &json, 1)
}

/// The viewer fed from a live run: each bucket is read from the model's instances
/// ([`crate::net::PortLive`], [`crate::net::ClockLive`]) while the run goes on, so a page can
/// draw the run as it happens ([`Bundle::live`]).
///
/// Within a bucket the run is sampled [`LiveView::SAMPLES_PER_BUCKET`] times: a port's queue
/// peak and a clock's offset extremes are taken over those samples, while busy time and drops
/// are exact counts.
pub struct LiveView {
    bundle: Bundle,
    /// Per bundle port: (model node index, port index in that node's ports).
    port_at: Vec<Option<(usize, usize)>>,
    /// Per bundle controller: its model node index.
    mcu_at: Vec<Option<usize>>,
    next: usize,
    last_busy_s: Vec<f64>,
    last_cpu_s: Vec<f64>,
    samples: usize,
    offset_min: Vec<f64>,
    offset_max: Vec<f64>,
}

/// `(ingress or clock, egress or clock, on-wire domain number, frames, bytes)`.
pub type TimingRow = (Option<usize>, Option<usize>, u8, u64, u64);

/// One bucket's values, in the order of [`Bundle::ports`] and [`Bundle::clocks`].
#[derive(Debug, Clone, Default, Serialize)]
pub struct BucketRow {
    /// gPTP frames sent and received; `None` is the node's own clock.
    pub timing_activity: Vec<TimingRow>,
    /// (egress port, timing domain or data, frames, Ethernet bytes), at transmit start.
    pub wire_activity: Vec<(usize, Option<u8>, u64, u64)>,
    /// Actual data transmissions, by egress port and scheduler queue.
    pub wire_queues: Vec<(usize, u8, u64)>,
    /// (ingress port, frames) that a rule, the VLANs, the size limit or an empty table discarded.
    pub discards: Vec<(usize, u64)>,
    /// (ingress port, egress port, multicast, accepted frames, Ethernet bytes).
    pub forwarding: Vec<(usize, usize, bool, u64, u64)>,
    pub util: Vec<f32>,
    pub queue_end_b: Vec<[u64; 8]>,
    pub queue_peak_b: Vec<[u64; 8]>,
    pub queue_max_b: Vec<f32>,
    pub drops: Vec<f32>,
    pub offset_min_s: Vec<f32>,
    pub offset_max_s: Vec<f32>,
    pub servo: Vec<u8>,
    /// In the order of [`Bundle::management`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub management: Vec<McuRow>,
}

/// One bucket of a management controller, as in [`VManagement`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct McuRow {
    pub cpu: f32,
    pub queue_max: u32,
    pub drops: u32,
    pub state: u8,
}

impl LiveView {
    const SAMPLES_PER_BUCKET: usize = 5;

    pub fn new(live: &crate::sim::LiveSim, buckets: usize) -> Self {
        let spec = &live.sim().spec;
        let model = live.model();
        let mut bundle = frame(spec, serde_json::Value::Null, buckets);
        bundle.live = true;
        bundle.servo_states = crate::sim::SERVO_STATES
            .iter()
            .map(|s| s.to_string())
            .collect();
        let node_at = |name: &str| model.nodes.iter().position(|e| e.name == name);
        let port_at = bundle
            .ports
            .iter()
            .map(|p| {
                let ni = node_at(&spec.nodes[p.node].name)?;
                let (ports, _) = model.nodes[ni].part.device().ports_and_clock();
                Some((ni, ports.iter().position(|q| q.name == p.name)?))
            })
            .collect();
        let mcu_at: Vec<Option<usize>> = bundle
            .management
            .iter()
            .map(|m| node_at(&spec.nodes[m.node].name))
            .collect();
        let (np, nm, nc) = (bundle.ports.len(), mcu_at.len(), bundle.clocks.len());
        Self {
            bundle,
            port_at,
            mcu_at,
            next: 0,
            last_busy_s: vec![0.0; np],
            last_cpu_s: vec![0.0; nm],
            samples: 0,
            offset_min: vec![f64::INFINITY; nc],
            offset_max: vec![f64::NEG_INFINITY; nc],
        }
    }

    /// A fixed-sized rolling display of a continuing simulation.
    pub fn rolling(live: &crate::sim::LiveSim, buckets: usize) -> Self {
        let mut view = Self::new(live, buckets);
        view.bundle.rolling = true;
        view.bundle.dt_s = 0.05;
        view.bundle.duration_s = Seconds(buckets as f64 * view.bundle.dt_s);
        view
    }

    /// The bundle with no buckets filled, to start the page with.
    pub fn bundle(&self) -> &Bundle {
        &self.bundle
    }

    /// Buckets read so far.
    pub fn filled(&self) -> usize {
        self.next
    }

    pub fn done(&self) -> bool {
        !self.bundle.rolling && self.next >= self.bundle.buckets
    }

    /// Run the next `n` buckets (fewer at the end of the run) and return their values.
    pub fn advance(
        &mut self,
        live: &mut crate::sim::LiveSim,
        n: usize,
    ) -> Result<Vec<BucketRow>, String> {
        let mut rows = Vec::new();
        while rows.len() < n && !self.done() {
            rows.push(self.bucket(live)?);
        }
        Ok(rows)
    }

    fn bucket_bounds(&self) -> (f64, f64) {
        let dt = self.bundle.dt_s;
        let start = self.next as f64 * dt;
        let boundary = (self.next + 1) as f64 * dt;
        let end = if self.bundle.rolling {
            boundary
        } else {
            boundary.min(self.bundle.duration_s.0)
        };
        (start, end)
    }

    /// Advance the engine to a scheduling deadline without flushing partial telemetry buckets.
    /// Clock samples still land on the fixed display grid, independently of how often this is called.
    pub fn advance_to(
        &mut self,
        live: &mut crate::sim::LiveSim,
        deadline_ns: u64,
    ) -> Result<Vec<BucketRow>, String> {
        let mut rows = Vec::new();
        live.count_traffic();
        while !self.done() {
            let (start, end) = self.bucket_bounds();
            let i = self.samples + 1;
            let sample = match i {
                Self::SAMPLES_PER_BUCKET => end,
                _ => start + (end - start) * i as f64 / Self::SAMPLES_PER_BUCKET as f64,
            };
            let sample_ns = (sample * 1e9).round() as u64;
            if sample_ns > deadline_ns {
                if deadline_ns > live.sim().now_ns() {
                    live.run_until(deadline_ns as f64 * 1e-9)?;
                }
                break;
            }
            if sample_ns > live.sim().now_ns() {
                live.run_until(sample_ns as f64 * 1e-9)?;
            }
            for (ci, clock) in self.bundle.clocks.iter().enumerate() {
                if let Some((domain, _)) = clock.source {
                    let offset = live.clock_in(clock.node, domain).true_offset_s;
                    self.offset_min[ci] = self.offset_min[ci].min(offset);
                    self.offset_max[ci] = self.offset_max[ci].max(offset);
                }
            }
            self.samples = i;
            if i == Self::SAMPLES_PER_BUCKET {
                rows.push(self.finish_bucket(live, end - start));
                self.samples = 0;
                self.offset_min.fill(f64::INFINITY);
                self.offset_max.fill(f64::NEG_INFINITY);
            }
        }
        Ok(rows)
    }

    fn bucket(&mut self, live: &mut crate::sim::LiveSim) -> Result<BucketRow, String> {
        let (_, end) = self.bucket_bounds();
        self.advance_to(live, (end * 1e9).round() as u64)?
            .pop()
            .ok_or_else(|| "display bucket could not be completed".into())
    }

    fn finish_bucket(&mut self, live: &mut crate::sim::LiveSim, duration_s: f64) -> BucketRow {
        // Both lists enumerate each spec node's ports in order.
        let queue_peaks = live.take_queue_peaks();
        let task_peaks = live.take_management_peaks();
        let forwarding = live.take_forwarding();
        let timing_activity = live.take_timing_activity();
        let wire_activity = live.take_wire_activity();
        let wire_queues = live.take_wire_queues();
        let discards = live.take_discards();
        let model = live.model();
        let mut row = BucketRow {
            forwarding,
            timing_activity,
            wire_activity,
            wire_queues,
            discards,
            ..BucketRow::default()
        };
        let span = duration_s.max(1e-12);
        for (pi, at) in self.port_at.iter().enumerate() {
            let port = at
                .map(|(ni, k)| model.nodes[ni].part.device().ports_and_clock().0[k].live)
                .unwrap_or_default();
            let (busy, drops) = (port.busy_s, port.drops as f64);
            row.queue_end_b.push(port.queue_b);
            row.queue_peak_b.push(queue_peaks[pi]);
            let util = ((busy - self.last_busy_s[pi]) / span).clamp(0.0, 1.0);
            self.last_busy_s[pi] = busy;
            row.util.push(util as f32);
            row.queue_max_b
                .push(queue_peaks[pi].into_iter().max().unwrap_or(0) as f32);
            row.drops.push(drops as f32);
        }
        let offsets = self.offset_min.iter().zip(&self.offset_max);
        for (c, (&min, &max)) in self.bundle.clocks.iter().zip(offsets) {
            let state = c.source.map(|(d, _)| live.clock_in(c.node, d).servo_state);
            let servo = crate::sim::SERVO_STATES
                .iter()
                .position(|s| Some(*s) == state);
            let finite = |v: f64| if v.is_finite() { v as f32 } else { 0.0 };
            row.offset_min_s.push(finite(min));
            row.offset_max_s.push(finite(max));
            row.servo.push(servo.unwrap_or(0) as u8);
        }
        row.management = self.management_rows(live, &task_peaks, span);
        self.next += 1;
        row
    }

    fn management_rows(
        &mut self,
        live: &crate::sim::LiveSim,
        task_peaks: &[u32],
        span: f64,
    ) -> Vec<McuRow> {
        let model = live.model();
        let mut rows = Vec::new();
        for (mi, at) in self.mcu_at.iter().enumerate() {
            let m = at
                .and_then(|ni| match model.nodes[ni].part.device() {
                    crate::net::DeviceRef::Bridge(b) => b.management.as_ref(),
                    _ => None,
                })
                .map(|m| *m.live)
                .unwrap_or_default();
            let cpu = ((m.busy_s - self.last_cpu_s[mi]) / span).clamp(0.0, 1.0);
            self.last_cpu_s[mi] = m.busy_s;
            let state = VManagement::STATES.iter().position(|s| *s == m.state);
            rows.push(McuRow {
                cpu: cpu as f32,
                queue_max: task_peaks[self.bundle.management[mi].node],
                drops: m.dropped as u32,
                state: state.unwrap_or(0) as u8,
            });
        }
        rows
    }
}
