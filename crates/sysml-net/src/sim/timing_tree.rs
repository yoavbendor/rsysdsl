//! Resolve an authored static gPTP tree to physical link and port indices.

use std::collections::HashSet;

use super::*;

pub(super) struct TimingTree {
    masters: HashMap<usize, usize>,
    slaves: HashSet<usize>,
    intervals_ns: HashMap<usize, u64>,
}

impl TimingTree {
    pub(super) fn from_model(
        spec: &NetSpec,
        dom: usize,
        nodes: &[NodeRt],
        ports: &[PortRt],
    ) -> Result<Option<Self>, String> {
        let g = spec.domain(dom);
        if g.sync_links.is_empty() {
            return Ok(None);
        }
        let error = |detail: &str| format!("{}.{}: {detail}", spec.system, g.name);
        if g.profile.bmca_enabled || !g.profile.two_step {
            return Err(error(
                "an explicit timing tree requires static two-step gPTP",
            ));
        }
        let gm = g
            .grandmaster
            .filter(|&node| node < nodes.len())
            .ok_or_else(|| error("an explicit timing tree requires a grandmaster"))?;
        let mut tree = Self {
            masters: HashMap::new(),
            slaves: HashSet::new(),
            intervals_ns: HashMap::new(),
        };
        for binding in &g.sync_links {
            let (index, link) = spec
                .links
                .iter()
                .enumerate()
                .find(|(_, l)| l.name == binding.link)
                .ok_or_else(|| error(&format!("unknown timing link {}", binding.link)))?;
            let (master, slave) = if spec.nodes[link.a.0].name == binding.master {
                (link.a, link.b)
            } else if spec.nodes[link.b.0].name == binding.master {
                (link.b, link.a)
            } else {
                return Err(error(&format!(
                    "{} is not an endpoint of {}",
                    binding.master, binding.link
                )));
            };
            if link.a.0 == link.b.0
                || slave.0 == gm
                || tree.masters.insert(index, master.0).is_some()
                || !tree.slaves.insert(slave.0)
            {
                return Err(error(&format!(
                    "conflicting timing roles on {}",
                    binding.link
                )));
            }
            let is_transparent = |i: usize| {
                spec.nodes[i]
                    .bridge
                    .as_ref()
                    .is_some_and(|bridge| bridge.kind != BridgeKind::TimeAware)
            };
            let can_relay = |i: usize| {
                spec.nodes[i]
                    .bridge
                    .as_ref()
                    .map_or(spec.nodes[i].gptp_relay, |b| {
                        b.kind == BridgeKind::TimeAware
                    })
            };
            if (master.0 != gm && !can_relay(master.0))
                || is_transparent(master.0)
                || is_transparent(slave.0)
            {
                return Err(error(&format!(
                    "{} requires a time-aware bridge or gptp_relay station for synchronization relay",
                    binding.link
                )));
            }
            let master_port = nodes[master.0].port_base + master.1;
            let slave_port = nodes[slave.0].port_base + slave.1;
            if ports[master_port].peer != Some(slave_port)
                || ports[slave_port].peer != Some(master_port)
            {
                return Err(error(&format!(
                    "ambiguous physical timing link {}",
                    binding.link
                )));
            }
            for (port, interval) in [
                (master_port, binding.master_log_pdelay),
                (slave_port, binding.slave_log_pdelay),
            ] {
                if let Some(interval) = interval {
                    if !(-30..=30).contains(&interval) {
                        return Err(error(&format!(
                            "invalid Pdelay interval on {}",
                            binding.link
                        )));
                    }
                    tree.intervals_ns
                        .insert(port, s_to_ns(Seconds(2f64.powi(interval))).max(1));
                }
            }
        }
        Ok(Some(tree))
    }

    pub(super) fn is_master(&self, link: usize, node: usize) -> bool {
        self.masters.get(&link) == Some(&node)
    }

    pub(super) fn pdelay(&self, port: usize) -> Option<u64> {
        self.intervals_ns.get(&port).copied()
    }

    pub(super) fn check_reachable(
        &self,
        spec: &NetSpec,
        dom: usize,
        seen: &[Option<usize>],
    ) -> Result<(), String> {
        if let Some((node, _)) = spec
            .nodes
            .iter()
            .enumerate()
            .find(|(i, _)| self.slaves.contains(i) && seen[*i].is_none())
        {
            return Err(format!(
                "{}.{}: {} is unreachable in the configured timing tree",
                spec.system,
                spec.domain(dom).name,
                spec.nodes[node].name
            ));
        }
        Ok(())
    }
}
