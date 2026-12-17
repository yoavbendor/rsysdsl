//! Multicast: a talker's streams with the same `group` are sent once and replicated by the
//! bridges' forwarding tables; delivery and loss stay per listener.

use std::cell::RefCell;
use std::rc::Rc;
use sysml_net::capture::{CaptureRecord, CaptureSink};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::{simulate, simulate_with_capture, CaptureRequest, RunSummary};
use sysml_net::spec::NetSpec;
use sysml_net::wire;

/// The reference network plus two more streams from c1 (to ecu1 and act1). With `group`, all
/// three of c1's streams form one multicast group; `extra` is added to the act1 stream's body.
fn spec(group: bool, extra: &str, sets: &[&str]) -> NetSpec {
    let g = if group {
        r#" :>> group = "c1video";"#
    } else {
        ""
    };
    let text = sysml_net::NET_SENSORS_REF_SYSML
        .replace(
            "#stream flow sc1 of UdpDatagram from c1.eth to ecu2.eth { :>> criticality = Criticality::control;",
            &format!("#stream flow sc1 of UdpDatagram from c1.eth to ecu2.eth {{{g} :>> criticality = Criticality::control;"),
        )
        .replace(
            "        // stream -> path allocation",
            &format!(
                "        #stream flow sc1b of UdpDatagram from c1.eth to ecu1.eth {{{g} :>> criticality = Criticality::control; :>> deadline = 0.005 [s]; }}\n\
                 \x20       #stream flow sc1c of UdpDatagram from c1.eth to act1.eth {{{g} :>> criticality = Criticality::control; :>> deadline = 0.005 [s];{extra} }}\n\
                 \x20       // stream -> path allocation"
            ),
        );
    let units = vec![
        (
            "SysmlStdNet.sysml".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ),
        ("NetSensorsRef.sysml".to_string(), text),
    ];
    let mut overrides: Vec<Override> = ["sim.duration=0.5", "sim.warmup=0.1"]
        .iter()
        .chain(sets)
        .map(|s| s.parse().unwrap())
        .collect();
    overrides.dedup_by(|a, b| a.path == b.path);
    let opts = ElaborateOptions {
        root: None,
        overrides,
    };
    let s = elaborate_units(&units, &opts).unwrap();
    assert_eq!(
        s.streams
            .iter()
            .filter(|s| s.name.starts_with("sc1"))
            .count(),
        3
    );
    s
}

fn stream<'a>(r: &'a RunSummary, name: &str) -> &'a sysml_net::sim::StreamSummary {
    r.streams.iter().find(|s| s.name == name).unwrap()
}

/// Data frames a port sent (gPTP, at PCP 7 in queue 7, is left out: every gPTP port also
/// answers its neighbour's Pdelay requests).
fn port_tx(r: &RunSummary, suffix: &str) -> u64 {
    r.ports
        .iter()
        .find(|p| p.path.ends_with(suffix))
        .unwrap()
        .queues
        .iter()
        .filter(|q| !q.path.ends_with("queues[7]"))
        .map(|q| q.frames)
        .sum()
}

const C1: [&str; 3] = ["sc1", "sc1b", "sc1c"];

#[test]
fn a_group_is_sent_once_and_reaches_every_listener() {
    let (uni, _) = simulate(spec(false, "", &[])).unwrap();
    let (multi, _) = simulate(spec(true, "", &[])).unwrap();
    for n in C1 {
        let (u, m) = (stream(&uni, n), stream(&multi, n));
        assert_eq!(u.multicast_group, None);
        assert_eq!(m.multicast_group.as_deref(), Some("c1video"), "{n}");
        assert!(m.frames_released > 5, "{n}");
        assert_eq!(m.frames_released, u.frames_released, "{n}");
        assert_eq!(m.frames_lost, 0, "{n}");
        assert_eq!(
            m.frames_delivered + m.in_flight_at_end,
            m.frames_released,
            "{n}"
        );
    }
    // c1's own link carries one copy instead of three; the trunk one instead of two.
    let (u, m) = (
        port_tx(&uni, "c1.egress[eth]"),
        port_tx(&multi, "c1.egress[eth]"),
    );
    assert_eq!(u, 3 * m, "c1 egress: {u} unicast vs {m} multicast");
    let (u, m) = (
        port_tx(&uni, "sw1.egress[p8]"),
        port_tx(&multi, "sw1.egress[p8]"),
    );
    assert!(m < u, "trunk: {u} unicast vs {m} multicast");
    assert!(
        multi.warnings.iter().all(|w| !w.contains("multicast")),
        "{:?}",
        multi.warnings
    );
}

#[test]
fn a_full_multicast_table_drops_the_group_below_that_bridge_only() {
    let (r, obs) = simulate(spec(
        true,
        "",
        &[
            "sw2.multicastEntries=0",
            "sw2.unknownMulticast=UnknownMulticastAction::drop",
        ],
    ))
    .unwrap();
    // ecu1 hangs off sw1, which has an entry; ecu2 and act1 are behind sw2, which has none.
    let ok = stream(&r, "sc1b");
    assert_eq!(ok.frames_lost, 0);
    assert_eq!(
        ok.frames_delivered + ok.in_flight_at_end,
        ok.frames_released
    );
    for n in ["sc1", "sc1c"] {
        let s = stream(&r, n);
        assert_eq!(s.frames_delivered, 0, "{n}");
        assert_eq!(s.frames_lost + s.in_flight_at_end, s.frames_released, "{n}");
    }
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("sw2: multicast table holds 0 entries")),
        "{:?}",
        r.warnings
    );
    let misses = obs
        .paths()
        .iter()
        .position(|p| p.ends_with("sw2.multicastTable.misses"));
    assert!(misses.is_some(), "the table's miss counter is a state");
}

#[test]
fn a_member_with_other_traffic_is_sent_as_unicast() {
    let (r, _) = simulate(spec(true, " :>> bytesPerFrame = 2000.0 [B];", &[])).unwrap();
    assert_eq!(stream(&r, "sc1c").multicast_group, None);
    assert_eq!(
        stream(&r, "sc1").multicast_group.as_deref(),
        Some("c1video")
    );
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("sc1c: multicast group `c1video`")),
        "{:?}",
        r.warnings
    );
    let s = stream(&r, "sc1c");
    assert_eq!(s.frames_delivered + s.in_flight_at_end, s.frames_released);
}

#[derive(Clone, Default)]
struct Collect(Rc<RefCell<Vec<CaptureRecord>>>);
impl CaptureSink for Collect {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.borrow_mut().push(r.clone());
        Ok(())
    }
}

#[test]
fn group_frames_carry_the_group_addresses_on_the_wire() {
    let sink = Collect::default();
    let req = CaptureRequest {
        ports: vec!["*.ecu1.*".into(), "*.act1.*".into()],
        sink: Box::new(sink.clone()),
    };
    simulate_with_capture(spec(true, "", &[]), None, Some(req)).unwrap();
    let recs = sink.0.borrow();
    let mac = wire::group_mac(0, false);
    let group: Vec<_> = recs
        .iter()
        .filter(|r| r.packet.bytes()[..6] == mac)
        .collect();
    for port in ["ecu1", "act1"] {
        assert!(
            group.iter().any(|r| r.port.contains(port)),
            "no group frame at {port}"
        );
    }
    for r in &group {
        let b = r.packet.bytes();
        assert_eq!(&b[16..18], &[0x08, 0x00]);
        assert_eq!(
            &b[18 + 16..18 + 20],
            &wire::group_ipv4(0),
            "IPv4 destination"
        );
        assert_eq!(wire::checksum(&b[18..38], 0), 0);
    }
}

#[test]
fn a_copy_lost_on_one_branch_is_lost_only_for_the_listeners_below_it() {
    let mut s = spec(true, "", &[]);
    let trunk = s.links.iter_mut().find(|l| l.name == "trunk").unwrap();
    trunk.bit_error_rate = 2e-6;
    let (r, _) = simulate(s).unwrap();
    let ok = stream(&r, "sc1b"); // ecu1, before the trunk
    assert_eq!(ok.frames_lost, 0);
    let behind: u64 = ["sc1", "sc1c"]
        .iter()
        .map(|n| stream(&r, n).frames_lost)
        .sum();
    assert!(
        behind > 0,
        "bit errors on the trunk lose frames for ecu2 and act1"
    );
}

/// Final value of a state, from the observer.
fn last(obs: &sysml_net::observe::Observer, suffix: &str) -> f64 {
    let id = obs
        .paths()
        .iter()
        .position(|p| p.ends_with(suffix))
        .unwrap_or_else(|| panic!("{suffix}"));
    obs.get(id as u32)
}

#[test]
fn a_group_without_an_entry_is_flooded_by_default() {
    let (r, obs) = simulate(spec(true, "", &["sw2.multicastEntries=0"])).unwrap();
    // sw2 floods: ecu2 and act1 still get the group, and so does every other station on sw2.
    for n in C1 {
        let s = stream(&r, n);
        assert_eq!(
            (s.frames_lost, s.frames_delivered + s.in_flight_at_end),
            (0, s.frames_released),
            "{n}"
        );
    }
    assert!(last(&obs, "sw2.multicastTable.misses") > 0.0);
    for other in ["a2", "b2", "c2", "d2"] {
        assert!(
            last(&obs, &format!(".{other}.stack.unwantedFrames")) > 0.0,
            "{other}"
        );
    }
    assert_eq!(
        last(&obs, ".a1.stack.unwantedFrames"),
        0.0,
        "sw1 has the entry: no flooding there"
    );
}

#[test]
fn a_broadcast_stream_reaches_every_end_station() {
    let (r, obs) = simulate(spec(false, " :>> broadcast = true;", &[])).unwrap();
    let s = stream(&r, "sc1c");
    assert_eq!(s.multicast_group.as_deref(), Some("broadcast"));
    assert_eq!(
        (s.frames_lost, s.frames_delivered + s.in_flight_at_end),
        (0, s.frames_released)
    );
    for other in ["a1", "b1", "d1", "a2", "b2", "c2", "d2", "ecu1", "ecu2"] {
        assert!(
            last(&obs, &format!(".{other}.stack.unwantedFrames")) > 0.0,
            "{other}"
        );
    }
    // The talker never gets its own broadcast back.
    assert_eq!(last(&obs, ".c1.stack.unwantedFrames"), 0.0);
}

#[test]
fn flooding_in_a_loop_is_a_storm_and_is_warned_about() {
    // A second trunk closes a loop between the two switches.
    let mut s = spec(
        false,
        " :>> broadcast = true;",
        &["sim.duration=0.05", "sim.warmup=0"],
    );
    let mut extra = s.links.iter().find(|l| l.name == "trunk").unwrap().clone();
    extra.name = "trunk2".into();
    let (sw1, sw2) = (extra.a.0, extra.b.0);
    let free = |s: &NetSpec, n: usize| {
        (0..s.nodes[n].ports.len())
            .find(|&p| !s.links.iter().any(|l| l.a == (n, p) || l.b == (n, p)))
            .unwrap()
    };
    extra.a = (sw1, free(&s, sw1));
    extra.b = (sw2, free(&s, sw2));
    s.links.push(extra);
    let (r, obs) = simulate(s).unwrap();
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("broadcast storm") && w.contains("trunk2")),
        "{:?}",
        r.warnings
    );
    // Each broadcast copy keeps circulating: far more copies arrive than were sent.
    let sent = stream(&r, "sc1c").frames_released as f64;
    assert!(
        last(&obs, ".a1.stack.unwantedFrames") > 10.0 * sent,
        "{}",
        last(&obs, ".a1.stack.unwantedFrames")
    );
}
