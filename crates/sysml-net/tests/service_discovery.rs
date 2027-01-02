//! SOME/IP service discovery: `net::SomeIpService`.

use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::observe::{EventKind, Observer};
use sysml_net::sim::{simulate, NetSim, RunSummary, ServiceClientSummary, ServiceSummary};
use sysml_net::spec::TraceLevel;

/// Every random delay has one value, so that each test can say when a message is sent.
fn timing() -> DiscoveryTiming {
    DiscoveryTiming {
        initial_delay_min_s: ms(10.0),
        initial_delay_max_s: ms(10.0),
        request_response_delay_min_s: ms(20.0),
        request_response_delay_max_s: ms(20.0),
        ..DiscoveryTiming::default()
    }
}

/// `radar` offers `objects` to `ecu` and `log` on switch `sw`: 1000 bytes every 10 ms to each.
fn lab() -> Network {
    let mut net = Network::new("lab");
    net.add_node("sw", Bridge::with_ports(3));
    for (node, port) in [("radar", "p1"), ("ecu", "p2"), ("log", "p3")] {
        net.add_node(node, EcuPart::default());
        net.connect(&format!("l_{node}"), (node, "eth"), ("sw", port));
    }
    for (name, to) in [("toEcu", "ecu"), ("toLog", "log")] {
        let s = net.stream(name, "radar", to);
        s.bytes_per_frame = Some(Bytes(1000.0));
        s.release = Some(Release {
            period_s: Some(ms(10.0)),
            ..Release::default()
        });
    }
    net.service("objects", "radar", &["toEcu", "toLog"]).timing = timing();
    net.gptp.grandmaster = Some("radar".into());
    net.sim.duration_s = Seconds(5.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net
}

fn run(net: &Network) -> (RunSummary, Observer) {
    simulate(net.to_spec().unwrap()).unwrap()
}

fn service(s: &RunSummary) -> &ServiceSummary {
    &s.services[0]
}

fn client<'a>(s: &'a RunSummary, name: &str) -> &'a ServiceClientSummary {
    let clients = &service(s).clients;
    clients.iter().find(|c| c.client == name).unwrap()
}

/// When the state changed (to the nearest millisecond), and to what. (At t = 0 everybody goes to
/// the initial wait.)
fn changes(obs: &Observer, path: &str) -> Vec<(f64, f64)> {
    let h = obs.history(path);
    let h = h.unwrap_or_else(|| panic!("no state {path}"));
    let ms = |t: u64| (t as f64 * 1e-6).round() / 1e3;
    h.iter().skip(1).map(|&(t, v)| (ms(t), v)).collect()
}

/// When frames of a stream were delivered to `node`.
fn deliveries(net: &Network, name: &str, node: &str) -> Vec<f64> {
    let (_, obs) = run(net);
    let events = obs.events.iter();
    let events =
        events.filter(|e| e.kind == EventKind::Deliver && e.what == name && e.at.contains(node));
    events.map(|e| e.t as f64 * 1e-9).collect()
}

fn near(a: Option<f64>, b: f64) {
    let a = a.expect("a time");
    assert!((a - b).abs() < 0.002, "{a} is not about {b}");
}

#[test]
fn a_client_finds_the_service_subscribes_and_gets_its_events() {
    let (s, obs) = run(&lab());
    let ecu = client(&s, "ecu");
    near(service(&s).first_offer_s, 0.010);
    near(ecu.found_s, 0.010);
    // The offer went to everybody, so the subscription waits for the random delay.
    near(ecu.subscribed_s, 0.030);
    near(ecu.first_event_s, 0.040);
    assert_eq!(
        changes(&obs, "lab.objects.clients[ecu].searchState")[1].1,
        4.0
    );
    assert_eq!(
        changes(&obs, "lab.objects.clients[ecu].subscriptionState"),
        [(0.030, 1.0)]
    );
}

#[test]
fn a_server_sends_no_event_before_somebody_subscribes() {
    let (_, obs) = run(&lab());
    let mut sent = obs.events.iter();
    let first = sent.find(|e| {
        e.kind == EventKind::Transmit && e.at.contains(".radar.") && e.what.starts_with("to")
    });
    let first = first.unwrap().t as f64 * 1e-9;
    assert!((0.030..0.045).contains(&first), "{first}");
}

#[test]
fn offers_come_faster_at_first_and_then_every_cycle() {
    let (s, obs) = run(&lab());
    // First at 10 ms, repetitions after 100, 200 and 400 ms, then every second.
    assert_eq!(
        changes(&obs, "lab.objects.offerState"),
        [(0.010, 2.0), (0.710, 3.0)]
    );
    let offers = deliveries(&lab(), "objects.offer[ecu]", "lab.ecu");
    let ms: Vec<f64> = offers.iter().map(|t| (t * 1e3).round()).collect();
    assert_eq!(
        ms,
        [10.0, 110.0, 310.0, 710.0, 1710.0, 2710.0, 3710.0, 4710.0]
    );
    assert_eq!(service(&s).offers_sent, 8);
}

#[test]
fn without_repetitions_the_cycle_starts_at_once() {
    let mut net = lab();
    net.services[0].timing.repetitions_max = 0;
    let (_, obs) = run(&net);
    assert_eq!(changes(&obs, "lab.objects.offerState"), [(0.010, 3.0)]);
}

#[test]
fn an_unsubscribed_client_gets_nothing_and_loses_nothing() {
    let mut net = lab();
    net.services[0].ready_time_s = Seconds(2.0);
    assert!(deliveries(&net, "toEcu", "lab.ecu")[0] > 2.0);
    let (s, _) = run(&net);
    let events = s.streams.iter().find(|x| x.name == "toEcu").unwrap();
    assert_eq!(events.frames_lost, 0);
    assert!(
        (295..=300).contains(&events.frames_released),
        "{}",
        events.frames_released
    );
}

/// The question of the whole model: how long does a late ECU take to get its data?
#[test]
fn a_late_ecu_asks_and_is_answered_before_the_next_cyclic_offer() {
    let mut net = lab();
    *net.power_mut("ecu").unwrap() = PowerSupply::late(Seconds(2.0), ms(300.0));
    net.links[1].link_up_time_s = ms(100.0);
    let (s, _) = run(&net);
    let ecu = client(&s, "ecu");
    near(ecu.looking_since_s, 2.3);
    // 10 ms initial delay, 20 ms until the answer, which it answers at once.
    near(ecu.found_s, 2.330);
    near(ecu.subscribed_s, 2.330);
    near(ecu.first_event_s, 2.340);
    assert_eq!(ecu.finds_sent, 1);
    near(client(&s, "log").subscribed_s, 0.030);
    let warned = s.warnings.iter().any(|w| w.contains("objects."));
    assert!(!warned, "{:?}", s.warnings);
}

#[test]
fn a_late_server_is_searched_for_and_then_waited_for() {
    let mut net = lab();
    *net.power_mut("radar").unwrap() = PowerSupply::late(Seconds(2.0), Seconds(0.0));
    let (s, obs) = run(&net);
    let ecu = client(&s, "ecu");
    assert_eq!(ecu.finds_sent, 4, "one and three repetitions");
    let search = changes(&obs, "lab.objects.clients[ecu].searchState");
    let states: Vec<f64> = search.iter().map(|c| c.1).collect();
    assert_eq!(states, [2.0, 3.0, 4.0]);
    assert_eq!(search[1].0, 0.710);
    near(ecu.found_s, service(&s).first_offer_s.unwrap());
}

#[test]
fn a_server_that_loses_power_is_forgotten_when_its_offer_runs_out() {
    let mut net = lab();
    net.power_mut("radar").unwrap().off_at_s = Some(Seconds(1.0));
    let (_, obs) = run(&net);
    let search = changes(&obs, "lab.objects.clients[ecu].searchState");
    // The last offer came at 0.71 s and counts for 3 s.
    assert_eq!(search[2..4], [(3.710, 1.0), (3.720, 2.0)]);
    assert_eq!(
        changes(&obs, "lab.objects.offerState").last(),
        Some(&(1.0, 0.0))
    );
}

#[test]
fn a_withdrawn_service_ends_the_subscriptions_at_once() {
    let mut net = lab();
    net.services[0].withdrawn_at_s = Some(Seconds(2.0));
    let (s, obs) = run(&net);
    let search = changes(&obs, "lab.objects.clients[ecu].searchState");
    assert_eq!(
        search.last(),
        Some(&(2.0, 3.0)),
        "it listens, it does not ask"
    );
    let subscription = changes(&obs, "lab.objects.clients[ecu].subscriptionState");
    assert_eq!(subscription, [(0.030, 1.0), (2.0, 0.0)]);
    assert!(*deliveries(&net, "toEcu", "lab.ecu").last().unwrap() < 2.005);
    assert_eq!(client(&s, "ecu").finds_sent, 1, "the one at the start");
}

/// The client asks at 2.01 s, the answer is due at 2.03 s, and by then there is none to give.
#[test]
fn a_service_withdrawn_before_it_answers_is_not_found() {
    let mut net = lab();
    net.power_mut("ecu").unwrap().on_at_s = Seconds(2.0);
    let found = |net: &Network| client(&run(net).0, "ecu").found_s;
    near(found(&net), 2.030);
    net.services[0].withdrawn_at_s = Some(Seconds(2.02));
    assert_eq!(found(&net), None);
}

#[test]
fn a_client_whose_link_fails_stops_getting_events_when_its_subscription_runs_out() {
    let mut net = lab();
    let cable = &mut net.links[1];
    cable.disconnected_at_s = Some(Seconds(1.0));
    let (s, obs) = run(&net);
    let subscription = changes(&obs, "lab.objects.clients[ecu].subscriptionState");
    // Renewed 20 ms after the offer at 0.71 s, for 3 s.
    assert_eq!(subscription, [(0.030, 1.0), (3.730, 0.0)]);
    assert!(client(&s, "ecu").looking_since_s.is_none());
}

#[test]
fn a_client_that_comes_back_subscribes_again() {
    let mut net = lab();
    let cable = &mut net.links[1];
    cable.disconnected_at_s = Some(Seconds(1.0));
    cable.reconnected_at_s = Some(Seconds(2.0));
    let (s, _) = run(&net);
    let ecu = client(&s, "ecu");
    near(ecu.looking_since_s, 2.0);
    near(ecu.found_s, 2.030);
    near(ecu.subscribed_s, 2.030);
    // The server has not noticed that it was away: its subscription still counts.
    near(ecu.first_event_s, 2.010);
}

/// One multicast event for two clients: it is sent while one of them is subscribed.
#[test]
fn a_multicast_event_is_sent_once_for_all_subscribers() {
    let mut net = lab();
    for s in &mut net.streams {
        s.group = Some("objects".into());
    }
    net.power_mut("ecu").unwrap().on_at_s = Seconds(2.0);
    let (s, _) = run(&net);
    let released = |name: &str| {
        s.streams
            .iter()
            .find(|x| x.name == name)
            .unwrap()
            .frames_released
    };
    assert!(
        (494..=498).contains(&released("toLog")),
        "{}",
        released("toLog")
    );
    assert!(
        (294..=298).contains(&released("toEcu")),
        "{}",
        released("toEcu")
    );
    near(client(&s, "ecu").first_event_s, 2.040);
}

/// Two switches in a ring with a third: every message still arrives once.
/// The offers go to a group too: with a controller that directs multicast the clients and the
/// server join it first, and all goes on as without one.
#[test]
fn discovery_works_when_the_cpu_directs_multicast() {
    let mut net = lab();
    let sw: &mut Bridge = net.part_mut("sw").unwrap();
    sw.unknown_multicast = UnknownMulticast::Drop;
    sw.management = Some(SwitchManagement {
        multicast: Some(MulticastControl::default()),
        ..SwitchManagement::default()
    });
    let (s, _) = run(&net);
    for name in ["ecu", "log"] {
        near(client(&s, name).found_s, 0.010);
    }
    let control = s.management[0].multicast.as_ref().unwrap();
    assert!(control.joins >= 2, "{control:?}");
    let delivered = |s: &RunSummary| s.streams[0].frames_delivered;
    assert!(delivered(&s) > 400 && delivered(&s) == delivered(&run(&lab()).0));
}

#[test]
fn messages_go_round_a_ring_only_once() {
    let mut net = lab();
    net.add_node("sw2", Bridge::with_ports(3));
    net.add_node("sw3", Bridge::with_ports(3));
    let sw = net.part_mut::<Bridge>("sw").unwrap();
    sw.ports.push(EthPort::named("p4"));
    sw.ports.push(EthPort::named("p5"));
    net.links.retain(|l| l.name != "l_log");
    net.connect("l_log", ("log", "eth"), ("sw2", "p1"));
    net.connect("t1", ("sw", "p4"), ("sw2", "p2"));
    net.connect("t2", ("sw2", "p3"), ("sw3", "p1"));
    net.connect("t3", ("sw3", "p2"), ("sw", "p5"));
    net.services[0].timing.initial_delay_max_s = ms(30.0);
    let (s, _) = run(&net);
    near(
        client(&s, "log").subscribed_s,
        client(&s, "log").found_s.unwrap() + 0.020,
    );
    let offers = s.streams.iter().find(|x| x.name == "objects.offer[log]");
    let offers = offers.unwrap();
    assert_eq!(
        (offers.frames_delivered, offers.frames_lost),
        (offers.frames_released, 0)
    );
    let warned = s.warnings.iter().any(|w| w.contains("objects"));
    assert!(!warned, "{:?}", s.warnings);
}

#[test]
fn random_delays_differ_between_the_nodes_but_not_between_runs() {
    let mut net = lab();
    net.services[0].timing = DiscoveryTiming::default();
    let times = |net: &Network| {
        let (s, _) = run(net);
        ["ecu", "log"].map(|c| client(&s, c).subscribed_s.unwrap())
    };
    let first = times(&net);
    assert_ne!(first[0], first[1]);
    assert_eq!(first, times(&net));
}

// ---------------------------------------------------------------------------------------------
// The bytes
// ---------------------------------------------------------------------------------------------

type Records = Arc<Mutex<Vec<CaptureRecord>>>;

struct Capture(Records);

impl CaptureSink for Capture {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

/// The SOME/IP messages that leave `node` for the service discovery port, in order: their
/// destination address and their bytes.
fn messages(net: &Network, node: &str) -> Vec<([u8; 4], Vec<u8>)> {
    let records = Records::default();
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    let port = format!("lab.{node}.eth");
    assert_eq!(
        sim.capture_ports(
            std::slice::from_ref(&port),
            Box::new(Capture(records.clone()))
        ),
        [port]
    );
    sim.run();
    sim.finish_capture().unwrap();
    let records = records.lock().unwrap();
    let frames = records.iter().filter(|r| r.direction == Direction::Egress);
    let frames = frames.map(|r| r.packet.bytes());
    frames
        .filter_map(|b| {
            let ip = if b[12..14] == [0x81, 0] { 18 } else { 14 };
            let udp = ip + 20;
            let is_sd = b[ip - 2..ip] == [8, 0] && b[udp + 2..udp + 4] == [0x77, 0x1a];
            let end = udp + usize::from(u16::from_be_bytes([b[udp + 4], b[udp + 5]]));
            is_sd.then(|| {
                (
                    b[ip + 16..ip + 20].try_into().unwrap(),
                    b[udp + 8..end].to_vec(),
                )
            })
        })
        .collect()
}

/// The layout of AUTOSAR PRS SOME/IP-SD, 5.1.2: SOME/IP header, flags, entries, options.
#[test]
fn an_offer_on_the_wire_is_a_someip_sd_message() {
    let mut net = lab();
    net.services[0].service_id = 0x1234;
    net.services[0].instance_id = 0x0042;
    net.services[0].major_version = 7;
    let sent = messages(&net, "radar");
    let (to, offer) = &sent[0];
    assert_eq!(*to, [224, 224, 224, 245]);
    let endpoint: [u8; 4] = offer[48..52].try_into().unwrap();
    #[rustfmt::skip]
    let expected = [
        0xff, 0xff, 0x81, 0x00, 0, 0, 0, 48, // service discovery, 48 bytes follow
        0, 0, 0, 1, 1, 1, 2, 0,              // session 1, a notification
        0xc0, 0, 0, 0,                       // rebooted, unicast
        0, 0, 0, 16,                         // one entry
        1, 0, 0, 0x10,                       // an offer with one option
        0x12, 0x34, 0x00, 0x42, 7, 0, 0, 3,  // the service, for 3 s
        0, 0, 0, 0,                          // minor version
        0, 0, 0, 12,                         // one option
        0, 9, 4, 0,                          // an IPv4 endpoint
        endpoint[0], endpoint[1], endpoint[2], endpoint[3],
        0, 0x11, offer[54], offer[55],       // UDP
    ];
    assert_eq!(offer[..], expected);
}

#[test]
fn session_numbers_start_again_with_the_node_but_not_with_the_link() {
    let finds = |change: fn(&mut Network)| {
        let mut net = lab();
        change(&mut net);
        let sent = messages(&net, "ecu");
        let finds = sent.iter().filter(|(_, m)| m[24] == 0);
        let sessions = finds.map(|(_, m)| u16::from_be_bytes([m[10], m[11]]));
        sessions.collect::<Vec<_>>()
    };
    let link = |net: &mut Network| {
        net.links[1].disconnected_at_s = Some(Seconds(1.0));
        net.links[1].reconnected_at_s = Some(Seconds(2.0));
    };
    assert_eq!(finds(link), [1, 2]);
    assert_eq!(
        finds(|net| {
            net.links[1].disconnected_at_s = Some(Seconds(1.0));
            net.links[1].reconnected_at_s = Some(Seconds(2.0));
            // It loses power while its link is already down.
            let power = net.power_mut("ecu").unwrap();
            power.off_at_s = Some(Seconds(1.2));
            power.on_again_at_s = Some(Seconds(1.4));
        }),
        [1, 1]
    );
}

/// A client says where it wants the events: at the port that they are sent to.
#[test]
fn a_subscription_names_the_port_of_the_clients_own_events() {
    let net = lab();
    for (client, port) in [("ecu", 0), ("log", 1)] {
        let sent = messages(&net, client);
        let (_, subscribe) = sent.iter().find(|(_, m)| m[24] == 6).unwrap();
        let named = u16::from_be_bytes([subscribe[54], subscribe[55]]);
        assert_eq!(named, sysml_net::wire::UDP_DST_BASE + port);
    }
}

/// Session numbers count per receiver: one count for everybody, one for each other node.
#[test]
fn every_kind_of_message_has_its_entry() {
    let mut net = lab();
    net.power_mut("ecu").unwrap().on_at_s = Seconds(1.0);
    net.services[0].withdrawn_at_s = Some(Seconds(1.2));
    net.services[0].eventgroup_id = 0x0321;
    let entry = |m: &[u8]| (m[24], u32::from_be_bytes([0, m[33], m[34], m[35]]));
    let session = |m: &[u8]| u16::from_be_bytes([m[10], m[11]]);

    let from_ecu = messages(&net, "ecu");
    let kinds: Vec<_> = from_ecu.iter().map(|(_, m)| entry(m)).collect();
    assert_eq!(kinds, [(0, 3), (6, 3)], "find, subscribe");
    assert_eq!(from_ecu[0].0, [224, 224, 224, 245]);
    assert_ne!(from_ecu[1].0, [224, 224, 224, 245]);
    assert_eq!(from_ecu[0].1[36..40], [0xff; 4], "any minor version");
    assert_eq!(
        from_ecu[1].1[36..40],
        [0, 0, 0x03, 0x21],
        "the group of events"
    );

    let from_radar = messages(&net, "radar");
    let to_all: Vec<_> = (from_radar.iter())
        .filter(|(to, _)| to[0] == 224)
        .map(|(_, m)| (entry(m), session(m)))
        .collect();
    let offer = (1, 3);
    assert_eq!(
        to_all,
        [(offer, 1), (offer, 2), (offer, 3), (offer, 4), ((1, 0), 5)]
    );
    let to_ecu: Vec<_> = (from_radar.iter())
        .filter(|(to, _)| to[0] != 224)
        .map(|(_, m)| (entry(m), session(m)))
        .collect();
    assert!(to_ecu.contains(&((1, 3), 1)), "the answer: {to_ecu:?}");
    assert!(
        to_ecu.contains(&((7, 3), 2)),
        "the confirmation: {to_ecu:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// The model
// ---------------------------------------------------------------------------------------------

#[test]
fn a_service_goes_to_sysml_and_back() {
    let mut net = lab();
    let s = &mut net.services[0];
    s.service_id = 0x1234;
    s.withdrawn_at_s = Some(Seconds(4.0));
    s.udp_multicast_v4 = Some(([239, 1, 2, 3], 30491));
    let text = net.to_sysml().unwrap();
    let units = [("lab.sysml".to_string(), text.clone())];
    let back = elaborate_units(&units, &ElaborateOptions::default());
    let back = back.unwrap_or_else(|e| panic!("{e:?}\n{text}"));
    assert_eq!(back.services, net.services);
    assert_eq!(
        serde_json::to_value(&back).unwrap()["streams"],
        serde_json::to_value(net.to_spec().unwrap()).unwrap()["streams"]
    );
}

#[test]
fn a_saved_network_does_not_keep_the_messages_as_streams_of_the_model() {
    let net = lab();
    let back = Network::from_spec(&net.to_spec().unwrap()).unwrap();
    assert_eq!(back.streams.len(), 2);
    assert_eq!(back.services, net.services);
}

#[test]
fn a_service_that_cannot_work_is_refused() {
    let refused = |change: fn(&mut Network), why: &str| {
        let mut net = lab();
        change(&mut net);
        let e = net.to_spec().unwrap_err();
        assert!(e.contains(why), "{e}");
    };
    refused(
        |n| n.services[0].events[0] = "nope".into(),
        "no stream `nope`",
    );
    refused(
        |n| n.services[0].server = "ecu".into(),
        "not from its server ecu",
    );
    refused(|n| n.services[0].events.clear(), "needs an event");
    refused(
        |n| n.services[0].timing.initial_delay_max_s = ms(1.0),
        "maximum below its minimum",
    );
    refused(
        |n| n.services[0].timing.time_to_live_s = Seconds(0.0),
        "must be positive",
    );
    refused(
        |n| n.services[0].timing.time_to_live_s = Seconds(1.5),
        "whole number of seconds",
    );
    refused(
        |n| {
            n.service("again", "radar", &["toEcu"]);
        },
        "an event of two services",
    );
}
