//! Validated browser overrides of the compiled Rust network.
use sysml_net::net::Network;

#[derive(Clone, Copy)]
pub struct Edit {
    pub port: u32,
    pub peer: u32,
    pub rate_bps: f64,
    pub delay_ns: f64,
}

pub fn apply(net: &mut Network, edits: &[Edit]) -> Result<(), String> {
    if edits.is_empty() {
        return Ok(());
    }
    let spec = net.to_spec()?;
    let ports: Vec<_> = spec
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(n, node)| {
            node.ports
                .iter()
                .enumerate()
                .map(move |(p, port)| (n, p, (node.name.clone(), port.name.clone())))
        })
        .collect();
    for edit in edits {
        let first = ports.get(edit.port as usize).ok_or("unknown edited port")?;
        let peer = if edit.peer == u32::MAX {
            None
        } else {
            Some(ports.get(edit.peer as usize).ok_or("unknown peer port")?)
        };
        if !edit.rate_bps.is_finite()
            || !(edit.rate_bps == 0.0 || (1e6..=100e9).contains(&edit.rate_bps))
            || !edit.delay_ns.is_finite()
            || !(edit.delay_ns == -1.0 || (0.0..=1e9).contains(&edit.delay_ns))
        {
            return Err("invalid scenario link rate or propagation delay".into());
        }
        let link = net
            .links
            .iter()
            .position(|l| l.a == first.2 || l.b == first.2);
        let second = match (link, peer) {
            (Some(i), None) => {
                let l = &net.links[i];
                let endpoint = if l.a == first.2 { &l.b } else { &l.a };
                ports.iter().find(|p| &p.2 == endpoint)
            }
            (None, Some(second)) => {
                if second.0 == first.0
                    || net.links.iter().any(|l| l.a == second.2 || l.b == second.2)
                {
                    return Err("peer must be a free port on another device".into());
                }
                let (a, b) = (&first.2, &second.2);
                net.connect(
                    &format!("scenario_link_{}", net.links.len()),
                    (&a.0, &a.1),
                    (&b.0, &b.1),
                )
                .propagation_delay_s = 25e-9;
                Some(second)
            }
            (Some(_), Some(_)) => return Err("port already has a cable".into()),
            (None, None) => None,
        };
        if edit.delay_ns >= 0.0 {
            let cable = link.or_else(|| second.map(|_| net.links.len() - 1));
            net.links[cable.ok_or("propagation delay needs a cable")?].propagation_delay_s =
                edit.delay_ns * 1e-9;
        }
        if edit.rate_bps > 0.0 {
            for (_, _, (node, port)) in std::iter::once(first).chain(second) {
                let node = net
                    .nodes
                    .iter_mut()
                    .find(|entry| &entry.name == node)
                    .ok_or("edited node is missing from the model")?;
                let (mut device_ports, _) = node.part.device_mut().ports_and_clock();
                let port = device_ports
                    .iter_mut()
                    .find(|candidate| &candidate.name == port)
                    .ok_or("edited port is missing from the model")?;
                port.link_speed_bps = edit.rate_bps;
            }
        }
    }
    Ok(())
}
