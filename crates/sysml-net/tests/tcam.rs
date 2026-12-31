//! Bridge TCAM rules act on the bytes of the frames in flight (DESIGN 2026-12-18, step 4):
//! a rule written in the Rust model drops, re-marks or counts the frames it matches, and a rule
//! past the bridge's parser depth never matches and says so.

use std::cell::RefCell;
use std::rc::Rc;
use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::{ms, reference::baseline8, Bridge, Network, TcamAction, TcamRule};
use sysml_net::sim::{simulate_with_capture, CaptureRequest, NetSim, RunSummary};
use sysml_net::spec::{NetSpec, TraceLevel};
use sysml_net::wire;

/// Offset of the UDP destination port in a VLAN-tagged IPv4 frame: 18 + 20 + 2.
const UDP_DST_AT: u16 = 40;

fn short(mut net: Network) -> NetSpec {
    net.sim.duration_s = ms(400.0);
    net.sim.warmup_s = ms(100.0);
    net.sim.trace_level = TraceLevel::Summary;
    net.to_spec().unwrap()
}

fn bridge<'a>(net: &'a mut Network, name: &str) -> &'a mut Bridge {
    let n = net.node_mut(name).unwrap();
    n.as_any_mut()
        .downcast_mut::<sysml_net::net::reference::Tsn8PortBridge>()
        .map(|b| &mut b.bridge)
        .unwrap()
}

/// A rule on the UDP destination port of stream `stream` of `spec`.
fn on_stream(spec: &NetSpec, stream: &str, name: &str, action: TcamAction) -> TcamRule {
    let si = spec.streams.iter().position(|s| s.name == stream).unwrap();
    TcamRule {
        name: name.into(),
        ingress_ports: Vec::new(),
        match_envelope: false,
        normalize_untagged: false,
        counter: None,
        ingress_vlan: None,
        offset: UDP_DST_AT,
        value: (wire::UDP_DST_BASE + si as u16).to_be_bytes().to_vec(),
        mask: vec![0xff, 0xff],
        action,
        ..sysml_net::net::TcamRule::default()
    }
}

fn with_rule(at: &str, stream: &str, name: &str, action: TcamAction) -> NetSpec {
    let plain = short(baseline8());
    let rule = on_stream(&plain, stream, name, action);
    let mut net = baseline8();
    bridge(&mut net, at).tcam.push(rule);
    short(net)
}

fn stream<'a>(s: &'a RunSummary, name: &str) -> &'a sysml_net::sim::StreamSummary {
    s.streams.iter().find(|x| x.name == name).unwrap()
}

fn run_with_hits(spec: NetSpec) -> (RunSummary, f64) {
    let mut sim = NetSim::new(spec).unwrap();
    sim.advance_to(sim.spec.sim.duration_s.as_ns() as u64 - 1);
    let hits: f64 = sim
        .obs
        .paths()
        .iter()
        .filter(|p| p.contains(".tcam["))
        .map(|p| sim.obs.get(sim.obs.id(p).unwrap()))
        .sum();
    (sim.finish(), hits)
}

#[derive(Clone, Default)]
struct Collect(Rc<RefCell<Vec<CaptureRecord>>>);

impl CaptureSink for Collect {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.borrow_mut().push(r.clone());
        Ok(())
    }
}

fn capture(spec: NetSpec, glob: &str) -> Vec<CaptureRecord> {
    let sink = Collect::default();
    let req = CaptureRequest {
        ports: vec![glob.into()],
        sink: Box::new(sink.clone()),
    };
    simulate_with_capture(spec, None, Some(req)).unwrap();
    let v = sink.0.borrow().clone();
    v
}

/// The frames of `stream` in `recs` (egress), by their UDP destination port.
fn frames_of<'a>(spec: &NetSpec, stream: &str, recs: &'a [CaptureRecord]) -> Vec<&'a [u8]> {
    let si = spec.streams.iter().position(|s| s.name == stream).unwrap();
    let port = (wire::UDP_DST_BASE + si as u16).to_be_bytes();
    let at = UDP_DST_AT as usize;
    recs.iter()
        .filter(|r| r.direction == Direction::Egress)
        .map(|r| r.packet.bytes())
        .filter(|b| {
            b.len() > at + 2 && b[12..14] == [0x81, 0x00] && b[16..18] == [0x08, 0x00] && {
                // first fragment only: the UDP header is there
                let frag = u16::from_be_bytes([b[24], b[25]]) & 0x1fff;
                frag == 0 && b[at..at + 2] == port
            }
        })
        .collect()
}

#[test]
fn the_udp_port_offset_is_where_the_frames_carry_it() {
    let spec = short(baseline8());
    let recs = capture(spec.clone(), "*.sw1.p8");
    assert!(!frames_of(&spec, "sc1", &recs).is_empty());
}

#[test]
fn a_drop_rule_loses_only_the_matched_stream() {
    let plain = run_with_hits(short(baseline8()));
    assert_eq!(plain.1, 0.0);
    assert_eq!(stream(&plain.0, "sc1").frames_lost, 0);

    let (s, hits) = run_with_hits(with_rule("sw1", "sc1", "denySc1", TcamAction::Drop));
    let sc1 = stream(&s, "sc1");
    assert!(sc1.frames_released > 0);
    assert_eq!(sc1.frames_delivered, 0, "{sc1:?}");
    assert_eq!(sc1.frames_lost, sc1.frames_released);
    assert!(hits > 0.0);
    for other in ["sa1", "sa2", "sc2", "cmd"] {
        assert_eq!(stream(&s, other).frames_lost, 0, "{other}");
    }
}

#[test]
fn a_set_pcp_rule_remarks_the_bytes_on_the_wire() {
    let spec = with_rule("sw1", "sc1", "remark", TcamAction::SetPcp(2));
    let plain = short(baseline8());
    let before = capture(plain.clone(), "*.p8");
    let after = capture(spec.clone(), "*.p8");
    let pcp = |b: &[u8]| b[14] >> 5;
    let b = frames_of(&plain, "sc1", &before);
    let a = frames_of(&spec, "sc1", &after);
    assert!(!a.is_empty() && !b.is_empty());
    assert!(b.iter().all(|f| pcp(f) != 2), "plain pcp {}", pcp(b[0]));
    assert!(a.iter().all(|f| pcp(f) == 2));
    // the other stream on the trunk keeps its marking
    let sa2 = |recs: &[CaptureRecord], s: &NetSpec| {
        frames_of(s, "sa2", recs)
            .iter()
            .map(|f| pcp(f))
            .collect::<Vec<_>>()
    };
    let (b2, a2) = (sa2(&before, &plain), sa2(&after, &spec));
    assert!(!b2.is_empty(), "sa2 crosses the trunk (sw2.p8)");
    assert_eq!(b2, a2);
    // and the run sees the new class: the summary changes
    let (s1, _) = run_with_hits(plain);
    let (s2, _) = run_with_hits(spec);
    assert_ne!(
        serde_json::to_string(&s1.ports).unwrap(),
        serde_json::to_string(&s2.ports).unwrap()
    );
}

#[test]
fn a_count_rule_counts_and_changes_nothing_else() {
    let (plain, _) = run_with_hits(short(baseline8()));
    let (s, hits) = run_with_hits(with_rule("sw1", "sc1", "count", TcamAction::Count));
    assert!(hits > 0.0);
    let released = stream(&s, "sc1").frames_released as f64;
    assert!(hits >= released, "hits {hits} < released frames {released}");
    assert_eq!(
        serde_json::to_string(&plain.streams).unwrap(),
        serde_json::to_string(&s.streams).unwrap()
    );
}

#[test]
fn a_rule_past_the_parser_depth_warns_and_never_matches() {
    let plain = short(baseline8());
    let mut rule = on_stream(&plain, "sc1", "deep", TcamAction::Drop);
    let mut net = baseline8();
    let b = bridge(&mut net, "sw1");
    b.parser_depth_b = 32;
    rule.offset = UDP_DST_AT;
    b.tcam.push(rule);
    let spec = short(net);
    assert!(
        spec.warnings
            .iter()
            .any(|w| w.contains("beyond parserDepth = 32 B")),
        "{:?}",
        spec.warnings
    );
    let (s, hits) = run_with_hits(spec);
    assert_eq!(hits, 0.0);
    assert_eq!(stream(&s, "sc1").frames_lost, 0);
}

/// A stream's DSCP is on the wire (IPv4 TOS = DSCP << 2), and a TCAM rule can match on it.
#[test]
fn dscp_is_on_the_wire_and_a_rule_can_match_it() {
    use sysml_net::net::reference::SensorC32M30;
    let marked = || {
        let mut net = baseline8();
        net.part_mut::<SensorC32M30>("c1")
            .unwrap()
            .sensor
            .packetization
            .dscp = 46;
        net
    };
    let spec = short(marked());
    let recs = capture(spec.clone(), "*.p8");
    let sc1 = frames_of(&spec, "sc1", &recs);
    let sa2 = frames_of(&spec, "sa2", &recs);
    assert!(!sc1.is_empty() && !sa2.is_empty());
    assert!(
        sc1.iter().all(|f| f[19] == 46 << 2),
        "TOS {:#x}",
        sc1[0][19]
    );
    assert!(sa2.iter().all(|f| f[19] == 0));

    // Drop by DSCP: offset 19 (18 B tagged Ethernet + 1), the six DSCP bits.
    let mut net = marked();
    bridge(&mut net, "sw1").tcam.push(TcamRule {
        name: "dropEf".into(),
        ingress_ports: Vec::new(),
        match_envelope: false,
        normalize_untagged: false,
        counter: None,
        ingress_vlan: None,
        offset: 19,
        value: vec![46 << 2],
        mask: vec![0xfc],
        action: TcamAction::Drop,
        ..sysml_net::net::TcamRule::default()
    });
    let (s, hits) = run_with_hits(short(net));
    assert!(hits > 0.0);
    assert_eq!(stream(&s, "sc1").frames_delivered, 0);
    assert_eq!(stream(&s, "sa2").frames_lost, 0);
}
