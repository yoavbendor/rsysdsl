//! `network!`: rustc refuses a network whose structure is wrong, with an error at the name; and the
//! checks that a network read from SysML or JSON goes through instead.

use sysml_net::net::{ms, ns, us, Bridge, Bytes, Ecu, Release, Seconds, Sensor};

#[test]
fn rustc_refuses_a_wrong_structure() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/network_valid.rs");
    for wrong in [
        "bad_vlan",
        "bad_priority",
        "missing_rule",
        "rule_at_missing_port",
        "missing_port",
        "two_cables_in_a_port",
        "stream_without_cable",
        "missing_stream",
        "missing_setting",
        "wrong_unit",
    ] {
        t.compile_fail(format!("tests/ui/network_{wrong}.rs"));
    }
}

sysml_net::network! {
    /// Every device kind keeps its own settings for the ports it has.
    fn two_ports() -> Network = "zone";
    nodes {
        sw: Bridge [a, b] { port b vlans [7]; }
        cam: Sensor [eth] {}
        ecu: Ecu [left, right] { port right vlans [7]; }
    }
    links {
        one: cam.eth <-> sw.a { propagation_delay_s = ns(100.0); }
        two: ecu.right <-> sw.b {}
    }
    streams { video: cam.eth -> ecu.right vlan 7 pcp 3 {
        bytes_per_frame = Some(Bytes(9_000.0));
        release = Some(Release { period_s: Some(ms(10.0)), ..Release::default() });
    } }
    with |net| { net.gptp.grandmaster = Some("ecu".into()); }
}

#[test]
fn the_network_has_what_was_written() {
    let net = two_ports();
    let spec = net.to_spec().unwrap();
    assert!(spec.warnings.is_empty(), "{:?}", spec.warnings);
    let node = |name: &str| spec.nodes.iter().find(|n| n.name == name).unwrap();
    let ecu = &node("ecu").ports;
    assert_eq!((&*ecu[0].name, &*ecu[1].name), ("left", "right"));
    assert_eq!(ecu[1].vlans, [7]);
    assert_eq!(node("sw").ports[1].vlans, [7]);
    assert_eq!(spec.links[0].propagation_delay_s, ns(100.0));
    let traffic = &spec.streams[0].traffic;
    assert_eq!((traffic.vid, traffic.pcp), (Some(7), 3));
    assert_eq!(spec.streams[0].listener_port, Some(1));
}

#[test]
fn two_cables_in_a_port_are_found_when_the_model_is_read_too() {
    let mut net = two_ports();
    net.connect("spare", ("ecu", "left"), ("sw", "b"));
    let findings = sysml_net::check::check_config(&net.to_spec().unwrap());
    let shared = findings.iter().find(|f| f.check == "shared_port").unwrap();
    assert!(shared.is_error());
    assert_eq!(shared.message, "zone.sw.b has 2 cables: two, spare");
}

sysml_net::network! {
    /// Two cameras whose bursts share a small buffer, half a period apart.
    fn shifted_bursts() -> Network = "zone";
    nodes {
        sw: Bridge [a, b, c] { set { shared_buffer_b = Some(Bytes(64_000.0)); } }
        left: Sensor [eth] {}
        right: Sensor [eth] {}
        ecu: Ecu [eth] {}
    }
    links {
        one: left.eth <-> sw.a {}
        two: right.eth <-> sw.b {}
        three: ecu.eth <-> sw.c {}
    }
    streams {
        first: left.eth -> ecu.eth { bytes_per_frame = Some(Bytes(100_000.0)); release = burst(0.0); }
        second: right.eth -> ecu.eth { bytes_per_frame = Some(Bytes(100_000.0)); release = burst(0.016); }
    }
    with |net| { net.gptp.grandmaster = Some("ecu".into()); }
}

fn burst(phase_s: f64) -> Option<Release> {
    let pattern = sysml_net::net::TxPattern::SingleBurst;
    let period_s = Some(ms(32.0));
    Some(Release {
        period_s,
        phase_s: Seconds(phase_s),
        pattern,
        ..Release::default()
    })
}

/// A port that is not in the stream's VLAN throws its frames away; that is found before a run.
#[test]
fn a_listener_outside_the_vlan_is_an_error() {
    let refused = |net: &sysml_net::net::Network| {
        let findings = sysml_net::check::check_config(&net.to_spec().unwrap());
        let mut found = findings.into_iter().filter(|f| f.check == "vlan_mismatch");
        found.next().map(|f| f.message)
    };
    let mut net = shifted_bursts();
    assert_eq!(refused(&net), None);
    let tagged = sysml_net::net::Packetization {
        vid: Some(20),
        ..Default::default()
    };
    net.stream_mut("first").unwrap().packetization = Some(tagged);
    let message = refused(&net).unwrap();
    assert!(message.contains("zone.ecu.eth is in VLAN 1"), "{message}");
    net.port_mut("ecu", "eth").unwrap().vlans = vec![1, 20];
    assert_eq!(refused(&net), None);
}

/// Phases keep bursts apart only as far as the clocks agree, which takes a requirement.
#[test]
fn the_buffer_check_says_why_it_ignores_the_phases() {
    let overflow = |net: &sysml_net::net::Network| {
        let (findings, _) = sysml_net::check::check_all(&net.to_spec().unwrap());
        let mut found = findings
            .into_iter()
            .filter(|f| f.check == "buffer_overflow_risk");
        found.next().unwrap()
    };
    let mut net = shifted_bursts();
    let free = overflow(&net);
    assert!(free.is_error());
    assert!(
        free.message.contains("no SyncAccuracy requirement"),
        "{}",
        free.message
    );

    let sync = sysml_net::net::RequirementKind::SyncAccuracy {
        max_offset_s: us(1.0),
        settle_time_s: ms(500.0),
    };
    net.satisfy("clocks_agree", "gptp", sync);
    assert!(!overflow(&net).is_error());
}
