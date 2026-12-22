//! Where each instance of a [`super::LiveSim`]'s model is in the simulator, resolved by name once
//! per lowering instead of at every law step; and each law node's device as the run has it.

use super::*;
use crate::net::{
    ClockLive, DeviceRef, ImportedDevice, NetNode, Network, NodeEntry, PortLive, PortLoad,
    StreamLive,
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
    /// Only the exact clock drift.
    Drift(Option<f64>),
    Other,
}

impl ModelMap {
    pub(super) fn new(model: &Network, sim: &NetSim) -> Self {
        let nodes: Vec<Option<NodeMap>> = model.nodes.iter().map(|e| node_map(e, sim)).collect();
        let streams = model
            .streams
            .iter()
            .map(|s| sim.spec.streams.iter().position(|x| x.name == s.name))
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
        let gm_t = sim.gm_time(sim.now_ns);
        for (entry, map) in model.nodes.iter_mut().zip(&self.nodes) {
            if let Some(map) = map {
                publish_node(entry, map, sim, served, gm_t);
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
        let gm_t = sim.gm_time(sim.now_ns);
        for law in &self.laws {
            if let Some(map) = &self.nodes[law.model_ix] {
                publish_node(&mut model.nodes[law.model_ix], map, sim, served, gm_t);
            }
        }
    }
}

fn node_map(entry: &NodeEntry, sim: &NetSim) -> Option<NodeMap> {
    let ni = sim.spec.node_index(&entry.name)?;
    let base = sim.nodes[ni].port_base;
    let spec_ports = &sim.spec.nodes[ni].ports;
    let at = |name: &str| spec_ports.iter().position(|p| p.name == name);
    let ports = match entry.part.device() {
        DeviceRef::Bridge(b) => b
            .ports
            .iter()
            .map(|p| at(&p.name).map(|k| base + k))
            .collect(),
        other => other
            .station()
            .map(|st| at(&st.eth.name).map(|k| base + k))
            .into_iter()
            .collect(),
    };
    Some(NodeMap { sim: ni, ports })
}

fn publish_node(entry: &mut NodeEntry, map: &NodeMap, sim: &NetSim, served: &[f64], gm_t: f64) {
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
    clock.live.set(ClockLive {
        true_offset_s: (rt.clock.read(sim.now_ns) - gm_t) * 1e-9,
        freq_adj_ppm: rt.clock.adj_ppm,
        servo_state: SERVO_STATES[rt.servo.state],
        syncs: rt.gptp.syncs,
        max_abs_offset_after_settle_s: rt.max_abs_offset_after_settle,
    });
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
    /// its clock drift.
    pub(super) fn diff(&mut self, part: &dyn NetNode) -> Diff {
        let now = part.device();
        if part.type_name() != self.type_name {
            return Diff::Other;
        }
        take_live(&mut self.device, now);
        if same(&self.device, now) {
            return Diff::Same;
        }
        let (Some(copy), Some(model)) = (clock_of(&mut self.device), drift_of(now)) else {
            return Diff::Other;
        };
        copy.drift_ppm = model;
        // A NaN never compares equal, so it takes the full path and its checks.
        if same(&self.device, now) {
            Diff::Drift(model)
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
    let (ports, clock) = match copy {
        ImportedDevice::Bridge(b) => (b.ports.as_mut_slice(), &mut b.clock),
        ImportedDevice::Sensor(s) => station(&mut s.station),
        ImportedDevice::Ecu(e) => station(&mut e.station),
        ImportedDevice::Actuator(a) => station(&mut a.station),
        ImportedDevice::Station(s) => station(s),
    };
    let (now_ports, now_clock) = match now {
        DeviceRef::Bridge(b) => (b.ports.as_slice(), &b.clock),
        other => match other.station() {
            Some(st) => (std::slice::from_ref(&st.eth), &st.clock),
            None => return,
        },
    };
    for (c, n) in ports.iter_mut().zip(now_ports) {
        c.live = n.live;
    }
    clock.live = now_clock.live;
}

fn station(
    st: &mut crate::net::EndStation,
) -> (&mut [crate::net::EthPort], &mut crate::net::PtpClock) {
    (std::slice::from_mut(&mut st.eth), &mut st.clock)
}
