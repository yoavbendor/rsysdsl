//! A run whose model stays live: the Rust [`Network`] the run was built from is kept, can be
//! read and changed between steps of the run, and the simulator takes each change from the
//! model (DESIGN 2026-12-18, step 2).

use super::*;
use crate::net::Network;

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
}

impl LiveSim {
    pub fn new(model: Network) -> Result<Self, String> {
        let sim = NetSim::new(model.to_spec()?)?;
        Ok(Self {
            model,
            sim,
            changes: Vec::new(),
        })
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

    pub fn now_s(&self) -> f64 {
        self.sim.now_s()
    }

    /// Apply model changes, then run to true time `t_s`.
    pub fn run_until(&mut self, t_s: f64) -> Result<(), String> {
        self.sync()?;
        self.sim.advance_to(s_to_ns(t_s));
        Ok(())
    }

    /// Apply model changes, run to the end and summarize.
    pub fn finish(&mut self) -> Result<RunSummary, String> {
        self.sync()?;
        Ok(self.sim.finish())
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
        if new.sim.duration_s < self.now_s() {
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
