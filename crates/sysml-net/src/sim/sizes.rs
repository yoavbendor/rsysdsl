//! How a stream's frames are cut into datagrams, and the size of each frame.

use std::cell::RefCell;

use super::setup::release_groups;
use super::*;
use crate::net::Bytes;
use crate::spec::TrafficSpec;

/// A frame of one size.
pub(super) struct FramePlan {
    /// Datagram groups: (offset from frame release, local ns; payload bytes of each datagram).
    pub(super) groups: Vec<(f64, Vec<u32>)>,
    pub(super) dgram_count: u32,
    /// Group index of each datagram.
    pub(super) dgram_group: Vec<u32>,
    pub(super) payload_b: u32,
    /// Its Ethernet frames, all together.
    pub(super) wire_b: u64,
}

impl FramePlan {
    pub(super) fn new(t: &TrafficSpec) -> Self {
        let groups = release_groups(t);
        let group = |(g, (_, d)): (usize, &(f64, Vec<u32>))| std::iter::repeat_n(g as u32, d.len());
        let dgram_group: Vec<u32> = groups.iter().enumerate().flat_map(group).collect();
        let vlan = t.vlan_tagged || t.vid.is_some();
        let payloads = || groups.iter().flat_map(|(_, d)| d);
        let fragments =
            payloads().flat_map(|&d| fragment_sizes(d, t.ip_version, t.mtu_b.0 as u32, vlan));
        Self {
            dgram_count: dgram_group.len() as u32,
            dgram_group,
            payload_b: payloads().sum(),
            wire_b: fragments.map(u64::from).sum(),
            groups,
        }
    }

    /// The group that datagram `d` is sent with.
    pub(super) fn group_of(&self, d: u32) -> usize {
        self.dgram_group.get(d as usize).copied().unwrap_or(0) as usize
    }

    /// Its Ethernet frames.
    pub(super) fn wire_frames(&self, ip: IpVersion, mtu: u32, vlan: bool) -> usize {
        let datagrams = self.groups.iter().flat_map(|(_, d)| d);
        datagrams
            .map(|&d| fragment_sizes(d, ip, mtu, vlan).len())
            .sum()
    }
}

/// The sizes of a stream's frames, drawn from a range. Frame `k` always has the same one,
/// whatever else happens in the run.
pub(super) struct FrameSizes {
    seed: u64,
    path: String,
    min_b: u64,
    /// With the largest size.
    traffic: TrafficSpec,
    /// The frame that was cut up last.
    last: RefCell<Option<(u32, Arc<FramePlan>)>>,
    pub(super) id: StateId,
}

impl FrameSizes {
    pub(super) fn new(t: &TrafficSpec, path: &str, seed: u64, obs: &mut Observer) -> Option<Self> {
        Some(Self {
            seed,
            path: format!("{path}.frameSize"),
            min_b: t.min_bytes_per_frame?.0.round() as u64,
            traffic: t.clone(),
            last: RefCell::new(None),
            id: obs.num(format!("{path}.frameSize"), "B", 0.0),
        })
    }

    fn bytes(&self, k: u32) -> u64 {
        let max_b = self.traffic.bytes_per_frame.0.round() as u64;
        let range = max_b.saturating_sub(self.min_b) + 1;
        let drawn = Rng::for_path(self.seed, &format!("{}[{k}]", self.path)).unit();
        self.min_b + ((drawn * range as f64) as u64).min(range - 1)
    }

    fn plan(&self, k: u32) -> Arc<FramePlan> {
        let mut last = self.last.borrow_mut();
        if let Some((_, plan)) = last.as_ref().filter(|(of, _)| *of == k) {
            return plan.clone();
        }
        let plan = Arc::new(FramePlan::new(&TrafficSpec {
            bytes_per_frame: Bytes(self.bytes(k) as f64),
            ..self.traffic.clone()
        }));
        *last = Some((k, plan.clone()));
        plan
    }
}

impl StreamRt {
    /// How frame `k` is cut up.
    pub(super) fn plan_of(&self, k: u32) -> Arc<FramePlan> {
        match &self.sizes {
            Some(sizes) => sizes.plan(k),
            None => self.plan.clone(),
        }
    }
}
