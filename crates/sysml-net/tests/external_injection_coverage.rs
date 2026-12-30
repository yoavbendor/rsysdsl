//! Coverage tests for `crates/sysml-net/src/sim/external.rs` (error branches, external mode
//! toggles, gPTP channeling, L2-less unicast/multicast forwarding, and drop paths).

use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, RingCaptureSink};
use sysml_net::net::packet::Packet;
use sysml_net::net::reference::EcuPart;
use sysml_net::net::text::parse;
use sysml_net::net::{Bridge, Network, Seconds};
use sysml_net::sim::NetSim;
use sysml_net::wire;

fn eth_frame(dst: [u8; 6], src: [u8; 6], ethertype: u16, payload_len: usize) -> Vec<u8> {
    let mut b = vec![0u8; 14 + payload_len];
    b[0..6].copy_from_slice(&dst);
    b[6..12].copy_from_slice(&src);
    b[12..14].copy_from_slice(&ethertype.to_be_bytes());
    b
}

fn two_switch_net(tcam_only: bool) -> Network {
    let mut net = Network::new("ext_cov");
    net.sim.duration_s = Seconds(0.005);
    net.add_node("cam", EcuPart::default());
    net.add_node(
        "sw1",
        Bridge {
            tcam_only,
            ..Bridge::with_ports(3)
        },
    );
    net.add_node("sw2", Bridge::with_ports(2));
    net.add_node("ecu", EcuPart::default());
    net.add_node("mon", EcuPart::default());
    net.connect("l1", ("cam", "eth"), ("sw1", "p1"));
    net.connect("l2", ("sw1", "p2"), ("sw2", "p1"));
    net.connect("l3", ("sw2", "p2"), ("ecu", "eth"));
    net.connect("l4", ("sw1", "p3"), ("mon", "eth"));
    net.gptp.grandmaster = Some("ecu".into());
    net
}

/// Each refusal says what is wrong; one refused for another reason would hide the check meant.
#[track_caller]
fn refused<T: std::fmt::Debug>(got: Result<T, String>, reason: &str) {
    let found = got.expect_err("accepted");
    assert!(found.contains(reason), "`{found}`, expected: {reason}");
}

#[test]
fn external_validation_and_mode_toggles() {
    let spec = two_switch_net(false).to_spec().unwrap();
    let mut sim = NetSim::new(spec).unwrap();

    let tiny = Arc::new(Packet::whole(vec![0u8; 10]));
    refused(sim.inject_external(0, "cam", "eth", tiny, 0), "length 10 B");
    let ok_pkt = Arc::new(Packet::whole(eth_frame([0x02; 6], [0x04; 6], 0x0800, 46)));
    let ghost = sim.inject_external(0, "ghost", "eth", ok_pkt.clone(), 0);
    refused(ghost, "unknown node `ghost`");
    let no_port = sim.inject_external(0, "cam", "nope", ok_pkt, 0);
    refused(no_port, "node `cam` has no port `nope`");

    let mode = |sim: &NetSim| sim.port_external_mode("cam", "eth").unwrap();
    assert_eq!(mode(&sim), (false, false));
    for (replace_tx, ptp_channel) in [(true, false), (false, true), (true, true)] {
        sim.set_port_external_mode("cam", "eth", replace_tx, ptp_channel)
            .unwrap();
        assert_eq!(mode(&sim), (replace_tx, ptp_channel));
    }
    // Only that port, also of a node with several.
    sim.set_port_external_mode("sw1", "p2", true, false)
        .unwrap();
    let modes = ["p1", "p2", "p3"].map(|p| sim.port_external_mode("sw1", p).unwrap().0);
    assert_eq!(modes, [false, true, false]);
    assert_eq!(
        sim.port_external_mode("ecu", "eth").unwrap(),
        (false, false)
    );
    let no_port = sim.set_port_external_mode("cam", "nope", true, false);
    refused(no_port, "has no port `nope`");

    let to_ptp = [0x01, 0x80, 0xc2, 0, 0, 0x0e];
    let not_ptp = eth_frame(to_ptp, [0x02; 6], 0x0800, 46);
    let not_ptp = sim.inject_external_ptp(0, "cam", "eth", not_ptp);
    refused(not_ptp, "not EtherType 0x88f7");
    let short = eth_frame(to_ptp, [0x02; 6], 0x88f7, 10);
    let short = sim.inject_external_ptp(0, "cam", "eth", short);
    refused(short, "too short (10 bytes)");
    let mut wrong_dom = eth_frame(to_ptp, [0x02; 6], 0x88f7, 44);
    wrong_dom[14] = 0x10; // Sync (not pdelay)
    wrong_dom[18] = 99;
    let wrong_dom = sim.inject_external_ptp(0, "cam", "eth", wrong_dom);
    refused(wrong_dom, "no gPTP domain matches domainNumber 99");

    let mut unlinked = two_switch_net(false);
    unlinked.add_node("spare", EcuPart::default());
    let mut sim_u = NetSim::new(unlinked.to_spec().unwrap()).unwrap();
    // Domain number 0 stands for any domain only in the messages that measure a link.
    let mut five = two_switch_net(false);
    five.gptp.profile.domain_number = 5;
    let mut five = NetSim::new(five.to_spec().unwrap()).unwrap();
    let sync = ptp(0, 1, 0, &wire::PtpMsg::Sync);
    let sync = five.inject_external_ptp(0, "cam", "eth", sync);
    refused(sync, "no gPTP domain matches domainNumber 0");
    let sync = eth_frame(to_ptp, [0x02; 6], 0x88f7, 44);
    let no_link = sim_u.inject_external_ptp(0, "spare", "eth", sync);
    refused(no_link, "port `spare.eth` is not linked");
}

#[test]
fn external_without_l2_forwards_multicast_unicast_and_drops_on_tcam_only() {
    let spec = two_switch_net(false).to_spec().unwrap();
    let ecu_idx = spec.node_index("ecu").unwrap();
    let ecu_mac = spec.nodes[ecu_idx].ports[0]
        .mac
        .unwrap_or_else(|| wire::port_mac(ecu_idx, 0));
    let src_mac = [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x01];

    let mut sim = NetSim::new(spec).unwrap();
    let delivered = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let d_clone = delivered.clone();
    sim.set_external_rx_handler(Box::new(move |ev| {
        d_clone.lock().unwrap().push((ev.node, ev.id));
    }));

    // Multi-hop unicast to ecu (exercises shortest_first_hop through sw2)
    let uni = Arc::new(Packet::whole(eth_frame(ecu_mac, src_mac, 0x0800, 64)));
    let id_uni = sim.inject_external(1_000, "cam", "eth", uni, 3).unwrap();

    // Multicast/broadcast flood (exercises dst[0] & 1 == 1 and shared slot fan-out)
    let mcast = Arc::new(Packet::whole(eth_frame([0xff; 6], src_mac, 0x0800, 64)));
    let id_mcast = sim.inject_external(2_000, "cam", "eth", mcast, 2).unwrap();

    // Unknown unicast dropped cleanly
    let unknown_uni = Arc::new(Packet::whole(eth_frame(
        [0x02, 0xde, 0xad, 0, 0, 1],
        src_mac,
        0x0800,
        64,
    )));
    sim.inject_external(3_000, "cam", "eth", unknown_uni, 0)
        .unwrap();

    let summary = sim.run();

    // The one frame only where it is addressed to, the other once to everybody else, the third nowhere.
    let mut got = delivered.lock().unwrap().clone();
    got.sort();
    let expected = [("ecu", id_uni), ("ecu", id_mcast), ("mon", id_mcast)];
    let expected = expected.map(|(node, id)| (node.to_string(), id));
    assert_eq!(got, expected, "{summary:?}");

    // tcam_only switch drops external frames without L2
    let tcam_spec = two_switch_net(true).to_spec().unwrap();
    let mut tcam_sim = NetSim::new(tcam_spec).unwrap();
    let tcam_rx = Arc::new(Mutex::new(0usize));
    let tr = tcam_rx.clone();
    tcam_sim.set_external_rx_handler(Box::new(move |_| {
        *tr.lock().unwrap() += 1;
    }));
    let pkt = Arc::new(Packet::whole(eth_frame(ecu_mac, src_mac, 0x0800, 64)));
    tcam_sim
        .inject_external(1_000, "cam", "eth", pkt, 0)
        .unwrap();
    tcam_sim.run();
    assert_eq!(*tcam_rx.lock().unwrap(), 0);
}

type Deliveries = Arc<Mutex<Vec<(String, u64, u64)>>>;

/// `node.port`, id and time of everything that arrives.
fn deliveries(sim: &mut NetSim) -> Deliveries {
    let all = Deliveries::default();
    let to = all.clone();
    sim.set_external_rx_handler(Box::new(move |d| {
        let at = format!("{}.{}", d.node, d.port);
        to.lock().unwrap().push((at, d.id, d.time_ns));
    }));
    all
}

/// Three ways lead to `ecu`, each to a port of its own. `a` is through a station, which passes
/// nothing on; `c` is one switch longer than `b`.
#[test]
fn an_external_frame_takes_the_shortest_way_through_switches() {
    let net = "net Ways {
      duration 5 ms
      station cam [eth]
      ecu ecu [a b c]
      station mon [x y z v]
      switch sw1 [c m l p]
      switch sw2 [i o back]
      switch sw3 [i o]
      switch sw4 [i o t]
      switch sw5 [i o]
      switch sw6 [i o]
      link l0 cam.eth <-> sw1.c
      link m1 sw1.m <-> mon.x
      link m2 mon.y <-> ecu.a
      link p1 sw1.p <-> sw2.i
      link p2 sw2.o <-> sw3.i
      link p3 sw3.o <-> ecu.b
      link c1 sw1.l <-> sw4.i
      link c2 sw4.o <-> sw5.i
      link c3 sw5.o <-> sw6.i
      link c4 sw6.o <-> ecu.c
      link t1 sw4.t <-> mon.z
    }";
    let spec = parse(net).unwrap().to_spec().unwrap();
    let to_ecu = wire::port_mac(spec.node_index("ecu").unwrap(), 0);
    let mut sim = NetSim::new(spec).unwrap();
    let got = deliveries(&mut sim);
    let frame = Arc::new(Packet::whole(eth_frame(to_ecu, [2; 6], 0x0800, 64)));
    for at in [1_000, 100_000] {
        sim.inject_external(at, "cam", "eth", frame.clone(), 3)
            .unwrap();
    }
    // One that starts at the switch, at the port towards the next.
    sim.inject_external(200_000, "sw1", "p", frame, 3).unwrap();
    sim.run();
    // Each frame has an id of its own. Its 78 bytes with 4 of checksum and 8 of preamble pass four
    // links of 1 Gbit/s and 25 ns, and three switches of 2 us.
    let travel_ns = 4 * ((78 + 4 + 8) * 8 + 25) + 3 * 2_000;
    let from_switch_ns = travel_ns - ((78 + 4 + 8) * 8 + 25) - 2_000;
    let expected = [
        (1, 1_000 + travel_ns),
        (2, 100_000 + travel_ns),
        (3, 200_000 + from_switch_ns),
    ];
    let expected = expected.map(|(id, at)| ("ecu.b".to_string(), id, at));
    assert_eq!(*got.lock().unwrap(), expected);
}

/// Two links between two switches are a loop, in which a broadcast goes round both ways. Each frame
/// has 32 switches to go; without that it would never end.
#[test]
fn a_broadcast_in_a_loop_of_switches_ends() {
    let net = "net Loop {
      duration 5 ms
      station cam [eth]
      ecu ecu [eth]
      switch sw1 [c x y]
      switch sw2 [x y e]
      link l0 cam.eth <-> sw1.c
      link l1 sw1.x <-> sw2.x
      link l2 sw1.y <-> sw2.y
      link l3 sw2.e <-> ecu.eth
    }";
    let mut sim = NetSim::new(parse(net).unwrap().to_spec().unwrap()).unwrap();
    let got = deliveries(&mut sim);
    let frame = Arc::new(Packet::whole(eth_frame([0xff; 6], [2; 6], 0x0800, 64)));
    sim.inject_external(1_000, "cam", "eth", frame, 3).unwrap();
    sim.run();
    // Of the 32 switches every second is `sw2`, which gives each of the two a copy to `ecu`.
    let of = |node: &str| {
        let got = got.lock().unwrap();
        got.iter().filter(|(at, ..)| at == node).count()
    };
    assert_eq!((of("ecu.eth"), of("cam.eth")), (2 * 16, 2 * 15));
}

/// A gPTP message of an outside device: Sync, Follow_Up, Pdelay_Resp.
fn ptp(domain: u8, sequence_id: u16, epoch_s: u64, msg: &wire::PtpMsg) -> Vec<u8> {
    let header = wire::PtpHeader {
        domain,
        source: (wire::clock_identity(0), 1),
        sequence_id,
        log_interval: -3,
        epoch_s,
    };
    let mut frame = wire::eth_header(wire::GPTP_MAC, [2; 6], None, wire::ETH_PTP);
    frame.extend(wire::ptp_message(msg, &header));
    frame
}

/// A real grandmaster on the network, 3 ms ahead in one domain and 8 ms in the other: the clocks
/// of the simulated nodes behind that port follow each in its domain; the one behind the other port
/// has the time of the simulated grandmaster.
#[test]
fn clocks_follow_a_grandmaster_from_outside_in_its_domain() {
    let net = "net Outside {
      duration 2 s
      gptp grandmaster gm sync_interval 125 ms
      sync_domain backup domain 7 gm gm log_sync -3
      mcu gm [p0 p1]
      ecu other [eth]
      switch sw [a b]
      ecu ecu [eth]
      link l0 gm.p0 <-> other.eth
      link l1 gm.p1 <-> sw.a
      link l2 sw.b <-> ecu.eth
    }";
    let mut net = parse(net).unwrap();
    net.gptp.profile.as_capable_static = true;
    net.other_domains[0].profile.as_capable_static = true;
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    sim.set_port_external_mode("gm", "p1", true, true).unwrap();
    let (sink, seen) = RingCaptureSink::new(1 << 20, 1 << 10);
    sim.capture_ports(&["Outside.gm.p1".into()], Box::new(sink));
    let epoch_s = sim.spec.gptp.ptp_epoch_s;
    for seq in 1..16u16 {
        for (domain, ahead_ns) in [(0, 3e6), (7, 8e6)] {
            // One after the other: the port sends one at a time.
            let t = u64::from(seq) * 125_000_000 + u64::from(domain) * 1_000;
            let follow_up = wire::PtpMsg::FollowUp {
                origin_ns: t as f64 + ahead_ns,
                correction_ns: 0.0,
                rate_ratio: 1.0,
                time_base: wire::TimeBase::default(),
            };
            for (after, msg) in [(0, wire::PtpMsg::Sync), (50_000, follow_up)] {
                let frame = ptp(domain, seq, epoch_s, &msg);
                sim.inject_external_ptp(t + after, "gm", "p1", frame)
                    .unwrap();
            }
        }
    }
    sim.advance_to(1_990_000_000);
    let main = sim.spec.gptp.name.clone();
    for (domain, ahead_ns) in [(main.as_str(), 3_000_000), ("backup", 8_000_000)] {
        for node in ["sw", "ecu"] {
            let time = sim.ptp_time_ns(node, domain).unwrap();
            let ahead = time - i128::from(epoch_s) * 1_000_000_000 - 1_990_000_000;
            assert!((ahead - ahead_ns).abs() < 200, "{node} {domain}: {ahead}");
        }
        let [gm, other] = ["gm", "other"].map(|n| sim.ptp_time_ns(n, domain).unwrap());
        assert!((other - gm).abs() < 200, "{domain}: {}", other - gm);
    }
    // Sent: 15 times in two domains, a Sync of 58 bytes, filled up to 60, and a Follow_Up of 90.
    // Received: the two requests of the switch, 68 bytes each, which measure the link.
    sim.finish_capture().unwrap();
    let seen = seen.stats();
    let bytes = 30 * (60 + 90) + 2 * 68;
    assert_eq!((seen.total_records, seen.retained_bytes), (62, bytes));
}

/// A switch measures the delay to an outside device, which answers with domain number 0 whatever
/// domain the network has; only then does the switch send it the time.
#[test]
fn a_sensor_from_outside_that_answers_gets_the_time() {
    let run = |net: &str, answers: bool| {
        let mut net = parse(net).unwrap();
        net.gptp.profile.domain_number = 5;
        net.gptp.profile.as_capable_static = false;
        for domain in &mut net.other_domains {
            domain.profile.as_capable_static = false;
        }
        let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
        sim.set_port_external_mode("cam", "p1", true, true).unwrap();
        let epoch_s = sim.spec.gptp.ptp_epoch_s;
        let sent = Arc::new(Mutex::new(Vec::new()));
        let to = sent.clone();
        sim.set_external_ptp_tx_handler(Box::new(move |f| to.lock().unwrap().push(f)));
        let (mut requests, mut syncs) = (0, 0);
        for ms in 1..2_000u64 {
            sim.advance_to(ms * 1_000_000);
            for f in std::mem::take(&mut *sent.lock().unwrap()) {
                let (_, payload) = wire::parse_eth_ptp_payload(&f.bytes).unwrap();
                let (msg, header) = wire::parse_ptp_message(payload, epoch_s).unwrap();
                match msg {
                    wire::PtpMsg::Sync => syncs += 1,
                    wire::PtpMsg::PdelayReq => {
                        requests += 1;
                        if answers {
                            let (requester, seq) = (header.source, header.sequence_id);
                            let (t2_ns, t3_ns) = (f.time_ns as f64, sim.now_ns() as f64);
                            let resp = wire::PtpMsg::PdelayResp { t2_ns, requester };
                            let more = wire::PtpMsg::PdelayRespFu { t3_ns, requester };
                            for (after, msg) in [(0, resp), (10_000, more)] {
                                let at = sim.now_ns() + after;
                                let frame = ptp(0, seq, epoch_s, &msg);
                                sim.inject_external_ptp(at, "cam", "p1", frame).unwrap();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        sim.clear_external_ptp_tx_handler();
        sim.run();
        let after_clear = sent.lock().unwrap().len();
        assert_eq!(after_clear, 0, "nobody listens any more");
        (requests, syncs)
    };
    let slave = "net Slave {
          duration 3 s
          gptp grandmaster gm sync_interval 125 ms
          mcu gm [eth]
          switch sw [a b c]
          switch other [x y]
          sensor cam [p0 p1]
          link l1 gm.eth <-> sw.a
          link l2 sw.b <-> cam.p1 delay 200 ns
          link l3 sw.c <-> other.x
          link l4 other.y <-> cam.p0
        }";
    // It asks every second, a first time somewhere in the first one, and needs both answers. Then the
    // time is sent 8 times a second.
    assert_eq!(run(slave, true), (2, 8));
    assert_eq!(run(slave, false), (2, 0));
    // The port is in another domain than the first port of the sensor.
    let two = "net Two {
      duration 3 s
      gptp grandmaster gm sync_interval 125 ms
      sync_domain backup domain 7 gm gm2 log_sync -3
      mcu gm [eth]
      mcu gm2 [eth]
      sensor cam [p0 p1]
      link l1 gm.eth <-> cam.p0
      link l2 gm2.eth <-> cam.p1
    }";
    assert_eq!(run(two, true), (2, 9));
    assert_eq!(run(two, false), (2, 0));
}

/// An outside device measures its link too: the switch at the other end of that port answers.
#[test]
fn a_request_from_outside_is_answered_by_the_node_at_the_other_end() {
    let net = "net Ask {
      duration 1 s
      gptp grandmaster gm
      mcu gm [eth]
      switch sw [a b c]
      ecu other [eth]
      sensor cam [p0 p1]
      link l0 gm.eth <-> sw.a
      link l1 other.eth <-> cam.p0
      link l2 sw.b <-> cam.p1
    }";
    let mut net = parse(net).unwrap();
    net.gptp.profile.as_capable_static = true;
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    sim.set_port_external_mode("cam", "p1", true, true).unwrap();
    let epoch_s = sim.spec.gptp.ptp_epoch_s;
    let answers = Arc::new(Mutex::new(Vec::new()));
    let to = answers.clone();
    sim.set_external_ptp_tx_handler(Box::new(move |f| {
        let (_, payload) = wire::parse_eth_ptp_payload(&f.bytes).unwrap();
        let (msg, header) = wire::parse_ptp_message(payload, epoch_s).unwrap();
        let at = format!("{}.{}", f.node, f.port);
        to.lock()
            .unwrap()
            .push((at, header.sequence_id, format!("{msg:?}")));
    }));
    let request = ptp(0, 77, epoch_s, &wire::PtpMsg::PdelayReq);
    sim.inject_external_ptp(1_000, "cam", "p1", request)
        .unwrap();
    sim.run();
    let answers = answers.lock().unwrap();
    let pdelay = answers
        .iter()
        .filter(|(.., msg)| msg.starts_with("PdelayResp"));
    let found: Vec<_> = pdelay
        .map(|(at, id, msg)| (at.as_str(), *id, msg.split(' ').next()))
        .collect();
    let expected = ["PdelayResp", "PdelayRespFu"].map(|msg| ("cam.p1", 77, Some(msg)));
    assert_eq!(found, expected);
}

/// Where no grandmaster is in reach, the frame still goes to the other end of that link.
#[test]
fn a_message_from_a_port_without_gptp_goes_to_the_other_end() {
    let net = "net Island {
      duration 1 ms
      gptp grandmaster gm
      mcu gm [eth]
      ecu near [eth]
      station x [p0 p1]
      station y [eth]
      station z [eth]
      switch sw [a b]
      link l0 gm.eth <-> sw.a
      link l3 sw.b <-> near.eth
      link l1 x.p0 <-> y.eth
      link l2 x.p1 <-> z.eth
      stream elsewhere gm.eth -> near.eth
    }";
    let mut sim = NetSim::new(parse(net).unwrap().to_spec().unwrap()).unwrap();
    let seen = Ports::default();
    let of_island = ["x.*", "y.*", "z.*"].map(|p| format!("Island.{p}"));
    sim.capture_ports(&of_island, Box::new(seen.clone()));
    let sync = ptp(0, 1, 0, &wire::PtpMsg::Sync);
    for (at, port) in [(1_000, "p1"), (50_000, "p0"), (100_000, "p1")] {
        sim.inject_external_ptp(at, "x", port, sync.clone())
            .unwrap();
    }
    sim.advance_to(200_000);
    sim.finish_capture().unwrap();
    let to = |ports: [&str; 2]| ports.map(|p| format!("Island.{p}"));
    let (z, y) = (to(["x.p1", "z.eth"]), to(["x.p0", "y.eth"]));
    assert_eq!(*seen.0.lock().unwrap(), [z.clone(), y, z].concat());
}

/// The port of each recorded frame.
#[derive(Clone, Default)]
struct Ports(Arc<Mutex<Vec<String>>>);

impl CaptureSink for Ports {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.port.clone());
        Ok(())
    }
}
