//! TCAM rules on the way out of a switch, and rules that change fields of a frame at both ends.

use std::cell::RefCell;
use std::rc::Rc;

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::packet::Packet;
use sysml_net::net::text::parse;
use sysml_net::net::*;
use sysml_net::observe::Observer;
use sysml_net::sim::{
    burst_bounds, simulate, simulate_with_capture, CaptureRequest, NetSim, RunSummary,
};
use sysml_net::wire;

/// `cam` sends `video` (VLAN 100) through `sw` to `ecu`; `rules` are lines of the switch.
fn text(rules: &str, rest: &str) -> String {
    format!(
        "net lab {{
  duration 200 ms
  warmup 0 s
  gptp grandmaster cam
  sensor cam [eth: 1 Gbps vlan 100]
  ecu ecu [eth: 100 Mbps vlan 100 vlan 200]
  ecu log [eth: 100 Mbps vlan 100 vlan 200]
  switch sw [a b c: 1 Gbps vlan 100 vlan 200] {{
    {rules}
  }}
  link l1 cam.eth <-> sw.a
  link l2 sw.b <-> ecu.eth
  link l3 sw.c <-> log.eth
  {rest}
}}"
    )
}

const VIDEO: &str =
    "stream video cam.eth -> ecu.eth vlan 100 pcp 3 { bytes 3000; period 10 ms; pattern single_burst }";
const GROUP: &str = r#"stream one cam.eth -> ecu.eth vlan 100 pcp 3 { bytes 900; group "g" }
  stream two cam.eth -> log.eth vlan 100 pcp 3 { bytes 900; group "g" }"#;

fn lab(rules: &str, rest: &str) -> Network {
    let text = text(rules, rest);
    parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn run(net: &Network) -> (RunSummary, Observer) {
    let spec = net.to_spec().unwrap();
    assert_eq!(spec.warnings, Vec::<String>::new());
    simulate(spec).unwrap()
}

fn last(obs: &Observer, path: &str) -> f64 {
    obs.get(obs.id(path).unwrap_or_else(|| panic!("no {path}")))
}

#[derive(Clone, Default)]
struct Collect(Rc<RefCell<Vec<CaptureRecord>>>);

impl CaptureSink for Collect {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.borrow_mut().push(r.clone());
        Ok(())
    }
}

/// The frames at a port of the switch.
fn frames(net: &Network, port: &str, direction: Direction) -> Vec<Vec<u8>> {
    let sink = Collect::default();
    let request = CaptureRequest {
        ports: vec![format!("lab.sw.{port}")],
        sink: Box::new(sink.clone()),
    };
    simulate_with_capture(net.to_spec().unwrap(), None, Some(request)).unwrap();
    let records = sink.0.borrow();
    let there = records.iter().filter(|r| r.direction == direction);
    there.map(|r| r.packet.bytes().to_vec()).collect()
}

fn is_gptp(b: &[u8]) -> bool {
    b[12..14] == [0x88, 0xf7] || b[16..18] == [0x88, 0xf7]
}

fn data(net: &Network, port: &str, direction: Direction) -> Vec<Vec<u8>> {
    let mut all = frames(net, port, direction);
    all.retain(|b| !is_gptp(b));
    assert!(!all.is_empty());
    all
}

fn vlan(b: &[u8]) -> Option<(u8, u16)> {
    let tci = u16::from_be_bytes([b[14], b[15]]);
    (b[12..14] == [0x81, 0]).then_some(((tci >> 13) as u8, tci & 0xfff))
}

/// The IP header's checksum, and that of the UDP datagram that the frame holds.
fn check_sums(b: &[u8]) {
    let ip = if vlan(b).is_some() { 18 } else { 14 };
    let be16 = |at: usize| usize::from(u16::from_be_bytes([b[at], b[at + 1]]));
    let (addresses, l4, length) = match b[ip] >> 4 {
        4 => {
            assert_eq!(wire::checksum(&b[ip..ip + 20], 0), 0);
            (ip + 12..ip + 20, ip + 20, be16(ip + 2) - 20)
        }
        _ => (ip + 8..ip + 40, ip + 40, be16(ip + 4)),
    };
    let pseudo = 17 + length as u32 + addresses.step_by(2).map(|i| be16(i) as u32).sum::<u32>();
    assert_eq!(wire::checksum(&b[l4..l4 + length], pseudo), 0);
}

// ---- fields ----

const EVERY_FIELD: &str = "set vlan 200 set pcp 6 set dst_mac \"02:00:00:00:00:77\" \
     set src_mac \"02:00:00:00:00:78\" set dscp 46 set src_port 7000 set dst_port 8000";

/// The same changes on the way in and on the way out give the same frames on the wire.
#[test]
fn a_rule_changes_every_field_at_either_end() {
    for (ip, from, to, tos) in [
        ("v4", "10.9.0.1", "10.9.0.2", 19..20),
        ("v6", "fd00::1", "fd00::2", 18..20),
    ] {
        let video =
            format!("stream video cam.eth -> ecu.eth vlan 100 pcp 3 {{ bytes 3000; ip {ip} }}");
        let edits = format!("{EVERY_FIELD} set src_ip \"{from}\" set dst_ip \"{to}\"");
        let after = |rule: &str| {
            let net = lab(&format!("rule r {rule} vlan 100 -> {edits}"), &video);
            assert_eq!(run(&net).0.streams[0].frames_lost, 0);
            let came = data(&net, "a", Direction::Ingress);
            assert!(came.iter().all(|b| vlan(b) == Some((3, 100))));
            let went = data(&net, "b", Direction::Egress);
            assert_eq!(came.len(), went.len());
            for (came, went) in came.iter().zip(&went) {
                check_sums(came);
                check_sums(went);
                assert_eq!(came.len(), went.len());
            }
            went
        };
        let went = after("[a] egress [b]");
        assert_eq!(after("[a]"), went);
        let b = &went[0];
        let l4 = if ip == "v4" { 38 } else { 58 };
        let bytes = |a: std::net::IpAddr| match a {
            std::net::IpAddr::V4(a) => a.octets().to_vec(),
            std::net::IpAddr::V6(a) => a.octets().to_vec(),
        };
        let addresses = [from, to].map(|a| bytes(a.parse().unwrap())).concat();
        assert_eq!(b[..12], [2, 0, 0, 0, 0, 0x77, 2, 0, 0, 0, 0, 0x78]);
        assert_eq!(vlan(b), Some((6, 200)));
        assert_eq!(b[l4 - addresses.len()..l4], addresses);
        assert_eq!(b[l4..l4 + 4], [0x1b, 0x58, 0x1f, 0x40]);
        let class = if ip == "v4" {
            vec![46 << 2]
        } else {
            vec![0x6b, 0x80]
        };
        assert_eq!(b[tos], class);
    }
}

/// Taking the tag off and putting one on change the length, on the wire and in the buffers.
#[test]
fn a_tag_can_be_taken_off_and_put_on() {
    let small = "stream video cam.eth -> ecu.eth vlan 100 pcp 3 { bytes 300 }";
    let net = lab("rule r egress [b] vlan 100 -> set untagged", small);
    let (came, went) = (
        data(&net, "a", Direction::Ingress),
        data(&net, "b", Direction::Egress),
    );
    assert_eq!(went[0].len(), came[0].len() - 4);
    assert_eq!(
        [&went[0][..12], &went[0][12..]].concat(),
        [&came[0][..12], &came[0][16..]].concat()
    );

    // The priority of an untagged frame is that of its stream.
    let net = lab(
        "rule r egress [b] vlan 100 -> set untagged set vlan 200",
        small,
    );
    assert_eq!(vlan(&data(&net, "b", Direction::Egress)[0]), Some((3, 200)));
}

/// Only the masked bits change.
#[test]
fn bytes_can_be_changed_by_their_place() {
    let mut net = lab("rule r egress vlan 100 -> count", VIDEO);
    let rule = &mut net.part_mut::<Bridge>("sw").unwrap().tcam[0];
    rule.edits = vec![PacketEdit::Bytes {
        offset: 26,
        value: vec![0xff, 7],
        mask: vec![0x0f, 0xff],
    }];
    let came = data(&net, "a", Direction::Ingress);
    let went = data(&net, "b", Direction::Egress);
    // The time to live and the protocol.
    assert_eq!(went[0][26..28], [came[0][26] | 0x0f, 7]);
    assert_eq!(wire::checksum(&went[0][18..38], 0), 0);
    assert_eq!(went[0][28..], [&went[0][28..30], &came[0][30..]].concat());
}

fn udp(protocol: u8, fragment: u16, sum: [u8; 2]) -> Vec<u8> {
    let mut b = vec![0; 80];
    b[12..14].copy_from_slice(&[8, 0]);
    b[14] = 0x45;
    b[16..18].copy_from_slice(&50u16.to_be_bytes());
    b[20..22].copy_from_slice(&fragment.to_be_bytes());
    b[23] = protocol;
    b[26..34].copy_from_slice(&[10, 0, 0, 1, 10, 0, 0, 2]);
    b[34..38].copy_from_slice(&[1, 2, 3, 4]);
    let at = if protocol == 6 { 50 } else { 40 };
    b[at..at + 2].copy_from_slice(&sum);
    b
}

/// A frame without the field stays as it is, and a change past the window is none.
#[test]
fn a_field_that_a_frame_does_not_have_stays_away() {
    let port = PacketEdit::DstPort(99);
    let to = PacketEdit::DstIp(Ip("10.0.0.9".parse().unwrap()));
    let edited = |bytes: Vec<u8>, edit: &PacketEdit| {
        let mut packet = Packet::whole(bytes);
        packet.edit(edit, 0).then(|| packet.bytes())
    };
    // A later fragment has no ports, but addresses.
    assert_eq!(edited(udp(17, 5, [9, 9]), &port), None);
    let b = edited(udp(17, 5, [9, 9]), &to).unwrap();
    assert_eq!((&b[30..34], &b[40..42]), (&[10, 0, 0, 9][..], &[9, 9][..]));
    // No checksum stays no checksum. ICMP has no ports.
    let b = edited(udp(17, 0, [0, 0]), &port).unwrap();
    assert_eq!((&b[36..38], &b[40..42]), (&[0, 99][..], &[0, 0][..]));
    assert_eq!(edited(udp(1, 0, [0, 0]), &port), None);
    // TCP has its checksum elsewhere: 0x0304 became 0x0063, so it is higher by 0x02a1.
    let b = edited(udp(6, 0, [0x10, 0]), &port).unwrap();
    assert_eq!(b[50..52], [0x12, 0xa1]);
    let six = PacketEdit::DstIp(Ip("fd00::1".parse().unwrap()));
    assert_eq!(edited(udp(17, 0, [9, 9]), &six), None);
    for edit in [PacketEdit::Pcp(3), PacketEdit::Untag] {
        assert_eq!(edited(udp(17, 0, [9, 9]), &edit), None);
    }
    let mut arp = udp(17, 0, [0, 0]);
    arp[12..14].copy_from_slice(&[8, 6]);
    for edit in [&port, &to, &PacketEdit::Dscp(3)] {
        assert_eq!(edited(arp.clone(), edit), None);
    }
    let far = PacketEdit::Bytes {
        offset: 79,
        value: vec![1, 1],
        mask: vec![1, 1],
    };
    assert_eq!(edited(udp(17, 0, [0, 0]), &far), None);
}

/// A checksum of zero would say that there is none, so UDP writes 0xffff.
#[test]
fn a_udp_checksum_does_not_become_zero() {
    let sum = |before: u16| {
        let mut packet = Packet::whole(udp(17, 0, before.to_be_bytes()));
        assert!(packet.edit(&PacketEdit::DstPort(0x0305), 0));
        let b = packet.bytes();
        u16::from_be_bytes([b[40], b[41]])
    };
    assert_eq!(sum(0x1000), 0x0fff);
    assert_eq!(sum(1), 0xffff);
}

// ---- where the frame goes ----

/// A VLAN that a rule sets on the way in decides about admission and the way through the switch;
/// one set on the way out is what the receiver sees.
#[test]
fn a_new_vlan_counts_from_where_it_is_set() {
    let tables = r#"l2_tables '{"vlans": {"100": {"fid": 1, "ports": ["a", "b"]}, "200": {"fid": 2, "ports": ["a", "b", "c"]}}, "pvids": {}, "static_entries": [], "flood_unknown_unicast": ["b", "c"]}'"#;
    let there = |rule: &str, port: &str| {
        let net = lab(&format!("{tables}\n    {rule}"), VIDEO);
        let mut all = frames(&net, port, Direction::Egress);
        all.retain(|b| !is_gptp(b));
        all.iter()
            .map(|b| vlan(b).unwrap().1)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let vlans = |rule: &str| (there(rule, "b"), there(rule, "c"));
    assert_eq!(vlans(""), ([100].into(), [].into()));
    assert_eq!(
        vlans("rule r [a] vlan 100 -> set vlan 200"),
        ([200].into(), [200].into())
    );
    let out = "rule r egress [b] vlan 100 -> set vlan 200";
    assert_eq!(vlans(out), ([200].into(), [].into()));

    // A receiver that is not in the new VLAN throws the frames away.
    let lost = |vid: u16| {
        let net = lab(&format!("rule r egress vlan 100 -> set vlan {vid}"), VIDEO);
        run(&net).0.streams[0].frames_lost
    };
    assert_eq!(lost(200), 0);
    assert_eq!(lost(300), 20);
}

/// Each copy of a frame to a group meets the rules of its own port.
#[test]
fn a_rule_of_one_port_leaves_the_other_copy_alone() {
    let net = lab(
        "rule r egress [c] vlan 100 -> set vlan 200 set dscp 9",
        GROUP,
    );
    let (b, c) = (
        data(&net, "b", Direction::Egress),
        data(&net, "c", Direction::Egress),
    );
    assert_eq!(b, data(&net, "a", Direction::Ingress));
    assert!(c
        .iter()
        .all(|f| vlan(f) == Some((3, 200)) && f[19] == 9 << 2));
    let (s, obs) = run(&net);
    assert!(s.streams.iter().all(|s| s.frames_lost == 0));
    assert_eq!(last(&obs, "lab.sw.tcam[r].hits"), c.len() as f64);

    let net = lab(
        "shared_buffer 4000\n    rule r egress [c] vlan 100 -> drop",
        GROUP,
    );
    let (s, obs) = run(&net);
    assert_eq!(
        (s.streams[0].frames_lost, s.streams[1].frames_lost),
        (0, 20)
    );
    assert_eq!(s.streams[1].frames_delivered, 0);
    assert_eq!(last(&obs, "lab.sw.tcam[r].hits"), 20.0);
    // The dropped copies hold no place in the shared buffer.
    assert_eq!(last(&obs, "lab.sw.sharedBufferUsed"), 0.0);
}

/// The first rule of its kind acts; an ingress rule does not hide an egress rule.
#[test]
fn each_stage_has_its_own_first_match() {
    let rules = "rule in1 vlan 100 -> count
    rule out1 [b] egress -> drop
    rule out2 [a] egress [b] vlan 100 -> requeue 6
    rule out3 egress vlan 100 -> drop
    rule in2 -> drop";
    let (s, obs) = run(&lab(rules, VIDEO));
    let hits = |rule: &str| last(&obs, &format!("lab.sw.tcam[{rule}].hits"));
    assert_eq!(s.streams[0].frames_lost, 0);
    let frames = hits("in1");
    assert!(frames >= 60.0);
    // Nothing comes in by `b` and leaves again: the switch's own messages came in nowhere.
    assert_eq!(
        [hits("out1"), hits("out2"), hits("out3")],
        [0.0, frames, 0.0]
    );
}

/// When a frame is spread over its period, each datagram has its own time: in its bytes, and as the start
/// of its latency.
#[test]
fn datagrams_that_are_spread_out_have_their_own_time() {
    let paced = VIDEO.replace("single_burst", "paced");
    let net = lab("", &paced);
    let stamps: Vec<u32> = data(&net, "a", Direction::Ingress)[..6]
        .iter()
        .map(|b| u32::from_be_bytes(b[50..54].try_into().unwrap()))
        .collect();
    let (s, _) = run(&net);
    let gaps: Vec<u32> = stamps.windows(2).map(|w| w[1] - w[0]).collect();
    let gap = gaps[0];
    assert!((2000..=3400).contains(&gap), "{stamps:?}");
    // Those of one frame are evenly apart, to the microsecond.
    assert!(gaps[1].abs_diff(gap) <= 1, "{stamps:?}");
    assert!(s.streams[0].latency_max_s.unwrap() < 1e-3);
    assert!(s.streams[0].frame_span_max_s.unwrap() > 4e-3);
}

// ---- queues and gPTP ----

/// The longest time (s) that a queue of `sw.b` was not empty.
fn waited(obs: &Observer, queue: u8) -> f64 {
    let path = format!("lab.sw.egress[b].queues[{queue}].frames");
    let h = obs.history(&path).unwrap();
    let busy = h.windows(2).filter(|w| w[0].1 > 0.0);
    busy.map(|w| (w[1].0 - w[0].0) as f64 * 1e-9)
        .fold(0.0, f64::max)
}

/// The switch's own gPTP messages meet the egress rules: they can go to a queue before all data.
#[test]
fn an_egress_rule_puts_gptp_before_the_data() {
    let load = "stream load cam.eth -> ecu.eth vlan 100 pcp 6 {
    bytes 100000; period 10 ms; pattern single_burst }";
    let run = |rule: &str| {
        let mut net = lab(rule, load);
        // A network that sends gPTP with the lowest priority.
        net.gptp.profile.ptp_pcp = 0;
        let (_, obs) = run(&net);
        (waited(&obs, 0), waited(&obs, 7), obs)
    };
    // It waits until the data is gone: up to 8 ms.
    let (low, high, _) = run("");
    assert!(low > 1e-3 && high == 0.0, "{low} {high}");
    // Now for the one frame that is on the wire at most: 0.13 ms.
    let (low, high, obs) = run("rule time egress [b] gptp -> requeue 7");
    assert!(low == 0.0 && high > 0.0 && high < 0.14e-3, "{low} {high}");
    assert!(last(&obs, "lab.sw.tcam[time].hits") > 0.0);
}

/// Messages with a tag have a priority to rewrite.
#[test]
fn the_priority_of_tagged_gptp_is_rewritten() {
    let mut net = lab("rule time egress [b] vlan 100 gptp -> set pcp 7", VIDEO);
    let sw = net.part_mut::<Bridge>("sw").unwrap();
    sw.ports[1].gptp_vlan = Some(100);
    net.gptp.profile.ptp_pcp = 2;
    let mut timing = frames(&net, "b", Direction::Egress);
    timing.retain(|b| is_gptp(b));
    assert!(!timing.is_empty());
    assert!(timing.iter().all(|b| vlan(b) == Some((7, 100))));
    let bounds = burst_bounds(&net.to_spec().unwrap()).unwrap();
    assert!(bounds.queues.is_empty());
    let (s, _) = run(&net);
    let used = |queue: u8| {
        let path = format!("lab.sw.egress[b].queues[{queue}]");
        let mut there = s.ports.iter().flat_map(|p| &p.queues);
        there.any(|q| q.path == path && q.frames > 0)
    };
    assert!(used(7) && !used(2));
}

/// Without its messages the clock behind the port is no longer in step.
#[test]
fn an_egress_rule_can_drop_gptp() {
    let net = |rule| lab(rule, VIDEO);
    let count = |net: &Network| {
        let all = frames(net, "b", Direction::Egress);
        all.iter().filter(|b| is_gptp(b)).count()
    };
    assert!(count(&net("")) > 0);
    let dropped = net("rule time egress [b] gptp -> drop");
    assert_eq!(count(&dropped), 0);
    assert_eq!(run(&dropped).0.streams[0].frames_lost, 0);
}

// ---- what cannot be ----

fn refused(change: impl Fn(&mut TcamRule)) -> String {
    let mut net = lab("rule r egress -> count", VIDEO);
    change(&mut net.part_mut::<Bridge>("sw").unwrap().tcam[0]);
    let refused = NetSim::new(net.to_spec().unwrap()).err();
    let refused = refused.expect("a rule that cannot be");
    refused.strip_prefix("sw.tcam[r]: ").unwrap().to_string()
}

#[test]
fn a_rule_that_cannot_be_is_an_error() {
    let to_c = || TcamAction::Forward {
        port: "c".into(),
        queue: None,
        vlan: None,
    };
    let edit = |edit: PacketEdit| refused(move |r| r.edits = vec![edit.clone()]);
    let bytes = |offset, value: &[u8], mask: &[u8]| {
        edit(PacketEdit::Bytes {
            offset,
            value: value.to_vec(),
            mask: mask.to_vec(),
        })
    };
    let only = "only a rule of the stage `egress` has egress ports";
    assert_eq!(
        refused(|r| {
            r.stage = TcamStage::Ingress;
            r.egress_ports = vec!["b".into()];
        }),
        only
    );
    assert_eq!(
        refused(|r| r.egress_ports = vec!["x".into()]),
        "invalid port, queue or VLAN"
    );
    let no_port = "an egress rule cannot choose a port: the frame already has one";
    assert_eq!(refused(|r| r.action = to_c()), no_port);
    let for_ingress = "`matchEnvelope` and `ingressVlan` are for ingress rules";
    assert_eq!(refused(|r| r.match_envelope = true), for_ingress);
    assert_eq!(refused(|r| r.ingress_vlan = Some(100)), for_ingress);
    assert_eq!(
        refused(|r| {
            r.action = TcamAction::Drop;
            r.edits = vec![PacketEdit::Untag];
        }),
        "a rule that drops the frame cannot change it"
    );
    assert_eq!(
        refused(|r| {
            r.stage = TcamStage::Ingress;
            r.ingress_vlan = Some(100);
            r.edits = vec![PacketEdit::Vlan(200)];
        }),
        "both `ingressVlan` and an edit change the VLAN"
    );
    for vid in [0, 4095] {
        assert_eq!(
            edit(PacketEdit::Vlan(vid)),
            "an edit's VLAN is not 1 to 4094"
        );
    }
    assert_eq!(edit(PacketEdit::Pcp(8)), "an edit's priority is not 0 to 7");
    assert_eq!(edit(PacketEdit::Dscp(64)), "an edit's DSCP is not 0 to 63");
    let place = "an edit's value and mask must be of one length and within `parserDepth`";
    assert_eq!(bytes(0, &[], &[]), place);
    assert_eq!(bytes(0, &[1], &[1, 2]), place);
    assert_eq!(bytes(127, &[1, 2], &[1, 2]), place);
    let mut net = lab("rule r egress -> count", VIDEO);
    net.part_mut::<Bridge>("sw").unwrap().tcam[0].edits = vec![PacketEdit::Bytes {
        offset: 126,
        value: vec![1, 2],
        mask: vec![0, 0],
    }];
    let edits = &mut net.part_mut::<Bridge>("sw").unwrap().tcam[0].edits;
    edits.extend([PacketEdit::Dscp(63), PacketEdit::Pcp(7)]);
    edits.push(PacketEdit::Vlan(4094));
    assert!(NetSim::new(net.to_spec().unwrap()).is_ok());
}

/// A rule can look at the last bytes that the switch reads.
#[test]
fn a_rule_can_match_up_to_the_parser_depth() {
    let mut net = lab("rule r egress [b] vlan 100 -> count", VIDEO);
    let rule = &mut net.part_mut::<Bridge>("sw").unwrap().tcam[0];
    rule.offset = 126;
    rule.value = vec![0; 2];
    rule.mask = vec![0; 2];
    assert_eq!(last(&run(&net).1, "lab.sw.tcam[r].hits"), 60.0);
}

/// Lines for the rule `r`, with what `change` makes of it.
fn lab_with(rules: &str, rest: &str, change: impl Fn(&mut TcamRule)) -> Network {
    let mut net = lab(rules, rest);
    let bridge = net.part_mut::<Bridge>("sw").unwrap();
    change(bridge.tcam.iter_mut().find(|r| r.name == "r").unwrap());
    net
}

/// A rule can see an untagged frame as one with a tag of zeros, so that every field has one place.
#[test]
fn a_rule_can_look_at_untagged_frames_as_if_they_had_a_tag() {
    const RULES: &str = "rule in [a] vlan 100 -> set untagged\n    rule r egress [b] -> count";
    const SMALL: &str = "stream video cam.eth -> ecu.eth vlan 100 pcp 3 { bytes 10 }";
    let went = frames(&lab(RULES, SMALL), "b", Direction::Egress);
    assert!(went.iter().any(|b| is_gptp(b)) && went.iter().any(|b| !is_gptp(b)));
    assert!(went.iter().all(|b| vlan(b).is_none()));
    let first = went.iter().find(|b| !is_gptp(b)).unwrap();
    assert_eq!(first.len(), 60);
    let as_tagged = |b: &[u8]| [&b[..12], &[0; 4], &b[12..]].concat();
    let seen = as_tagged(first);

    let check = |at: usize, value: Vec<u8>, mask: Vec<u8>| {
        let hit = |b: &&Vec<u8>| {
            let b = as_tagged(b);
            let there = b.get(at..at + value.len());
            let same = |((b, v), m): ((&u8, &u8), &u8)| b & m == v & m;
            there.is_some_and(|b| b.iter().zip(&value).zip(&mask).all(same))
        };
        let wanted = went.iter().filter(hit).count();
        let net = lab_with(RULES, SMALL, |r| {
            r.normalize_untagged = true;
            (r.offset, r.value, r.mask) = (at as u16, value.clone(), mask.clone());
        });
        let hits = last(&run(&net).1, "lab.sw.tcam[r].hits");
        assert_eq!(hits, wanted as f64, "{at}: {value:x?} & {mask:x?}");
        wanted
    };
    for at in [0, 6, 11, 12, 15, 16, 17, 30, 63] {
        let byte = seen[at];
        assert!(check(at, vec![byte], vec![0xff]) > 0);
        assert!(check(at, vec![byte ^ 1], vec![0xff]) < went.len());
        // Only the bits of the mask count.
        assert!(check(at, vec![byte ^ 0xf0], vec![0x0f]) > 0);
    }
    // From in front of the tag to behind it.
    assert!(check(10, seen[10..20].to_vec(), vec![0xff; 10]) > 0);
    assert!(check(10, seen[10..20].to_vec(), vec![0; 10]) == went.len());
    // One byte more than such a short frame has.
    assert!(check(60, vec![0; 4], vec![0; 4]) > 0);
    let past = went.iter().filter(|b| b.len() > 60).count();
    assert_eq!(check(60, vec![0; 5], vec![0; 5]), past);
}

/// Which queue a frame waits in after a rule on the way in chose the fifth: that of a priority which
/// is written on the way out, else the same.
#[test]
fn a_priority_that_is_written_decides_the_queue() {
    let queue = |change: &dyn Fn(&mut TcamRule)| {
        let rules = "rule in [a] vlan 100 -> requeue 5\n    rule r egress [b] vlan 100 -> count";
        let net = lab_with(rules, VIDEO, change);
        let (s, _) = run(&net);
        let port = s.ports.iter().find(|p| p.path == "lab.sw.egress[b]");
        let queues = &port.unwrap().queues;
        let used = queues.iter().filter(|q| q.frames >= 60);
        let used: Vec<_> = used.map(|q| q.path.clone()).collect();
        let priority = vlan(&data(&net, "b", Direction::Egress)[0]).unwrap().0;
        (used, priority)
    };
    let is = |queue: u8, pcp: u8| (vec![format!("lab.sw.egress[b].queues[{queue}]")], pcp);
    let edit = |edit: PacketEdit| queue(&move |r| r.edits = vec![edit.clone()]);
    let tag = |value: u8| PacketEdit::Bytes {
        offset: 14,
        value: vec![value],
        mask: vec![0xe0],
    };
    assert_eq!(queue(&|_| ()), is(5, 3));
    assert_eq!(edit(PacketEdit::Dscp(9)), is(5, 3));
    assert_eq!(edit(PacketEdit::Vlan(200)), is(5, 3));
    assert_eq!(edit(tag(3 << 5)), is(5, 3));
    assert_eq!(edit(tag(6 << 5)), is(6, 6));
    assert_eq!(edit(PacketEdit::Pcp(6)), is(6, 6));
    // The one that it had already, too.
    assert_eq!(edit(PacketEdit::Pcp(3)), is(3, 3));
    assert_eq!(queue(&|r| r.action = TcamAction::SetPcp(6)), is(6, 6));
}

/// A counter that rules share counts what they let through.
#[test]
fn a_shared_counter_leaves_out_what_is_dropped() {
    let count = |action: TcamAction| {
        let net = lab_with("rule r egress [b] vlan 100 -> count", VIDEO, |r| {
            r.counter = Some(7);
            r.action = action.clone();
        });
        let (_, obs) = run(&net);
        let shared = obs.id("lab.sw.tcamCounters[7]").map(|id| obs.get(id));
        (last(&obs, "lab.sw.tcam[r].hits"), shared)
    };
    assert_eq!(count(TcamAction::Count), (60.0, Some(60.0)));
    assert_eq!(count(TcamAction::Drop), (60.0, Some(0.0)));
}

/// A frame that a rule made shorter is shorter on the wire.
#[test]
fn a_tag_that_is_gone_takes_no_time() {
    let sent = |rule: &str| {
        let (s, _) = run(&lab(rule, VIDEO));
        let port = s.ports.iter().find(|p| p.path == "lab.sw.egress[b]");
        port.unwrap().utilization
    };
    let (with, without) = (
        sent("rule r egress [b] vlan 100 -> count"),
        sent("rule r egress [b] vlan 100 -> set untagged"),
    );
    let bits = (with - without) * 100e6 * 0.2;
    assert!((bits - 60.0 * 4.0 * 8.0).abs() < 1.0, "{bits}");
}

#[test]
fn the_text_says_which_rule_is_meant() {
    let rule = |line: &str| {
        let net = lab(line, "");
        net.part::<Bridge>("sw").unwrap().tcam[0].clone()
    };
    let r = rule("rule r [a, c] egress [b] pcp 5 -> requeue 2 set dscp 0");
    assert_eq!(
        (r.stage, r.ingress_ports, r.egress_ports),
        (
            TcamStage::Egress,
            vec!["a".into(), "c".into()],
            vec!["b".into()]
        )
    );
    assert_eq!(
        (r.action, r.edits),
        (TcamAction::SetQueue(2), vec![PacketEdit::Dscp(0)])
    );
    let r = rule("rule r -> set untagged");
    assert_eq!((r.stage, r.action), (TcamStage::Ingress, TcamAction::Count));
    let r = rule("rule r gptp -> count");
    assert_eq!(
        (r.offset, r.value, r.mask),
        (12, vec![0x88, 0xf7], vec![0xff; 2])
    );
    let r = rule("rule r vlan 5 gptp -> count");
    assert_eq!(r.value, [0x81, 0, 0, 5, 0x88, 0xf7]);
    assert_eq!(r.mask, [0xff, 0xff, 0x0f, 0xff, 0xff, 0xff]);

    let error = |line: &str| parse(&text(line, "")).unwrap_err();
    for (line, why) in [
        ("rule r egress [x] -> drop", "the switch has no port `x`"),
        ("rule r -> set", "a field after `set`"),
        ("rule r -> set colour 5", "unknown field `colour`"),
        ("rule r -> set dscp 64", "dscp is from 0 to 63"),
        (
            "rule r -> set dst_mac \"1:2\"",
            "`1:2` is not a MAC address",
        ),
        (
            "rule r -> set src_ip \"10.0.0\"",
            "`10.0.0` is not an IP address",
        ),
        (
            "rule r -> drop requeue 3",
            "a rule has one action, next to what it `set`s",
        ),
        ("rule r ->", "an action"),
        (
            "rule r -> fly",
            "there is count, drop, redirect, requeue, set",
        ),
    ] {
        let said = error(line);
        assert!(said.contains(why), "{line}: {said}");
    }
}

// ---- what the analyses say ----

/// A bound follows the priority and the length of a frame, so a rule that changes them withholds it.
#[test]
fn bounds_and_checks_know_what_a_rule_changes() {
    let bounds = |rule: &str| {
        let spec = lab(rule, VIDEO).to_spec().unwrap();
        !burst_bounds(&spec).unwrap().queues.is_empty()
    };
    let out = |what: &str| bounds(&format!("rule r egress -> {what}"));
    assert!(bounds("") && out("count") && out("drop"));
    assert!(out(
        "set dscp 9 set dst_port 5 set src_mac \"02:00:00:00:00:01\""
    ));
    for what in ["requeue 6", "set pcp 6", "set vlan 200", "set untagged"] {
        assert!(!out(what), "{what}");
    }

    // `ecu` is not in VLAN 300; a rule may still make the frames fit.
    let odd = "stream video cam.eth -> ecu.eth vlan 300 pcp 3 { bytes 300 }";
    let found = |rule: &str| {
        let spec = lab(rule, odd).to_spec().unwrap();
        let all = sysml_net::check::check_all(&spec);
        all.0.iter().any(|f| f.check == "vlan_mismatch")
    };
    assert!(found("") && found("rule r egress -> set dscp 3"));
    assert!(!found("rule r egress -> set vlan 100"));
}
