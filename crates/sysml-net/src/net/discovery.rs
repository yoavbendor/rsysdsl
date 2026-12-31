//! The messages of SOME/IP service discovery as streams of the lowered network.
//!
//! What a service's server and its clients say to each other is sent like all other data: through
//! the ports, queues and switches of the network. So every kind of message between a server and a
//! client is a stream of [`NetSpec::streams`](crate::spec::NetSpec), after those of the model. Its
//! period is only a figure for the load checks: the simulator sends a message when the state
//! machines of the vocabulary say so.

use super::*;
use crate::spec::{
    DiscoveryMessage, DiscoveryStream, IpVersion, LinkSpec, NodeKind, NodeSpec, StreamSpec,
    TrafficSpec,
};

/// Where service discovery messages go when the service does not say.
const DISCOVERY_SOCKET: ([u8; 4], u16) = ([224, 224, 224, 245], 30490);

/// Bytes of a SOME/IP message with one service discovery entry (header 16, flags 4, two lengths of
/// 4, entry 16), and of an IPv4 endpoint option.
const ENTRY_MESSAGE_B: f64 = 44.0;
const ENDPOINT_OPTION_B: f64 = 12.0;

impl SomeIpService {
    /// The multicast address and port of its discovery.
    pub fn discovery_socket(&self) -> ([u8; 4], u16) {
        self.udp_multicast_v4.unwrap_or(DISCOVERY_SOCKET)
    }
}

/// The streams of the discovery of every service, after the model's own.
pub(super) fn add_messages(
    services: &[SomeIpService],
    nodes: &[NodeSpec],
    links: &[LinkSpec],
    streams: &mut Vec<StreamSpec>,
) -> Result<(), String> {
    let model = streams.len();
    for (service, s) in services.iter().enumerate() {
        check(s, services)?;
        let clients = clients(s, nodes, &streams[..model])?;
        let first = &streams[clients[0].1];
        let (server, traffic) = (first.talker, first.traffic.clone());
        for (client, _) in clients {
            let to_client = [
                DiscoveryMessage::Offer,
                DiscoveryMessage::OfferToOne,
                DiscoveryMessage::SubscribeAck,
            ];
            let to_server = [DiscoveryMessage::Find, DiscoveryMessage::Subscribe];
            let stop = s.withdrawn_at_s.map(|_| DiscoveryMessage::StopOffer);
            for message in to_client.into_iter().chain(stop).chain(to_server) {
                let ends = match message {
                    DiscoveryMessage::Find | DiscoveryMessage::Subscribe => (client, server),
                    _ => (server, client),
                };
                let of = DiscoveryStream {
                    service,
                    client,
                    message,
                };
                streams.push(stream(s, of, ends, &traffic, (nodes, links)));
            }
        }
    }
    Ok(())
}

/// The nodes that listen to an event of the service, each with one such stream.
fn clients(
    s: &SomeIpService,
    nodes: &[NodeSpec],
    streams: &[StreamSpec],
) -> Result<Vec<(usize, usize)>, String> {
    let mut clients: Vec<(usize, usize)> = Vec::new();
    for event in &s.events {
        let mut named = streams.iter().enumerate();
        let Some((i, stream)) = named.find(|(_, x)| x.name == *event) else {
            return Err(format!("{}: no stream `{event}` for its events", s.name));
        };
        let talker = &nodes[stream.talker].name;
        if *talker != s.server {
            let (name, server) = (&s.name, &s.server);
            return Err(format!(
                "{name}: `{event}` comes from {talker}, not from its server {server}"
            ));
        }
        if !clients.iter().any(|(node, _)| *node == stream.listener) {
            clients.push((stream.listener, i));
        }
    }
    match clients.is_empty() {
        true => Err(format!("{}: a service needs an event", s.name)),
        false => Ok(clients),
    }
}

fn check(s: &SomeIpService, all: &[SomeIpService]) -> Result<(), String> {
    let t = &s.timing;
    let name = &s.name;
    let ranges = [
        (t.initial_delay_min_s, t.initial_delay_max_s),
        (
            t.request_response_delay_min_s,
            t.request_response_delay_max_s,
        ),
    ];
    if ranges.iter().any(|(min, max)| min.0 < 0.0 || max < min) {
        return Err(format!("{name}: a delay has a maximum below its minimum"));
    }
    let periods = [
        t.repetitions_base_delay_s,
        t.cyclic_offer_delay_s,
        t.time_to_live_s,
    ];
    if periods.iter().any(|p| p.0.is_nan() || p.0 <= 0.0) {
        return Err(format!(
            "{name}: repetitionsBaseDelay, cyclicOfferDelay and timeToLive must be positive"
        ));
    }
    if t.time_to_live_s.0.fract() != 0.0 || t.time_to_live_s.0 > f64::from(0xff_ffff) {
        return Err(format!(
            "{name}: timeToLive is a whole number of seconds up to 16777215 on the wire"
        ));
    }
    let twice = |event: &&String| all.iter().filter(|o| o.events.contains(event)).count() > 1;
    if let Some(event) = s.events.iter().find(twice) {
        return Err(format!(
            "{name}: `{event}` is an event of two services; a stream belongs to one"
        ));
    }
    Ok(())
}

/// One kind of message between the server and one client.
fn stream(
    s: &SomeIpService,
    of: DiscoveryStream,
    (talker, listener): (usize, usize),
    events: &TrafficSpec,
    (nodes, links): (&[NodeSpec], &[LinkSpec]),
) -> StreamSpec {
    let (kind, option) = match of.message {
        DiscoveryMessage::Offer => ("offer", true),
        DiscoveryMessage::OfferToOne => ("offerToOne", true),
        DiscoveryMessage::StopOffer => ("stopOffer", true),
        DiscoveryMessage::Find => ("find", false),
        DiscoveryMessage::Subscribe => ("subscribe", true),
        DiscoveryMessage::SubscribeAck => ("subscribeAck", false),
    };
    let bytes = ENTRY_MESSAGE_B + if option { ENDPOINT_OPTION_B } else { 0.0 };
    let multicast = of.message.is_multicast();
    let traffic = TrafficSpec {
        period_s: s.timing.cyclic_offer_delay_s,
        phase_s: Seconds(0.0),
        active_fraction: 1.0,
        pattern: TxPattern::SingleBurst,
        lines_per_frame: 1,
        ip_version: IpVersion::Ipv4,
        udp_payload_b: Bytes(bytes),
        bytes_per_frame: Bytes(bytes),
        min_bytes_per_frame: None,
        ..events.clone()
    };
    let allocated_links = match multicast {
        true => tree_path(nodes, links, talker, listener),
        false => Vec::new(),
    };
    StreamSpec {
        name: format!("{}.{kind}[{}]", s.name, nodes[of.client].name),
        talker,
        listener,
        talker_port: None,
        listener_port: None,
        criticality: Criticality::default().as_str().into(),
        deadline_s: None,
        traffic,
        allocated_links,
        group: multicast.then(|| format!("{}.{kind}", s.name)),
        group_mac: None,
        udp_multicast_v4: multicast.then(|| s.discovery_socket()),
        broadcast: false,
        join_at_s: None,
        leave_at_s: None,
        discovery: Some(of),
    }
}

impl DiscoveryMessage {
    pub(crate) fn is_multicast(self) -> bool {
        matches!(self, Self::Offer | Self::StopOffer | Self::Find)
    }
}

/// The links from `from` to `to` on one tree over the whole network; empty where the shortest path
/// will do, because the links form no loop.
///
/// Every node sends its multicast messages to the same address, so a switch forwards them all by
/// the same entry. On paths of their own they would go round in a loop.
fn tree_path(nodes: &[NodeSpec], links: &[LinkSpec], from: usize, to: usize) -> Vec<usize> {
    // The way from every node to the root: over which link, to which node.
    let mut up: Vec<Option<(usize, usize)>> = vec![None; nodes.len()];
    let mut seen = vec![false; nodes.len()];
    let is_bridge = |n: usize| nodes[n].kind == NodeKind::Bridge;
    let Some(root) = (0..nodes.len()).find(|&n| is_bridge(n)) else {
        return Vec::new();
    };
    seen[root] = true;
    let mut todo = std::collections::VecDeque::from([root]);
    while let Some(n) = todo.pop_front() {
        for (i, l) in links.iter().enumerate() {
            let next = match (l.a.0 == n, l.b.0 == n) {
                (true, _) => l.b.0,
                (_, true) => l.a.0,
                _ => continue,
            };
            if !std::mem::replace(&mut seen[next], true) {
                up[next] = Some((i, n));
                if is_bridge(next) {
                    todo.push_back(next);
                }
            }
        }
    }
    let used = up.iter().flatten().count();
    if !(seen[from] && seen[to]) || used == links.len() {
        return Vec::new();
    }
    let to_root = |mut n: usize| {
        let mut path = Vec::new();
        while let Some((link, above)) = up[n] {
            path.push(link);
            n = above;
        }
        path
    };
    let (mut there, mut back) = (to_root(from), to_root(to));
    while there.last().is_some() && there.last() == back.last() {
        there.pop();
        back.pop();
    }
    back.reverse();
    there.extend(back);
    there
}
