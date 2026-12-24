//! `network!`: rustc refuses a network whose structure is wrong, with an error at the name; and the
//! checks that a network read from SysML or JSON goes through instead.

use sysml_net::net::{Bridge, Ecu, Release, Sensor};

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
        one: cam.eth <-> sw.a { propagation_delay_s = 1e-7; }
        two: ecu.right <-> sw.b {}
    }
    streams { video: cam.eth -> ecu.right vlan 7 pcp 3 {
        bytes_per_frame = Some(9_000.0);
        release = Some(Release { period_s: Some(0.01), ..Release::default() });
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
    assert_eq!(spec.links[0].propagation_delay_s, 1e-7);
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
