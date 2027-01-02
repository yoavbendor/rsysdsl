//! SOME/IP service discovery: servers offer services, clients find them and subscribe, and a
//! client gets its events only while it is subscribed.
//!
//! What a server, a client and a subscription do is in the model: [`OfferState`], [`SearchState`]
//! and [`SubscriptionState`]. Here those machines meet the network: they start when the node runs
//! and its link is up, their messages go out as frames
//! ([`DiscoveryStream`](crate::spec::DiscoveryStream)), and what arrives is an event for the
//! machine at the other end. A message that is lost on the way is simply not there, and the next
//! cyclic offer makes up for it.
//!
//! Of the options that the specification (AUTOSAR PRS SOME/IP-SD) leaves open: a find is answered
//! to the client alone, and that answer does not put off the next cyclic offer. A message has one
//! entry. The session number and the reboot flag are on the wire, but nothing reads them: a client
//! subscribes anew at every offer, so it needs no reboot detection to get back its events.

use super::*;
use crate::net::vocabulary::net_vocabulary::{
    DiscoveryStart, DiscoveryStop, DiscoveryTiming, OfferEnded, OfferReceived, OfferState,
    SearchState, ServiceOffer, ServiceSearch, StopOfferReceived, SubscribeReceived, Subscription,
    SubscriptionState,
};
use crate::spec::{DiscoveryMessage as Message, DiscoveryStream};
use sysml_dsl::core_contracts::{Machine, StepOutcome, SysmlMachine};

/// The states of the machines, in their order, for the observer.
const OFFER_STATES: [&str; 4] = ["down", "initialWait", "repetition", "main"];
const SEARCH_STATES: [&str; 5] = ["down", "initialWait", "repetition", "listening", "found"];
const SUBSCRIPTION_STATES: [&str; 2] = ["notSubscribed", "subscribed"];

#[derive(Debug, Clone, Copy)]
pub(super) enum DiscoveryEv {
    /// Something that decides whether a service or a client is there may have changed.
    Look,
    /// A time in a machine may have come.
    Step { service: u32, who: Who },
    /// A message whose delay is over.
    Send { stream: u32 },
    /// A whole message is with the software of its receiver.
    Received { stream: u32 },
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Who {
    Server,
    Client(u32),
    /// What the server knows of the client.
    Subscriber(u32),
}

struct ServiceRun {
    name: String,
    server: usize,
    offer: ServiceOffer,
    machine: Machine<OfferState>,
    id: StateId,
    ready_ns: u64,
    withdrawn_ns: Option<u64>,
    clients: Vec<ClientRun>,
    first_offer_ns: Option<u64>,
}

struct ClientRun {
    node: usize,
    search: ServiceSearch,
    machine: Machine<SearchState>,
    id: StateId,
    subscription: Subscription,
    subscribed: Machine<SubscriptionState>,
    id_subscribed: StateId,
    /// Since the client last began to look.
    since: Since,
}

/// What a client got, and when.
#[derive(Clone, Copy, Default)]
struct Since {
    looking_ns: Option<u64>,
    found_ns: Option<u64>,
    subscribed_ns: Option<u64>,
    first_event_ns: Option<u64>,
}

pub(super) struct Discovery {
    services: Vec<ServiceRun>,
    /// Per stream: the message it is, and the service and client (its place in
    /// [`ServiceRun::clients`]) that it is an event for.
    messages: Vec<Option<DiscoveryStream>>,
    events: Vec<Option<(usize, usize)>>,
    /// Messages sent since the node started, to everybody (`None`) and to each other node.
    sessions: HashMap<(usize, Option<usize>), u32>,
}

impl Discovery {
    /// `None`: the network has no services.
    pub(super) fn new(spec: &NetSpec, streams: &[StreamRt], obs: &mut Observer) -> Option<Self> {
        if spec.services.is_empty() {
            return None;
        }
        let of = |s: &StreamRt| &spec.streams[s.spec_ix];
        let mut out = Self {
            services: Vec::new(),
            messages: streams.iter().map(|s| of(s).discovery).collect(),
            events: vec![None; streams.len()],
            sessions: HashMap::new(),
        };
        for (service, s) in spec.services.iter().enumerate() {
            let path = format!("{}.{}", spec.system, s.name);
            let mut clients: Vec<ClientRun> = Vec::new();
            for (si, stream) in streams.iter().enumerate() {
                if !s.events.contains(&stream.name) {
                    continue;
                }
                let known = clients.iter().position(|c| c.node == stream.listener);
                let client = known.unwrap_or_else(|| {
                    let name = &spec.nodes[stream.listener].name;
                    let path = format!("{path}.clients[{name}]");
                    clients.push(ClientRun::new(stream.listener, &s.timing, &path, obs));
                    clients.len() - 1
                });
                out.events[si] = Some((service, client));
            }
            let offer = ServiceOffer {
                timing: s.timing,
                ..ServiceOffer::default()
            };
            out.services.push(ServiceRun {
                name: s.name.clone(),
                server: spec.nodes.iter().position(|n| n.name == s.server)?,
                offer,
                machine: Machine::resume(OfferState::Down, 0.0),
                id: obs.enumeration(format!("{path}.offerState"), &OFFER_STATES, 0),
                ready_ns: s_to_ns(s.ready_time_s),
                withdrawn_ns: s.withdrawn_at_s.map(s_to_ns),
                clients,
                first_offer_ns: None,
            });
        }
        Some(out)
    }

    /// The stream that carries `message` between the service's server and the client.
    fn stream(&self, service: usize, client: usize, message: Message) -> Option<usize> {
        let wanted = DiscoveryStream {
            service,
            client: self.services[service].clients[client].node,
            message,
        };
        self.messages.iter().position(|m| *m == Some(wanted))
    }

    /// The place of the client that a message is from or for.
    fn client(&self, m: &DiscoveryStream) -> Option<usize> {
        let mut clients = self.services[m.service].clients.iter();
        clients.position(|c| c.node == m.client)
    }

    /// The number of the next message from `node` to everybody or to `peer`, and whether the
    /// numbers have not started again since the node did.
    fn next_session(&mut self, node: usize, peer: Option<usize>) -> (u16, bool) {
        let sent = self.sessions.entry((node, peer)).or_default();
        let number = (*sent % 0xffff) as u16 + 1;
        let rebooted = *sent < 0xffff;
        *sent += 1;
        (number, rebooted)
    }
}

impl ClientRun {
    fn new(node: usize, timing: &DiscoveryTiming, path: &str, obs: &mut Observer) -> Self {
        Self {
            node,
            search: ServiceSearch {
                timing: *timing,
                ..ServiceSearch::default()
            },
            machine: Machine::resume(SearchState::Down, 0.0),
            id: obs.enumeration(format!("{path}.searchState"), &SEARCH_STATES, 0),
            subscription: Subscription {
                time_to_live_s: timing.time_to_live_s,
            },
            subscribed: Machine::resume(SubscriptionState::NotSubscribed, 0.0),
            id_subscribed: obs.enumeration(
                format!("{path}.subscriptionState"),
                &SUBSCRIPTION_STATES,
                0,
            ),
            since: Since::default(),
        }
    }
}

impl ServiceRun {
    fn offers(&self) -> bool {
        matches!(
            self.machine.state(),
            OfferState::Repetition | OfferState::Main
        )
    }
}

impl NetSim {
    fn discovery(&mut self) -> &mut Discovery {
        self.discovery.as_mut().expect("a network with services")
    }

    /// `stream` is an event of a service and its listener is not subscribed.
    pub(super) fn not_subscribed(&self, stream: usize) -> bool {
        let Some(d) = &self.discovery else {
            return false;
        };
        d.events[stream].is_some_and(|(service, client)| {
            let client = &d.services[service].clients[client];
            client.subscribed.state() == SubscriptionState::NotSubscribed
        })
    }

    pub(super) fn is_discovery_message(&self, stream: usize) -> bool {
        let messages = self.discovery.as_ref().map(|d| &d.messages);
        messages.is_some_and(|m| m[stream].is_some())
    }

    /// The first look, and one at every time that the model names.
    pub(super) fn begin_discovery(&mut self, q: &mut EventQueue<Ev>) {
        let Some(d) = &self.discovery else {
            return;
        };
        for at in d.services.iter().filter_map(|s| s.withdrawn_ns) {
            q.schedule(SimTimeNs(at), Ev::Discovery(DiscoveryEv::Look));
        }
        q.schedule(SimTimeNs(0), Ev::Discovery(DiscoveryEv::Look));
    }

    pub(super) fn on_discovery(&mut self, now: u64, ev: DiscoveryEv, q: &mut EventQueue<Ev>) {
        match ev {
            DiscoveryEv::Look => self.look_who_is_there(now, q),
            DiscoveryEv::Step { service, who } => {
                let service = service as usize;
                match who {
                    Who::Server => self.advance_offer(now, service, q),
                    Who::Client(c) => self.advance_search(now, service, c as usize, q),
                    Who::Subscriber(c) => self.advance_subscription(now, service, c as usize),
                }
            }
            DiscoveryEv::Send { stream } => {
                let stream = stream as usize;
                if !self.answer_is_void(stream) {
                    self.release_stream_once(now, stream, now, q);
                }
            }
            DiscoveryEv::Received { stream } => self.message_received(now, stream as usize, q),
        }
    }

    // ---- who is there ----

    /// Start and stop the machines of the nodes that came or went.
    pub(super) fn look_who_is_there(&mut self, now: u64, q: &mut EventQueue<Ev>) {
        let Some(d) = &self.discovery else {
            return;
        };
        let services = d.services.len();
        // A node that is off starts its session numbers again.
        let runs: Vec<bool> = (0..self.nodes.len()).map(|n| self.runs(n)).collect();
        let sessions = &mut self.discovery().sessions;
        sessions.retain(|(node, _), _| runs[*node]);
        for service in 0..services {
            self.look_at_server(now, service, q);
            for client in 0..self.discovery().services[service].clients.len() {
                self.look_at_client(now, service, client, q);
            }
        }
    }

    /// The node runs, and the link that `message` leaves by is up. `client` is any of the
    /// service's.
    fn is_there(&mut self, service: usize, client: usize, message: Message) -> bool {
        let Some(stream) = self.discovery().stream(service, client, message) else {
            return false;
        };
        let s = &self.streams[stream];
        let port = self.routes[s.route as usize][0] as usize;
        self.runs(s.talker) && !self.link_down(port)
    }

    fn look_at_server(&mut self, now: u64, service: usize, q: &mut EventQueue<Ev>) {
        let up = self.is_there(service, 0, Message::Offer);
        let s = &self.discovery().services[service];
        let (server, ready) = (s.server, s.ready_ns);
        let withdrawn = s.withdrawn_ns.is_some_and(|t| t <= now);
        let was_down = s.machine.state() == OfferState::Down;
        // Its application needs its time after the node has started.
        let ready = self.started_ns(server).map(|t| t + ready);
        if up && !withdrawn && ready.is_some_and(|t| t <= now) {
            if was_down {
                self.start_offering(now, service, q);
            }
            return;
        }
        if let Some(at) = ready.filter(|t| up && !withdrawn && *t > now) {
            q.schedule(SimTimeNs(at), Ev::Discovery(DiscoveryEv::Look));
        }
        if !was_down {
            self.stop_offering(now, service, up, q);
        }
    }

    fn start_offering(&mut self, now: u64, service: usize, q: &mut EventQueue<Ev>) {
        let s = &self.discovery().services[service];
        let (server, timing) = (s.server, s.offer.timing);
        let wait_s = self.initial_delay(server, &timing);
        let s = &mut self.discovery().services[service];
        s.first_offer_ns = None;
        s.offer.wait_s = wait_s;
        s.machine
            .dispatch(now as f64 * 1e-9, &DiscoveryStart {}, &mut s.offer);
        self.advance_offer(now, service, q);
    }

    /// `up`: it is still there to say so.
    fn stop_offering(&mut self, now: u64, service: usize, up: bool, q: &mut EventQueue<Ev>) {
        let s = &mut self.discovery().services[service];
        let offered = s.offers();
        s.machine
            .dispatch(now as f64 * 1e-9, &DiscoveryStop {}, &mut s.offer);
        let id = s.id;
        self.obs.set(now, id, OfferState::Down as usize as f64);
        if up && offered {
            self.send_to_all(now, service, Message::StopOffer, q);
        }
        for client in 0..self.discovery().services[service].clients.len() {
            let c = &mut self.discovery().services[service].clients[client];
            c.subscribed
                .dispatch(now as f64 * 1e-9, &OfferEnded {}, &mut c.subscription);
            self.show_subscription(now, service, client);
        }
    }

    fn look_at_client(&mut self, now: u64, service: usize, client: usize, q: &mut EventQueue<Ev>) {
        let up = self.is_there(service, client, Message::Find);
        let c = &self.discovery().services[service].clients[client];
        let (node, timing) = (c.node, c.search.timing);
        if up != (c.machine.state() == SearchState::Down) {
            return;
        }
        let now_s = now as f64 * 1e-9;
        if up {
            let wait_s = self.initial_delay(node, &timing);
            let c = &mut self.discovery().services[service].clients[client];
            c.search.wait_s = wait_s;
            c.machine.dispatch(now_s, &DiscoveryStart {}, &mut c.search);
            c.since = Since {
                looking_ns: Some(now),
                ..Since::default()
            };
        } else {
            let c = &mut self.discovery().services[service].clients[client];
            c.machine.dispatch(now_s, &DiscoveryStop {}, &mut c.search);
            c.since = Since::default();
        }
        self.advance_search(now, service, client, q);
    }

    fn initial_delay(&mut self, node: usize, t: &DiscoveryTiming) -> Seconds {
        self.random_delay(node, t.initial_delay_min_s, t.initial_delay_max_s)
    }

    fn random_delay(&mut self, node: usize, min: Seconds, max: Seconds) -> Seconds {
        min + (max - min) * self.nodes[node].rng.unit()
    }

    // ---- the machines ----

    /// Take the steps of the server that are due, send the offers they ask for and wait for the
    /// next.
    fn advance_offer(&mut self, now: u64, service: usize, q: &mut EventQueue<Ev>) {
        let s = &mut self.discovery().services[service];
        let before = s.offer.sent;
        step(now, &mut s.machine, &mut s.offer);
        let offers = s.offer.sent - before;
        if offers > 0 {
            s.first_offer_ns.get_or_insert(now);
        }
        let (id, state) = (s.id, s.machine.state());
        let due = s.machine.deadline_s(&s.offer);
        self.obs.set(now, id, state as usize as f64);
        for _ in 0..offers {
            self.send_to_all(now, service, Message::Offer, q);
        }
        plan(now, service, Who::Server, due, q);
    }

    fn advance_search(&mut self, now: u64, service: usize, client: usize, q: &mut EventQueue<Ev>) {
        let c = &mut self.discovery().services[service].clients[client];
        let before = c.search.sent;
        step(now, &mut c.machine, &mut c.search);
        let finds = c.search.sent - before;
        let (id, state) = (c.id, c.machine.state());
        let due = c.machine.deadline_s(&c.search);
        self.obs.set(now, id, state as usize as f64);
        for _ in 0..finds {
            self.send(now, service, client, Message::Find, q);
        }
        plan(now, service, Who::Client(client as u32), due, q);
    }

    fn advance_subscription(&mut self, now: u64, service: usize, client: usize) {
        let c = &mut self.discovery().services[service].clients[client];
        step(now, &mut c.subscribed, &mut c.subscription);
        self.show_subscription(now, service, client);
    }

    fn show_subscription(&mut self, now: u64, service: usize, client: usize) {
        let c = &self.discovery().services[service].clients[client];
        let (id, state) = (c.id_subscribed, c.subscribed.state());
        self.obs.set(now, id, state as usize as f64);
    }

    // ---- messages ----

    fn send(&mut self, now: u64, s: usize, client: usize, what: Message, q: &mut EventQueue<Ev>) {
        if let Some(stream) = self.discovery().stream(s, client, what) {
            self.release_stream_once(now, stream, now, q);
        }
    }

    /// One frame for all clients, or one for each that the multicast group could not take in.
    fn send_to_all(&mut self, now: u64, service: usize, what: Message, q: &mut EventQueue<Ev>) {
        for client in 0..self.discovery().services[service].clients.len() {
            let Some(stream) = self.discovery().stream(service, client, what) else {
                continue;
            };
            if !matches!(self.streams[stream].mcast, Some((_, false))) {
                self.release_stream_once(now, stream, now, q);
            }
        }
    }

    /// The answer to a message to everybody, after a random delay.
    fn answer_later(
        &mut self,
        now: u64,
        (service, client): (usize, usize),
        what: Message,
        q: &mut EventQueue<Ev>,
    ) {
        let Some(stream) = self.discovery().stream(service, client, what) else {
            return;
        };
        let t = self.discovery().services[service].offer.timing;
        let (min, max) = (
            t.request_response_delay_min_s,
            t.request_response_delay_max_s,
        );
        let at = now + s_to_ns(self.random_delay(self.streams[stream].talker, min, max));
        let stream = stream as u32;
        q.schedule(SimTimeNs(at), Ev::Discovery(DiscoveryEv::Send { stream }));
    }

    /// The answer to a find whose service was withdrawn during its delay.
    fn answer_is_void(&mut self, stream: usize) -> bool {
        let d = self.discovery();
        let answer = d.messages[stream].filter(|m| m.message == Message::OfferToOne);
        answer.is_some_and(|m| !d.services[m.service].offers())
    }

    /// A whole frame of `stream` is with the application at `done`.
    pub(super) fn note_event(&mut self, done: u64, stream: usize, q: &mut EventQueue<Ev>) {
        let Some(d) = self.discovery.as_mut() else {
            return;
        };
        if let Some((service, client)) = d.events[stream] {
            let since = &mut d.services[service].clients[client].since;
            since.first_event_ns.get_or_insert(done);
        }
        if d.messages[stream].is_some() {
            let stream = stream as u32;
            let received = DiscoveryEv::Received { stream };
            q.schedule(SimTimeNs(done), Ev::Discovery(received));
        }
    }

    fn message_received(&mut self, now: u64, stream: usize, q: &mut EventQueue<Ev>) {
        let d = self.discovery();
        let Some(m) = d.messages[stream] else {
            return;
        };
        let Some(client) = d.client(&m) else {
            return;
        };
        if !self.runs(self.streams[stream].listener) {
            return;
        }
        let at = (m.service, client);
        match m.message {
            Message::Offer | Message::OfferToOne => self.offer_received(now, at, m.message, q),
            Message::StopOffer => {
                let c = &mut self.discovery().services[m.service].clients[client];
                c.machine
                    .dispatch(now as f64 * 1e-9, &StopOfferReceived {}, &mut c.search);
                self.advance_search(now, m.service, client, q);
            }
            Message::Find if self.discovery().services[m.service].offers() => {
                self.answer_later(now, at, Message::OfferToOne, q);
            }
            Message::Subscribe if self.discovery().services[m.service].offers() => {
                self.subscribe_received(now, at, q);
            }
            Message::SubscribeAck => {
                let since = &mut self.discovery().services[m.service].clients[client].since;
                since.subscribed_ns.get_or_insert(now);
            }
            // A server that is not offering does not answer.
            Message::Find | Message::Subscribe => {}
        }
    }

    /// The client notes the offer and subscribes, or renews its subscription.
    fn offer_received(
        &mut self,
        now: u64,
        (service, client): (usize, usize),
        what: Message,
        q: &mut EventQueue<Ev>,
    ) {
        let c = &mut self.discovery().services[service].clients[client];
        let offer = OfferReceived {};
        let step = c.machine.dispatch(now as f64 * 1e-9, &offer, &mut c.search);
        if step != StepOutcome::Moved(SearchState::Found) {
            return;
        }
        c.since.found_ns.get_or_insert(now);
        self.advance_search(now, service, client, q);
        if what == Message::Offer {
            self.answer_later(now, (service, client), Message::Subscribe, q);
        } else {
            self.send(now, service, client, Message::Subscribe, q);
        }
    }

    fn subscribe_received(
        &mut self,
        now: u64,
        (service, client): (usize, usize),
        q: &mut EventQueue<Ev>,
    ) {
        let c = &mut self.discovery().services[service].clients[client];
        let subscribe = SubscribeReceived {};
        c.subscribed
            .dispatch(now as f64 * 1e-9, &subscribe, &mut c.subscription);
        let due = c.subscribed.deadline_s(&c.subscription);
        self.show_subscription(now, service, client);
        plan(now, service, Who::Subscriber(client as u32), due, q);
        self.send(now, service, client, Message::SubscribeAck, q);
    }

    /// The frame of a discovery message with its real bytes; the usual one for other streams.
    pub(super) fn discovery_packet(
        &mut self,
        stream: usize,
        d: &wire::Datagram,
        eth: &EthAddr,
        wire_len: usize,
    ) -> Option<Packet> {
        if !self.is_discovery_message(stream) {
            return None;
        }
        let udp = self.discovery_datagram(d, stream);
        let mtu = self.streams[stream].mtu;
        let mut bytes = wire::eth_header(eth.dst, eth.src, eth.tag, wire::ETH_IPV4);
        bytes.extend(wire::ip_fragment(d, &udp, mtu, 0));
        bytes.resize(bytes.len().max(wire_len), 0);
        Some(Packet::whole(bytes))
    }

    fn discovery_datagram(&mut self, d: &wire::Datagram, stream: usize) -> Vec<u8> {
        let m = self.discovery().messages[stream].expect("a discovery message");
        let (from, to) = (self.streams[stream].talker, self.streams[stream].listener);
        let peer = (!m.message.is_multicast()).then_some(to);
        let session = self.discovery().next_session(from, peer);
        let service = &self.spec.services[m.service];
        let port = service.discovery_socket().1;
        // Where the sender wants to be reached: the ports of the first event of this client.
        let mut streams = self.spec.streams.iter();
        let event = streams
            .position(|s| s.listener == m.client && service.events.contains(&s.name))
            .expect("a client listens to an event");
        let endpoint = match m.message {
            Message::Subscribe => (self.spec.streams[event].udp_multicast_v4)
                .map_or(wire::UDP_DST_BASE.wrapping_add(event as u16), |s| s.1),
            _ => wire::UDP_SRC_BASE.wrapping_add(event as u16),
        };
        let message = sd_message(service, m.message, session, (d.src_ip4, endpoint));
        let d = wire::Datagram {
            udp_destination_port: Some(port),
            ..*d
        };
        wire::udp_message(&d, port, &message)
    }

    // ---- results ----

    pub(super) fn service_summaries(&self) -> Vec<ServiceSummary> {
        let services = self.discovery.iter().flat_map(|d| &d.services);
        let seconds = |t: Option<u64>| t.map(|t| t as f64 * 1e-9);
        let client = |c: &ClientRun| ServiceClientSummary {
            client: self.nodes[c.node].name.clone(),
            finds_sent: c.search.sent,
            looking_since_s: seconds(c.since.looking_ns),
            found_s: seconds(c.since.found_ns),
            subscribed_s: seconds(c.since.subscribed_ns),
            first_event_s: seconds(c.since.first_event_ns),
        };
        services
            .map(|s| ServiceSummary {
                service: s.name.clone(),
                server: self.nodes[s.server].name.clone(),
                offers_sent: s.offer.sent,
                first_offer_s: seconds(s.first_offer_ns),
                clients: s.clients.iter().map(client).collect(),
            })
            .collect()
    }
}

/// Take the steps of a machine that are due.
fn step<S: SysmlMachine>(now: u64, machine: &mut Machine<S>, subject: &mut S::Subject) {
    machine.advance(now as f64 * 1e-9, subject);
}

/// Come back when the next step of a machine is due.
fn plan(now: u64, service: usize, who: Who, due_s: Option<f64>, q: &mut EventQueue<Ev>) {
    if let Some(due) = due_s {
        let service = service as u32;
        let at = s_to_ns(Seconds(due)).max(now + 1);
        q.schedule(
            SimTimeNs(at),
            Ev::Discovery(DiscoveryEv::Step { service, who }),
        );
    }
}

/// A SOME/IP message with one service discovery entry (AUTOSAR PRS SOME/IP-SD, 5.1.2).
/// `endpoint`: the sender's address and port for the service.
fn sd_message(
    s: &SomeIpService,
    what: Message,
    (session, rebooted): (u16, bool),
    (ip, port): ([u8; 4], u16),
) -> Vec<u8> {
    let has_endpoint = matches!(
        what,
        Message::Offer | Message::OfferToOne | Message::StopOffer | Message::Subscribe
    );
    let of_eventgroup = matches!(what, Message::Subscribe | Message::SubscribeAck);
    let ttl = match what {
        Message::StopOffer => 0,
        _ => s.timing.time_to_live_s.0 as u32,
    };
    let mut entry = vec![
        match what {
            Message::Find => 0x00,
            Message::Offer | Message::OfferToOne | Message::StopOffer => 0x01,
            Message::Subscribe => 0x06,
            Message::SubscribeAck => 0x07,
        },
        0,
        0,
        u8::from(has_endpoint) << 4,
    ];
    entry.extend(s.service_id.to_be_bytes());
    entry.extend(s.instance_id.to_be_bytes());
    entry.extend((u32::from(s.major_version) << 24 | ttl).to_be_bytes());
    entry.extend(match (of_eventgroup, what) {
        (true, _) => u32::from(s.eventgroup_id).to_be_bytes(),
        // Any minor version.
        (_, Message::Find) => [0xff; 4],
        _ => [0; 4],
    });
    let mut options = Vec::new();
    if has_endpoint {
        // IPv4 endpoint, UDP.
        options.extend([0, 9, 0x04, 0]);
        options.extend(ip);
        options.extend([0, 0x11]);
        options.extend(port.to_be_bytes());
    }
    let mut body = vec![if rebooted { 0xc0 } else { 0x40 }, 0, 0, 0];
    for array in [entry, options] {
        body.extend((array.len() as u32).to_be_bytes());
        body.extend(array);
    }
    let mut out = vec![0xff, 0xff, 0x81, 0x00];
    out.extend((8 + body.len() as u32).to_be_bytes());
    out.extend([0, 0]);
    out.extend(session.to_be_bytes());
    out.extend([1, 1, 2, 0]);
    out.extend(body);
    out
}

/// A service, and how its clients got to it.
#[derive(Debug, Clone, Serialize)]
pub struct ServiceSummary {
    pub service: String,
    pub server: String,
    pub offers_sent: u32,
    /// Simulation time, like all of these; since the server last started to offer it.
    pub first_offer_s: Option<f64>,
    pub clients: Vec<ServiceClientSummary>,
}

/// Since the client last began to look (its node ran and its link was up). `None`: not yet.
#[derive(Debug, Clone, Serialize)]
pub struct ServiceClientSummary {
    pub client: String,
    pub finds_sent: u32,
    pub looking_since_s: Option<f64>,
    /// The first offer reached it.
    pub found_s: Option<f64>,
    /// The server confirmed its subscription.
    pub subscribed_s: Option<f64>,
    /// The first whole frame of an event of the service.
    pub first_event_s: Option<f64>,
}
