//! What a switch does with a frame on the way in: which TCAM rules can be, and where a rule or the
//! lack of one sends the frame.

use sysml_net::net::text::parse;
use sysml_net::net::*;
use sysml_net::observe::Observer;
use sysml_net::sim::{simulate, NetSim, RunSummary};

/// `cam` sends over the switch `sw` to `ecu`; nothing is at the switch's port `d`. `rules` are
/// lines of the switch.
fn lab(rules: &str, stream: &str) -> Network {
    let text = format!(
        "net lab {{
  duration 200 ms
  warmup 0 s
  gptp grandmaster cam
  sensor cam [eth: 1 Gbps vlan 100]
  ecu ecu [eth: 100 Mbps vlan 100 vlan 200]
  ecu log [eth: 100 Mbps vlan 100 vlan 200]
  switch sw [a b c d: 1 Gbps vlan 100 vlan 200] {{
    {rules}
  }}
  link l1 cam.eth <-> sw.a
  link l2 sw.b <-> ecu.eth
  link l3 sw.c <-> log.eth
  {stream}
}}"
    );
    parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

/// 20 frames of one packet each.
const VIDEO: &str =
    "stream video cam.eth -> ecu.eth vlan 100 pcp 3 { bytes 900; period 10 ms; pattern single_burst }";
const GROUP: &str = r#"stream to_ecu cam.eth -> ecu.eth vlan 100 pcp 3 { bytes 900; group "g" }
  stream to_log cam.eth -> log.eth vlan 100 pcp 3 { bytes 900; group "g" }"#;

fn bridge<'a>(net: &'a mut Network, name: &str) -> &'a mut Bridge {
    net.part_mut::<Bridge>(name).unwrap()
}

/// Both VLANs at the ports named, which also get what the switch has no entry for.
fn tables(ports: &[&str]) -> L2Forwarding {
    let ports: Vec<_> = ports.iter().map(|p| p.to_string()).collect();
    let domain = |fid| VlanDomain {
        fid,
        ports: ports.clone(),
    };
    L2Forwarding {
        vlans: [(100, domain(1)), (200, domain(2))].into(),
        flood_unknown_unicast: ports.clone(),
        flood_unknown_multicast: ports.clone(),
        ..L2Forwarding::default()
    }
}

fn run(net: &Network) -> (RunSummary, Observer) {
    simulate(net.to_spec().unwrap()).unwrap()
}

/// The frames of the first stream that arrived and that were lost.
fn fate(net: &Network) -> (u64, u64) {
    let s = &run(net).0.streams[0];
    (s.frames_delivered, s.frames_lost)
}

fn sent_by(net: &Network, port: &str) -> f64 {
    let (s, _) = run(net);
    let port = s.ports.iter().find(|p| p.path == port);
    port.unwrap().utilization
}

// ---- which rules can be ----

fn made(change: impl Fn(&mut Bridge)) -> Result<(), String> {
    let mut net = lab("rule r [a] vlan 100 -> count", VIDEO);
    let sw = bridge(&mut net, "sw");
    sw.l2 = Some(tables(&["a", "b", "c"]));
    change(sw);
    NetSim::new(net.to_spec()?).map(|_| ())
}

fn refused(change: impl Fn(&mut TcamRule)) -> bool {
    match made(|sw| change(&mut sw.tcam[0])) {
        Ok(()) => false,
        Err(why) => {
            assert_eq!(why, "sw.tcam[r]: invalid port, queue or VLAN");
            true
        }
    }
}

#[test]
fn an_action_names_ports_queues_and_vlans_that_exist() {
    let action = |action: TcamAction| refused(|r| r.action = action.clone());
    let forward = |port: &str, queue, vlan| {
        let port = port.to_string();
        action(TcamAction::Forward { port, queue, vlan })
    };
    assert!(!forward("c", None, None));
    assert!(!forward("c", Some(7), Some(4094)) && !forward("c", Some(0), Some(0)));
    assert!(forward("x", None, None));
    assert!(forward("c", Some(8), None));
    assert!(forward("c", None, Some(4095)));
    assert!(!action(TcamAction::SetQueue(7)) && action(TcamAction::SetQueue(8)));

    let out = |port: &str, queue, tag| TcamEgress {
        port: port.into(),
        queue,
        tag,
    };
    let plain = |port: &str| out(port, None, VlanEdit::Preserve);
    let vector = |outputs: Vec<TcamEgress>, queue, mirror| TcamAction::ForwardVector {
        mode: PortVectorMode::Replace,
        allow_ingress: false,
        outputs,
        queue,
        mirror,
    };
    let both = vec![plain("b"), plain("c")];
    assert!(!action(vector(both.clone(), Some(7), Some(plain("c")))));
    assert!(action(vector(both.clone(), Some(8), None)));
    assert!(action(vector(both.clone(), None, Some(plain("x")))));
    assert!(action(vector(vec![plain("b"), plain("b")], None, None)));
    // The same for each output as for the mirror.
    let output = |to: TcamEgress| {
        let as_output = action(vector(vec![plain("b"), to.clone()], None, None));
        assert_eq!(as_output, action(vector(vec![], None, Some(to))));
        as_output
    };
    assert!(output(plain("x")));
    assert!(!output(out("c", Some(7), VlanEdit::Remove)));
    assert!(output(out("c", Some(8), VlanEdit::Remove)));
    let tag = |tag| output(out("c", None, tag));
    let service = |vid| tag(VlanEdit::PushService { vid });
    assert!(!service(None) && !service(Some(1)) && !service(Some(4094)));
    assert!(service(Some(0)) && service(Some(4095)));
    assert!(!tag(VlanEdit::Replace(0)) && tag(VlanEdit::Replace(4095)));
    let insert = |vid, pcp| tag(VlanEdit::Insert { vid, pcp });
    assert!(!insert(4094, 7) && insert(4095, 7) && insert(4094, 8));

    // A list of ports is for a switch with forwarding tables.
    let without = made(|sw| {
        sw.l2 = None;
        sw.tcam[0].action = vector(vec![plain("b")], None, None);
    });
    assert!(without.unwrap_err().contains("sw.tcam[r]: invalid port"));
}

#[test]
fn a_frame_can_only_be_moved_to_a_vlan_of_the_switch() {
    let to = |vid| move |r: &mut TcamRule| r.ingress_vlan = Some(vid);
    assert!(!refused(to(200)) && refused(to(300)) && refused(to(0)));
    assert!(refused(|r| {
        to(200)(r);
        r.match_envelope = true;
    }));
    assert!(refused(|r| {
        to(200)(r);
        r.action = TcamAction::Drop;
    }));
    assert!(made(|sw| {
        sw.l2 = None;
        to(200)(&mut sw.tcam[0]);
    })
    .is_err());
    assert!(!refused(|r| r.match_envelope = true));
    assert!(!refused(|r| r.normalize_untagged = true));
    assert!(refused(|r| {
        (r.match_envelope, r.normalize_untagged) = (true, true);
    }));
    // VLAN 0 is none, whatever the tables say.
    assert!(made(|sw| {
        let vlans = &mut sw.l2.as_mut().unwrap().vlans;
        vlans.insert(0, vlans[&100].clone());
        to(0)(&mut sw.tcam[0]);
    })
    .is_err());
}

#[test]
fn each_priority_has_a_queue_that_exists() {
    let with = |queue| {
        let mut net = lab("", VIDEO);
        let map = [0, 1, 2, queue, 4, 5, 6, 7];
        net.port_mut("ecu", "eth").unwrap().pcp_to_queue = Some(map);
        NetSim::new(net.to_spec().unwrap()).map(|_| ())
    };
    assert_eq!(with(7), Ok(()));
    let why = "ecu.eth: a priority is mapped to queue 8, not 0 to 7";
    assert_eq!(with(8), Err(why.into()));
}

// ---- where a frame goes ----

#[test]
fn a_redirect_needs_another_port_with_a_link() {
    assert_eq!(fate(&lab("", VIDEO)), (20, 0));
    let to = |port: &str| fate(&lab(&format!("rule r vlan 100 -> redirect {port}"), VIDEO));
    assert_eq!(to("b"), (20, 0));
    // Back to where it came from; to a port without a cable.
    assert_eq!(to("a"), (0, 20));
    assert_eq!(to("d"), (0, 20));
}

/// Without forwarding tables a frame to a group follows the group, which one port is not.
#[test]
fn a_group_is_redirected_by_a_switch_with_tables_only() {
    let hits = |tables: Option<L2Forwarding>| {
        let mut net = lab("rule r [a] vlan 100 -> redirect b", GROUP);
        bridge(&mut net, "sw").l2 = tables;
        let (s, _) = run(&net);
        let to = |name: &str| s.streams.iter().find(|s| s.name == name).unwrap();
        (
            to("to_ecu").frames_delivered > 0,
            to("to_log").frames_delivered > 0,
        )
    };
    assert_eq!(hits(Some(tables(&["a", "b", "c"]))), (true, false));
    assert_eq!(hits(None), (false, false));
}

/// Two switches send each of 20 frames round and round: after 32 hops it is dropped.
#[test]
fn a_redirect_in_a_circle_ends() {
    let text = "net ring {
  duration 200 ms
  warmup 0 s
  gptp grandmaster cam
  sensor cam [eth: 1 Gbps vlan 100]
  ecu ecu [eth: 1 Gbps vlan 100]
  switch one [a b c: 1 Gbps vlan 100] { rule r vlan 100 -> redirect b }
  switch two [a b c: 1 Gbps vlan 100] { rule r vlan 100 -> redirect b }
  link l1 cam.eth <-> one.a
  link l2 one.b <-> two.a
  link l3 two.b <-> one.c
  link l4 two.c <-> ecu.eth
  stream video cam.eth -> ecu.eth vlan 100 pcp 3 { bytes 900; period 10 ms; pattern single_burst }
}";
    let (s, obs) = run(&parse(text).unwrap());
    let hits = |switch: &str| obs.get(obs.id(&format!("ring.{switch}.tcam[r].hits")).unwrap());
    assert_eq!((hits("one"), hits("two")), (20.0 * 17.0, 20.0 * 16.0));
    assert_eq!(s.streams[0].frames_lost, 20);
}

/// A tag that is exchanged, or put in where there was none, gives a frame of the same length.
#[test]
fn a_frame_with_a_new_tag_takes_as_long_as_before() {
    let redirected = |rule: &str, to: Option<u16>| {
        let mut net = lab(&format!("rule r vlan 100 -> {rule}"), VIDEO);
        match &mut bridge(&mut net, "sw").tcam[0].action {
            TcamAction::Forward { vlan, .. } => *vlan = to,
            other => panic!("{other:?}"),
        }
        sent_by(&net, "lab.sw.egress[c]")
    };
    let as_it_was = redirected("redirect c", None);
    // 20 frames of more than 900 bytes, and not the timing frames alone.
    let video = 20.0 * 900.0 * 8.0 / (100e6 * 0.2);
    assert!(as_it_was > video);
    assert_eq!(redirected("redirect c", Some(200)), as_it_was);
    assert_eq!(redirected("redirect c set untagged", Some(200)), as_it_was);

    let moved = |vid: Option<u16>| {
        let mut net = lab("rule r [a] vlan 100 -> count", VIDEO);
        let sw = bridge(&mut net, "sw");
        sw.l2 = Some(tables(&["a", "b", "c"]));
        sw.tcam[0].ingress_vlan = vid;
        sent_by(&net, "lab.sw.egress[b]")
    };
    let as_it_was = moved(None);
    assert!(as_it_was > video);
    assert_eq!(moved(Some(200)), as_it_was);
}

#[test]
fn a_switch_of_rules_only_drops_what_no_rule_takes() {
    let with = |rule: &str| {
        let mut net = lab(rule, VIDEO);
        bridge(&mut net, "sw").tcam_only = true;
        fate(&net)
    };
    assert_eq!(with("rule r vlan 100 -> redirect b"), (20, 0));
    assert_eq!(with("rule r vlan 200 -> redirect b"), (0, 20));
}

/// `cam`, the switches `one` and `two`, `ecu` and `log`.
fn two_switches(rule: &str, stream: &str) -> Network {
    let text = format!(
        "net lab {{
  duration 200 ms
  warmup 0 s
  gptp grandmaster cam
  sensor cam [eth: 1 Gbps vlan 100]
  ecu ecu [eth: 1 Gbps vlan 100]
  ecu log [eth: 1 Gbps vlan 100]
  switch one [a b: 1 Gbps vlan 100] {{ {rule} }}
  switch two [a b c: 1 Gbps vlan 100]
  link l1 cam.eth <-> one.a
  link l2 one.b <-> two.a
  link l3 two.b <-> ecu.eth
  link l4 two.c <-> log.eth
  {stream}
}}"
    );
    parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

/// A frame that a rule sent off its route is not on a route at the next switch, which needs a rule
/// for it; a frame to a group is still to the group.
#[test]
fn after_a_switch_that_decided_the_next_one_has_to_decide_too() {
    assert_eq!(fate(&two_switches("", VIDEO)), (20, 0));
    let redirect = "rule r vlan 100 -> redirect b";
    assert_eq!(fate(&two_switches(redirect, VIDEO)), (0, 20));
    let mut net = two_switches("", GROUP);
    bridge(&mut net, "one").l2 = Some(tables(&["a", "b"]));
    let (s, _) = run(&net);
    for stream in &s.streams {
        assert!(stream.frames_delivered > 0, "{}", stream.name);
        assert_eq!(stream.frames_lost, 0, "{}", stream.name);
    }
}
