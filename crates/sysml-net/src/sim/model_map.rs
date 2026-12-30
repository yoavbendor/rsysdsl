//! Where each instance of a [`super::LiveSim`]'s model is in the simulator, resolved by name once
//! per lowering instead of at every law step; and each law node's device as the run has it.

use super::*;
use crate::net::{
    ClockLive, DeviceMut, DeviceRef, ImportedDevice, NetNode, Network, NodeEntry, PortLive,
    PortLoad, StreamLive,
};

pub(super) struct ModelMap {
    /// By model node index.
    nodes: Vec<Option<NodeMap>>,
    /// By model stream index: the simulator stream.
    streams: Vec<Option<usize>>,
    /// The nodes with laws, in model order.
    pub(super) laws: Vec<LawNode>,
    /// By model node index: the observer states of the node's dynamic values.
    pub(super) dyn_ids: Vec<Vec<(&'static str, StateId)>>,
}

struct NodeMap {
    sim: usize,
    /// By model port index: the simulator port.
    ports: Vec<Option<usize>>,
}

/// A node whose laws run.
pub(super) struct LawNode {
    pub(super) model_ix: usize,
    pub(super) sim_ix: usize,
    /// The law's input, one per simulator port of the node.
    pub(super) loads: Vec<PortLoad>,
    /// The node's part as last taken into the run.
    type_name: String,
    device: ImportedDevice,
}

/// How a law node differs from what the run has of it.
pub(super) enum Diff {
    Same,
    /// Only exact clock drifts (`0` = main clock, `1..` = `other_clocks`).
    Drifts(Vec<(usize, Option<f64>)>),
    Other,
}

impl ModelMap {
    pub(super) fn new(model: &Network, sim: &NetSim) -> Self {
        let nodes: Vec<Option<NodeMap>> = model.nodes.iter().map(|e| node_map(e, sim)).collect();
        let streams = model
            .streams
            .iter()
            .map(|s| {
                // Not the place in the spec: a stream without a route is not simulated.
                let is = |x: &StreamRt| sim.spec.streams[x.spec_ix].name == s.name;
                sim.streams.iter().position(is)
            })
            .collect();
        let laws = model
            .nodes
            .iter()
            .zip(&nodes)
            .enumerate()
            .filter(|(_, (e, _))| e.part.has_laws())
            .filter_map(|(i, (e, map))| Some(LawNode::new(i, map.as_ref()?.sim, e, sim)))
            .collect();
        Self {
            dyn_ids: vec![Vec::new(); nodes.len()],
            nodes,
            streams,
            laws,
        }
    }

    /// Write the run's state into the model's instances: each port's queues, counts and
    /// served bandwidth, each clock's offset and servo, each stream's deliveries.
    pub(super) fn publish(&self, model: &mut Network, sim: &NetSim, served: &[f64]) {
        for (entry, map) in model.nodes.iter_mut().zip(&self.nodes) {
            if let Some(map) = map {
                publish_node(entry, map, sim, served);
            }
        }
        for (s, at) in model.streams.iter_mut().zip(&self.streams) {
            let Some(at) = *at else { continue };
            let st = &sim.streams[at];
            s.live.set(StreamLive {
                released: st.released_counted,
                delivered: st.delivered,
                lost: st.lost,
                max_latency_s: st.max_latency_ns.map(|n| n as f64 * 1e-9),
            });
        }
    }

    /// [`Self::publish`] for the law nodes only: all a law can read is its own part.
    pub(super) fn publish_law_nodes(&self, model: &mut Network, sim: &NetSim, served: &[f64]) {
        for law in &self.laws {
            if let Some(map) = &self.nodes[law.model_ix] {
                publish_node(&mut model.nodes[law.model_ix], map, sim, served);
            }
        }
    }
}

fn node_map(entry: &NodeEntry, sim: &NetSim) -> Option<NodeMap> {
    let ni = sim.spec.node_index(&entry.name)?;
    let base = sim.nodes[ni].port_base;
    let spec_ports = &sim.spec.nodes[ni].ports;
    let at = |name: &str| spec_ports.iter().position(|p| p.name == name);
    let (ports, _) = entry.part.device().ports_and_clock();
    let ports = ports
        .iter()
        .map(|p| at(&p.name).map(|k| base + k))
        .collect();
    Some(NodeMap { sim: ni, ports })
}

fn publish_node(entry: &mut NodeEntry, map: &NodeMap, sim: &NetSim, served: &[f64]) {
    let rt = &sim.nodes[map.sim];
    let (ports, clock) = entry.part.device_mut().ports_and_clock();
    for (port, at) in ports.into_iter().zip(&map.ports) {
        let Some(i) = *at else { continue };
        let p = &sim.ports[i];
        let queue_drops: f64 = p.ids.iter().map(|q| sim.obs.get(q.drops)).sum();
        port.live.set(PortLive {
            queue_b: p.q_bytes,
            tx_frames: p.tx_frames,
            drops: (queue_drops + sim.obs.get(p.id_link_drops)) as u64,
            busy_s: p.busy_ns as f64 * 1e-9,
            served_bps: served.get(i).copied().unwrap_or(0.0),
        });
    }
    clock.live.set(clock_live(rt, 0, sim));
    if let (DeviceMut::Bridge(b), Some(mcu)) = (entry.part.device_mut(), &rt.mcu) {
        if let Some(m) = &mut b.management {
            m.live.set(mcu.live(sim.time.now_ns));
        }
    }
    if let Some(st) = entry.part.device_mut().station_mut() {
        for c in &mut st.other_clocks {
            let clocks = &sim.spec.nodes[map.sim].other_clocks;
            if let Some(k) = clocks.iter().position(|x| x.name == c.name) {
                c.clock.live.set(clock_live(rt, k + 1, sim));
            }
        }
    }
}

/// What clock `clk` of a node shows (see [`NodeRt::shown`]).
fn clock_live(rt: &NodeRt, clk: usize, sim: &NetSim) -> ClockLive {
    let nd = rt.shown(clk);
    let dom = rt.domains.iter().position(|d| std::ptr::eq(d, nd));
    domain_live(nd, dom.unwrap_or(0), sim)
}

/// A clock's time in domain `dom`.
pub(super) fn domain_live(nd: &domains::NodeDomain, dom: usize, sim: &NetSim) -> ClockLive {
    ClockLive {
        true_offset_s: (nd.clock.read(sim.time.now_ns) - sim.gm_time(dom, sim.time.now_ns)) * 1e-9,
        freq_adj_ppm: nd.clock.adj_ppm,
        servo_state: SERVO_STATES[nd.servo.state() as usize],
        syncs: nd.syncs,
        max_abs_offset_after_settle_s: nd.max_abs_offset_after_settle,
    }
}

impl LawNode {
    fn new(model_ix: usize, sim_ix: usize, entry: &NodeEntry, sim: &NetSim) -> Self {
        let loads = sim.spec.nodes[sim_ix]
            .ports
            .iter()
            .map(|p| PortLoad {
                port: p.name.clone(),
                tx_bps: 0.0,
                rx_bps: 0.0,
            })
            .collect();
        Self {
            model_ix,
            sim_ix,
            loads,
            type_name: entry.part.type_name().to_string(),
            device: entry.part.device().into(),
        }
    }

    pub(super) fn set_loads(&mut self, sim: &NetSim, served: &[f64]) {
        let base = sim.nodes[self.sim_ix].port_base;
        for (k, load) in self.loads.iter_mut().enumerate() {
            load.tx_bps = served[base + k];
            load.rx_bps = sim.ports[base + k].peer.map_or(0.0, |q| served[q]);
        }
    }

    /// Compare `part` with the copy, which takes over `part`'s run state (never lowered) and
    /// its clock drifts.
    pub(super) fn diff(&mut self, part: &dyn NetNode) -> Diff {
        let now = part.device();
        if part.type_name() != self.type_name {
            return Diff::Other;
        }
        take_live(&mut self.device, now);
        if same(&self.device, now) {
            return Diff::Same;
        }
        let mut changed = Vec::new();
        if let (Some(copy), Some(model)) = (clock_of(&mut self.device), drift_of(now)) {
            if copy.drift_ppm != model {
                copy.drift_ppm = model;
                changed.push((0, model));
            }
        }
        if let (Some(copy_st), Some(now_st)) =
            (self.device.device_mut().station_mut(), now.station())
        {
            if copy_st.other_clocks.len() == now_st.other_clocks.len() {
                for (k, (cc, nc)) in copy_st
                    .other_clocks
                    .iter_mut()
                    .zip(&now_st.other_clocks)
                    .enumerate()
                {
                    if cc.name == nc.name
                        && cc.port == nc.port
                        && cc.clock.drift_ppm != nc.clock.drift_ppm
                    {
                        cc.clock.drift_ppm = nc.clock.drift_ppm;
                        changed.push((k + 1, nc.clock.drift_ppm));
                    }
                }
            }
        }
        // A NaN never compares equal, so it takes the full path and its checks.
        if !changed.is_empty() && same(&self.device, now) {
            Diff::Drifts(changed)
        } else {
            Diff::Other
        }
    }
}

fn same(copy: &ImportedDevice, now: DeviceRef<'_>) -> bool {
    match (copy, now) {
        (ImportedDevice::Bridge(a), DeviceRef::Bridge(b)) => a == b,
        (ImportedDevice::Sensor(a), DeviceRef::Sensor(b)) => a == b,
        (ImportedDevice::Ecu(a), DeviceRef::Ecu(b)) => a == b,
        (ImportedDevice::Mcu(a), DeviceRef::Mcu(b)) => a == b,
        (ImportedDevice::Actuator(a), DeviceRef::Actuator(b)) => a == b,
        (ImportedDevice::Station(a), DeviceRef::Station(b)) => a == b,
        _ => false,
    }
}

fn clock_of(copy: &mut ImportedDevice) -> Option<&mut crate::net::PtpClock> {
    Some(match copy {
        ImportedDevice::Bridge(b) => &mut b.clock,
        ImportedDevice::Sensor(s) => &mut s.station.clock,
        ImportedDevice::Ecu(e) => &mut e.station.clock,
        ImportedDevice::Mcu(m) => &mut m.station.clock,
        ImportedDevice::Actuator(a) => &mut a.station.clock,
        ImportedDevice::Station(s) => &mut s.clock,
    })
}

fn drift_of(now: DeviceRef<'_>) -> Option<Option<f64>> {
    match now {
        DeviceRef::Bridge(b) => Some(b.clock.drift_ppm),
        other => other.station().map(|st| st.clock.drift_ppm),
    }
}

fn take_live(copy: &mut ImportedDevice, now: DeviceRef<'_>) {
    if let (Some(copy), Some(now)) = (copy.device_mut().station_mut(), now.station()) {
        for (c, n) in copy.other_clocks.iter_mut().zip(&now.other_clocks) {
            c.clock.live = n.clock.live;
        }
    }
    if let (DeviceMut::Bridge(c), DeviceRef::Bridge(n)) = (copy.device_mut(), now) {
        if let (Some(c), Some(n)) = (&mut c.management, &n.management) {
            c.live = n.live;
        }
    }
    let (ports, clock) = copy.device_mut().ports_and_clock();
    let (now_ports, now_clock) = now.ports_and_clock();
    for (c, n) in ports.into_iter().zip(now_ports) {
        c.live = n.live;
    }
    if let Some(now) = now_clock {
        clock.live = now.live;
    }
}
