//! A run whose model stays live: the Rust [`Network`] the run was built from is kept, can be
//! read and changed between steps of the run, and the simulator takes each change from the
//! model (DESIGN 2026-12-18, step 2).

use super::*;
use crate::net::{ClockLive, Evidence, LawInputs, Network, PortLive, PortLoad, StreamLive};

/// A simulation that holds its model.
///
/// ```no_run
/// use sysml_net::net::reference::baseline8;
/// use sysml_net::sim::LiveSim;
///
/// let mut live = LiveSim::new(baseline8()).unwrap();
/// live.run_until(3.0).unwrap();
/// live.model_mut().links.iter_mut().find(|l| l.name == "trunk").unwrap().bit_error_rate = 1e-7;
/// live.run_until(5.0).unwrap(); // the trunk is noisy from t = 3 s
/// let summary = live.finish().unwrap();
/// ```
pub struct LiveSim {
    model: Network,
    sim: NetSim,
    /// Changes applied so far: (true time s, what changed).
    pub changes: Vec<(f64, String)>,
    law_step_ns: u64,
    next_law_ns: u64,
    /// Each simulator port's busy time at the last law step.
    last_busy_ns: Vec<u64>,
    /// Each simulator port's served bandwidth over the last law step.
    last_served: Vec<f64>,
    dyn_ids: HashMap<String, StateId>,
}

/// Default law step: 10 ms.
pub const DEFAULT_LAW_STEP_S: f64 = 0.01;

impl LiveSim {
    pub fn new(model: Network) -> Result<Self, String> {
        let sim = NetSim::new(model.to_spec()?)?;
        let ports = sim.ports.len();
        let mut live = Self {
            model,
            sim,
            changes: Vec::new(),
            law_step_ns: s_to_ns(DEFAULT_LAW_STEP_S),
            next_law_ns: s_to_ns(DEFAULT_LAW_STEP_S),
            last_busy_ns: vec![0; ports],
            last_served: vec![0.0; ports],
            dyn_ids: HashMap::new(),
        };
        live.record_dynamic_values(0);
        let zeros = vec![0.0; ports];
        live.publish(&zeros);
        Ok(live)
    }

    /// Capture both directions at the matching modeled ports.
    pub fn capture_ports(&mut self, globs: &[String], sink: Box<dyn CaptureSink>) -> Vec<String> {
        self.sim.capture_ports(globs, sink)
    }

    /// Flush capture records, including ones still held for timestamp ordering.
    pub fn finish_capture(&mut self) -> std::io::Result<u64> {
        self.sim.finish_capture()
    }

    /// Run the model's laws every `step_s` (default [`DEFAULT_LAW_STEP_S`]).
    pub fn with_law_step(mut self, step_s: f64) -> Self {
        self.law_step_ns = s_to_ns(step_s).max(1);
        self.next_law_ns = self.sim.now_ns + self.law_step_ns;
        self
    }

    /// The live model: its values are the run's parameters.
    pub fn model(&self) -> &Network {
        &self.model
    }

    /// Change the model; the change takes effect at the next [`Self::run_until`] or
    /// [`Self::finish`], at the time the run has reached.
    pub fn model_mut(&mut self) -> &mut Network {
        &mut self.model
    }

    pub fn sim(&self) -> &NetSim {
        &self.sim
    }

    /// Check the resolved network used by this run and report analytic queue
    /// backlog and delay bounds when the analysis can model its traffic.
    pub fn check_network(&self) -> (Vec<crate::check::Finding>, Option<super::BurstReport>) {
        crate::check::check_all(&self.sim.spec)
    }

    pub fn now_s(&self) -> f64 {
        self.sim.now_s()
    }

    /// Multicast source node indices, names and nominal payload bit rates.
    /// Count each multicast group's transmission once, regardless of listener count.
    pub fn multicast_sources(&self) -> Vec<(usize, &str, f64)> {
        let mut rates = std::collections::BTreeMap::new();
        for stream in &self.sim.streams {
            if matches!(stream.mcast, Some((_, true))) {
                let traffic = &self.sim.spec.streams[stream.spec_ix].traffic;
                *rates.entry(stream.talker).or_insert(0.0) +=
                    8.0 * traffic.bytes_per_frame / traffic.period_s;
            }
        }
        rates
            .into_iter()
            .map(|(node, rate)| (node, self.sim.spec.nodes[node].name.as_str(), rate))
            .collect()
    }

    /// Adjust all multicast sources from each source's next frame release.
    pub fn set_multicast_load(&mut self, multiplier: f64) -> Result<(), String> {
        self.set_multicast_source_load(None, multiplier)
    }

    /// Adjust one multicast source, or all sources when no node is specified.
    /// The node index refers to the run's model. Already scheduled datagrams
    /// keep their release times.
    pub fn set_multicast_source_load(
        &mut self,
        talker: Option<usize>,
        multiplier: f64,
    ) -> Result<(), String> {
        if !(1.0..=32.0).contains(&multiplier) {
            return Err("multicast load must be between 1× and 32×".into());
        }
        let mut found = false;
        let mut changed = false;
        for stream in &mut self.sim.streams {
            if stream.mcast.is_some() && talker.is_none_or(|node| node == stream.talker) {
                found = true;
                if stream.load_multiplier.unwrap_or(1.0) != multiplier {
                    stream.load_multiplier = Some(multiplier);
                    changed = true;
                }
            }
        }
        if !found && talker.is_some() {
            return Err("selected node is not a multicast source".into());
        }
        if changed {
            let source = talker.map_or("all multicast sources", |node| {
                self.sim.spec.nodes[node].name.as_str()
            });
            self.changes
                .push((self.now_s(), format!("{source} load = {multiplier}×")));
        }
        Ok(())
    }

    /// Return egress queue peaks since the last read, seeding the next interval
    /// with the bytes still waiting. The order matches the simulator's ports.
    pub(crate) fn take_queue_peaks(&mut self) -> Vec<[u64; 8]> {
        self.sim
            .ports
            .iter_mut()
            .map(|port| std::mem::replace(&mut port.queue_peaks_b, port.q_bytes))
            .collect()
    }

    /// Apply model changes, then run to true time `t_s`, running the model's laws every law
    /// step on the way.
    pub fn run_until(&mut self, t_s: f64) -> Result<(), String> {
        self.sync()?;
        let target = s_to_ns(t_s).min(self.sim.duration_ns);
        while self.next_law_ns <= target {
            let t = self.next_law_ns;
            self.sim.advance_to(t);
            self.law_step(t)?;
            self.next_law_ns += self.law_step_ns;
        }
        self.sim.advance_to(target);
        let served = std::mem::take(&mut self.last_served);
        self.publish(&served);
        self.last_served = served;
        Ok(())
    }

    /// [`Self::run_until`], also publishing the run state into the model every `sample_s` of
    /// true time on the way and handing the model and the time (s) to `f` each time. This is
    /// how a viewer follows a run from the model's instances without the cost of re-reading
    /// the model for changes at every sample.
    pub fn run_until_sampled(
        &mut self,
        t_s: f64,
        sample_s: f64,
        mut f: impl FnMut(&Network, f64),
    ) -> Result<(), String> {
        self.sync()?;
        let target = s_to_ns(t_s).min(self.sim.duration_ns);
        let step = s_to_ns(sample_s).max(1);
        while self.sim.now_ns < target {
            let t = (self.sim.now_ns + step).min(target);
            while self.next_law_ns <= t {
                let law = self.next_law_ns;
                self.sim.advance_to(law);
                self.law_step(law)?;
                self.next_law_ns += self.law_step_ns;
            }
            self.sim.advance_to(t);
            let served = std::mem::take(&mut self.last_served);
            self.publish(&served);
            self.last_served = served;
            f(&self.model, self.sim.now_s());
        }
        Ok(())
    }

    /// Apply model changes, run to the end and summarize. The requirements' `evidence` is
    /// filled in from the verdicts.
    pub fn finish(&mut self) -> Result<RunSummary, String> {
        self.run_until(self.sim.duration_s())?;
        let summary = self.sim.finish();
        for r in &mut self.model.requirements {
            r.evidence = summary
                .requirements
                .iter()
                .find(|v| v.id == r.id)
                .map(|v| Evidence {
                    pass: v.pass,
                    measured: v.measured.clone(),
                    limit: v.limit.clone(),
                });
        }
        Ok(summary)
    }

    /// Stop a continuing run at its current simulation time.
    pub fn stop(&mut self) -> Result<RunSummary, String> {
        self.model.sim.duration_s = self.now_s();
        self.finish()
    }

    /// Limit the observer data retained by a long-running visual preview.
    /// The cumulative delivery and clock counters are kept. Reported latency
    /// percentiles use the most recent retained deliveries.
    pub fn trim_preview_samples(&mut self) {
        for stream in &mut self.sim.streams {
            let discard = stream.latencies_ns.len().saturating_sub(4096);
            if discard != 0 {
                stream.latencies_ns.drain(..discard);
            }
            let cutoff = self.sim.now_ns.saturating_sub(60_000_000_000);
            stream
                .frames
                .retain(|_, frame| !frame.lost || frame.release_t >= cutoff);
        }
    }

    /// The model, the simulator and the change log, for reports after the run.
    pub fn into_parts(self) -> (Network, NetSim, Vec<(f64, String)>) {
        (self.model, self.sim, self.changes)
    }

    fn sync(&mut self) -> Result<(), String> {
        let spec = self.model.to_spec()?;
        let now = self.sim.now_s();
        for c in self.sim.apply_spec(&spec)? {
            self.changes.push((now, c));
        }
        Ok(())
    }

    /// Feed each node's laws what its ports served since the last step, record the dynamic
    /// values, and take what the laws changed into the run.
    fn law_step(&mut self, now: u64) -> Result<(), String> {
        let dt_ns = self.law_step_ns;
        let dt_s = dt_ns as f64 * 1e-9;
        let served: Vec<f64> = (0..self.sim.ports.len())
            .map(|i| {
                let p = &self.sim.ports[i];
                (p.busy_ns - self.last_busy_ns[i]) as f64 * p.speed_bps / dt_ns as f64
            })
            .collect();
        for (i, p) in self.sim.ports.iter().enumerate() {
            self.last_busy_ns[i] = p.busy_ns;
        }
        // The laws see the run's state as of now.
        self.publish(&served);
        let ambient_c = self.model.environment.ambient_c;
        for entry in &mut self.model.nodes {
            let Some(ni) = self.sim.spec.node_index(&entry.name) else {
                continue;
            };
            let n = &self.sim.spec.nodes[ni];
            let base = self.sim.nodes[ni].port_base;
            let ports: Vec<PortLoad> = n
                .ports
                .iter()
                .enumerate()
                .map(|(k, p)| PortLoad {
                    port: p.name.clone(),
                    tx_bps: served[base + k],
                    rx_bps: self.sim.ports[base + k].peer.map_or(0.0, |q| served[q]),
                })
                .collect();
            entry.part.step_laws(&LawInputs {
                t_s: now as f64 * 1e-9,
                dt_s,
                ambient_c,
                ports: &ports,
            });
        }
        self.record_dynamic_values(now);
        self.last_served = served;
        self.sync()
    }

    /// Write the run's state into the model's instances: each port's queues, counts and
    /// served bandwidth, each clock's offset and servo, each stream's deliveries.
    fn publish(&mut self, served: &[f64]) {
        let sim = &self.sim;
        let now = sim.now_ns;
        let gm_t = sim.gm_time(now);
        for entry in &mut self.model.nodes {
            let Some(ni) = sim.spec.node_index(&entry.name) else {
                continue;
            };
            let rt = &sim.nodes[ni];
            let (ports, clock) = entry.part.device_mut().ports_and_clock();
            for port in ports {
                let Some(k) = sim.spec.nodes[ni]
                    .ports
                    .iter()
                    .position(|p| p.name == port.name)
                else {
                    continue;
                };
                let i = rt.port_base + k;
                let p = &sim.ports[i];
                let queue_drops: f64 = p.ids.iter().map(|q| sim.obs.get(q.drops)).sum();
                port.live = PortLive {
                    queue_b: p.q_bytes,
                    tx_frames: p.tx_frames,
                    drops: (queue_drops + sim.obs.get(p.id_link_drops)) as u64,
                    busy_s: p.busy_ns as f64 * 1e-9,
                    served_bps: served.get(i).copied().unwrap_or(0.0),
                };
            }
            clock.live = ClockLive {
                true_offset_s: (rt.clock.read(now) - gm_t) * 1e-9,
                freq_adj_ppm: rt.clock.adj_ppm,
                servo_state: SERVO_STATES[rt.servo.state],
                syncs: rt.gptp.syncs,
                max_abs_offset_after_settle_s: rt.max_abs_offset_after_settle,
            };
        }
        for s in &mut self.model.streams {
            let Some(rt) = sim.spec.streams.iter().position(|x| x.name == s.name) else {
                continue;
            };
            let st = &sim.streams[rt];
            s.live = StreamLive {
                released: st.released_counted,
                delivered: st.delivered,
                lost: st.lost,
                max_latency_s: st.max_latency_ns.map(|n| n as f64 * 1e-9),
            };
        }
    }

    fn record_dynamic_values(&mut self, now: u64) {
        let sys = self.sim.spec.system.clone();
        for entry in &self.model.nodes {
            for v in entry.part.dynamic_values() {
                let path = format!("{sys}.{}.{}", entry.name, v.name);
                let obs = &mut self.sim.obs;
                let id = *self
                    .dyn_ids
                    .entry(path.clone())
                    .or_insert_with(|| obs.num(path, v.unit, v.value));
                obs.set(now, id, v.value);
            }
        }
    }
}

/// Fields that may change during a run, copied from `from` into `to`.
fn copy_live_fields(from: &NetSpec, to: &mut NetSpec) {
    for (a, b) in from.nodes.iter().zip(to.nodes.iter_mut()) {
        b.egress_shaper = a.egress_shaper;
        b.clock.drift_ppm = a.clock.drift_ppm;
        if let (Some(x), Some(y)) = (&a.bridge, &mut b.bridge) {
            y.shared_buffer_b = x.shared_buffer_b;
            y.fabric_latency = x.fabric_latency;
        }
        for (p, q) in a.ports.iter().zip(b.ports.iter_mut()) {
            q.pcp_to_queue = p.pcp_to_queue;
            q.queue_capacity_b = p.queue_capacity_b;
            q.link_speed_bps = p.link_speed_bps;
        }
    }
    for (a, b) in from.links.iter().zip(to.links.iter_mut()) {
        b.propagation_delay_s = a.propagation_delay_s;
        b.delay_asymmetry_s = a.delay_asymmetry_s;
        b.bit_error_rate = a.bit_error_rate;
        b.speed_bps = a.speed_bps;
    }
    to.sim.duration_s = from.sim.duration_s;
    to.warnings.clone_from(&from.warnings);
    to.code_defaults.clone_from(&from.code_defaults);
    to.findings.clone_from(&from.findings);
}

/// Where two specs differ in something a run cannot change (for the error message).
fn first_structural_difference(old: &NetSpec, new: &NetSpec) -> String {
    if old.nodes.len() != new.nodes.len() {
        return "the set of nodes".into();
    }
    for (a, b) in old.nodes.iter().zip(&new.nodes) {
        if a != b {
            return format!("node `{}`", a.name);
        }
    }
    if old.links != new.links {
        return "the links".into();
    }
    for (a, b) in old.streams.iter().zip(&new.streams) {
        if a != b {
            return format!("stream `{}`", a.name);
        }
    }
    if old.streams.len() != new.streams.len() {
        return "the set of streams".into();
    }
    if old.gptp != new.gptp {
        return "the gPTP domain".into();
    }
    if old.sim != new.sim {
        return "the simulation settings".into();
    }
    "the requirements".into()
}

impl NetSim {
    /// Take the values of `new` that may change during a run: link propagation delay,
    /// asymmetry, bit error rate and speed; port queue maps and capacities; NIC shapers; bridge
    /// shared buffers and fabric latency; exact clock drift; the run's duration. Anything else
    /// (topology, streams, gPTP settings) is refused. Returns what changed.
    pub fn apply_spec(&mut self, new: &NetSpec) -> Result<Vec<String>, String> {
        let mut probe = new.clone();
        copy_live_fields(&self.spec, &mut probe);
        if probe != self.spec {
            return Err(format!(
                "{} cannot change during a run (t = {} s)",
                first_structural_difference(&self.spec, &probe),
                self.now_s()
            ));
        }
        if s_to_ns(new.sim.duration_s) < self.now_ns {
            return Err(format!(
                "sim.duration = {} s is before the time the run has reached ({} s)",
                new.sim.duration_s,
                self.now_s()
            ));
        }
        let now = self.now_ns;
        let sys = self.spec.system.clone();
        let mut out = Vec::new();
        let old = std::mem::replace(&mut self.spec, new.clone());
        let mut kick = Vec::new();

        for (ni, (a, b)) in old.nodes.iter().zip(&new.nodes).enumerate() {
            let path = format!("{sys}.{}", b.name);
            if a.egress_shaper != b.egress_shaper && b.bridge.is_none() {
                for pi in 0..b.ports.len() {
                    let port = self.nodes[ni].port_base + pi;
                    let p = &mut self.ports[port];
                    p.shaper = match (p.shaper.take(), b.egress_shaper) {
                        (_, None) => None,
                        (None, Some(sh)) => Some(ShaperRt {
                            rate_bps: sh.rate_bps,
                            burst_bits: sh.burst_b * 8.0,
                            tokens: sh.burst_b * 8.0,
                            at: now,
                            wake: None,
                        }),
                        (Some(mut rt), Some(sh)) => {
                            rt.refill(now);
                            rt.rate_bps = sh.rate_bps;
                            rt.burst_bits = sh.burst_b * 8.0;
                            rt.tokens = rt.tokens.min(rt.burst_bits);
                            Some(rt)
                        }
                    };
                    kick.push(port);
                }
                out.push(format!("{path}.nic shaper: {:?}", b.egress_shaper));
            }
            if a.clock.drift_ppm != b.clock.drift_ppm {
                if let Some(d) = b.clock.drift_ppm {
                    let n = &mut self.nodes[ni];
                    let delta = d - n.osc.drift_ppm;
                    n.osc.rebase(now);
                    n.osc.drift_ppm = d;
                    n.clock.rebase(now);
                    n.clock.drift_ppm += delta;
                    out.push(format!("{path}.clock.driftPpm = {d}"));
                }
            }
            if let (Some(x), Some(y)) = (&a.bridge, &b.bridge) {
                if x.shared_buffer_b != y.shared_buffer_b {
                    self.nodes[ni].shared_cap = y.shared_buffer_b.map(|v| v as u64);
                    out.push(format!("{path}.sharedBuffer = {:?} B", y.shared_buffer_b));
                }
                if x.fabric_latency != y.fabric_latency {
                    out.push(format!("{path}.fabricLatency = {:?}", y.fabric_latency));
                }
                self.nodes[ni].bridge = Some(y.clone());
            }
            for (pi, (p, q)) in a.ports.iter().zip(&b.ports).enumerate() {
                let rt = &mut self.ports[self.nodes[ni].port_base + pi];
                if p.pcp_to_queue != q.pcp_to_queue {
                    rt.pcp_to_queue = q.pcp_to_queue;
                    out.push(format!(
                        "{path}.{}.pcpToQueue = {:?}",
                        q.name, q.pcp_to_queue
                    ));
                }
                if p.queue_capacity_b != q.queue_capacity_b {
                    for (k, c) in q.queue_capacity_b.iter().enumerate() {
                        rt.cap_b[k] = c.map(|v| v as u64);
                    }
                    out.push(format!(
                        "{path}.{}.queues.capacity = {:?} B",
                        q.name, q.queue_capacity_b[0]
                    ));
                }
            }
        }
        for (a, b) in old.links.iter().zip(&new.links) {
            if a == b {
                continue;
            }
            let pa = self.nodes[b.a.0].port_base + b.a.1;
            let pb = self.nodes[b.b.0].port_base + b.b.1;
            for (x, sign) in [(pa, 1.0), (pb, -1.0)] {
                let p = &mut self.ports[x];
                p.prop_ns = s_to_ns(b.propagation_delay_s + sign * b.delay_asymmetry_s / 2.0);
                p.ber = b.bit_error_rate;
                p.speed_bps = b.speed_bps;
            }
            out.push(format!(
                "{sys}.{}: propagationDelay {} s, delayAsymmetry {} s, bitErrorRate {}, speed {} bit/s",
                b.name, b.propagation_delay_s, b.delay_asymmetry_s, b.bit_error_rate, b.speed_bps
            ));
        }
        if old.sim.duration_s != new.sim.duration_s {
            self.duration_ns = s_to_ns(new.sim.duration_s);
            out.push(format!("{sys}.sim.duration = {} s", new.sim.duration_s));
        }
        // A NIC whose shaper changed re-decides at once (its wake-up was for the old rate).
        if let Some(q) = self.queue.as_mut() {
            for port in kick {
                q.schedule(SimTimeNs(now), Ev::ShaperReady { port: port as u32 });
            }
        }
        Ok(out)
    }
}
